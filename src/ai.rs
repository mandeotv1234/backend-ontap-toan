//! Gọi Claude để soạn đề, giải kiểm tra lại và giải thích từng câu.
use crate::{
    App,
    attempts::ensure_not_in_exam,
    auth::{Student, Teacher, User},
    claude_code,
    error::*,
    exams::{QuestionIn, TOPICS, insert_question, owns_exam},
    grading, images, row, rows,
};
use anthropic::{
    ApiErrorKind, CallError, Client,
    types::messages::{
        ContentBlockParam, EffortLevel, JsonOutputFormat, MessageCreateParams, MessageParam, OutputConfig, StopReason,
    },
};
use base64::Engine;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use rand::seq::SliceRandom;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::HashMap, convert::Infallible};
use uuid::Uuid;

const MAX_PROMPT: usize = 4000;

#[derive(Deserialize, Serialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Kind {
    /// Trắc nghiệm 4 phương án, một đáp án đúng
    Mcq,
    /// Đúng/sai gồm 4 ý
    Tf,
    /// Trả lời ngắn bằng một số
    Short,
}
#[derive(Deserialize, Serialize, JsonSchema, Clone, Copy)]
enum Level {
    #[serde(rename = "NB")]
    Nb,
    #[serde(rename = "TH")]
    Th,
    #[serde(rename = "VD")]
    Vd,
    #[serde(rename = "VDC")]
    Vdc,
}
#[derive(Deserialize, JsonSchema)]
struct GenQuestion {
    kind: Kind,
    /// Tên chuyên đề, lấy đúng từ danh sách đã cho
    topic: String,
    level: Level,
    stem: String,
    /// Mã SVG của hình minh họa nếu câu cần hình; không cần thì null
    #[serde(default)]
    figure: Option<String>,
    /// mcq: 4 phương án; tf: 4 ý; short: để rỗng
    #[serde(default)]
    options: Vec<String>,
    /// Lời giải từng bước; không nhắc tới chữ cái A, B, C, D
    #[serde(default)]
    solution: String,
    /// mcq: vị trí phương án đúng, từ 0 đến 3; loại khác: null
    #[serde(default)]
    correct_option: Option<u8>,
    /// tf: 4 giá trị đúng/sai theo thứ tự ý; loại khác: để rỗng
    #[serde(default)]
    correct_statements: Vec<bool>,
    /// short: đáp án là một số, ví dụ "12,5"; loại khác: null
    #[serde(default)]
    short_answer: Option<String>,
}
#[derive(Deserialize, JsonSchema)]
struct GenExam {
    title: String,
    /// 10, 11 hoặc 12
    grade: i32,
    /// Thời gian làm bài tính bằng phút
    duration_min: i32,
    questions: Vec<GenQuestion>,
}
#[derive(Deserialize, JsonSchema)]
struct Solved {
    /// Số thứ tự câu, bắt đầu từ 1
    number: usize,
    correct_option: Option<u8>,
    correct_statements: Vec<bool>,
    short_answer: Option<String>,
    /// Ghi ngắn gọn nếu đề sai, thiếu dữ kiện hoặc có nhiều đáp án đúng; nếu ổn thì null
    problem: Option<String>,
}
#[derive(Deserialize, JsonSchema)]
struct SolvedAll {
    answers: Vec<Solved>,
}

fn answer_of(kind: Kind, option: Option<u8>, statements: &[bool], short: &Option<String>) -> Value {
    match kind {
        Kind::Mcq => json!(option),
        Kind::Tf => json!(statements),
        Kind::Short => json!(short.as_deref().map(|s| s.trim().replace('.', ","))),
    }
}
impl GenQuestion {
    fn into_question(self) -> QuestionIn {
        let answer = answer_of(self.kind, self.correct_option, &self.correct_statements, &self.short_answer);
        let name = |v: Value| v.as_str().unwrap_or_default().to_owned();
        QuestionIn {
            kind: name(json!(self.kind)),
            topic: self.topic,
            level: name(json!(self.level)),
            stem: self.stem,
            options: self.options,
            answer,
            solution: self.solution,
            points: None,
            review_flag: None,
            figure: self.figure.as_deref().and_then(images::clean_svg),
        }
    }
}
/// Tách câu dùng được và lý do loại các câu còn lại.
fn sort_out(raw: Vec<GenQuestion>) -> (Vec<QuestionIn>, Vec<String>) {
    let (mut good, mut skipped) = (vec![], vec![]);
    for (i, q) in raw.into_iter().enumerate() {
        let q = q.into_question();
        match q.check() {
            Ok(()) => good.push(q),
            Err(e) => skipped.push(format!("Câu {}: {}", i + 1, e.1)),
        }
    }
    (good, skipped)
}
/// Mô hình hay đặt đáp án đúng ở cùng một vị trí, nên xáo lại các phương án.
fn shuffle_options(q: &mut QuestionIn) {
    if let ("mcq", Some(right)) = (q.kind.as_str(), q.answer.as_u64()) {
        let mut perm: Vec<usize> = (0..4).collect();
        perm.shuffle(&mut rand::rng());
        q.options = perm.iter().map(|&i| q.options[i].clone()).collect();
        q.answer = json!(perm.iter().position(|&i| i as u64 == right));
    }
}

fn author_rules() -> String {
    let topics = TOPICS.iter().map(|(g, t)| format!("- Lớp {g}: {}", t.join("; "))).collect::<Vec<_>>().join("\n");
    format!(
        "Bạn là giáo viên Toán THPT Việt Nam giàu kinh nghiệm, soạn đề theo Chương trình GDPT 2018.

Chuyên đề được phép dùng (ghi đúng tên này vào trường topic):
{topics}

Loại câu:
- mcq: 4 phương án, đúng một phương án đúng, các phương án nhiễu xuất phát từ lỗi sai thường gặp.
- tf: một tình huống chung và 4 ý, mỗi ý đúng hoặc sai độc lập, độ khó tăng dần.
- short: đáp án là một số nguyên hoặc số thập phân hữu hạn, tối đa 4 ký tự kể cả dấu trừ và dấu phẩy. Nếu phải làm tròn thì nói rõ trong đề.
Mức độ: NB nhận biết, TH thông hiểu, VD vận dụng, VDC vận dụng cao.

Yêu cầu:
- Làm theo đúng số câu, chuyên đề, mức độ và thời gian giáo viên nêu. Điều gì không nêu thì tự chọn hợp lý. Nếu giáo viên muốn đề theo cấu trúc tốt nghiệp THPT: 12 câu mcq, 4 câu tf, 6 câu short, 90 phút.
- Chỉ dùng kiến thức trong chương trình của khối lớp đó.
- Đề phải đủ dữ kiện. Bảng số liệu viết bằng bảng Markdown.
- Câu nào cần nhìn mới hiểu (đọc đồ thị, bảng biến thiên, hình học, hình khối thực tế) thì vẽ hình vào trường figure; câu khác để null và không nhắc tới hình. Nếu người ra đề yêu cầu có hình thì làm theo.
- figure là một thẻ <svg> hoàn chỉnh có xmlns và viewBox rộng 400 đến 520, nền trắng, nét #14213d, điểm nhấn #1d56d6, chữ font sans-serif cỡ 14 đến 16, chỉ dùng path, line, polyline, polygon, circle, ellipse, rect, text. Tính tọa độ từ dữ kiện để hình đúng: đường cong lấy ít nhất 40 điểm theo công thức hàm số để nét trơn, không gãy khúc, trục có mũi tên và số; hình không gian dùng nét đứt cho cạnh khuất; nhãn không đè lên nét. Không ghi đáp án lên hình.
- Công thức viết bằng LaTeX trong $...$, công thức đứng riêng trong $$...$$. Số thập phân dùng dấu phẩy, trong LaTeX viết {{,}}.
- Tự giải từng câu trước khi chốt đáp án. Lời giải viết từng bước cho học sinh tự học, nêu kiến thức dùng tới. Thứ tự phương án sẽ bị xáo nên không gọi phương án theo chữ cái.
- Viết tiếng Việt có dấu."
    )
}

// ---------- Gọi API ----------

fn client(app: &App) -> Res<&Client> {
    app.ai.as_ref().ok_or_else(|| AppError(StatusCode::SERVICE_UNAVAILABLE, "Chưa bật AI trên máy chủ. Giáo viên có thể dùng cách dán thủ công.".into()))
}
/// Claude Code là tài khoản cá nhân của thầy, học sinh không được dùng qua đó.
fn available(app: &App, student: bool) -> bool {
    app.ai.is_some() || (app.claude_code && !student)
}
fn ensure_available(app: &App, student: bool) -> Res<()> {
    if available(app, student) { Ok(()) } else { client(app).map(|_| ()) }
}
fn call_error(e: &CallError) -> String {
    tracing::error!("claude: {e}");
    match e {
        CallError::Api(e) if matches!(e.kind(), ApiErrorKind::RateLimit | ApiErrorKind::Overloaded) => "AI đang quá tải, hãy thử lại sau ít phút",
        CallError::Api(e) if matches!(e.kind(), ApiErrorKind::Authentication | ApiErrorKind::PermissionDenied) => "API key của AI không hợp lệ, hãy báo quản trị viên",
        CallError::Api(_) => "AI từ chối yêu cầu, có thể do hết tiền trong tài khoản API hoặc sai tên model. Hãy báo quản trị viên",
        CallError::Timeout(_) => "AI trả lời quá lâu, hãy thử lại",
        _ => "Không kết nối được tới AI, hãy thử lại",
    }
    .into()
}
/// Schema theo mẫu số chung của các nhà cung cấp: trường nào cũng bắt buộc, và lựa chọn cố định viết bằng enum.
fn schema_of<T: JsonSchema>() -> Value {
    fn tidy(v: &mut Value) {
        match v {
            Value::Array(a) => a.iter_mut().for_each(tidy),
            Value::Object(o) => {
                for key in ["oneOf", "anyOf"] {
                    let fixed: Option<Vec<Value>> = o.get(key).and_then(Value::as_array).and_then(|a| a.iter().map(|x| x.get("const").cloned()).collect());
                    if let Some(values) = fixed {
                        o.remove(key);
                        o.insert("type".into(), json!("string"));
                        o.insert("enum".into(), json!(values));
                    }
                }
                if let Some(names) = o.get("properties").and_then(Value::as_object).map(|p| p.keys().cloned().collect::<Vec<_>>()) {
                    o.insert("required".into(), json!(names));
                }
                o.values_mut().for_each(tidy);
            }
            _ => {}
        }
    }
    let mut schema = JsonOutputFormat::for_type::<T>().schema;
    tidy(&mut schema);
    schema
}
/// Yêu cầu Claude trả về JSON đúng kiểu T, đồng thời ghi lại lượng token đã dùng.
async fn ask<T: DeserializeOwned + JsonSchema>(app: &App, user: Uuid, usage_kind: &str, system: String, prompt: String, effort: EffortLevel) -> Result<T, String> {
    if app.claude_code {
        let schema = schema_of::<T>().to_string();
        let reply = claude_code::ask(&app.gen_model, &system, &prompt, &schema).await?;
        record(app, user, usage_kind, reply.input_tokens, reply.output_tokens).await;
        return serde_json::from_value(reply.output).map_err(|e| {
            tracing::error!("claude code output: {e}");
            "AI trả về dữ liệu không đúng dạng, hãy thử lại".into()
        });
    }
    let ai = client(app).map_err(|e| e.1)?;
    let params = MessageCreateParams::new(&*app.gen_model, [MessageParam::user(prompt)], 64_000)
        .system(system)
        .output_config(OutputConfig::new().effort(effort).format(JsonOutputFormat::new(schema_of::<T>())));
    let stream = ai.messages().create_stream(params).accumulate().await.map_err(|e| call_error(&e))?;
    let msg = stream.final_message().await.map_err(|e| {
        tracing::error!("claude stream: {e}");
        "Mất kết nối với AI giữa chừng, hãy thử lại".to_owned()
    })?;
    record(app, user, usage_kind, msg.usage.input_tokens as i64, msg.usage.output_tokens as i64).await;
    match msg.stop_reason {
        Some(StopReason::MaxTokens) => return Err("Đề quá dài, hãy giảm số câu rồi thử lại".into()),
        Some(StopReason::Refusal) => return Err("AI từ chối yêu cầu này, hãy viết lại nội dung".into()),
        _ => {}
    }
    msg.parse_output::<T>().map_err(|e| {
        tracing::error!("claude output: {e}");
        "AI trả về dữ liệu không đúng dạng, hãy thử lại".into()
    })
}

async fn limit(app: &App, key: &str) -> Res<i32> {
    Ok(sqlx::query_scalar("select value from settings where key = $1").bind(key).fetch_one(&app.db).await?)
}
/// Trừ một lượt trong ngày; cộng dồn nguyên tử nên gửi song song cũng không vượt hạn mức.
async fn charge(app: &App, user: Uuid, kind: &str, max: i32) -> Res<()> {
    let ok: Option<i32> = if max > 0 {
        sqlx::query_scalar("insert into ai_usage (user_id, day, kind, calls) values ($1, (now() at time zone 'Asia/Ho_Chi_Minh')::date, $2, 1)
            on conflict (user_id, day, kind) do update set calls = ai_usage.calls + 1 where ai_usage.calls < $3 returning calls")
            .bind(user).bind(kind).bind(max).fetch_optional(&app.db).await?
    } else {
        None
    };
    ok.map(|_| ()).ok_or_else(|| AppError(StatusCode::TOO_MANY_REQUESTS, format!("Đã dùng hết {max} lượt AI của hôm nay, mai quay lại nhé")))
}
async fn refund(app: &App, user: Uuid, kind: &str) {
    let _ = sqlx::query("update ai_usage set calls = greatest(calls - 1, 0) where user_id = $1 and kind = $2 and day = (now() at time zone 'Asia/Ho_Chi_Minh')::date")
        .bind(user).bind(kind).execute(&app.db).await;
}
async fn record(app: &App, user: Uuid, kind: &str, input: i64, output: i64) {
    let _ = sqlx::query("insert into ai_usage (user_id, day, kind, input_tokens, output_tokens) values ($1, (now() at time zone 'Asia/Ho_Chi_Minh')::date, $2, $3, $4)
        on conflict (user_id, day, kind) do update set input_tokens = ai_usage.input_tokens + excluded.input_tokens, output_tokens = ai_usage.output_tokens + excluded.output_tokens")
        .bind(user).bind(kind).bind(input).bind(output).execute(&app.db).await;
}
pub async fn status(State(app): State<App>, user: User) -> JsonRes {
    let used = rows!(&app.db, "select kind, calls from ai_usage where user_id = $1 and day = (now() at time zone 'Asia/Ho_Chi_Minh')::date", user.id);
    let used = |k: &str| used.as_array().into_iter().flatten().find(|r| r["kind"] == k).map_or(0, |r| r["calls"].as_i64().unwrap_or(0));
    let student = user.role == "student";
    Ok(Json(json!({
        "enabled": available(&app, student),
        "generate": { "used": used("generate"), "limit": limit(&app, if student { "student_gen_daily" } else { "teacher_gen_daily" }).await? },
        "chat": { "used": used("chat"), "limit": limit(&app, "student_chat_daily").await? },
    })))
}

// ---------- Tạo đề ----------

#[derive(Deserialize)]
pub struct GenerateIn {
    prompt: String,
    grade: Option<i32>,
}
fn check_prompt(p: &str) -> Res<()> {
    if p.trim().chars().count() < 5 {
        return Err(bad("Hãy mô tả đề cần tạo, ví dụ: 10 câu về đạo hàm lớp 11"));
    }
    if p.chars().count() > MAX_PROMPT {
        return Err(bad("Yêu cầu quá dài (tối đa 4000 ký tự)"));
    }
    Ok(())
}
fn exam_request(b: &GenerateIn) -> String {
    let grade = b.grade.map_or(String::new(), |g| format!("Khối lớp: {g} (bắt buộc, kể cả khi yêu cầu bên dưới nhắc tới lớp khác)\n"));
    format!("{grade}Yêu cầu của người ra đề:\n<yeu_cau>\n{}\n</yeu_cau>", b.prompt.trim())
}
/// Tạo đề mất vài phút nên chạy nền; trình duyệt hỏi lại trạng thái qua `job`.
pub async fn generate(State(app): State<App>, user: User, Json(mut b): Json<GenerateIn>) -> JsonRes {
    check_prompt(&b.prompt)?;
    let student = user.role == "student";
    if !student {
        b.grade = user.author_grade()?.or(b.grade);
    }
    ensure_available(&app, student)?;
    if student {
        ensure_not_in_exam(&app, user.id).await?;
    }
    let max = limit(&app, if student { "student_gen_daily" } else { "teacher_gen_daily" }).await?;
    let running: bool = sqlx::query_scalar("select exists(select 1 from ai_jobs where user_id = $1 and status = 'running')").bind(user.id).fetch_one(&app.db).await?;
    if running {
        return Err(conflict("Đang có một đề được tạo, hãy chờ xong rồi tạo tiếp"));
    }
    charge(&app, user.id, "generate", max).await?;
    let job: Uuid = sqlx::query_scalar("insert into ai_jobs (user_id, step, runner) values ($1, 'Đang xếp hàng', $2) returning id").bind(user.id).bind(app.runner()).fetch_one(&app.db).await?;
    tokio::spawn(async move {
        let result = {
            let _slot = app.gen_slots.acquire().await.expect("semaphore open");
            build_exam(&app, job, &user, &b, student).await
        };
        let (status, exam, error) = match result {
            Ok(id) => ("done", Some(id), None),
            Err(e) => {
                refund(&app, user.id, "generate").await;
                ("failed", None, Some(e))
            }
        };
        if let Err(e) = sqlx::query("update ai_jobs set status = $2, exam_id = $3, error = $4 where id = $1").bind(job).bind(status).bind(exam).bind(error).execute(&app.db).await {
            tracing::error!("job {job}: {e}");
        }
    });
    Ok(Json(json!({ "id": job })))
}
async fn step(app: &App, job: Uuid, text: &str) {
    let _ = sqlx::query("update ai_jobs set step = $2 where id = $1").bind(job).bind(text).execute(&app.db).await;
}
async fn build_exam(app: &App, job: Uuid, user: &User, b: &GenerateIn, student: bool) -> Result<Uuid, String> {
    step(app, job, "AI đang soạn câu hỏi và lời giải").await;
    let mut prompt = exam_request(b);
    if student {
        prompt.push_str("\n\nĐây là đề tự luyện của một học sinh: tối đa 10 câu, không dùng câu cần hình.");
    }
    let raw: GenExam = ask(app, user.id, "generate", author_rules(), prompt, EffortLevel::Medium).await?;
    let (mut questions, skipped) = sort_out(raw.questions);
    if student {
        questions.truncate(10);
    }
    if questions.is_empty() {
        return Err("AI chưa tạo được câu nào dùng được, hãy mô tả rõ hơn rồi thử lại".into());
    }
    questions.iter_mut().for_each(shuffle_options);
    step(app, job, "AI đang giải lại từng câu để kiểm tra đáp án").await;
    verify(app, user.id, &mut questions).await;
    if student {
        // Không có giáo viên duyệt nên chỉ giữ câu đã kiểm tra khớp và không phụ thuộc hình AI vẽ.
        questions.retain(|q| q.review_flag.is_none() && q.figure.is_none());
        if questions.is_empty() {
            return Err("Các câu vừa tạo chưa đủ tin cậy, hãy thử lại".into());
        }
    }
    let note = if skipped.is_empty() { String::new() } else { format!("Đã bỏ {} câu AI tạo không đúng dạng.", skipped.len()) };
    save_exam(app, user, &raw.title, &note, b.grade.unwrap_or(raw.grade), raw.duration_min, &questions, student).await.map_err(|e| e.1)
}
#[allow(clippy::too_many_arguments)]
async fn save_exam(app: &App, user: &User, title: &str, note: &str, grade: i32, minutes: i32, questions: &[QuestionIn], practice: bool) -> Res<Uuid> {
    let questions = attach_figures(app, user.id, questions).await?;
    let title: String = title.trim().chars().take(200).collect();
    let mut tx = app.db.begin().await?;
    let id: Uuid = sqlx::query_scalar("insert into exams (owner_id, title, description, grade, duration_min, kind, status) values ($1,$2,$3,$4,$5,$6,$7) returning id")
        .bind(user.id).bind(if title.is_empty() { "Đề ôn tập".into() } else { title }).bind(note).bind(grade.clamp(10, 12)).bind(minutes.clamp(1, 300))
        .bind(if practice { "practice" } else { "exam" }).bind(if practice { "published" } else { "draft" }).fetch_one(&mut *tx).await?;
    for q in &questions {
        insert_question(&mut tx, id, q).await?;
    }
    tx.commit().await?;
    Ok(id)
}
/// Lưu hình AI vẽ rồi chèn vào cuối đề bài. Hình nào cũng cần giáo viên nhìn qua vì máy không tự kiểm tra được nét vẽ.
async fn attach_figures(app: &App, owner: Uuid, questions: &[QuestionIn]) -> Res<Vec<QuestionIn>> {
    let mut out = questions.to_vec();
    for q in &mut out {
        if let Some(svg) = q.figure.take() {
            q.stem = format!("{}\n\n{}", q.stem.trim_end(), images::insert_svg(app, owner, &svg).await?);
            q.review_flag.get_or_insert("Hình do AI vẽ, thầy cô xem hình đã đúng với đề chưa.".into());
        }
    }
    Ok(out)
}
/// Giải lại độc lập, không cho xem đáp án cũ. Câu nào lệch hoặc không kiểm tra được thì gắn cờ.
async fn verify(app: &App, user: Uuid, questions: &mut [QuestionIn]) {
    let sheet = questions.iter().enumerate().map(|(i, q)| {
        let options = q.options.iter().enumerate().map(|(j, o)| format!("[{j}] {o}")).collect::<Vec<_>>().join("\n");
        let figure = q.figure.as_deref().map_or(String::new(), |f| format!("\nHình của câu này (mã SVG):\n{f}"));
        format!("### Câu {} (loại {})\n{}{figure}\n{options}", i + 1, q.kind, q.stem)
    }).collect::<Vec<_>>().join("\n\n");
    let system = "Bạn là người phản biện đề Toán THPT. Tự giải từng câu từ đầu rồi điền đáp án: mcq ghi correct_option là số trong ngoặc vuông; tf ghi correct_statements gồm 4 giá trị đúng/sai theo thứ tự ý; short ghi short_answer là một số dùng dấu phẩy thập phân. Trường không dùng thì để null hoặc rỗng. Nếu câu sai đề, thiếu dữ kiện hoặc không có đúng một đáp án thì ghi vào problem. Câu có hình thì đối chiếu tọa độ trong mã SVG với dữ kiện, hình sai cũng ghi vào problem.";
    let solved = ask::<SolvedAll>(app, user, "generate", system.into(), sheet, EffortLevel::Medium).await;
    let by_number: HashMap<usize, Solved> = match solved {
        Ok(s) => s.answers.into_iter().map(|a| (a.number, a)).collect(),
        Err(_) => HashMap::new(),
    };
    for (i, q) in questions.iter_mut().enumerate() {
        q.review_flag = match by_number.get(&(i + 1)) {
            None => Some("AI chưa kiểm tra lại được câu này, thầy cô xem giúp đáp án.".into()),
            Some(s) => compare(q, s),
        };
    }
}
fn compare(q: &QuestionIn, s: &Solved) -> Option<String> {
    if let Some(p) = s.problem.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        return Some(format!("AI thấy có vấn đề: {p}"));
    }
    let (kind, shown) = match q.kind.as_str() {
        "mcq" => (Kind::Mcq, s.correct_option.map_or("không có".into(), |i| ["A", "B", "C", "D"].get(i as usize).unwrap_or(&"?").to_string())),
        "tf" => (Kind::Tf, s.correct_statements.iter().map(|b| if *b { "Đúng" } else { "Sai" }).collect::<Vec<_>>().join(", ")),
        _ => (Kind::Short, s.short_answer.clone().unwrap_or("không có".into())),
    };
    let theirs = answer_of(kind, s.correct_option, &s.correct_statements, &s.short_answer);
    (grading::grade(&q.kind, &q.answer, &theirs) < 1.0).then(|| format!("AI giải lại ra đáp án khác: {shown}. Hãy kiểm tra trước khi duyệt."))
}
pub async fn job(State(app): State<App>, user: User, Path(id): Path<Uuid>) -> JsonRes {
    Ok(Json(row!(&app.db, "select id, status, step, exam_id, error, extract(epoch from now() - created_at)::int seconds from ai_jobs where id = $1 and user_id = $2", id, user.id)))
}

#[derive(Deserialize)]
pub struct OneIn {
    instruction: String,
    grade: i32,
    /// Câu hiện tại nếu muốn đổi; bỏ trống nếu tạo mới
    base: Option<QuestionIn>,
}
/// Trả về bản nháp một câu cho trình soạn, chưa ghi vào đề.
pub async fn one_question(State(app): State<App>, Teacher(t): Teacher, Json(b): Json<OneIn>) -> JsonRes {
    check_prompt(&b.instruction)?;
    t.check_grade(b.grade)?;
    ensure_available(&app, false)?;
    charge(&app, t.id, "question", limit(&app, "teacher_gen_daily").await?.saturating_mul(5)).await?;
    let base = b.base.map_or(String::new(), |q| format!("\n\nCâu hiện tại cần thay hoặc sửa:\n{}", json!({ "kind": q.kind, "topic": q.topic, "level": q.level, "stem": q.stem, "options": q.options, "answer": q.answer })));
    let prompt = format!("Soạn đúng một câu hỏi cho lớp {}.\n<yeu_cau>\n{}\n</yeu_cau>{base}", b.grade, b.instruction.trim());
    let made: Result<GenQuestion, String> = ask(&app, t.id, "question", author_rules(), prompt, EffortLevel::Medium).await;
    let checked = made.and_then(|q| { let q = q.into_question(); q.check().map(|_| q).map_err(|e| e.1) });
    match checked {
        Ok(mut q) => {
            shuffle_options(&mut q);
            let q = attach_figures(&app, t.id, &[q]).await?.remove(0);
            Ok(Json(json!({ "kind": q.kind, "topic": q.topic, "level": q.level, "stem": q.stem, "options": q.options, "answer": q.answer, "solution": q.solution })))
        }
        Err(e) => {
            refund(&app, t.id, "question").await;
            Err(AppError(StatusCode::BAD_GATEWAY, e))
        }
    }
}

// ---------- Cách dán thủ công ----------

pub async fn manual_prompt(Teacher(t): Teacher, Json(mut b): Json<GenerateIn>) -> JsonRes {
    check_prompt(&b.prompt)?;
    b.grade = t.author_grade()?.or(b.grade);
    let shape = r#"{"title":"...","grade":12,"duration_min":45,"questions":[
 {"kind":"mcq","topic":"...","level":"NB","stem":"...","figure":null,"options":["...","...","...","..."],"solution":"...","correct_option":0},
 {"kind":"tf","topic":"...","level":"TH","stem":"...","options":["...","...","...","..."],"solution":"...","correct_statements":[true,false,true,false]},
 {"kind":"short","topic":"...","level":"VD","stem":"...","options":[],"solution":"...","short_answer":"12,5"}]}"#;
    Ok(Json(json!({ "prompt": format!("{}\n\n{}\n\nChỉ trả về một khối JSON hợp lệ theo mẫu dưới đây, không viết gì thêm. correct_option tính từ 0. Trong figure dùng dấu nháy đơn cho thuộc tính SVG. Dấu \\ của LaTeX trong JSON phải viết thành \\\\.\n\n{shape}", author_rules(), exam_request(&b)) })))
}
#[derive(Deserialize)]
pub struct ImportIn {
    text: String,
    exam_id: Option<Uuid>,
}
pub async fn import(State(app): State<App>, Teacher(t): Teacher, Json(b): Json<ImportIn>) -> JsonRes {
    let grade = t.author_grade()?;
    let raw = parse_pasted(&b.text).map_err(bad)?;
    let (questions, skipped) = sort_out(raw.questions);
    if questions.is_empty() {
        return Err(bad(skipped.first().cloned().unwrap_or("Không thấy câu hỏi nào trong nội dung đã dán".into())));
    }
    let id = if let Some(id) = b.exam_id {
        owns_exam(&app, id, t.id).await?;
        let used: bool = sqlx::query_scalar("select exists(select 1 from attempts where exam_id = $1)").bind(id).fetch_one(&app.db).await?;
        if used {
            return Err(conflict("Đề đã có học sinh làm nên không thể thêm câu"));
        }
        let questions = attach_figures(&app, t.id, &questions).await?;
        let mut tx = app.db.begin().await?;
        for q in &questions {
            insert_question(&mut tx, id, q).await?;
        }
        tx.commit().await?;
        id
    } else {
        save_exam(&app, &t, &raw.title, "", grade.unwrap_or(raw.grade), raw.duration_min, &questions, false).await?
    };
    Ok(Json(json!({ "id": id, "added": questions.len(), "skipped": skipped })))
}
fn parse_pasted(text: &str) -> Result<GenExam, String> {
    let (Some(a), Some(z)) = (text.find('{'), text.rfind('}')) else { return Err("Nội dung dán vào không có khối JSON".into()) };
    if a > z {
        return Err("Nội dung dán vào không có khối JSON".into());
    }
    let raw = &text[a..=z];
    // "\frac" viết một dấu \ vẫn là JSON hợp lệ nhưng biến thành ký tự điều khiển, nên phải dò cả trường hợp đó.
    let value = match serde_json::from_str::<Value>(raw) {
        Ok(v) if !control_chars(&v) => v,
        first => serde_json::from_str(&double_latex_slashes(raw)).or(first).map_err(|e| format!("JSON không hợp lệ ở dòng {}", e.line()))?,
    };
    serde_json::from_value(value).map_err(|e| format!("Thiếu hoặc sai trường dữ liệu: {e}"))
}
fn control_chars(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains(['\u{8}', '\u{c}', '\t', '\r']),
        Value::Array(a) => a.iter().any(control_chars),
        Value::Object(o) => o.values().any(control_chars),
        _ => false,
    }
}
fn double_latex_slashes(raw: &str) -> String {
    const N_COMMANDS: [&str; 9] = ["neq", "ne", "nu", "nabla", "notin", "not", "ni", "nmid", "nearrow"];
    let mut out = String::with_capacity(raw.len() + 64);
    let mut rest = raw;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let next = tail.chars().next().unwrap_or(' ');
        let word: String = tail.chars().take_while(char::is_ascii_alphabetic).collect();
        let keep = match next {
            '"' | '\\' | '/' => true,
            'n' => !N_COMMANDS.contains(&word.as_str()),
            'u' => tail.len() > 4 && tail.as_bytes()[1..5].iter().all(u8::is_ascii_hexdigit),
            _ => false,
        };
        out.push_str(if keep { "\\" } else { "\\\\" });
        if keep {
            out.push(next);
            rest = &tail[next.len_utf8()..];
        } else {
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

// ---------- Hỏi AI về một câu đã làm ----------

const TUTOR: &str = "Bạn là gia sư Toán THPT Việt Nam, đang giúp một học sinh xem lại bài đã nộp. Xưng 'mình', gọi học sinh là 'bạn', giọng thân thiện và khích lệ.

- Trả lời đúng điều học sinh hỏi. Khi giải thích cách giải, đi từng bước ngắn và nói vì sao làm bước đó. Nếu học sinh chọn sai, chỉ ra lỗi có khả năng đã mắc.
- Khi được hỏi cách học, nêu kiến thức cần nắm, dấu hiệu nhận dạng và cách luyện cụ thể.
- Khi được nhờ cho câu tương tự, ra câu mới cùng dạng, để học sinh tự làm trước rồi mới đưa lời giải nếu họ yêu cầu.
- Đáp án trong đề do giáo viên duyệt. Nếu bạn giải ra khác, nói rõ chỗ khác và khuyên học sinh hỏi lại giáo viên.
- Chỉ dùng kiến thức THPT theo Chương trình 2018. Nếu câu hỏi không liên quan tới việc học Toán, nhẹ nhàng đưa về bài.
- Công thức viết bằng LaTeX trong $...$ hoặc $$...$$. Trả lời gọn, bằng tiếng Việt.

Cuối mỗi câu trả lời luôn thêm đúng phần sau, kể cả khi các lượt trước trong hội thoại không có:
<<<GOI_Y>>>
ba dòng, mỗi dòng là một câu mà chính học sinh này có thể muốn nhắn tiếp ngay lúc này
Các câu đó viết bằng lời học sinh (xưng 'mình'), viết hoa chữ đầu câu, tối đa 12 từ, không dùng LaTeX, không đánh số, bám sát điều vừa trao đổi: hỏi sâu vào bước vừa nêu, trả lời hoặc xin gợi ý cho câu bạn vừa ra, hoặc thử cách khác. Không lặp lại câu học sinh đã hỏi, không viết câu chung chung dùng cho bài nào cũng được.";

const NEXT: &str = "<<<GOI_Y>>>";
/// Số byte đầu của câu trả lời được phép hiện: dừng trước dấu tách, kể cả khi dấu mới về một phần.
fn shown(answer: &str) -> usize {
    answer.find(NEXT).unwrap_or_else(|| {
        let held = (1..NEXT.len()).rev().find(|&n| answer.ends_with(&NEXT[..n])).unwrap_or(0);
        answer.len() - held
    })
}
fn suggestions(answer: &str, most: usize) -> Vec<String> {
    let Some((_, tail)) = answer.split_once(NEXT) else { return vec![] };
    tail.lines()
        .map(|l| l.trim().trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '-' | '*' | '•' | '.' | ')' | ' ')).trim_matches('"').trim().to_owned())
        .filter(|l| !l.is_empty() && l.chars().count() <= 120)
        .take(most)
        .collect()
}

const STARTERS: &str = "Một học sinh THPT vừa nộp bài và đang xem lại một câu Toán. Viết sẵn bốn câu mà chính học sinh này nên hỏi gia sư đầu tiên, hợp với kết quả của em ở câu này.

- Làm sai: hỏi trúng chỗ sai. Ít nhất một câu nêu thẳng kết quả em đã chọn (câu trả lời ngắn thì nói 'mình ra') và hỏi vì sao nó không đúng, một câu hỏi về bước hoặc công thức dễ nhầm của bài, một câu xin bài tương tự để sửa đúng lỗi đó.
- Đúng một phần: hỏi về đúng những ý đã sai hoặc bỏ trống, gọi tên ý a, b, c, d.
- Bỏ trống: hỏi nên bắt đầu từ đâu, dấu hiệu nhận dạng, công thức cần dùng.
- Làm đúng: không giải thích lại bài. Hỏi cách nhanh hơn, xin bài nâng cao từ chính bài này, hỏi nếu đổi một dữ kiện cụ thể trong đề thì sao, hoặc kiến thức nối tiếp.

Mỗi câu phải nhắc tới nội dung riêng của bài (tên hàm số, đại lượng, bước giải, con số), không viết câu dùng được cho bài nào cũng được. Viết bằng lời học sinh, xưng 'mình', viết hoa chữ đầu câu, tối đa 14 từ, không dùng LaTeX, không gọi phương án theo chữ cái A, B, C, D. Bốn câu hỏi về bốn điều khác nhau.

Chỉ trả về dòng <<<GOI_Y>>> rồi bốn dòng, mỗi dòng một câu, không đánh số.";
/// Lời dặn về kết quả của câu, kèm từng ý đúng sai đối với câu bốn ý.
fn outcome(q: &Value) -> String {
    let kind = q["kind"].as_str().unwrap_or("");
    let blank = q["response"].is_null() || q["response"].as_array().is_some_and(|a| a.iter().all(Value::is_null));
    let earned = grading::grade(kind, &q["answer"], &q["response"]);
    let mut out = if blank { "BỎ TRỐNG" } else if earned >= 1.0 { "LÀM ĐÚNG" } else if earned > 0.0 { "ĐÚNG MỘT PHẦN" } else { "LÀM SAI" }.to_owned();
    if let (false, "tf", Some(right), Some(mine)) = (blank, kind, q["answer"].as_array(), q["response"].as_array()) {
        for ((name, r), m) in ["a", "b", "c", "d"].iter().zip(right).zip(mine) {
            out.push_str(&format!("\n- Ý {name}: {}", if m.is_null() { "bỏ trống" } else if m == r { "trả lời đúng" } else { "trả lời sai" }));
        }
    }
    out
}
/// Gợi ý mở đầu theo đúng câu hỏi và câu trả lời. Không tính vào lượt hỏi của học sinh.
pub async fn starters(State(app): State<App>, Student(s): Student, Path((attempt, question)): Path<(Uuid, Uuid)>) -> JsonRes {
    let q = reviewable_question(&app, s.id, attempt, question).await?;
    ensure_not_in_exam(&app, s.id).await?;
    let ai = client(&app)?;
    // Đề được sửa hoặc trả lời khác đi thì khóa cũng khác.
    let key: String = sqlx::query_scalar("select md5($1)").bind(json!([q["stem"], q["options"], q["answer"], q["response"]]).to_string()).fetch_one(&app.db).await?;
    let saved: Option<Value> = sqlx::query_scalar("select suggestions from ai_starters where question_id = $1 and key = $2").bind(question).bind(&key).fetch_optional(&app.db).await?;
    if let Some(v) = saved {
        return Ok(Json(v));
    }
    let prompt = format!("{}\n\nKết quả của học sinh: {}", about(&q), outcome(&q));
    let params = MessageCreateParams::new(&*app.chat_model, [MessageParam::user(prompt)], 4_000).system(STARTERS).output_config(OutputConfig::new().effort(EffortLevel::Low));
    let fail = |e: String| AppError(StatusCode::BAD_GATEWAY, e);
    let mut stream = ai.messages().create_stream(params).accumulate().await.map_err(|e| fail(call_error(&e)))?;
    let mut answer = String::new();
    while let Some(event) = stream.try_next().await.map_err(|e| fail(e.to_string()))? {
        answer.push_str(event.text_delta().unwrap_or_default());
    }
    if let Ok(m) = stream.final_message().await {
        record(&app, s.id, "starters", m.usage.input_tokens, m.usage.output_tokens).await;
    }
    let list = suggestions(&answer, 4);
    if list.len() < 3 {
        return Err(fail("AI chưa viết được gợi ý".into()));
    }
    sqlx::query("insert into ai_starters (question_id, key, suggestions) values ($1, $2, $3) on conflict do nothing").bind(question).bind(&key).bind(json!(list)).execute(&app.db).await?;
    Ok(Json(json!(list)))
}

async fn reviewable_question(app: &App, student: Uuid, attempt: Uuid, question: Uuid) -> Res<Value> {
    Ok(row!(&app.db, "select q.kind, q.topic, q.level, q.stem, q.options, q.answer, q.solution, x.response, e.grade from attempts a join exam_questions q on q.exam_id = a.exam_id join exams e on e.id = a.exam_id
        left join attempt_answers x on x.attempt_id = a.id and x.question_id = q.id where a.id = $1 and q.id = $2 and a.student_id = $3 and attempt_reviewable(a)", attempt, question, student))
}
pub async fn chat_history(State(app): State<App>, Student(s): Student, Path((attempt, question)): Path<(Uuid, Uuid)>) -> JsonRes {
    reviewable_question(&app, s.id, attempt, question).await?;
    Ok(Json(rows!(&app.db, "select id, role, content, suggestions from ai_messages where attempt_id = $1 and question_id = $2 order by id", attempt, question)))
}
#[derive(Deserialize)]
pub struct ChatIn {
    message: String,
}
pub async fn chat(State(app): State<App>, Student(s): Student, Path((attempt, question)): Path<(Uuid, Uuid)>, Json(b): Json<ChatIn>) -> Res<Response> {
    let message = b.message.trim().to_owned();
    if message.is_empty() || message.chars().count() > 2000 {
        return Err(bad("Câu hỏi cần từ 1 đến 2000 ký tự"));
    }
    let q = reviewable_question(&app, s.id, attempt, question).await?;
    ensure_not_in_exam(&app, s.id).await?;
    let ai = client(&app)?.clone();
    charge(&app, s.id, "chat", limit(&app, "student_chat_daily").await?).await?;

    let past: Vec<(String, String)> = sqlx::query_as("select role, content from (select * from ai_messages where attempt_id = $1 and question_id = $2 order by id desc limit 20) m order by id")
        .bind(attempt).bind(question).fetch_all(&app.db).await?;
    let mut turns: Vec<MessageParam> = past.into_iter().map(|(r, c)| if r == "user" { MessageParam::user(c) } else { MessageParam::assistant(c) }).collect();
    turns.push(MessageParam::user(message.as_str()));
    let mut drawings = String::new();
    let mut pictures: Vec<ContentBlockParam> = vec![];
    for (mime, data) in images::referenced(&app, &format!("{} {} {}", q["stem"], q["options"], q["solution"])).await? {
        if mime == "image/svg+xml" {
            drawings.push_str(&format!("\n\nHình của câu (mã SVG):\n{}", String::from_utf8_lossy(&data)));
        } else {
            let source = json!({ "type": "base64", "media_type": mime, "data": base64::engine::general_purpose::STANDARD.encode(data) });
            pictures.extend(ContentBlockParam::try_from(json!({ "type": "image", "source": source })).ok());
        }
    }
    if !pictures.is_empty() {
        pictures.push(ContentBlockParam::from("Đây là hình của câu đang xem."));
        turns.insert(0, MessageParam::user(pictures));
    }
    let context = format!(
        "{TUTOR}\n\n{}{drawings}", about(&q)
    );
    let params = MessageCreateParams::new(&*app.chat_model, turns, 16_000).system(context).output_config(OutputConfig::new().effort(EffortLevel::Low));

    let events = async_stream::stream! {
        let send = |v: Value| Ok::<_, Infallible>(Event::default().data(v.to_string()));
        let mut stream = match ai.messages().create_stream(params).accumulate().await {
            Ok(s) => s,
            Err(e) => {
                refund(&app, s.id, "chat").await;
                yield send(json!({ "error": call_error(&e) }));
                return;
            }
        };
        let mut answer = String::new();
        let mut sent = 0;
        loop {
            match stream.try_next().await {
                Ok(Some(event)) => if let Some(t) = event.text_delta() {
                    answer.push_str(t);
                    let end = shown(&answer);
                    if end > sent {
                        yield send(json!({ "text": &answer[sent..end] }));
                        sent = end;
                    }
                },
                Ok(None) => break,
                Err(e) => {
                    tracing::error!("claude chat: {e}");
                    refund(&app, s.id, "chat").await;
                    yield send(json!({ "error": "Mất kết nối với AI giữa chừng, hãy thử lại" }));
                    return;
                }
            }
        }
        if let Ok(m) = stream.final_message().await {
            record(&app, s.id, "chat", m.usage.input_tokens, m.usage.output_tokens).await;
        }
        let next = suggestions(&answer, 3);
        // Hết câu trả lời mà không thấy dấu tách thì phần đang giữ lại là nội dung thật.
        let end = answer.find(NEXT).unwrap_or(answer.len());
        if end > sent {
            yield send(json!({ "text": &answer[sent..end] }));
        }
        let answer = answer[..end].trim_end();
        if answer.is_empty() {
            refund(&app, s.id, "chat").await;
            yield send(json!({ "error": "AI chưa trả lời được câu này, hãy hỏi theo cách khác" }));
            return;
        }
        let saved = sqlx::query("insert into ai_messages (attempt_id, question_id, role, content, suggestions) values ($1,$2,'user',$3,'[]'), ($1,$2,'assistant',$4,$5)")
            .bind(attempt).bind(question).bind(&message).bind(answer).bind(json!(next)).execute(&app.db).await;
        if let Err(e) = saved {
            tracing::error!("save chat: {e}");
        }
        yield send(json!({ "done": true }));
    };
    Ok((
        [("cache-control", "no-cache, no-transform"), ("x-accel-buffering", "no")],
        Sse::new(events).keep_alive(KeepAlive::default()),
    )
        .into_response())
}
/// Đề, đáp án, câu trả lời và lời giải, viết thành lời cho AI đọc.
fn about(q: &Value) -> String {
    format!(
        "Câu đang xem (lớp {}, chuyên đề {}):\n{}\n\n{}\n\nĐáp án đúng: {}\nHọc sinh đã trả lời: {}\n\nLời giải trong đề:\n{}",
        q["grade"], q["topic"].as_str().unwrap_or(""), q["stem"].as_str().unwrap_or(""),
        q["options"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|o| format!("- {o}")).collect::<Vec<_>>().join("\n"),
        in_words(q, &q["answer"]), in_words(q, &q["response"]), q["solution"].as_str().unwrap_or("")
    )
}
/// Học sinh thấy phương án đã xáo, nên nói bằng nội dung thay vì chữ cái.
fn in_words(q: &Value, v: &Value) -> String {
    match (q["kind"].as_str(), v) {
        (_, Value::Null) => "bỏ trống".into(),
        (Some("mcq"), v) => v.as_u64().and_then(|i| q["options"][i as usize].as_str()).unwrap_or("?").into(),
        (Some("tf"), Value::Array(a)) => a.iter().map(|b| match b.as_bool() { Some(true) => "Đúng", Some(false) => "Sai", None => "bỏ trống" }).collect::<Vec<_>>().join(", "),
        (_, v) => v.as_str().unwrap_or("?").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(stem: &str) -> String {
        format!(r#"Đây là đề: ```json
{{"title":"T","grade":12,"duration_min":15,"questions":[{{"kind":"short","topic":"Đạo hàm","level":"NB","stem":"{stem}","short_answer":"2.5"}}]}}
```"#)
    }
    #[test]
    fn follow_ups_are_split_from_the_answer() {
        let full = "Đạo hàm là $2x$.\n<<<GOI_Y>>>\n- Vì sao là 2x?\n2. Mình thử lại nhé\n\n\"Cho mình gợi ý\"\nthừa";
        assert_eq!(suggestions(full, 3), ["Vì sao là 2x?", "Mình thử lại nhé", "Cho mình gợi ý"]);
        // Dù bị cắt ở đâu thì học sinh cũng không thấy dấu tách.
        for (i, _) in full.char_indices() {
            let part = &full[..i];
            assert!(!part[..shown(part)].contains("<<"), "{part}");
        }
        assert_eq!(shown("a < b"), 5);
        assert!(suggestions("không có", 3).is_empty());
    }
    #[test]
    fn outcome_names_the_wrong_statements() {
        let q = |kind: &str, answer: Value, response: Value| outcome(&json!({ "kind": kind, "answer": answer, "response": response }));
        assert_eq!(q("mcq", json!(1), json!(1)), "LÀM ĐÚNG");
        assert_eq!(q("mcq", json!(1), json!(0)), "LÀM SAI");
        assert_eq!(q("short", json!("2,5"), Value::Null), "BỎ TRỐNG");
        assert_eq!(q("tf", json!([true, true, false, true]), json!([null, null, null, null])), "BỎ TRỐNG");
        assert_eq!(q("tf", json!([true, true, false, true]), json!([true, false, null, true])), "ĐÚNG MỘT PHẦN\n- Ý a: trả lời đúng\n- Ý b: trả lời sai\n- Ý c: bỏ trống\n- Ý d: trả lời đúng");
    }
    #[test]
    fn pasted_json_with_fences_and_escaped_latex() {
        let e = parse_pasted(&one(r"Tính $\\frac{1}{2}$\nTa có")).ok().unwrap();
        assert_eq!(e.questions[0].stem, "Tính $\\frac{1}{2}$\nTa có");
        let (good, skipped) = sort_out(e.questions);
        assert!(skipped.is_empty());
        assert_eq!(good[0].answer, json!("2,5"));
    }
    #[test]
    fn pasted_json_with_single_slashes_is_repaired() {
        for latex in [r"\frac{1}{2}", r"\sqrt{2} \times \beta", r"x \neq 0", r"\right)"] {
            let e = parse_pasted(&one(&format!("${latex}$ \\frac"))).ok().unwrap();
            assert_eq!(e.questions[0].stem, format!("${latex}$ \\frac"));
        }
    }
    #[test]
    fn schema_is_accepted_by_strict_providers() {
        fn check(v: &Value) {
            match v {
                Value::Array(a) => a.iter().for_each(check),
                Value::Object(o) => {
                    if let Some(p) = o.get("properties").and_then(Value::as_object) {
                        assert_eq!(o["required"].as_array().unwrap().len(), p.len());
                        assert_eq!(o["additionalProperties"], json!(false));
                    }
                    assert!(!o.contains_key("const") && !o.contains_key("oneOf"), "{v}");
                    o.values().for_each(check);
                }
                _ => {}
            }
        }
        let s = schema_of::<GenExam>();
        check(&s);
        check(&schema_of::<SolvedAll>());
        assert!(s.to_string().contains(r#"["mcq","tf","short"]"#), "{s}");
    }
    #[test]
    fn broken_questions_are_reported_not_imported() {
        let e: GenExam = serde_json::from_value(json!({"title":"","grade":12,"duration_min":1,"questions":[
            {"kind":"mcq","topic":"x","level":"NB","stem":"s","options":["1","2"],"correct_option":0},
            {"kind":"tf","topic":"x","level":"NB","stem":"s","options":["1","2","3","4"],"correct_statements":[true]}]})).unwrap();
        let (good, skipped) = sort_out(e.questions);
        assert_eq!((good.len(), skipped.len()), (0, 2));
    }
    #[test]
    fn shuffling_keeps_the_right_option() {
        for _ in 0..50 {
            let mut q = QuestionIn { kind: "mcq".into(), topic: "x".into(), level: "NB".into(), stem: "s".into(), options: ["a", "b", "c", "d"].map(String::from).to_vec(), answer: json!(2), solution: String::new(), points: None, review_flag: None, figure: None };
            shuffle_options(&mut q);
            assert_eq!(q.options[q.answer.as_u64().unwrap() as usize], "c");
        }
    }
}

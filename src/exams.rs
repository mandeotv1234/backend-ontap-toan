use crate::{App, auth::Teacher, error::*, grading, row, rows};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

pub const TOPICS: [(i32, &[&str]); 3] = [
    (10, &["Mệnh đề và tập hợp", "Bất phương trình bậc nhất hai ẩn", "Hệ thức lượng trong tam giác", "Vectơ", "Thống kê (mẫu số liệu không ghép nhóm)", "Hàm số bậc hai và đồ thị", "Tọa độ trong mặt phẳng", "Đại số tổ hợp", "Xác suất cổ điển"]),
    (11, &["Hàm số lượng giác và phương trình lượng giác", "Dãy số, cấp số cộng, cấp số nhân", "Thống kê (mẫu số liệu ghép nhóm)", "Quan hệ song song trong không gian", "Giới hạn và hàm số liên tục", "Hàm số mũ và hàm số lôgarit", "Quan hệ vuông góc trong không gian", "Quy tắc tính xác suất", "Đạo hàm"]),
    (12, &["Ứng dụng đạo hàm và khảo sát hàm số", "Vectơ trong không gian", "Mức độ phân tán của mẫu số liệu ghép nhóm", "Nguyên hàm và tích phân", "Tọa độ trong không gian", "Xác suất có điều kiện"]),
];
pub async fn topics() -> Json<Value> {
    Json(TOPICS.iter().map(|(g, t)| (g.to_string(), json!(t))).collect::<serde_json::Map<_, _>>().into())
}

#[derive(Deserialize, Clone, Debug)]
pub struct QuestionIn {
    pub kind: String,
    pub topic: String,
    pub level: String,
    pub stem: String,
    #[serde(default)]
    pub options: Vec<String>,
    pub answer: Value,
    #[serde(default)]
    pub solution: String,
    pub points: Option<f64>,
    /// Chỉ máy chủ tự gắn cờ, không nhận từ trình duyệt.
    #[serde(skip)]
    pub review_flag: Option<String>,
    /// SVG do AI vẽ, sẽ được lưu thành hình trước khi ghi câu hỏi.
    #[serde(skip)]
    pub figure: Option<String>,
}
impl QuestionIn {
    pub fn check(&self) -> Res<()> {
        if self.stem.len() + self.solution.len() + self.options.iter().map(String::len).sum::<usize>() > 60_000 {
            return Err(bad("Nội dung câu hỏi quá dài"));
        }
        if self.points.is_some_and(|p| !(0.01..=10.0).contains(&p)) {
            return Err(bad("Điểm mỗi câu phải từ 0,01 đến 10"));
        }
        grading::check_question(&self.kind, &self.level, &self.topic, &self.stem, &self.options, &self.answer).map_err(bad)
    }
    fn options_json(&self) -> Value {
        if self.kind == "short" { json!([]) } else { json!(self.options) }
    }
}
pub async fn insert_question(db: &mut PgConnection, exam: Uuid, q: &QuestionIn) -> Res<Uuid> {
    Ok(sqlx::query_scalar("insert into exam_questions (exam_id, position, kind, topic, level, stem, options, answer, solution, points, review_flag)
        values ($1, (select coalesce(max(position), 0) + 1 from exam_questions where exam_id = $1), $2,$3,$4,$5,$6,$7,$8,$9,$10) returning id")
        .bind(exam).bind(&q.kind).bind(&q.topic).bind(&q.level).bind(&q.stem).bind(q.options_json()).bind(&q.answer).bind(&q.solution)
        .bind(q.points.unwrap_or_else(|| grading::default_points(&q.kind))).bind(&q.review_flag).fetch_one(db).await?)
}

pub async fn owns_exam(app: &App, exam: Uuid, user: Uuid) -> Res<()> {
    let ok: bool = sqlx::query_scalar("select exists(select 1 from exams where id = $1 and owner_id = $2 and kind = 'exam')")
        .bind(exam).bind(user).fetch_one(&app.db).await?;
    if ok { Ok(()) } else { Err(not_found()) }
}
/// Khi đã có bài làm thì chỉ được sửa nội dung/đáp án, không thêm bớt câu.
async fn structure_editable(app: &App, exam: Uuid, user: Uuid) -> Res<()> {
    owns_exam(app, exam, user).await?;
    let used: bool = sqlx::query_scalar("select exists(select 1 from attempts where exam_id = $1)").bind(exam).fetch_one(&app.db).await?;
    if used { Err(conflict("Đề đã có học sinh làm nên không thể thêm, xóa hay đổi thứ tự câu")) } else { Ok(()) }
}
async fn touch(app: &App, exam: Uuid) -> Res<()> {
    sqlx::query("update exams set updated_at = now() where id = $1").bind(exam).execute(&app.db).await?;
    Ok(())
}

pub async fn list(State(app): State<App>, Teacher(t): Teacher) -> JsonRes {
    Ok(Json(rows!(&app.db, "select e.id, title, grade, category, duration_min, status, updated_at,
        (select count(*) from exam_questions where exam_id = e.id) questions, (select count(*) from exam_questions where exam_id = e.id and review_flag is not null) flags,
        (select count(*) from attempts where exam_id = e.id and submitted_at is not null) attempts
        from exams e where owner_id = $1 and kind = 'exam' order by updated_at desc", t.id)))
}
#[derive(Deserialize)]
pub struct ExamIn {
    title: String,
    #[serde(default)]
    description: String,
    grade: i32,
    duration_min: Option<i32>,
    /// hk1, hk2, tn hoặc bỏ trống
    category: Option<String>,
}
fn check_exam(b: &ExamIn) -> Res<()> {
    if b.title.trim().is_empty() || b.title.chars().count() > 200 {
        return Err(bad("Tên đề cần từ 1 đến 200 ký tự"));
    }
    if !(10..=12).contains(&b.grade) {
        return Err(bad("Khối lớp phải là 10, 11 hoặc 12"));
    }
    if b.duration_min.is_some_and(|d| !(1..=300).contains(&d)) {
        return Err(bad("Thời gian làm bài phải từ 1 đến 300 phút"));
    }
    if b.category.as_deref().is_some_and(|c| !["hk1", "hk2", "tn"].contains(&c)) {
        return Err(bad("Nhóm đề không hợp lệ"));
    }
    Ok(())
}
pub async fn create(State(app): State<App>, Teacher(t): Teacher, Json(b): Json<ExamIn>) -> JsonRes {
    check_exam(&b)?;
    t.check_grade(b.grade)?;
    let id: Uuid = sqlx::query_scalar("insert into exams (owner_id, title, description, grade, duration_min, category) values ($1,$2,$3,$4,$5,$6) returning id")
        .bind(t.id).bind(b.title.trim()).bind(b.description).bind(b.grade).bind(b.duration_min).bind(b.category).fetch_one(&app.db).await?;
    Ok(Json(json!({ "id": id })))
}
pub async fn info(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>) -> JsonRes {
    owns_exam(&app, id, t.id).await?;
    let mut o = row!(&app.db, "select id, title, description, grade, category, duration_min, status, updated_at, (select count(*) from attempts where exam_id = $1) attempts from exams where id = $1", id);
    o["questions"] = rows!(&app.db, "select id, position, kind, topic, level, stem, options, answer, solution, points, review_flag from exam_questions where exam_id = $1 order by position", id);
    o["assignments"] = rows!(&app.db, "select s.id, c.id class_id, c.name class_name, s.opens_at, s.closes_at, s.max_attempts, s.shuffle, s.show_answers,
        (select count(distinct student_id) from attempts where assignment_id = s.id and submitted_at is not null) submitted, (select count(*) from class_members where class_id = c.id) students
        from assignments s join classes c on c.id = s.class_id where exam_id = $1 order by s.created_at desc", id);
    Ok(Json(o))
}
pub async fn update(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>, Json(b): Json<ExamIn>) -> JsonRes {
    check_exam(&b)?;
    t.check_grade(b.grade)?;
    owns_exam(&app, id, t.id).await?;
    sqlx::query("update exams set title=$2, description=$3, grade=$4, duration_min=$5, category=$6, updated_at=now() where id=$1")
        .bind(id).bind(b.title.trim()).bind(b.description).bind(b.grade).bind(b.duration_min).bind(b.category).execute(&app.db).await?;
    Ok(Json(json!({})))
}
pub async fn delete(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>) -> JsonRes {
    structure_editable(&app, id, t.id).await.map_err(|e| if e.0 == axum::http::StatusCode::CONFLICT { conflict("Đề đã có học sinh làm nên không thể xóa") } else { e })?;
    sqlx::query("delete from exams where id = $1").bind(id).execute(&app.db).await?;
    Ok(Json(json!({})))
}
pub async fn duplicate(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>) -> JsonRes {
    owns_exam(&app, id, t.id).await?;
    let grade: i32 = sqlx::query_scalar("select grade from exams where id = $1").bind(id).fetch_one(&app.db).await?;
    t.check_grade(grade)?;
    let mut tx = app.db.begin().await?;
    let copy: Uuid = sqlx::query_scalar("insert into exams (owner_id, title, description, grade, duration_min, category) select owner_id, left(title, 188) || ' (bản sao)', description, grade, duration_min, category from exams where id=$1 returning id")
        .bind(id).fetch_one(&mut *tx).await?;
    sqlx::query("insert into exam_questions (exam_id, position, kind, topic, level, stem, options, answer, solution, points, review_flag)
        select $2, position, kind, topic, level, stem, options, answer, solution, points, review_flag from exam_questions where exam_id = $1")
        .bind(id).bind(copy).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": copy })))
}
#[derive(Deserialize)]
pub struct Publish {
    published: bool,
}
pub async fn publish(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>, Json(b): Json<Publish>) -> JsonRes {
    owns_exam(&app, id, t.id).await?;
    if b.published {
        let (n, flags): (i64, i64) = sqlx::query_as("select count(*), count(review_flag) from exam_questions where exam_id = $1").bind(id).fetch_one(&app.db).await?;
        if n == 0 {
            return Err(bad("Đề chưa có câu hỏi nào"));
        }
        if flags > 0 {
            return Err(bad(format!("Còn {flags} câu cần kiểm tra lại trước khi duyệt đề")));
        }
    } else {
        let assigned: bool = sqlx::query_scalar("select exists(select 1 from assignments where exam_id = $1)").bind(id).fetch_one(&app.db).await?;
        if assigned {
            return Err(conflict("Đề đã giao cho lớp nên không thể chuyển về bản nháp"));
        }
    }
    sqlx::query("update exams set status = $2, updated_at = now() where id = $1")
        .bind(id).bind(if b.published { "published" } else { "draft" }).execute(&app.db).await?;
    Ok(Json(json!({})))
}

pub async fn add_question(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>, Json(q): Json<QuestionIn>) -> JsonRes {
    q.check()?;
    structure_editable(&app, id, t.id).await?;
    let qid = insert_question(&mut *app.db.acquire().await?, id, &q).await?;
    touch(&app, id).await?;
    Ok(Json(json!({ "id": qid })))
}
/// Lưu câu hỏi cũng là xác nhận đã kiểm tra. Nếu đề đã có bài nộp thì chấm lại toàn bộ.
pub async fn update_question(State(app): State<App>, Teacher(t): Teacher, Path((id, qid)): Path<(Uuid, Uuid)>, Json(q): Json<QuestionIn>) -> JsonRes {
    q.check()?;
    owns_exam(&app, id, t.id).await?;
    let used: bool = sqlx::query_scalar("select exists(select 1 from attempts where exam_id = $1)").bind(id).fetch_one(&app.db).await?;
    let kind: Option<String> = sqlx::query_scalar("select kind from exam_questions where id=$1 and exam_id=$2").bind(qid).bind(id).fetch_optional(&app.db).await?;
    let kind = kind.ok_or_else(not_found)?;
    if used && kind != q.kind {
        return Err(conflict("Đề đã có học sinh làm nên không thể đổi loại câu hỏi"));
    }
    sqlx::query("update exam_questions set kind=$3, topic=$4, level=$5, stem=$6, options=$7, answer=$8, solution=$9, points=$10, review_flag=null where id=$1 and exam_id=$2")
        .bind(qid).bind(id).bind(&q.kind).bind(&q.topic).bind(&q.level).bind(&q.stem).bind(q.options_json()).bind(&q.answer).bind(&q.solution)
        .bind(q.points.unwrap_or_else(|| grading::default_points(&q.kind))).execute(&app.db).await?;
    touch(&app, id).await?;
    let regraded = if used { crate::attempts::regrade_exam(&app, id).await? } else { 0 };
    Ok(Json(json!({ "regraded": regraded })))
}
pub async fn confirm_question(State(app): State<App>, Teacher(t): Teacher, Path((id, qid)): Path<(Uuid, Uuid)>) -> JsonRes {
    owns_exam(&app, id, t.id).await?;
    sqlx::query("update exam_questions set review_flag = null where id=$1 and exam_id=$2").bind(qid).bind(id).execute(&app.db).await?;
    Ok(Json(json!({})))
}
pub async fn delete_question(State(app): State<App>, Teacher(t): Teacher, Path((id, qid)): Path<(Uuid, Uuid)>) -> JsonRes {
    structure_editable(&app, id, t.id).await?;
    sqlx::query("delete from exam_questions where id=$1 and exam_id=$2").bind(qid).bind(id).execute(&app.db).await?;
    touch(&app, id).await?;
    Ok(Json(json!({})))
}
#[derive(Deserialize)]
pub struct Ids {
    ids: Vec<Uuid>,
}
pub async fn reorder(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>, Json(b): Json<Ids>) -> JsonRes {
    structure_editable(&app, id, t.id).await?;
    sqlx::query("update exam_questions q set position = o.n from unnest($2::uuid[]) with ordinality o(id, n) where q.id = o.id and q.exam_id = $1")
        .bind(id).bind(b.ids).execute(&app.db).await?;
    Ok(Json(json!({})))
}
pub async fn add_from_bank(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>, Json(b): Json<Ids>) -> JsonRes {
    structure_editable(&app, id, t.id).await?;
    let done = sqlx::query("insert into exam_questions (exam_id, position, kind, topic, level, stem, options, answer, solution, points)
        select $1, (select coalesce(max(position),0) from exam_questions where exam_id=$1) + row_number() over (order by o.n), kind, topic, level, stem, options, answer, solution,
        case kind when 'mcq' then 0.25 when 'tf' then 1 else 0.5 end
        from unnest($2::uuid[]) with ordinality o(id, n) join bank_questions b on b.id = o.id where b.owner_id = $3 or b.is_public")
        .bind(id).bind(b.ids).bind(t.id).execute(&app.db).await?;
    touch(&app, id).await?;
    Ok(Json(json!({ "added": done.rows_affected() })))
}
pub async fn save_to_bank(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>, Json(b): Json<Ids>) -> JsonRes {
    owns_exam(&app, id, t.id).await?;
    // Bỏ qua câu trùng nội dung và câu còn chờ kiểm tra đáp án.
    let done = sqlx::query("insert into bank_questions (owner_id, kind, grade, topic, level, stem, options, answer, solution)
        select $3, q.kind, e.grade, q.topic, q.level, q.stem, q.options, q.answer, q.solution from exam_questions q join exams e on e.id = q.exam_id
        where q.exam_id = $1 and q.id = any($2) and q.review_flag is null and not exists (select 1 from bank_questions b where b.owner_id = $3 and b.stem = q.stem) order by q.position")
        .bind(id).bind(b.ids).bind(t.id).execute(&app.db).await?;
    Ok(Json(json!({ "added": done.rows_affected() })))
}

#[derive(Deserialize)]
pub struct BankFilter {
    grade: Option<i32>,
    #[serde(default)]
    topic: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    level: String,
    #[serde(default)]
    q: String,
    #[serde(default)]
    page: i64,
}
pub async fn bank(State(app): State<App>, Teacher(t): Teacher, Query(f): Query<BankFilter>) -> JsonRes {
    Ok(Json(rows!(&app.db, "select id, kind, grade, topic, level, stem, options, answer, solution, is_public, owner_id = $1 mine, count(*) over () total from bank_questions
        where (owner_id = $1 or is_public) and ($2::int is null or grade = $2) and ($3 = '' or topic = $3) and ($4 = '' or kind = $4) and ($5 = '' or level = $5) and ($6 = '' or strpos(lower(stem), lower($6)) > 0)
        order by created_at desc, id limit 20 offset $7", t.id, f.grade, f.topic, f.kind, f.level, f.q.trim(), f.page.clamp(0, 10_000) * 20)))
}
#[derive(Deserialize)]
pub struct BankIn {
    grade: i32,
    #[serde(default)]
    is_public: bool,
    #[serde(flatten)]
    q: QuestionIn,
}
fn check_bank(b: &BankIn) -> Res<()> {
    b.q.check()?;
    if (10..=12).contains(&b.grade) { Ok(()) } else { Err(bad("Khối lớp phải là 10, 11 hoặc 12")) }
}
pub async fn bank_add(State(app): State<App>, Teacher(t): Teacher, Json(b): Json<BankIn>) -> JsonRes {
    check_bank(&b)?;
    t.check_grade(b.grade)?;
    let id: Uuid = sqlx::query_scalar("insert into bank_questions (owner_id, kind, grade, topic, level, stem, options, answer, solution, is_public) values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) returning id")
        .bind(t.id).bind(&b.q.kind).bind(b.grade).bind(&b.q.topic).bind(&b.q.level).bind(&b.q.stem).bind(b.q.options_json()).bind(&b.q.answer).bind(&b.q.solution).bind(b.is_public).fetch_one(&app.db).await?;
    Ok(Json(json!({ "id": id })))
}
pub async fn bank_update(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>, Json(b): Json<BankIn>) -> JsonRes {
    check_bank(&b)?;
    t.check_grade(b.grade)?;
    let done = sqlx::query("update bank_questions set kind=$3, grade=$4, topic=$5, level=$6, stem=$7, options=$8, answer=$9, solution=$10, is_public=$11 where id=$1 and owner_id=$2")
        .bind(id).bind(t.id).bind(&b.q.kind).bind(b.grade).bind(&b.q.topic).bind(&b.q.level).bind(&b.q.stem).bind(b.q.options_json()).bind(&b.q.answer).bind(&b.q.solution).bind(b.is_public).execute(&app.db).await?;
    if done.rows_affected() == 0 { Err(not_found()) } else { Ok(Json(json!({}))) }
}
pub async fn bank_delete(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>) -> JsonRes {
    let done = sqlx::query("delete from bank_questions where id=$1 and owner_id=$2").bind(id).bind(t.id).execute(&app.db).await?;
    if done.rows_affected() == 0 { Err(not_found()) } else { Ok(Json(json!({}))) }
}

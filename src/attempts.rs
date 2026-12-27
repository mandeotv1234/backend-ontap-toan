use crate::{
    App,
    auth::{Student, Teacher},
    error::*,
    grading::{grade, to_displayed, to_original, valid_response},
    row, rows, session,
};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Duration, Utc};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, types::Json as Db};
use std::collections::HashMap;
use uuid::Uuid;

/// Bù độ trễ mạng cho lần lưu cuối cùng khi đồng hồ về 0.
const GRACE_SECS: i64 = 10;
/// Quá hạn chừng này giây mà chưa nộp thì máy chủ nộp hộ.
pub const LATE_SECS: i64 = GRACE_SECS + 5;

type Time = DateTime<Utc>;
type Rules = (Uuid, Time, Option<Time>, i32, bool, Option<i32>, i32);
type OpenAttempt = (Option<Time>, Option<Time>, Db<Vec<Slot>>);

/// Thứ tự câu và phương án mà riêng lượt làm này nhìn thấy.
#[derive(Serialize, Deserialize, Clone)]
struct Slot {
    q: Uuid,
    perm: Vec<usize>,
}

/// Chỉ bài của khối mình. Bài đang thi dở thì vẫn hiện dù vừa đổi khối, vì đồng hồ còn chạy.
pub async fn assignments(State(app): State<App>, Student(s): Student) -> JsonRes {
    finalize_overdue(&app).await?;
    Ok(Json(rows!(&app.db, "select s.id, e.title, e.grade, e.category, e.duration_min, c.id class_id, c.name class_name, u.name teacher, s.opens_at, s.closes_at, s.max_attempts, s.show_answers,
        (select count(*) from exam_questions where exam_id = e.id) questions, x.used, x.best, x.open_id, p.practiced, p.practice_id, h.done, h.last_id
        from classes c join assignments s on s.class_id = c.id left join users u on u.id = c.teacher_id join exams e on e.id = s.exam_id
        left join lateral (select count(*) used, max(score) best, (array_agg(id) filter (where submitted_at is null))[1] open_id
            from attempts where assignment_id = s.id and student_id = $1) x on true
        left join lateral (select count(submitted_at) practiced, (array_agg(id) filter (where submitted_at is null))[1] practice_id from attempts where practice_of = s.id and student_id = $1) p on true
        left join lateral (select count(*) done, (array_agg(id order by submitted_at desc))[1] last_id from attempts where s.id in (assignment_id, practice_of) and student_id = $1 and submitted_at is not null) h on true
        where not c.archived and (c.grade = $2 or x.open_id is not null) order by s.closes_at nulls last, s.created_at desc", s.id, s.grade)))
}
pub async fn history(State(app): State<App>, Student(s): Student) -> JsonRes {
    Ok(Json(rows!(&app.db, "select a.id, a.exam_id, e.title, e.grade, e.kind, a.started_at, a.submitted_at, a.score, a.practice_of is not null class_practice, attempt_reviewable(a) reviewable
        from attempts a join exams e on e.id = a.exam_id where a.student_id = $1 order by a.started_at desc limit 200", s.id)))
}

pub async fn start(State(app): State<App>, Student(s): Student, Path(id): Path<Uuid>) -> JsonRes {
    finalize_overdue(&app).await?;
    let a: Option<Rules> = sqlx::query_as(
        "select s.exam_id, s.opens_at, s.closes_at, s.max_attempts, s.shuffle, e.duration_min, c.grade from assignments s join exams e on e.id = s.exam_id join classes c on c.id = s.class_id where s.id = $1 and not c.archived")
        .bind(id).fetch_optional(&app.db).await?;
    let (exam, opens, closes, max, shuffle, minutes, grade) = a.ok_or_else(not_found)?;
    let open: Option<Uuid> = sqlx::query_scalar("select id from attempts where assignment_id = $1 and student_id = $2 and submitted_at is null")
        .bind(id).bind(s.id).fetch_optional(&app.db).await?;
    if let Some(open) = open {
        return Ok(Json(json!({ "id": open })));
    }
    if s.grade != Some(grade) {
        return Err(not_found());
    }
    let now = Utc::now();
    if now < opens {
        return Err(bad("Bài thi chưa mở"));
    }
    if closes.is_some_and(|c| now >= c) {
        return Err(bad("Bài thi đã đóng"));
    }
    let used: i64 = sqlx::query_scalar("select count(*) from attempts where assignment_id = $1 and student_id = $2").bind(id).bind(s.id).fetch_one(&app.db).await?;
    if used >= max as i64 {
        return Err(bad("Em đã dùng hết số lượt làm bài"));
    }
    let minutes = minutes.ok_or_else(|| bad("Đề này chưa đặt thời gian nên chỉ luyện được, không thi tính giờ được"))?;
    let end = now + Duration::minutes(minutes as i64);
    let deadline = closes.map_or(end, |c| c.min(end));
    join(&app, id, s.id).await?;
    create(&app, exam, Mode::Timed(id), s.id, shuffle, Some(deadline)).await
}
/// Luyện một bài của lớp: không tính giờ, không giới hạn lượt, không vào điểm của lớp. Bài đã đóng vẫn luyện được.
pub async fn practise(State(app): State<App>, Student(s): Student, Path(id): Path<Uuid>) -> JsonRes {
    ensure_not_in_exam(&app, s.id).await?;
    let a: Option<(Uuid, Time, bool)> = sqlx::query_as("select s.exam_id, s.opens_at, s.shuffle from assignments s join classes c on c.id = s.class_id where s.id = $1 and not c.archived and c.grade = $2")
        .bind(id).bind(s.grade).fetch_optional(&app.db).await?;
    let (exam, opens, shuffle) = a.ok_or_else(not_found)?;
    if Utc::now() < opens {
        return Err(bad("Bài thi chưa mở"));
    }
    join(&app, id, s.id).await?;
    create(&app, exam, Mode::Practice(id), s.id, shuffle, None).await
}
/// Làm bài của lớp nào thì có tên trong danh sách lớp đó.
async fn join(app: &App, assignment: Uuid, student: Uuid) -> Res<()> {
    sqlx::query("insert into class_members (class_id, student_id) select class_id, $2 from assignments where id = $1 on conflict do nothing").bind(assignment).bind(student).execute(&app.db).await?;
    Ok(())
}
enum Mode {
    Timed(Uuid),
    Practice(Uuid),
    /// Đề tự luyện riêng, không thuộc lớp nào
    Own,
}
/// Lượt luyện tập cá nhân, không giới hạn số lần.
pub async fn start_practice(app: &App, exam: Uuid, student: Uuid) -> JsonRes {
    let minutes: Option<Option<i32>> = sqlx::query_scalar("select duration_min from exams where id = $1 and owner_id = $2 and kind = 'practice'")
        .bind(exam).bind(student).fetch_optional(&app.db).await?;
    let minutes = minutes.ok_or_else(not_found)?;
    create(app, exam, Mode::Own, student, true, minutes.map(|m| Utc::now() + Duration::minutes(m as i64))).await
}
async fn create(app: &App, exam: Uuid, mode: Mode, student: Uuid, shuffle: bool, deadline: Option<Time>) -> JsonRes {
    let (assignment, practice_of) = match mode {
        Mode::Timed(a) => (Some(a), None),
        Mode::Practice(a) => (None, Some(a)),
        Mode::Own => (None, None),
    };
    let mut qs: Vec<(Uuid, String)> = sqlx::query_as("select id, kind from exam_questions where exam_id = $1 order by position").bind(exam).fetch_all(&app.db).await?;
    let layout: Vec<Slot> = {
        let mut rng = rand::rng();
        if shuffle {
            qs.shuffle(&mut rng);
            // Vẫn giữ thứ tự ba phần của đề.
            qs.sort_by_key(|(_, k)| match k.as_str() { "mcq" => 0, "tf" => 1, _ => 2 });
        }
        qs.into_iter()
            .map(|(q, kind)| {
                let mut perm: Vec<usize> = (0..4).collect();
                if shuffle && kind == "mcq" {
                    perm.shuffle(&mut rng);
                }
                Slot { q, perm }
            })
            .collect()
    };
    let id: Option<Uuid> = sqlx::query_scalar("insert into attempts (assignment_id, practice_of, exam_id, student_id, layout, deadline_at) values ($1,$2,$3,$4,$5,$6) on conflict do nothing returning id")
        .bind(assignment).bind(practice_of).bind(exam).bind(student).bind(Db(layout)).bind(deadline).fetch_optional(&app.db).await?;
    let id = match id {
        Some(id) => {
            if let Some(end) = deadline {
                session::open(app, id, student, end).await;
            }
            id
        }
        // Bấm hai lần hoặc mở hai tab: dùng lại lượt vừa tạo.
        None => sqlx::query_scalar("select id from attempts where coalesce(assignment_id, practice_of) = $1 and (practice_of is not null) = $3 and student_id = $2 and submitted_at is null").bind(assignment.or(practice_of)).bind(student).bind(practice_of.is_some()).fetch_one(&app.db).await?,
    };
    Ok(Json(json!({ "id": id })))
}

/// `answers` quyết định có kèm đáp án và lời giải hay không. Giáo viên chỉ xem các lần thi, không xem lần luyện của học sinh.
async fn render(app: &App, id: Uuid, answers: bool, teacher: bool) -> Res<Value> {
    let mut o = row!(&app.db, "select a.id, a.exam_id, a.assignment_id, a.practice_of, e.title, e.kind, a.started_at, a.deadline_at, a.submitted_at, a.score, a.tab_leaves, u.name student, now() server_now,
        s.show_answers, s.closes_at from attempts a join exams e on e.id = a.exam_id join users u on u.id = a.student_id left join assignments s on s.id = coalesce(a.assignment_id, a.practice_of) where a.id = $1", id);
    o["reviewable"] = json!(answers);
    // Mọi lần đã nộp của cùng một bài, cũ trước mới sau.
    o["tries"] = rows!(&app.db, "select b.id, b.score, b.submitted_at, b.assignment_id is null practice from attempts a join attempts b on b.student_id = a.student_id and b.exam_id = a.exam_id
        and coalesce(b.assignment_id, b.practice_of) is not distinct from coalesce(a.assignment_id, a.practice_of)
        where a.id = $1 and b.submitted_at is not null and (not $2 or b.assignment_id is not null) order by b.submitted_at", id, teacher);
    if !answers && !o["submitted_at"].is_null() {
        return Ok(o);
    }
    let Db(layout): Db<Vec<Slot>> = sqlx::query_scalar("select layout from attempts where id = $1").bind(id).fetch_one(&app.db).await?;
    let data = rows!(&app.db, "select q.id, q.kind, q.topic, q.level, q.stem, q.options, q.points, q.answer, q.solution, x.response, coalesce(x.flagged, false) flagged, x.earned, x.correct
        from attempts a join exam_questions q on q.exam_id = a.exam_id left join attempt_answers x on x.attempt_id = a.id and x.question_id = q.id where a.id = $1", id);
    let mut by_id: HashMap<String, Value> = data
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|q| Some((q["id"].as_str()?.to_owned(), q)))
        .collect();
    let mut out = vec![];
    for slot in layout {
        let Some(mut q) = by_id.remove(&slot.q.to_string()) else { continue };
        let kind = q["kind"].as_str().unwrap_or_default().to_owned();
        if kind == "mcq" {
            q["options"] = slot.perm.iter().map(|&i| q["options"][i].clone()).collect();
        }
        q["response"] = to_displayed(&kind, &slot.perm, &q["response"]);
        if answers {
            q["answer"] = to_displayed(&kind, &slot.perm, &q["answer"]);
        } else if let Some(m) = q.as_object_mut() {
            for secret in ["answer", "solution", "earned", "correct", "topic", "level"] {
                m.remove(secret);
            }
        }
        out.push(q);
    }
    o["questions"] = json!(out);
    Ok(o)
}
pub async fn view(State(app): State<App>, Student(s): Student, Path(id): Path<Uuid>) -> JsonRes {
    finalize_overdue(&app).await?;
    let reviewable: Option<bool> = sqlx::query_scalar("select attempt_reviewable(a) from attempts a where id = $1 and student_id = $2")
        .bind(id).bind(s.id).fetch_optional(&app.db).await?;
    Ok(Json(render(&app, id, reviewable.ok_or_else(not_found)?, false).await?))
}
pub async fn teacher_view(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>) -> JsonRes {
    let ok: bool = sqlx::query_scalar("select exists(select 1 from attempts a join assignments s on s.id = a.assignment_id join classes c on c.id = s.class_id where a.id = $1 and c.teacher_id = $2 and a.submitted_at is not null)")
        .bind(id).bind(t.id).fetch_one(&app.db).await?;
    if !ok {
        return Err(not_found());
    }
    Ok(Json(render(&app, id, true, true).await?))
}

#[derive(Deserialize)]
pub struct Item {
    question_id: Uuid,
    response: Value,
    #[serde(default)]
    flagged: bool,
}
#[derive(Deserialize)]
pub struct Save {
    #[serde(default)]
    items: Vec<Item>,
}
/// Khóa lượt làm để lưu và nộp không chen nhau. Trả về false nếu đã hết giờ.
async fn lock_open(db: &mut PgConnection, id: Uuid, student: Uuid) -> Res<(bool, Vec<Slot>)> {
    let a: Option<OpenAttempt> =
        sqlx::query_as("select submitted_at, deadline_at, layout from attempts where id = $1 and student_id = $2 for update")
            .bind(id).bind(student).fetch_optional(db).await?;
    let (submitted, deadline, Db(layout)) = a.ok_or_else(not_found)?;
    if submitted.is_some() {
        return Err(conflict("Bài đã được nộp"));
    }
    Ok((deadline.is_none_or(|d| Utc::now() <= d + Duration::seconds(GRACE_SECS)), layout))
}
async fn store(db: &mut PgConnection, id: Uuid, layout: &[Slot], items: &[Item]) -> Res<()> {
    let kinds: HashMap<Uuid, String> = sqlx::query_as::<_, (Uuid, String)>("select q.id, q.kind from exam_questions q join attempts a on a.exam_id = q.exam_id where a.id = $1")
        .bind(id).fetch_all(&mut *db).await?.into_iter().collect();
    for it in items {
        let (Some(kind), Some(slot)) = (kinds.get(&it.question_id), layout.iter().find(|s| s.q == it.question_id)) else {
            return Err(bad("Câu hỏi không thuộc bài này"));
        };
        if !valid_response(kind, &it.response) {
            return Err(bad("Câu trả lời không hợp lệ"));
        }
        let r = to_original(kind, &slot.perm, &it.response);
        sqlx::query("insert into attempt_answers (attempt_id, question_id, response, flagged) values ($1,$2,$3,$4) on conflict (attempt_id, question_id) do update set response = excluded.response, flagged = excluded.flagged")
            .bind(id).bind(it.question_id).bind((!r.is_null()).then_some(r)).bind(it.flagged).execute(&mut *db).await?;
    }
    Ok(())
}
pub async fn save(State(app): State<App>, Student(s): Student, Path(id): Path<Uuid>, Json(b): Json<Save>) -> JsonRes {
    let mut tx = app.db.begin().await?;
    let (in_time, layout) = lock_open(&mut tx, id, s.id).await?;
    if !in_time {
        return Err(AppError(StatusCode::GONE, "Đã hết giờ làm bài".into()));
    }
    store(&mut tx, id, &layout, &b.items).await?;
    sqlx::query("update attempts set active_at = now() where id = $1").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({})))
}
pub async fn submit(State(app): State<App>, Student(s): Student, Path(id): Path<Uuid>, Json(b): Json<Save>) -> JsonRes {
    let mut tx = app.db.begin().await?;
    let (in_time, layout) = lock_open(&mut tx, id, s.id).await?;
    if in_time {
        store(&mut tx, id, &layout, &b.items).await?;
    }
    close(&mut tx, id).await?;
    tx.commit().await?;
    session::close(&app, id).await;
    Ok(Json(json!({})))
}
pub async fn leave_tab(State(app): State<App>, Student(s): Student, Path(id): Path<Uuid>) -> JsonRes {
    sqlx::query("update attempts set tab_leaves = tab_leaves + 1 where id = $1 and student_id = $2 and submitted_at is null")
        .bind(id).bind(s.id).execute(&app.db).await?;
    Ok(Json(json!({})))
}

async fn close(db: &mut PgConnection, id: Uuid) -> Res<()> {
    let score = grade_attempt(db, id).await?;
    sqlx::query("update attempts set score = $2, submitted_at = least(now(), deadline_at) where id = $1").bind(id).bind(score).execute(db).await?;
    Ok(())
}
/// Ghi điểm từng câu (kể cả câu bỏ trống) và trả về điểm thang 10.
async fn grade_attempt(db: &mut PgConnection, id: Uuid) -> Res<f64> {
    let qs: Vec<(Uuid, String, Value, f64, Option<Value>)> = sqlx::query_as("select q.id, q.kind, q.answer, q.points, x.response from attempts a join exam_questions q on q.exam_id = a.exam_id
        left join attempt_answers x on x.attempt_id = a.id and x.question_id = q.id where a.id = $1").bind(id).fetch_all(&mut *db).await?;
    let (mut got, mut total) = (0.0, 0.0);
    let (mut ids, mut earned, mut correct) = (vec![], vec![], vec![]);
    for (q, kind, answer, points, response) in qs {
        let part = grade(&kind, &answer, &response.unwrap_or(Value::Null));
        got += part * points;
        total += points;
        ids.push(q);
        earned.push(part * points);
        correct.push(part == 1.0);
    }
    sqlx::query("insert into attempt_answers (attempt_id, question_id, earned, correct) select $1, t.q, t.e, t.c from unnest($2::uuid[], $3::float8[], $4::bool[]) t(q, e, c) on conflict (attempt_id, question_id) do update set earned = excluded.earned, correct = excluded.correct")
        .bind(id).bind(ids).bind(earned).bind(correct).execute(db).await?;
    Ok(if total > 0.0 { (got / total * 1000.0).round() / 100.0 } else { 0.0 })
}
/// Nộp hộ các bài quá giờ. Gọi khi có người xem; giữa hai lần đó `session::watch` nộp đúng giờ nhờ Redis.
pub async fn finalize_overdue(app: &App) -> Res<()> {
    let ids: Vec<Uuid> = sqlx::query_scalar("select id from attempts where submitted_at is null and deadline_at < now() - make_interval(secs => $1)")
        .bind(LATE_SECS as f64).fetch_all(&app.db).await?;
    for id in ids {
        finalize_one(app, id).await?;
    }
    Ok(())
}
/// Trả về false nếu bài đã nộp rồi hoặc vẫn còn giờ.
pub async fn finalize_one(app: &App, id: Uuid) -> Res<bool> {
    let mut tx = app.db.begin().await?;
    let mine: Option<Uuid> = sqlx::query_scalar("select id from attempts where id = $1 and submitted_at is null and deadline_at < now() for update skip locked").bind(id).fetch_optional(&mut *tx).await?;
    if mine.is_some() {
        close(&mut tx, id).await?;
        tx.commit().await?;
    }
    Ok(mine.is_some())
}
/// Các bài có tính giờ đang làm dở.
pub async fn running(app: &App) -> Res<Vec<(Uuid, Uuid, Time)>> {
    Ok(sqlx::query_as("select id, student_id, deadline_at from attempts where submitted_at is null and deadline_at is not null").fetch_all(&app.db).await?)
}
pub async fn regrade_exam(app: &App, exam: Uuid) -> Res<usize> {
    let ids: Vec<Uuid> = sqlx::query_scalar("select id from attempts where exam_id = $1 and submitted_at is not null").bind(exam).fetch_all(&app.db).await?;
    let mut tx = app.db.begin().await?;
    for id in &ids {
        let score = grade_attempt(&mut tx, *id).await?;
        sqlx::query("update attempts set score = $2 where id = $1").bind(id).bind(score).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(ids.len())
}
/// AI và luyện tập bị khóa trong lúc đang có bài kiểm tra chưa nộp.
pub async fn ensure_not_in_exam(app: &App, student: Uuid) -> Res<()> {
    finalize_overdue(app).await?;
    let open: Option<(String, Option<i32>)> = sqlx::query_as("select e.title, ceil(extract(epoch from a.deadline_at - now()) / 60)::int from attempts a join exams e on e.id = a.exam_id
        where a.student_id = $1 and a.submitted_at is null and a.assignment_id is not null order by a.started_at limit 1")
        .bind(student).fetch_optional(&app.db).await?;
    if let Some((title, left)) = open {
        let left = left.map_or(String::new(), |m| format!(", còn {} phút", m.max(1)));
        return Err(AppError(StatusCode::LOCKED, format!("Bạn đang thi dở “{title}”{left}. Nộp bài đó rồi dùng tính năng này nhé.")));
    }
    Ok(())
}

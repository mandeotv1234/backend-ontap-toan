use crate::{
    App,
    attempts::{ensure_not_in_exam, start_practice},
    auth::Student,
    error::*,
    rows,
};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
pub struct PracticeIn {
    grade: i32,
    #[serde(default)]
    topic: String,
    #[serde(default)]
    level: String,
    count: i64,
    duration_min: Option<i32>,
}
/// Rút ngẫu nhiên từ các câu giáo viên đã mở cho tự luyện.
pub async fn create(State(app): State<App>, Student(s): Student, Json(b): Json<PracticeIn>) -> JsonRes {
    ensure_not_in_exam(&app, s.id).await?;
    if !(10..=12).contains(&b.grade) || b.duration_min.is_some_and(|d| !(1..=300).contains(&d)) {
        return Err(bad("Khối lớp hoặc thời gian không hợp lệ"));
    }
    let title = if b.topic.is_empty() { format!("Luyện tập Toán {}", b.grade) } else { format!("Luyện tập: {}", b.topic) };
    let mut tx = app.db.begin().await?;
    let exam: Uuid = sqlx::query_scalar("insert into exams (owner_id, title, grade, duration_min, kind, status) values ($1,$2,$3,$4,'practice','published') returning id")
        .bind(s.id).bind(title).bind(b.grade).bind(b.duration_min).fetch_one(&mut *tx).await?;
    let done = sqlx::query("insert into exam_questions (exam_id, position, kind, topic, level, stem, options, answer, solution, points)
        select $1, row_number() over (order by array_position(array['mcq','tf','short'], kind)), kind, topic, level, stem, options, answer, solution, case kind when 'mcq' then 0.25 when 'tf' then 1 else 0.5 end
        from (select * from bank_questions where is_public and grade = $2 and ($3 = '' or topic = $3) and ($4 = '' or level = $4) order by random() limit $5) b")
        .bind(exam).bind(b.grade).bind(&b.topic).bind(&b.level).bind(b.count.clamp(1, 50)).execute(&mut *tx).await?;
    if done.rows_affected() == 0 {
        return Err(bad("Chưa có câu luyện tập nào cho lựa chọn này. Hãy thử chuyên đề khác hoặc nhờ AI tạo đề."));
    }
    tx.commit().await?;
    start_practice(&app, exam, s.id).await
}
pub async fn again(State(app): State<App>, Student(s): Student, Path(exam): Path<Uuid>) -> JsonRes {
    ensure_not_in_exam(&app, s.id).await?;
    start_practice(&app, exam, s.id).await
}
/// Câu đang sai: xét lần làm gần nhất của mỗi nội dung, làm lại đúng thì tự biến mất.
pub async fn mistakes(State(app): State<App>, Student(s): Student) -> JsonRes {
    Ok(Json(rows!(&app.db, "select question_id, attempt_id, kind, grade, topic, level, stem, submitted_at from (
        select distinct on (q.stem) q.id question_id, a.id attempt_id, q.kind, e.grade, q.topic, q.level, q.stem, x.correct, a.submitted_at
        from attempts a join attempt_answers x on x.attempt_id = a.id join exam_questions q on q.id = x.question_id join exams e on e.id = a.exam_id
        where a.student_id = $1 and attempt_reviewable(a) order by q.stem, a.submitted_at desc) m where not correct order by submitted_at desc limit 300", s.id)))
}
#[derive(Deserialize)]
pub struct RetryIn {
    question_ids: Vec<Uuid>,
}
pub async fn retry(State(app): State<App>, Student(s): Student, Json(b): Json<RetryIn>) -> JsonRes {
    ensure_not_in_exam(&app, s.id).await?;
    let mut tx = app.db.begin().await?;
    let exam: Uuid = sqlx::query_scalar("insert into exams (owner_id, title, grade, kind, status) values ($1,'Làm lại câu sai', coalesce($2, 12),'practice','published') returning id")
        .bind(s.id).bind(s.grade).fetch_one(&mut *tx).await?;
    // Chỉ chép câu mà em này đã làm và đã được xem đáp án.
    let done = sqlx::query("insert into exam_questions (exam_id, position, kind, topic, level, stem, options, answer, solution, points)
        select $1, row_number() over (order by array_position(array['mcq','tf','short'], q.kind)), q.kind, q.topic, q.level, q.stem, q.options, q.answer, q.solution, q.points from exam_questions q
        where q.id = any($2) and exists (select 1 from attempts a where a.exam_id = q.exam_id and a.student_id = $3 and attempt_reviewable(a)) limit 50")
        .bind(exam).bind(b.question_ids).bind(s.id).execute(&mut *tx).await?;
    if done.rows_affected() == 0 {
        return Err(bad("Hãy chọn ít nhất một câu"));
    }
    tx.commit().await?;
    start_practice(&app, exam, s.id).await
}

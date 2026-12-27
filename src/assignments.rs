use crate::{App, attempts::finalize_overdue, auth::Teacher, classes::owns_class, error::*, exams::owns_exam, row, rows};
use axum::{
    Json,
    extract::{Path, State},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

#[derive(Deserialize)]
pub struct AssignIn {
    class_ids: Vec<Uuid>,
    opens_at: Option<DateTime<Utc>>,
    closes_at: Option<DateTime<Utc>>,
    max_attempts: i32,
    shuffle: bool,
    show_answers: String,
}
fn check(b: &AssignIn) -> Res<()> {
    if !["after_submit", "after_close", "never"].contains(&b.show_answers.as_str()) {
        return Err(bad("Cách hiện đáp án không hợp lệ"));
    }
    if !(1..=20).contains(&b.max_attempts) {
        return Err(bad("Số lượt làm phải từ 1 đến 20"));
    }
    if b.closes_at.is_some_and(|c| c <= b.opens_at.unwrap_or_else(Utc::now)) {
        return Err(bad("Giờ đóng phải sau giờ mở"));
    }
    if b.show_answers == "after_close" && b.closes_at.is_none() {
        return Err(bad("Cần đặt giờ đóng nếu muốn hiện đáp án sau khi đóng"));
    }
    Ok(())
}
async fn owns(app: &App, id: Uuid, teacher: Uuid) -> Res<()> {
    let ok: bool = sqlx::query_scalar("select exists(select 1 from assignments s join classes c on c.id = s.class_id where s.id = $1 and c.id in (select class_id from class_teachers where teacher_id = $2))")
        .bind(id).bind(teacher).fetch_one(&app.db).await?;
    if ok { Ok(()) } else { Err(not_found()) }
}
pub async fn create(State(app): State<App>, Teacher(t): Teacher, Path(exam): Path<Uuid>, Json(b): Json<AssignIn>) -> JsonRes {
    owns_exam(&app, exam, t.id).await?;
    check(&b)?;
    if b.class_ids.is_empty() {
        return Err(bad("Hãy chọn ít nhất một lớp"));
    }
    let (status, grade, minutes): (String, i32, Option<i32>) = sqlx::query_as("select status, grade, duration_min from exams where id = $1").bind(exam).fetch_one(&app.db).await?;
    if status != "published" {
        return Err(bad("Cần duyệt đề trước khi giao"));
    }
    if minutes.is_none() {
        return Err(bad("Hãy đặt thời gian làm bài cho đề trước khi giao, để học sinh thi có tính giờ"));
    }
    for c in &b.class_ids {
        owns_class(&app, *c, t.id).await?;
    }
    let fits: bool = sqlx::query_scalar("select bool_and(grade = $2) from classes where id = any($1)").bind(&b.class_ids).bind(grade).fetch_one(&app.db).await?;
    if !fits {
        return Err(bad(format!("Đề lớp {grade} chỉ giao được cho lớp khối {grade}")));
    }
    sqlx::query("insert into assignments (exam_id, class_id, opens_at, closes_at, max_attempts, shuffle, show_answers) select $1, c, coalesce($3, now()), $4, $5, $6, $7 from unnest($2::uuid[]) c")
        .bind(exam).bind(b.class_ids).bind(b.opens_at).bind(b.closes_at).bind(b.max_attempts).bind(b.shuffle).bind(b.show_answers).execute(&app.db).await?;
    Ok(Json(json!({})))
}
pub async fn update(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>, Json(b): Json<AssignIn>) -> JsonRes {
    owns(&app, id, t.id).await?;
    check(&b)?;
    sqlx::query("update assignments set opens_at = coalesce($2, opens_at), closes_at = $3, max_attempts = $4, shuffle = $5, show_answers = $6 where id = $1")
        .bind(id).bind(b.opens_at).bind(b.closes_at).bind(b.max_attempts).bind(b.shuffle).bind(b.show_answers).execute(&app.db).await?;
    Ok(Json(json!({})))
}
pub async fn delete(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>) -> JsonRes {
    owns(&app, id, t.id).await?;
    let done = sqlx::query("delete from assignments where id = $1 and not exists (select 1 from attempts where $1 in (assignment_id, practice_of))").bind(id).execute(&app.db).await?;
    if done.rows_affected() == 0 { Err(conflict("Đã có học sinh làm bài nên không thể xóa. Hãy đổi giờ đóng để kết thúc.")) } else { Ok(Json(json!({}))) }
}
/// Thống kê một lần giao bài: từng em, phổ điểm, từng câu, từng chuyên đề.
pub async fn results(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>) -> JsonRes {
    owns(&app, id, t.id).await?;
    finalize_overdue(&app).await?;
    let mut o = row!(&app.db, "select s.id, s.opens_at, s.closes_at, s.max_attempts, s.shuffle, s.show_answers, e.id exam_id, e.title, e.duration_min, c.id class_id, c.name class_name, u.name author, e.owner_id = $2 mine
        from assignments s join exams e on e.id = s.exam_id join users u on u.id = e.owner_id join classes c on c.id = s.class_id where s.id = $1", id, t.id);
    o["students"] = rows!(&app.db, "select u.id, u.name, u.email, x.n attempts, x.best score, x.leaves tab_leaves, x.last submitted_at, x.secs seconds, x.open working, x.attempt_id
        from (select student_id from class_members where class_id = (select class_id from assignments where id = $1) union select student_id from attempts where assignment_id = $1) m
        join users u on u.id = m.student_id
        left join lateral (select count(*) filter (where submitted_at is not null) n, max(score) best, sum(tab_leaves) leaves, max(submitted_at) last, bool_or(submitted_at is null) open,
            (array_agg(extract(epoch from submitted_at - started_at)::int order by score desc) filter (where submitted_at is not null))[1] secs,
            (array_agg(id order by score desc) filter (where submitted_at is not null))[1] attempt_id
            from attempts where assignment_id = $1 and student_id = u.id) x on true
        order by x.best desc nulls last, u.name", id);
    o["questions"] = rows!(&app.db, "select q.id, q.position, q.kind, q.topic, q.level, q.stem, q.options, q.answer, avg(x.earned / q.points) rate, count(*) filter (where x.response is null) blank,
        case when q.kind = 'mcq' then array[count(*) filter (where x.response = '0'), count(*) filter (where x.response = '1'), count(*) filter (where x.response = '2'), count(*) filter (where x.response = '3')] end picks
        from exam_questions q join attempts a on a.exam_id = q.exam_id and a.assignment_id = $1 and a.submitted_at is not null join attempt_answers x on x.attempt_id = a.id and x.question_id = q.id
        group by q.id order by q.position", id);
    o["topics"] = rows!(&app.db, "select q.topic, count(*) total, avg(x.earned / q.points) rate from attempts a join attempt_answers x on x.attempt_id = a.id join exam_questions q on q.id = x.question_id
        where a.assignment_id = $1 and a.submitted_at is not null group by q.topic order by rate", id);
    Ok(Json(o))
}

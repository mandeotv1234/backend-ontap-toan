use crate::{
    App,
    attempts::finalize_overdue,
    auth::{Student, Teacher},
    error::*,
    row, rows,
};
use axum::{
    Json,
    extract::{Path, State},
};
use chrono::NaiveDate;
use serde_json::{Value, json};
use uuid::Uuid;

/// `teacher` = None: học sinh tự xem. Có giá trị: chỉ tính bài thuộc lớp của giáo viên đó.
async fn student_stats(app: &App, student: Uuid, teacher: Option<Uuid>) -> Res<Value> {
    finalize_overdue(app).await?;
    let mut o = row!(&app.db, "select count(*) attempts, round(avg(score)::numeric, 2)::float8 average, max(score) best, coalesce(sum(extract(epoch from submitted_at - started_at)), 0)::int seconds
        from attempts a where student_id = $1 and submitted_at is not null and ($2::uuid is null or exists (select 1 from assignments s join classes c on c.id = s.class_id where s.id = a.assignment_id and c.id in (select class_id from class_teachers where teacher_id = $2)))", student, teacher);
    o["series"] = rows!(&app.db, "select * from (select a.id, e.title, e.kind, a.submitted_at, a.score from attempts a join exams e on e.id = a.exam_id where student_id = $1 and submitted_at is not null
        and ($2::uuid is null or exists (select 1 from assignments s join classes c on c.id = s.class_id where s.id = a.assignment_id and c.id in (select class_id from class_teachers where teacher_id = $2))) order by submitted_at desc limit 30) x order by submitted_at", student, teacher);
    o["topics"] = rows!(&app.db, "select q.topic, count(*) total, avg(x.earned / q.points) rate from attempts a join attempt_answers x on x.attempt_id = a.id join exam_questions q on q.id = x.question_id
        where a.student_id = $1 and a.submitted_at is not null and (($2::uuid is null and attempt_reviewable(a)) or exists (select 1 from assignments s join classes c on c.id = s.class_id where s.id = a.assignment_id and c.id in (select class_id from class_teachers where teacher_id = $2))) group by q.topic order by rate", student, teacher);
    o["levels"] = rows!(&app.db, "select q.level, count(*) total, avg(x.earned / q.points) rate from attempts a join attempt_answers x on x.attempt_id = a.id join exam_questions q on q.id = x.question_id
        where a.student_id = $1 and a.submitted_at is not null and (($2::uuid is null and attempt_reviewable(a)) or exists (select 1 from assignments s join classes c on c.id = s.class_id where s.id = a.assignment_id and c.id in (select class_id from class_teachers where teacher_id = $2))) group by q.level order by array_position(array['NB','TH','VD','VDC'], q.level)", student, teacher);
    o["kinds"] = rows!(&app.db, "select q.kind, count(*) total, avg(x.earned / q.points) rate, count(*) filter (where x.correct) correct, count(*) filter (where not x.correct and x.earned > 0) partial, count(*) filter (where x.response is null) blank
        from attempts a join attempt_answers x on x.attempt_id = a.id join exam_questions q on q.id = x.question_id
        where a.student_id = $1 and a.submitted_at is not null and (($2::uuid is null and attempt_reviewable(a)) or exists (select 1 from assignments s join classes c on c.id = s.class_id where s.id = a.assignment_id and c.id in (select class_id from class_teachers where teacher_id = $2))) group by q.kind order by array_position(array['mcq','tf','short'], q.kind)", student, teacher);
    o["weeks"] = rows!(&app.db, "select w::date monday, count(a.id) attempts from generate_series(date_trunc('week', now() at time zone 'Asia/Ho_Chi_Minh') - interval '7 weeks', date_trunc('week', now() at time zone 'Asia/Ho_Chi_Minh'), interval '1 week') w
        left join attempts a on a.student_id = $1 and a.submitted_at is not null and date_trunc('week', a.submitted_at at time zone 'Asia/Ho_Chi_Minh') = w
        and ($2::uuid is null or exists (select 1 from assignments s join classes c on c.id = s.class_id where s.id = a.assignment_id and c.id in (select class_id from class_teachers where teacher_id = $2))) group by w order by w", student, teacher);
    Ok(o)
}
pub async fn mine(State(app): State<App>, Student(s): Student) -> JsonRes {
    let mut o = student_stats(&app, s.id, None).await?;
    let days: Vec<NaiveDate> = sqlx::query_scalar("select distinct (submitted_at at time zone 'Asia/Ho_Chi_Minh')::date d from attempts where student_id = $1 and submitted_at is not null order by d desc")
        .bind(s.id).fetch_all(&app.db).await?;
    let today: NaiveDate = sqlx::query_scalar("select (now() at time zone 'Asia/Ho_Chi_Minh')::date").fetch_one(&app.db).await?;
    o["streak"] = json!(streak(&days, today));
    Ok(Json(o))
}
/// Số ngày học liên tiếp; hôm nay chưa làm bài thì chuỗi tính đến hôm qua vẫn còn.
fn streak(days: &[NaiveDate], today: NaiveDate) -> usize {
    match days.first() {
        Some(&d) if (today - d).num_days() <= 1 => days.iter().zip(0..).take_while(|(x, i)| (d - **x).num_days() == *i).count(),
        _ => 0,
    }
}
pub async fn of_student(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>) -> JsonRes {
    let mut student = row!(&app.db, "select u.id, u.name, u.email, u.grade from users u where id = $1 and exists (select 1 from class_members m join classes c on c.id = m.class_id where m.student_id = u.id and c.id in (select class_id from class_teachers where teacher_id = $2))", id, t.id);
    student["stats"] = student_stats(&app, id, Some(t.id)).await?;
    Ok(Json(student))
}
pub async fn teacher_home(State(app): State<App>, Teacher(t): Teacher) -> JsonRes {
    finalize_overdue(&app).await?;
    let mut o = row!(&app.db, "select (select count(*) from classes c where c.id in (select class_id from class_teachers where teacher_id = $1) and not archived) classes,
        (select count(distinct m.student_id) from class_members m join classes c on c.id = m.class_id where c.id in (select class_id from class_teachers where teacher_id = $1) and not c.archived) students,
        (select count(*) from exams where owner_id = $1 and kind = 'exam') exams,
        (select count(*) from assignments s join classes c on c.id = s.class_id where c.id in (select class_id from class_teachers where teacher_id = $1) and s.opens_at <= now() and (s.closes_at is null or s.closes_at > now())) active,
        (select round(avg(a.score)::numeric, 2)::float8 from attempts a join assignments s on s.id = a.assignment_id join classes c on c.id = s.class_id where c.id in (select class_id from class_teachers where teacher_id = $1) and a.submitted_at > now() - interval '30 days') average", t.id);
    o["recent"] = rows!(&app.db, "select a.id, u.name student, e.title, a.score, a.submitted_at, s.id assignment_id from attempts a join assignments s on s.id = a.assignment_id join classes c on c.id = s.class_id
        join users u on u.id = a.student_id join exams e on e.id = a.exam_id where c.id in (select class_id from class_teachers where teacher_id = $1) and a.submitted_at is not null order by a.submitted_at desc limit 8", t.id);
    o["assignments"] = rows!(&app.db, "select s.id, e.title, c.name class_name, s.closes_at, (select count(*) from class_members where class_id = c.id) students,
        (select count(distinct student_id) from attempts where assignment_id = s.id and submitted_at is not null) submitted, (select round(avg(score)::numeric, 2)::float8 from attempts where assignment_id = s.id and submitted_at is not null) average
        from assignments s join classes c on c.id = s.class_id join exams e on e.id = s.exam_id where c.id in (select class_id from class_teachers where teacher_id = $1) order by s.created_at desc limit 8", t.id);
    o["topics"] = rows!(&app.db, "select q.topic, count(*) total, avg(x.earned / q.points) rate from attempt_answers x join exam_questions q on q.id = x.question_id join attempts a on a.id = x.attempt_id
        join assignments s on s.id = a.assignment_id join classes c on c.id = s.class_id where c.id in (select class_id from class_teachers where teacher_id = $1) and a.submitted_at is not null group by q.topic order by rate limit 6", t.id);
    // Điểm cao nhất của từng em ở từng bài, 30 ngày qua.
    o["scores"] = rows!(&app.db, "select max(a.score) score from attempts a join assignments s on s.id = a.assignment_id join classes c on c.id = s.class_id where c.id in (select class_id from class_teachers where teacher_id = $1) and a.submitted_at > now() - interval '30 days' group by a.student_id, a.assignment_id", t.id);
    o["weeks"] = rows!(&app.db, "select w::date monday, count(a.id) attempts from generate_series(date_trunc('week', now() at time zone 'Asia/Ho_Chi_Minh') - interval '7 weeks', date_trunc('week', now() at time zone 'Asia/Ho_Chi_Minh'), interval '1 week') w
        left join (attempts a join assignments s on s.id = a.assignment_id join classes c on c.id = s.class_id and c.id in (select class_id from class_teachers where teacher_id = $1)) on a.submitted_at is not null and date_trunc('week', a.submitted_at at time zone 'Asia/Ho_Chi_Minh') = w group by w order by w", t.id);
    Ok(Json(o))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn streak_counts_consecutive_days() {
        let d = |n| NaiveDate::from_ymd_opt(2026, 12, n).unwrap();
        assert_eq!(streak(&[d(26), d(25), d(24), d(20)], d(26)), 3);
        assert_eq!(streak(&[d(25), d(24)], d(26)), 2);
        assert_eq!(streak(&[d(24)], d(26)), 0);
        assert_eq!(streak(&[], d(26)), 0);
    }
}

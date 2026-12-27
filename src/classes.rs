use crate::{
    App,
    auth::{Student, Teacher},
    error::*,
    row, rows,
};
use axum::{
    Json,
    extract::{Path, State},
};
use serde_json::json;
use uuid::Uuid;

pub async fn owns_class(app: &App, class: Uuid, teacher: Uuid) -> Res<()> {
    let ok: bool =
        sqlx::query_scalar("select exists(select 1 from class_teachers where class_id = $1 and teacher_id = $2)")
            .bind(class)
            .bind(teacher)
            .fetch_one(&app.db)
            .await?;
    if ok { Ok(()) } else { Err(not_found()) }
}

pub async fn list(State(app): State<App>, Teacher(t): Teacher) -> JsonRes {
    Ok(Json(rows!(&app.db, "select c.id, name, grade, (select count(*) from class_members where class_id = c.id) students,
        (select count(*) from assignments where class_id = c.id) assignments from classes c where c.id in (select class_id from class_teachers where teacher_id = $1) and not archived order by grade, name", t.id)))
}
pub async fn remove_member(
    State(app): State<App>,
    Teacher(t): Teacher,
    Path((id, student)): Path<(Uuid, Uuid)>,
) -> JsonRes {
    owns_class(&app, id, t.id).await?;
    sqlx::query("delete from class_members where class_id=$1 and student_id=$2")
        .bind(id)
        .bind(student)
        .execute(&app.db)
        .await?;
    Ok(Json(json!({})))
}

/// Học sinh thấy các lớp thuộc khối của mình, không cần mã.
pub async fn mine(State(app): State<App>, Student(s): Student) -> JsonRes {
    Ok(Json(rows!(&app.db, "select c.id, c.name, c.grade, (select string_agg(u.name, ', ' order by u.name) from class_teachers t join users u on u.id = t.teacher_id where t.class_id = c.id) teacher, (select count(*) from assignments where class_id = c.id) exams
        from classes c where not c.archived and c.grade = $1 order by c.name", s.grade)))
}
pub async fn info(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>) -> JsonRes {
    owns_class(&app, id, t.id).await?;
    crate::attempts::finalize_overdue(&app).await?;
    let mut o = row!(&app.db, "select id, name, grade, array(select u.name from class_teachers t join users u on u.id = t.teacher_id where t.class_id = c.id order by u.name) teachers from classes c where id = $1", id);
    // Mỗi bài giao lấy lần làm điểm cao nhất của từng em.
    o["members"] = rows!(&app.db, "select u.id, u.name, u.email, m.joined_at, round(avg(b.score)::numeric, 2)::float8 average, count(b.score) done
        from class_members m join users u on u.id = m.student_id
        left join lateral (select max(a.score) score from attempts a join assignments s on s.id = a.assignment_id where s.class_id = m.class_id and a.student_id = u.id and a.submitted_at is not null group by s.id) b on true
        where m.class_id = $1 group by u.id, m.joined_at order by u.name", id);
    o["assignments"] = rows!(&app.db, "select s.id, e.id exam_id, e.title, u.name author, s.opens_at, s.closes_at, s.max_attempts, s.show_answers,
        (select count(distinct student_id) from attempts a where a.assignment_id = s.id and submitted_at is not null) submitted,
        (select round(avg(score)::numeric, 2)::float8 from attempts a where a.assignment_id = s.id and submitted_at is not null) average
        from assignments s join exams e on e.id = s.exam_id join users u on u.id = e.owner_id where s.class_id = $1 order by s.created_at desc", id);
    o["topics"] = rows!(&app.db, "select q.topic, count(*) total, avg(x.earned / q.points) rate from attempt_answers x join exam_questions q on q.id = x.question_id
        join attempts a on a.id = x.attempt_id join assignments s on s.id = a.assignment_id where s.class_id = $1 and a.submitted_at is not null group by q.topic order by rate", id);
    Ok(Json(o))
}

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
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

/// Bỏ các ký tự dễ nhầm như 0/O, 1/I.
fn join_code() -> String {
    const A: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    rand::random::<[u8; 7]>()
        .iter()
        .map(|b| A[*b as usize % A.len()] as char)
        .collect()
}
pub async fn owns_class(app: &App, class: Uuid, teacher: Uuid) -> Res<()> {
    let ok: bool =
        sqlx::query_scalar("select exists(select 1 from classes where id = $1 and teacher_id = $2)")
            .bind(class)
            .bind(teacher)
            .fetch_one(&app.db)
            .await?;
    if ok { Ok(()) } else { Err(not_found()) }
}

pub async fn list(State(app): State<App>, Teacher(t): Teacher) -> JsonRes {
    Ok(Json(rows!(&app.db, "select c.id, name, grade, join_code, archived, (select count(*) from class_members where class_id = c.id) students,
        (select count(*) from assignments where class_id = c.id) assignments from classes c where teacher_id = $1 order by archived, created_at desc", t.id)))
}
#[derive(Deserialize)]
pub struct ClassIn {
    name: String,
    grade: i32,
    #[serde(default)]
    archived: bool,
}
fn check(b: &ClassIn) -> Res<()> {
    if b.name.trim().is_empty() || b.name.chars().count() > 80 {
        return Err(bad("Tên lớp cần từ 1 đến 80 ký tự"));
    }
    if !(10..=12).contains(&b.grade) {
        return Err(bad("Khối lớp phải là 10, 11 hoặc 12"));
    }
    Ok(())
}
pub async fn create(State(app): State<App>, Teacher(t): Teacher, Json(b): Json<ClassIn>) -> JsonRes {
    check(&b)?;
    let id: Uuid = sqlx::query_scalar("insert into classes (teacher_id, name, grade, join_code) values ($1,$2,$3,$4) returning id")
        .bind(t.id).bind(b.name.trim()).bind(b.grade).bind(join_code()).fetch_one(&app.db).await?;
    Ok(Json(json!({ "id": id })))
}
pub async fn update(
    State(app): State<App>,
    Teacher(t): Teacher,
    Path(id): Path<Uuid>,
    Json(b): Json<ClassIn>,
) -> JsonRes {
    check(&b)?;
    owns_class(&app, id, t.id).await?;
    sqlx::query("update classes set name=$2, grade=$3, archived=$4 where id=$1")
        .bind(id)
        .bind(b.name.trim())
        .bind(b.grade)
        .bind(b.archived)
        .execute(&app.db)
        .await?;
    Ok(Json(json!({})))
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

#[derive(Deserialize)]
pub struct Join {
    code: String,
}
pub async fn join(State(app): State<App>, Student(s): Student, Json(b): Json<Join>) -> JsonRes {
    let class: Option<(Uuid, String)> =
        sqlx::query_as("select id, name from classes where join_code = $1 and not archived")
            .bind(b.code.trim().to_uppercase())
            .fetch_optional(&app.db)
            .await?;
    let (id, name) = class.ok_or_else(|| bad("Mã lớp không đúng hoặc lớp đã đóng"))?;
    sqlx::query("insert into class_members (class_id, student_id) values ($1,$2) on conflict do nothing")
        .bind(id)
        .bind(s.id)
        .execute(&app.db)
        .await?;
    Ok(Json(json!({ "id": id, "name": name })))
}
pub async fn mine(State(app): State<App>, Student(s): Student) -> JsonRes {
    Ok(Json(rows!(&app.db, "select c.id, c.name, c.grade, u.name teacher from class_members m join classes c on c.id = m.class_id join users u on u.id = c.teacher_id
        where m.student_id = $1 and not c.archived order by m.joined_at desc", s.id)))
}
pub async fn info(State(app): State<App>, Teacher(t): Teacher, Path(id): Path<Uuid>) -> JsonRes {
    owns_class(&app, id, t.id).await?;
    crate::attempts::finalize_overdue(&app).await?;
    let mut o = row!(&app.db, "select id, name, grade, join_code, archived from classes where id = $1", id);
    // Mỗi bài giao lấy lần làm điểm cao nhất của từng em.
    o["members"] = rows!(&app.db, "select u.id, u.name, u.email, m.joined_at, round(avg(b.score)::numeric, 2)::float8 average, count(b.score) done
        from class_members m join users u on u.id = m.student_id
        left join lateral (select max(a.score) score from attempts a join assignments s on s.id = a.assignment_id where s.class_id = m.class_id and a.student_id = u.id and a.submitted_at is not null group by s.id) b on true
        where m.class_id = $1 group by u.id, m.joined_at order by u.name", id);
    o["assignments"] = rows!(&app.db, "select s.id, e.id exam_id, e.title, s.opens_at, s.closes_at, s.max_attempts, s.show_answers,
        (select count(distinct student_id) from attempts a where a.assignment_id = s.id and submitted_at is not null) submitted,
        (select round(avg(score)::numeric, 2)::float8 from attempts a where a.assignment_id = s.id and submitted_at is not null) average
        from assignments s join exams e on e.id = s.exam_id where s.class_id = $1 order by s.created_at desc", id);
    o["topics"] = rows!(&app.db, "select q.topic, count(*) total, avg(x.earned / q.points) rate from attempt_answers x join exam_questions q on q.id = x.question_id
        join attempts a on a.id = x.attempt_id join assignments s on s.id = a.assignment_id where s.class_id = $1 and a.submitted_at is not null group by q.topic order by rate", id);
    Ok(Json(o))
}

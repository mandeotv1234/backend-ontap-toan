use crate::{
    App,
    auth::{Admin, check_password_rule, insert_user, set_password},
    error::*,
    row, rows,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Deserialize)]
pub struct Search {
    #[serde(default)]
    q: String,
}
pub async fn users(State(app): State<App>, _: Admin, Query(s): Query<Search>) -> JsonRes {
    Ok(Json(rows!(&app.db, "select id, email, name, role, grade, active, created_at from users where strpos(email || ' ' || lower(name), lower($1)) > 0 order by created_at desc limit 200", s.q.trim())))
}
#[derive(Deserialize)]
pub struct NewUser {
    email: String,
    name: String,
    password: String,
    role: String,
}
pub async fn create_user(State(app): State<App>, _: Admin, Json(b): Json<NewUser>) -> JsonRes {
    if !["admin", "teacher", "student"].contains(&b.role.as_str()) {
        return Err(bad("Vai trò không hợp lệ"));
    }
    Ok(Json(json!(
        insert_user(&app, &b.email, &b.name, b.password, &b.role, None).await?
    )))
}
#[derive(Deserialize)]
pub struct EditUser {
    role: String,
    active: bool,
    password: Option<String>,
}
pub async fn edit_user(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<Uuid>,
    Json(b): Json<EditUser>,
) -> JsonRes {
    if !["admin", "teacher", "student"].contains(&b.role.as_str()) {
        return Err(bad("Vai trò không hợp lệ"));
    }
    if id == me.id && (b.role != "admin" || !b.active) {
        return Err(bad("Không thể tự hạ quyền hoặc khóa chính mình"));
    }
    if let Some(p) = &b.password {
        check_password_rule(p)?;
    }
    let done = sqlx::query("update users set role = $2, active = $3 where id = $1")
        .bind(id)
        .bind(b.role)
        .bind(b.active)
        .execute(&app.db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(not_found());
    }
    // Người thôi dạy thì lớp chờ giáo viên mới.
    sqlx::query("update classes set teacher_id = null where teacher_id = $1 and exists (select 1 from users where id = $1 and (role = 'student' or not active))").bind(id).execute(&app.db).await?;
    if let Some(p) = b.password {
        set_password(&app, id, p, None).await?;
    }
    Ok(Json(json!({})))
}
pub async fn classes(State(app): State<App>, _: Admin) -> JsonRes {
    let classes = rows!(&app.db, "select id, name, grade, teacher_id from classes where not archived order by grade, name");
    let teachers = rows!(&app.db, "select id, name, email from users where role <> 'student' and active order by role desc, name");
    Ok(Json(json!({ "classes": classes, "teachers": teachers })))
}
#[derive(Deserialize)]
pub struct ClassTeacher {
    teacher_id: Option<Uuid>,
}
/// Mỗi giáo viên chỉ phụ trách một lớp: chọn người đang dạy lớp khác thì hai lớp đổi giáo viên cho nhau.
pub async fn set_class_teacher(State(app): State<App>, _: Admin, Path(id): Path<Uuid>, Json(b): Json<ClassTeacher>) -> JsonRes {
    if let Some(t) = b.teacher_id {
        let ok: bool = sqlx::query_scalar("select exists(select 1 from users where id = $1 and role <> 'student' and active)").bind(t).fetch_one(&app.db).await?;
        if !ok {
            return Err(bad("Tài khoản này không phải giáo viên"));
        }
    }
    let done = sqlx::query("update classes c set teacher_id = case when c.id = $1 then $2 else (select teacher_id from classes where id = $1) end where c.id = $1 or c.teacher_id = $2")
        .bind(id).bind(b.teacher_id).execute(&app.db).await?;
    if done.rows_affected() == 0 { Err(not_found()) } else { Ok(Json(json!({}))) }
}
pub async fn overview(State(app): State<App>, _: Admin) -> JsonRes {
    let mut o = row!(
        &app.db,
        "select (select count(*) from users where role='student') students, (select count(*) from users where role<>'student') teachers,
        (select count(*) from exams where kind='exam') exams, (select count(*) from attempts where submitted_at is not null) attempts"
    );
    o["settings"] = row!(
        &app.db,
        "select max(value) filter (where key='student_chat_daily') student_chat_daily, max(value) filter (where key='student_gen_daily') student_gen_daily, max(value) filter (where key='teacher_gen_daily') teacher_gen_daily from settings"
    );
    o["usage"] = rows!(
        &app.db,
        "select kind, sum(calls) calls, sum(input_tokens)::bigint input_tokens, sum(output_tokens)::bigint output_tokens from ai_usage where day > current_date - 30 group by kind order by kind"
    );
    Ok(Json(o))
}
pub async fn save_settings(State(app): State<App>, _: Admin, Json(b): Json<Value>) -> JsonRes {
    for key in ["student_chat_daily", "student_gen_daily", "teacher_gen_daily"] {
        let v = b[key]
            .as_i64()
            .filter(|v| (0..=1000).contains(v))
            .ok_or_else(|| bad("Hạn mức phải từ 0 đến 1000"))?;
        sqlx::query("insert into settings values ($1, $2) on conflict (key) do update set value = excluded.value")
            .bind(key).bind(v as i32).execute(&app.db).await?;
    }
    Ok(Json(json!({})))
}

use crate::{
    App,
    attempts::finalize_overdue,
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
    #[serde(default)]
    role: String,
    #[serde(default)]
    show: String,
    #[serde(default)]
    page: i64,
}
pub async fn users(State(app): State<App>, _: Admin, Query(s): Query<Search>) -> JsonRes {
    Ok(Json(row!(
        &app.db,
        "with f as (select u.*, case when pending then grade else work_grade(u) end at_grade from users u where strpos(email || ' ' || lower(name), lower($1)) > 0 and ($2 = '' or role = $2)
            and case $3 when 'online' then last_seen_at > now() - interval '5 minutes' when 'doing' then exists (select 1 from live_attempts l where l.student_id = u.id)
                when 'new' then created_at > now() - interval '7 days' when 'locked' then not active when 'pending' then pending else true end)
        select (select count(*) from f) total, (select coalesce(json_agg(t), '[]') from (
            select id, email, name, role, at_grade grade, active, pending, created_at, last_seen_at, coalesce(last_seen_at > now() - interval '5 minutes', false) online, x.attempts, x.average,
                (select e.title from live_attempts l join exams e on e.id = l.exam_id where l.student_id = f.id order by (l.assignment_id is null), l.active_at desc limit 1) doing
            from f, lateral (select count(*) attempts, round(avg(score)::numeric, 2)::float8 average from attempts where student_id = f.id and submitted_at is not null) x
            order by pending desc, created_at desc, id limit 10 offset $4) t) items",
        s.q.trim(),
        s.role,
        s.show,
        (s.page.clamp(1, 100_000) - 1) * 10
    )))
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
        insert_user(&app, &b.email, &b.name, b.password, &b.role, None, false).await?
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
    let done = sqlx::query("update users set role = $2, active = $3, pending = pending and $2 = 'teacher' where id = $1")
        .bind(id)
        .bind(b.role)
        .bind(b.active)
        .execute(&app.db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(not_found());
    }
    // Người thôi dạy thì rời lớp.
    sqlx::query("delete from class_teachers where teacher_id = $1 and exists (select 1 from users where id = $1 and (role = 'student' or not active))").bind(id).execute(&app.db).await?;
    if let Some(p) = b.password {
        set_password(&app, id, p, None).await?;
    }
    Ok(Json(json!({})))
}
#[derive(Deserialize)]
pub struct Decision {
    approve: bool,
    class_id: Option<Uuid>,
}
/// Duyệt thì vào dạy được ngay, có thể giao luôn một lớp. Từ chối thì xóa yêu cầu, người đó đăng ký lại được.
pub async fn decide(State(app): State<App>, _: Admin, Path(id): Path<Uuid>, Json(b): Json<Decision>) -> JsonRes {
    let mut db = app.db.begin().await?;
    let sql = if b.approve { "update users set pending = false, grade = null where id = $1 and pending" } else { "delete from users where id = $1 and pending" };
    if sqlx::query(sql).bind(id).execute(&mut *db).await?.rows_affected() == 0 {
        return Err(conflict("Yêu cầu này đã được xử lý"));
    }
    if let Some(class) = b.class_id.filter(|_| b.approve) {
        let done = sqlx::query("insert into class_teachers (teacher_id, class_id) select $2, id from classes where id = $1 and not archived").bind(class).bind(id).execute(&mut *db).await?;
        if done.rows_affected() == 0 {
            return Err(not_found());
        }
    }
    db.commit().await?;
    Ok(Json(json!({})))
}
pub async fn classes(State(app): State<App>, _: Admin) -> JsonRes {
    let classes = rows!(&app.db, "select id, name, grade, array(select t.teacher_id from class_teachers t join users u on u.id = t.teacher_id where t.class_id = c.id order by u.name) teacher_ids from classes c where not archived order by grade, name");
    let teachers = rows!(&app.db, "select id, name, email from users where role <> 'student' and active and not pending order by role desc, name");
    Ok(Json(json!({ "classes": classes, "teachers": teachers })))
}
#[derive(Deserialize)]
pub struct ClassTeachers {
    teacher_ids: Vec<Uuid>,
}
/// Đặt lại danh sách giáo viên của lớp. Mỗi giáo viên chỉ phụ trách một lớp: thêm người đang dạy lớp khác thì người đó chuyển sang lớp này.
pub async fn set_class_teachers(State(app): State<App>, _: Admin, Path(id): Path<Uuid>, Json(b): Json<ClassTeachers>) -> JsonRes {
    let mut db = app.db.begin().await?;
    // Khóa dòng lớp để hai lần lưu cùng lúc không trộn danh sách vào nhau.
    let found: Option<Uuid> = sqlx::query_scalar("select id from classes where id = $1 and not archived for update").bind(id).fetch_optional(&mut *db).await?;
    found.ok_or_else(not_found)?;
    let ok: bool = sqlx::query_scalar("select not exists(select 1 from unnest($1::uuid[]) t(id) left join users u on u.id = t.id and u.role <> 'student' and u.active and not u.pending where u.id is null)").bind(&b.teacher_ids).fetch_one(&mut *db).await?;
    if !ok {
        return Err(bad("Có tài khoản không phải giáo viên đang hoạt động"));
    }
    sqlx::query("delete from class_teachers where class_id = $1 and teacher_id <> all($2)").bind(id).bind(&b.teacher_ids).execute(&mut *db).await?;
    sqlx::query("insert into class_teachers (teacher_id, class_id) select distinct t, $1 from unnest($2::uuid[]) t on conflict (teacher_id) do update set class_id = excluded.class_id")
        .bind(id).bind(&b.teacher_ids).execute(&mut *db).await?;
    db.commit().await?;
    Ok(Json(json!({})))
}
pub async fn overview(State(app): State<App>, _: Admin) -> JsonRes {
    finalize_overdue(&app).await?;
    let mut o = row!(
        &app.db,
        "select (select count(*) from users where role = 'student') students, (select count(*) from users where role = 'teacher' and not pending) teachers, (select count(*) from users where pending) pending,
        (select count(*) from users where role = 'student' and created_at > now() - interval '7 days') new_week,
        (select count(*) from users where role = 'student' and created_at between now() - interval '14 days' and now() - interval '7 days') new_before,
        (select count(*) from users where last_seen_at > now() - interval '5 minutes') online,
        (select count(distinct student_id) from attempts where started_at > now() - interval '7 days') active_week,
        (select count(*) from attempts where submitted_at is not null) submitted,
        (select count(*) from attempts where submitted_at >= date_trunc('day', now() at time zone 'Asia/Ho_Chi_Minh') at time zone 'Asia/Ho_Chi_Minh') submitted_today,
        (select count(*) from exams where kind = 'exam') exams, (select count(*) from feedback where read_at is null) feedback_unread,
        (select avg(rating)::float8 from feedback) feedback_rating, (select count(*) from feedback) feedback_count, now() server_now"
    );
    o["live"] = rows!(&app.db, "select l.id, u.name student, u.email, e.title, c.name class_name, l.assignment_id is not null timed, l.started_at, l.deadline_at, l.active_at, l.tab_leaves,
            (select count(*) from exam_questions where exam_id = e.id) questions, (select count(*) from attempt_answers where attempt_id = l.id and response is not null and response <> 'null') answered
        from live_attempts l join users u on u.id = l.student_id join exams e on e.id = l.exam_id left join assignments s on s.id = coalesce(l.assignment_id, l.practice_of) left join classes c on c.id = s.class_id
        order by (l.assignment_id is null), l.deadline_at, l.started_at desc limit 100");
    o["days"] = rows!(&app.db, "select d::date::text \"day\", (select count(*) from users where role = 'student' and (created_at at time zone 'Asia/Ho_Chi_Minh')::date = d::date) signups,
            (select count(*) from attempts where (submitted_at at time zone 'Asia/Ho_Chi_Minh')::date = d::date) submitted
        from generate_series((now() at time zone 'Asia/Ho_Chi_Minh')::date - 13, (now() at time zone 'Asia/Ho_Chi_Minh')::date, interval '1 day') d order by d");
    o["comments"] = rows!(&app.db, "select f.id, u.name, f.rating, f.comment, f.created_at from feedback f join users u on u.id = f.user_id where f.comment <> '' order by f.created_at desc limit 4");
    o["newest"] = rows!(&app.db, "select id, name, email, grade, created_at from users where role = 'student' order by created_at desc limit 6");
    Ok(Json(o))
}
pub async fn settings(State(app): State<App>, _: Admin) -> JsonRes {
    let limits = row!(
        &app.db,
        "select max(value) filter (where key='student_chat_daily') student_chat_daily, max(value) filter (where key='student_gen_daily') student_gen_daily, max(value) filter (where key='teacher_gen_daily') teacher_gen_daily from settings"
    );
    let usage = rows!(
        &app.db,
        "select kind, sum(calls) calls, sum(input_tokens)::bigint input_tokens, sum(output_tokens)::bigint output_tokens from ai_usage where day > current_date - 30 group by kind order by kind"
    );
    Ok(Json(json!({ "limits": limits, "usage": usage })))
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

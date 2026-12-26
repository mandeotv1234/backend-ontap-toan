//! Khảo sát học sinh sau khi nộp bài, và trang đọc đánh giá của quản trị viên.
use crate::{
    App,
    auth::{Admin, Student},
    error::*,
    row,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

/// Tính năng học sinh chọn được, tên hiển thị nằm ở giao diện.
const WANTS: [&str; 8] = ["video", "formula", "plan", "photo", "rank", "remind", "discuss", "dark"];
const PER_DAY: i64 = 5;

pub async fn due(State(app): State<App>, Student(s): Student) -> JsonRes {
    Ok(Json(row!(&app.db, "select survey_after <= now() due from users where id = $1", s.id)))
}
pub async fn later(State(app): State<App>, Student(s): Student) -> JsonRes {
    sqlx::query("update users set survey_after = greatest(survey_after, now() + interval '3 days') where id = $1").bind(s.id).execute(&app.db).await?;
    Ok(Json(json!({})))
}
#[derive(Deserialize)]
pub struct Answers {
    attempt_id: Option<Uuid>,
    rating: i32,
    ease: Option<i32>,
    helpful: Option<i32>,
    ai: Option<i32>,
    difficulty: Option<String>,
    #[serde(default)]
    wants: Vec<String>,
    #[serde(default)]
    comment: String,
}
fn check(b: &Answers) -> Res<()> {
    if [Some(b.rating), b.ease, b.helpful, b.ai].into_iter().flatten().any(|v| !(1..=5).contains(&v)) {
        return Err(bad("Mức đánh giá phải từ 1 đến 5"));
    }
    if b.difficulty.as_deref().is_some_and(|d| !["easy", "right", "hard"].contains(&d)) {
        return Err(bad("Độ khó không hợp lệ"));
    }
    if b.wants.len() > 3 || b.wants.iter().enumerate().any(|(i, w)| !WANTS.contains(&w.as_str()) || b.wants[..i].contains(w)) {
        return Err(bad("Chọn tối đa 3 tính năng trong danh sách"));
    }
    if b.comment.chars().count() > 1000 {
        return Err(bad("Góp ý dài tối đa 1000 ký tự"));
    }
    Ok(())
}
pub async fn send(State(app): State<App>, Student(s): Student, Json(b): Json<Answers>) -> JsonRes {
    check(&b)?;
    let mut db = app.db.begin().await?;
    // Khóa dòng người dùng để bấm gửi nhiều lần cùng lúc không vượt giới hạn.
    sqlx::query("update users set survey_after = now() + interval '14 days' where id = $1").bind(s.id).execute(&mut *db).await?;
    let sent: i64 = sqlx::query_scalar("select count(*) from feedback where user_id = $1 and created_at > now() - interval '1 day'").bind(s.id).fetch_one(&mut *db).await?;
    if sent >= PER_DAY {
        return Err(bad("Hôm nay bạn đã gửi đủ góp ý rồi, mai gửi tiếp nhé"));
    }
    if let Some(a) = b.attempt_id {
        let mine: bool = sqlx::query_scalar("select exists(select 1 from attempts where id = $1 and student_id = $2 and submitted_at is not null)").bind(a).bind(s.id).fetch_one(&mut *db).await?;
        if !mine {
            return Err(not_found());
        }
    }
    sqlx::query("insert into feedback (user_id, attempt_id, rating, ease, helpful, ai, difficulty, wants, comment) values ($1,$2,$3,$4,$5,$6,$7,$8,$9)")
        .bind(s.id).bind(b.attempt_id).bind(b.rating).bind(b.ease).bind(b.helpful).bind(b.ai)
        .bind(b.attempt_id.and(b.difficulty)).bind(b.wants).bind(b.comment.trim()).execute(&mut *db).await?;
    db.commit().await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct Filter {
    /// Chỉ tính bấy nhiêu ngày gần đây, 0 là tất cả.
    #[serde(default)]
    days: i32,
    #[serde(default)]
    show: String,
    #[serde(default)]
    page: i64,
}
pub async fn list(State(app): State<App>, _: Admin, Query(f): Query<Filter>) -> JsonRes {
    let days = f.days.clamp(0, 3650);
    let mut o = row!(
        &app.db,
        "with f as (select * from feedback where $1 = 0 or created_at > now() - make_interval(days => $1))
        select count(*) count, count(*) filter (where read_at is null) unread, count(*) filter (where rating <= 2) low, count(*) filter (where comment <> '') comments,
        avg(rating)::float8 rating, avg(ease)::float8 ease, count(ease) ease_n, avg(helpful)::float8 helpful, count(helpful) helpful_n, avg(ai)::float8 ai, count(ai) ai_n,
        (select json_agg((select count(*) from f where rating = r) order by r) from generate_series(1, 5) r) spread,
        (select coalesce(json_agg(t), '[]') from (select w key, count(*) n from f, unnest(wants) w group by w order by n desc, w) t) wants,
        json_build_object('easy', count(*) filter (where difficulty = 'easy'), 'right', count(*) filter (where difficulty = 'right'), 'hard', count(*) filter (where difficulty = 'hard')) difficulty from f",
        days
    );
    let part = row!(
        &app.db,
        "with f as (select * from feedback where ($1 = 0 or created_at > now() - make_interval(days => $1))
            and case $2 when 'unread' then read_at is null when 'low' then rating <= 2 when 'comment' then comment <> '' else true end)
        select (select count(*) from f) total, (select coalesce(json_agg(t), '[]') from (select f.id, f.rating, f.ease, f.helpful, f.ai, f.difficulty, f.wants, f.comment, f.created_at, f.read_at, u.name, u.email, u.grade, e.title exam
            from f join users u on u.id = f.user_id left join attempts a on a.id = f.attempt_id left join exams e on e.id = a.exam_id order by f.created_at desc, f.id limit 10 offset $3) t) items",
        days,
        f.show,
        (f.page.clamp(1, 100_000) - 1) * 10
    );
    o["total"] = part["total"].clone();
    o["items"] = part["items"].clone();
    Ok(Json(o))
}
#[derive(Deserialize)]
pub struct Mark {
    read: bool,
}
pub async fn mark(State(app): State<App>, _: Admin, Path(id): Path<Uuid>, Json(b): Json<Mark>) -> JsonRes {
    let done = sqlx::query("update feedback set read_at = case when $2 then now() end where id = $1").bind(id).bind(b.read).execute(&app.db).await?;
    if done.rows_affected() == 0 { Err(not_found()) } else { Ok(Json(json!({}))) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ans(v: serde_json::Value) -> bool {
        check(&serde_json::from_value(v).unwrap()).is_ok()
    }
    #[test]
    fn answers_are_checked() {
        assert!(ans(json!({ "rating": 4 })));
        assert!(ans(json!({ "rating": 1, "ease": 5, "difficulty": "hard", "wants": ["video", "plan"], "comment": "ổn" })));
        assert!(!ans(json!({ "rating": 0 })));
        assert!(!ans(json!({ "rating": 3, "ai": 6 })));
        assert!(!ans(json!({ "rating": 3, "difficulty": "x" })));
        assert!(!ans(json!({ "rating": 3, "wants": ["video", "video"] })));
        assert!(!ans(json!({ "rating": 3, "wants": ["video", "plan", "photo", "rank"] })));
        assert!(!ans(json!({ "rating": 3, "comment": "a".repeat(1001) })));
    }
}

use crate::{App, error::*};
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    Json,
    extract::{FromRequestParts, State},
    http::{HeaderMap, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Clone, Serialize, sqlx::FromRow)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    pub role: String,
    /// Học sinh: khối tự khai. Giáo viên: khối của lớp phụ trách, để trống nếu chưa được phân lớp.
    pub grade: Option<i32>,
    /// Học sinh muốn nhận thư nhắc khi mất chuỗi ngày học.
    pub streak_mail: bool,
    /// Đã quá một phút chưa ghi lại lần hoạt động cuối.
    #[serde(skip)]
    #[sqlx(default)]
    stale: bool,
}
impl User {
    /// Mỗi giáo viên chỉ ra đề cho khối của lớp mình; quản trị viên không phụ trách lớp thì không bị giới hạn.
    pub fn check_grade(&self, grade: i32) -> Res<()> {
        match self.author_grade()? {
            Some(mine) if mine != grade => Err(forbidden(&format!("Thầy cô phụ trách lớp {mine} nên chỉ tạo được đề lớp {mine}"))),
            _ => Ok(()),
        }
    }
    /// Khối bắt buộc khi ra đề, None là tự do.
    pub fn author_grade(&self) -> Res<Option<i32>> {
        if self.grade.is_none() && self.role == "teacher" {
            return Err(forbidden("Tài khoản chưa được phân lớp, hãy báo quản trị viên"));
        }
        Ok(self.grade)
    }
}
/// Giáo viên hoặc quản trị. Quyền trên từng lớp/đề vẫn phải kiểm tra owner_id trong câu SQL.
pub struct Teacher(pub User);
pub struct Student(pub User);
pub struct Admin(pub User);

impl FromRequestParts<App> for User {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Res<Self> {
        let expired = || AppError(StatusCode::UNAUTHORIZED, "Vui lòng đăng nhập".into());
        let token = session_token(&parts.headers).ok_or_else(expired)?;
        let user: User = sqlx::query_as("select u.id, email, name, role, work_grade(u) grade, streak_mail, coalesce(last_seen_at < now() - interval '1 minute', true) stale from sessions s join users u on u.id = s.user_id where token_hash = $1 and expires_at > now() and active and not pending")
            .bind(digest(&token)).fetch_optional(&app.db).await?.ok_or_else(expired)?;
        if user.stale {
            let (db, id) = (app.db.clone(), user.id);
            // Ghi riêng để người dùng không phải chờ.
            tokio::spawn(async move {
                if let Err(e) = sqlx::query("update users set last_seen_at = now() where id = $1").bind(id).execute(&db).await {
                    tracing::warn!("last_seen_at: {e}");
                }
            });
        }
        Ok(user)
    }
}
macro_rules! role_guard {
    ($t:ident, $msg:literal, $($r:literal)|+) => {
        impl FromRequestParts<App> for $t {
            type Rejection = AppError;
            async fn from_request_parts(parts: &mut Parts, app: &App) -> Res<Self> {
                let user = User::from_request_parts(parts, app).await?;
                if matches!(user.role.as_str(), $($r)|+) { Ok(Self(user)) } else { Err(forbidden($msg)) }
            }
        }
    };
}
role_guard!(Teacher, "Chức năng này dành cho giáo viên", "teacher" | "admin");
role_guard!(Student, "Chức năng này dành cho học sinh", "student");
role_guard!(Admin, "Chức năng này dành cho quản trị viên", "admin");

fn session_token(h: &HeaderMap) -> Option<String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix("sid=").map(str::to_owned))
}
fn digest(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub async fn hash_password(app: &App, password: String) -> Res<String> {
    let _permit = app.hashing.acquire().await.expect("semaphore open");
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
    })
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or_else(|| {
        AppError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Không xử lý được mật khẩu".into(),
        )
    })
}
async fn verify_password(app: &App, password: String, hash: String) -> bool {
    let _permit = app.hashing.acquire().await.expect("semaphore open");
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash).is_ok_and(|h| {
            Argon2::default()
                .verify_password(password.as_bytes(), &h)
                .is_ok()
        })
    })
    .await
    .unwrap_or(false)
}
pub fn check_password_rule(p: &str) -> Res<()> {
    let has = |f: fn(&u8) -> bool| p.as_bytes().iter().any(f);
    if !(8..=64).contains(&p.chars().count()) {
        return Err(bad("Mật khẩu cần từ 8 đến 64 ký tự"));
    }
    // Chữ có dấu tùy bộ gõ mà ra mã khác nhau, dễ khiến người dùng không đăng nhập lại được.
    if !p.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad("Mật khẩu không được có dấu tiếng Việt hoặc khoảng trắng"));
    }
    if !(has(u8::is_ascii_uppercase) && has(u8::is_ascii_lowercase) && has(u8::is_ascii_digit) && has(u8::is_ascii_punctuation)) {
        return Err(bad("Mật khẩu cần có chữ hoa, chữ thường, chữ số và ký tự đặc biệt"));
    }
    Ok(())
}
pub fn check_identity(email: &str, name: &str) -> Res<(String, String)> {
    let (email, name) = (email.trim().to_lowercase(), name.trim().to_owned());
    if email.chars().count() > 100 {
        return Err(bad("Email dài tối đa 100 ký tự"));
    }
    let valid = email.split_once('@').is_some_and(|(user, host)| {
        !user.is_empty() && !host.contains('@') && host.rsplit_once('.').is_some_and(|(h, tld)| !h.is_empty() && tld.chars().count() >= 2)
    });
    if !valid || email.contains(char::is_whitespace) {
        return Err(bad("Email không đúng dạng, ví dụ: ten@gmail.com"));
    }
    if !(2..=50).contains(&name.chars().count()) {
        return Err(bad("Họ tên cần từ 2 đến 50 ký tự"));
    }
    Ok((email, name))
}
pub async fn insert_user(
    app: &App,
    email: &str,
    name: &str,
    password: String,
    role: &str,
    grade: Option<i32>,
    pending: bool,
) -> Res<User> {
    let (email, name) = check_identity(email, name)?;
    check_password_rule(&password)?;
    if grade.is_some_and(|g| !(10..=12).contains(&g)) {
        return Err(bad("Khối lớp phải là 10, 11 hoặc 12"));
    }
    let hash = hash_password(app, password).await?;
    sqlx::query_as("insert into users (email, name, password_hash, role, grade, pending) values ($1,$2,$3,$4,$5,$6) on conflict (email) do nothing returning id, email, name, role, grade, streak_mail")
        .bind(email).bind(name).bind(hash).bind(role).bind(grade).bind(pending).fetch_optional(&app.db).await?
        .ok_or_else(|| conflict("Email này đã được đăng ký"))
}

async fn open_session(app: &App, user: User) -> Res<Response> {
    let token = hex::encode(rand::random::<[u8; 32]>());
    sqlx::query("delete from sessions where expires_at < now()")
        .execute(&app.db)
        .await?;
    sqlx::query("insert into sessions values ($1, $2, now() + interval '30 days')")
        .bind(digest(&token))
        .bind(user.id)
        .execute(&app.db)
        .await?;
    Ok((
        [(header::SET_COOKIE, cookie(app, &token, 30 * 86400))],
        Json(user),
    )
        .into_response())
}
fn cookie(app: &App, token: &str, age: i64) -> String {
    let secure = if app.cookie_secure { "; Secure" } else { "" };
    format!("sid={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{secure}")
}

#[derive(Deserialize)]
pub struct Register {
    email: String,
    name: String,
    password: String,
    grade: Option<i32>,
    #[serde(default)]
    role: String,
}
/// Học sinh đăng ký xong là vào học. Giáo viên chỉ gửi yêu cầu, chưa có phiên đăng nhập cho tới khi quản trị viên duyệt.
pub async fn register(State(app): State<App>, Json(b): Json<Register>) -> Res<Response> {
    if b.role == "teacher" {
        let u = insert_user(&app, &b.email, &b.name, b.password, "teacher", b.grade, true).await?;
        crate::mail::signed_up(&app, u.name, u.email, true, u.grade);
        return Ok(Json(json!({ "pending": true })).into_response());
    }
    let user = insert_user(&app, &b.email, &b.name, b.password, "student", b.grade, false).await?;
    crate::mail::signed_up(&app, user.name.clone(), user.email.clone(), false, user.grade);
    open_session(&app, user).await
}

#[derive(Deserialize)]
pub struct Login {
    email: String,
    password: String,
}
pub async fn login(State(app): State<App>, Json(b): Json<Login>) -> Res<Response> {
    const WINDOW: Duration = Duration::from_secs(300);
    let email = b.email.trim().to_lowercase();
    {
        let mut fails = app.login_fails.lock().unwrap();
        fails.retain(|_, (_, at)| at.elapsed() < WINDOW);
        if fails.get(&email).is_some_and(|(n, _)| *n >= 10) {
            return Err(AppError(
                StatusCode::TOO_MANY_REQUESTS,
                "Sai mật khẩu quá nhiều lần, hãy thử lại sau 5 phút".into(),
            ));
        }
    }
    let row: Option<(Uuid, String, bool)> =
        sqlx::query_as("select id, password_hash, pending from users where email = $1 and active")
            .bind(&email)
            .fetch_optional(&app.db)
            .await?;
    // Vẫn băm khi email không tồn tại để thời gian phản hồi không làm lộ email nào có tài khoản.
    let (id, hash, pending) = row
        .map(|(i, h, p)| (Some(i), h, p))
        .unwrap_or((None, app.dummy_hash.clone(), false));
    let ok = verify_password(&app, b.password, hash).await;
    let Some(id) = id.filter(|_| ok) else {
        app.login_fails
            .lock()
            .unwrap()
            .entry(email)
            .or_insert((0, Instant::now()))
            .0 += 1;
        return Err(AppError(
            StatusCode::UNAUTHORIZED,
            "Email hoặc mật khẩu không đúng".into(),
        ));
    };
    app.login_fails.lock().unwrap().remove(&email);
    // Chỉ báo khi đã đúng mật khẩu, để người lạ không dò được ai đang chờ duyệt.
    if pending {
        return Err(forbidden("Tài khoản giáo viên đang chờ quản trị viên duyệt, duyệt xong là đăng nhập được"));
    }
    let user = sqlx::query_as("select id, email, name, role, work_grade(u) grade, streak_mail from users u where id = $1")
        .bind(id)
        .fetch_one(&app.db)
        .await?;
    open_session(&app, user).await
}
pub async fn logout(State(app): State<App>, headers: HeaderMap) -> Res<Response> {
    if let Some(t) = session_token(&headers) {
        sqlx::query("delete from sessions where token_hash = $1")
            .bind(digest(&t))
            .execute(&app.db)
            .await?;
    }
    Ok((
        [(header::SET_COOKIE, cookie(&app, "", 0))],
        Json(json!({})),
    )
        .into_response())
}
pub async fn me(user: User) -> Json<User> {
    Json(user)
}
#[derive(Deserialize)]
pub struct Profile {
    name: String,
    grade: Option<i32>,
    /// Không gửi thì giữ nguyên.
    streak_mail: Option<bool>,
}
pub async fn update_me(State(app): State<App>, user: User, Json(b): Json<Profile>) -> JsonRes {
    let (_, name) = check_identity(&user.email, &b.name)?;
    if b.grade.is_some_and(|g| !(10..=12).contains(&g)) {
        return Err(bad("Khối lớp phải là 10, 11 hoặc 12"));
    }
    sqlx::query("update users set name = $2, grade = $3, streak_mail = coalesce($4, streak_mail) where id = $1")
        .bind(user.id)
        .bind(name)
        .bind(b.grade)
        .bind(b.streak_mail)
        .execute(&app.db)
        .await?;
    Ok(Json(json!({})))
}
#[derive(Deserialize)]
pub struct ChangePassword {
    current: String,
    next: String,
}
pub async fn change_password(
    State(app): State<App>,
    user: User,
    headers: HeaderMap,
    Json(b): Json<ChangePassword>,
) -> JsonRes {
    check_password_rule(&b.next)?;
    let hash: String = sqlx::query_scalar("select password_hash from users where id = $1")
        .bind(user.id)
        .fetch_one(&app.db)
        .await?;
    if !verify_password(&app, b.current, hash).await {
        return Err(bad("Mật khẩu hiện tại không đúng"));
    }
    set_password(&app, user.id, b.next, session_token(&headers)).await?;
    Ok(Json(json!({})))
}
/// Đổi mật khẩu và đăng xuất mọi thiết bị khác.
pub async fn set_password(app: &App, id: Uuid, password: String, keep: Option<String>) -> Res<()> {
    let hash = hash_password(app, password).await?;
    sqlx::query("update users set password_hash = $2 where id = $1")
        .bind(id)
        .bind(hash)
        .execute(&app.db)
        .await?;
    sqlx::query("delete from sessions where user_id = $1 and token_hash is distinct from $2")
        .bind(id)
        .bind(keep.map(|t| digest(&t)))
        .execute(&app.db)
        .await?;
    Ok(())
}
/// ADMIN_EMAIL chỉ dùng khi chưa có quản trị viên nào. Đổi email của quản trị viên rồi thì không được tạo lại người cũ.
pub async fn bootstrap_admin(app: &App) -> Res<Option<Uuid>> {
    let var = |k| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    if let (Some(email), Some(password)) = (var("ADMIN_EMAIL"), var("ADMIN_PASSWORD")) {
        let exists: bool =
            sqlx::query_scalar("select exists(select 1 from users where role = 'admin' and active)")
                .fetch_one(&app.db)
                .await?;
        if !exists {
            let name = var("ADMIN_NAME").unwrap_or("Quản trị viên".into());
            insert_user(app, &email, &name, password, "admin", None, false).await?;
        }
    }
    first_admin(&app.db).await
}
async fn first_admin(db: &PgPool) -> Res<Option<Uuid>> {
    Ok(
        sqlx::query_scalar("select id from users where role = 'admin' order by created_at limit 1")
            .fetch_optional(db)
            .await?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_needs_every_kind_of_character() {
        assert!(check_password_rule("Toan@2026").is_ok());
        for p in ["Aa1@", "toan@2026", "TOAN@2026", "Toan@abcd", "Toan12026", "Toan @2026", "Toán@2026"] {
            assert!(check_password_rule(p).is_err(), "{p}");
        }
        assert!(check_password_rule(&"Aa1@".repeat(16)).is_ok());
        assert!(check_password_rule(&"Aa1@".repeat(17)).is_err());
    }
    #[test]
    fn identity_is_trimmed_and_limited() {
        assert_eq!(check_identity(" An@Gmail.com ", " Nguyễn An ").ok().unwrap(), ("an@gmail.com".into(), "Nguyễn An".into()));
        for e in ["an", "an@gmail", "@gmail.com", "an@.com", "an@gmail.c", "a n@gmail.com", "an@@gmail.com"] {
            assert!(check_identity(e, "Nguyễn An").is_err(), "{e}");
        }
        assert!(check_identity(&format!("{}@gmail.com", "a".repeat(91)), "Nguyễn An").is_err());
        assert!(check_identity("an@gmail.com", "A").is_err());
        assert!(check_identity("an@gmail.com", &"ă".repeat(50)).is_ok());
        assert!(check_identity("an@gmail.com", &"ă".repeat(51)).is_err());
    }
}

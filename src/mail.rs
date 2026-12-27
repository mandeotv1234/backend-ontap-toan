//! Gửi email. Render gói miễn phí chặn cổng SMTP, nên máy chủ này chỉ soạn thư rồi nhờ hàm `api/gui-mail` của
//! giao diện trên Vercel gửi qua Gmail. Hai bên nhận ra nhau bằng mã băm từ SMTP_PASSWORD, vì vậy phải đặt cùng một mật khẩu ở cả hai nơi.
use crate::{App, attempts::finalize_overdue, auth::Admin, error::*};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

/// Gmail cho khoảng 500 thư mỗi ngày: quá mức này thì thôi báo từng người đăng ký, để dành phần cho thư khác.
const SIGNUPS_PER_DAY: i64 = 100;
const REMINDERS_PER_RUN: i64 = 300;

#[derive(Clone)]
pub struct Mailer {
    http: reqwest::Client,
    site: Arc<str>,
    token: Arc<str>,
}
/// Google hiển thị mật khẩu ứng dụng thành bốn nhóm cách nhau, dán có hay không có khoảng trắng đều được.
fn token(password: &str) -> String {
    let p: String = password.split_whitespace().collect();
    hex::encode(Sha256::digest(format!("ontoan-mail:{p}")))
}
struct Letter {
    subject: String,
    lines: Vec<String>,
    button: &'static str,
    path: &'static str,
    foot: &'static str,
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
impl Letter {
    fn html(&self, site: &str) -> String {
        let lines: String = self.lines.iter().map(|l| format!(r#"<p style="margin:0 0 12px">{}</p>"#, escape(l))).collect();
        format!(
            r#"<div style="background:#f5f9ff;padding:24px 12px;font-family:Arial,sans-serif;color:#14213d;font-size:16px;line-height:1.5"><div style="max-width:520px;margin:auto;background:#fff;border:1px solid #dce6f5;border-radius:16px;padding:24px"><p style="margin:0 0 16px;font-weight:bold;color:#1d56d8">Ôn Toán</p>{lines}<p style="margin:20px 0 0"><a href="{site}{}" style="display:inline-block;background:#1d56d8;color:#fff;text-decoration:none;font-weight:bold;padding:12px 20px;border-radius:12px">{}</a></p><p style="margin:24px 0 0;font-size:13px;color:#5b6b85">{}</p></div></div>"#,
            self.path, self.button, escape(self.foot)
        )
    }
    fn text(&self, site: &str) -> String {
        format!("{}\n\n{}: {site}{}\n\n{}", self.lines.join("\n\n"), self.button, self.path, self.foot)
    }
}
impl Mailer {
    pub fn new(password: &str, site: &str) -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(40)).build().expect("reqwest");
        Self { http, site: site.trim_end_matches('/').into(), token: token(password).into() }
    }
    async fn once(&self, to: &str, l: &Letter) -> Result<(), String> {
        let body = json!({ "to": to, "subject": l.subject, "html": l.html(&self.site), "text": l.text(&self.site) });
        let r = self.http.post(format!("{}/api/gui-mail", self.site)).bearer_auth(&self.token).json(&body).send().await.map_err(|e| e.without_url().to_string())?;
        let status = r.status();
        if status.is_success() {
            return Ok(());
        }
        let why = r.json::<serde_json::Value>().await.ok().and_then(|v| v["error"].as_str().map(str::to_owned));
        Err(why.unwrap_or_else(|| format!("Dịch vụ gửi thư trả lỗi {}", status.as_u16())))
    }
    async fn send(&self, to: &str, l: &Letter) -> Result<(), String> {
        let mut last = String::new();
        for wait in [0, 5, 30] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            match self.once(to, l).await {
                Ok(()) => return Ok(()),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

/// Báo quản trị viên có người vừa đăng ký. Chạy riêng để người đăng ký không phải chờ, gửi hỏng cũng không ảnh hưởng tới họ.
pub fn signed_up(app: &App, name: String, email: String, teacher: bool, grade: Option<i32>) {
    let Some(mailer) = app.mail.clone() else { return };
    let db = app.db.clone();
    tokio::spawn(async move {
        let today: i64 = sqlx::query_scalar("select count(*) from users where created_at > now() - interval '1 day'").fetch_one(&db).await.unwrap_or(0);
        if today > SIGNUPS_PER_DAY {
            return tracing::warn!("Hơn {SIGNUPS_PER_DAY} người đăng ký trong một ngày, không gửi thư báo nữa");
        }
        let who = if teacher { "giáo viên" } else { "học sinh" };
        let mut lines = vec![
            if teacher { "Có giáo viên vừa đăng ký và đang chờ thầy duyệt.".into() } else { "Có học sinh mới vừa đăng ký.".to_owned() },
            format!("Họ tên: {name}"),
            format!("Email: {email}"),
        ];
        if let Some(g) = grade {
            lines.push(format!("{}: {g}", if teacher { "Khối xin dạy" } else { "Khối" }));
        }
        let letter = Letter {
            subject: if teacher { format!("Cần duyệt giáo viên: {name}") } else { format!("Học sinh mới: {name}") },
            lines,
            button: if teacher { "Mở trang duyệt" } else { "Xem người dùng" },
            path: if teacher { "/nguoi-dung?loc=pending" } else { "/nguoi-dung" },
            foot: "Thư tự động gửi cho quản trị viên khi có người đăng ký.",
        };
        let admins: Vec<String> = sqlx::query_scalar("select email from users where role = 'admin' and active").fetch_all(&db).await.unwrap_or_default();
        for to in admins {
            if let Err(e) = mailer.send(&to, &letter).await {
                tracing::warn!("Không gửi được thư báo {who} đăng ký: {e}");
            }
        }
    });
}

/// Vercel gọi mỗi chiều. Chuỗi từ 2 ngày trở lên vừa bị đứt thì nhắc đúng một lần; lỡ vài buổi (tối đa 4 ngày) thì vẫn nhắc bù.
pub async fn streaks(State(app): State<App>, headers: HeaderMap) -> JsonRes {
    let mailer = app.mail.clone().ok_or_else(not_set)?;
    let sent = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    // So hai mã băm nên thời gian phản hồi không làm lộ mã đúng.
    if Sha256::digest(sent) != Sha256::digest(&*mailer.token) {
        return Err(AppError(StatusCode::UNAUTHORIZED, "Sai mã".into()));
    }
    finalize_overdue(&app).await?;
    // Đánh dấu trước khi gửi, để hai lượt gọi trùng nhau không nhắc một em hai lần.
    let list: Vec<(Uuid, String, String, i64)> = sqlx::query_as(
        "with today as (select (now() at time zone 'Asia/Ho_Chi_Minh')::date t),
        days as (select distinct student_id, (submitted_at at time zone 'Asia/Ho_Chi_Minh')::date d from attempts where submitted_at is not null),
        runs as (select student_id, d, d - (row_number() over (partition by student_id order by d))::int run from days),
        chains as (select distinct on (student_id) student_id, max(d) last, count(*) len from runs group by student_id, run order by student_id, max(d) desc),
        due as (select u.id, c.last, c.len from chains c join users u on u.id = c.student_id cross join today
            where c.len >= 2 and c.last between t - 4 and t - 2 and u.role = 'student' and u.active and u.streak_mail and (u.streak_mailed is null or u.streak_mailed < c.last) limit $1)
        update users u set streak_mailed = due.last from due where u.id = due.id and (u.streak_mailed is null or u.streak_mailed < due.last) returning u.id, u.name, u.email, due.len")
        .bind(REMINDERS_PER_RUN).fetch_all(&app.db).await?;
    let queued = list.len();
    tokio::spawn(async move {
        for (id, name, to, len) in list {
            let first = name.split_whitespace().last().unwrap_or_default();
            let letter = Letter {
                subject: format!("{first} ơi, chuỗi {len} ngày học vừa bị ngắt"),
                lines: vec![
                    format!("Chào {first},"),
                    format!("Bạn đã ôn Toán {len} ngày liên tiếp, nhưng hôm qua chưa nộp bài nào nên chuỗi đã dừng lại."),
                    "Nộp một bài luyện ngắn hôm nay là bắt đầu được chuỗi mới.".into(),
                ],
                button: "Ôn 10 câu ngay",
                path: "/luyen-tap",
                foot: "Không muốn nhận thư này nữa? Vào trang Tài khoản và tắt mục nhắc giữ chuỗi.",
            };
            if let Err(e) = mailer.send(&to, &letter).await {
                tracing::warn!("Không gửi được thư nhắc chuỗi: {e}");
                // Để lần chạy sau thử lại.
                let _ = sqlx::query("update users set streak_mailed = null where id = $1").bind(id).execute(&app.db).await;
            }
        }
    });
    Ok(Json(json!({ "queued": queued })))
}

fn not_set() -> AppError {
    bad("Chưa bật gửi thư: máy chủ trên Render chưa có SMTP_PASSWORD")
}
/// Gửi một thư cho chính quản trị viên đang đăng nhập, để biết cấu hình đã đúng chưa.
pub async fn test(State(app): State<App>, Admin(me): Admin) -> JsonRes {
    let mailer = app.mail.as_ref().ok_or_else(not_set)?;
    let letter = Letter {
        subject: "Thư thử từ Ôn Toán".into(),
        lines: vec!["Gửi thư đã chạy. Từ giờ có người đăng ký là thầy nhận được thư ở địa chỉ này.".into()],
        button: "Mở trang quản trị",
        path: "/",
        foot: "Thư này được gửi vì quản trị viên bấm nút gửi thử.",
    };
    mailer.once(&me.email, &letter).await.map_err(|e| AppError(StatusCode::BAD_GATEWAY, format!("Chưa gửi được: {e}")))?;
    Ok(Json(json!({ "to": me.email })))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn token_ignores_spaces_in_app_password() {
        assert_eq!(token("abcd efgh ijkl mnop"), token(" abcdefghijklmnop\n"));
        assert_ne!(token("abcd"), token("abce"));
        // Phải khớp với frontend/server/mail.js.
        assert_eq!(token("abcd efgh"), "ac5016a6cc4bcf30481825c8804fa49b39fe3d5a0957470283bf9a6f92f535cb");
    }
    #[test]
    fn names_cannot_inject_html() {
        let l = Letter { subject: String::new(), lines: vec!["<img src=x onerror=\"a\">&".into()], button: "b", path: "/", foot: "" };
        assert!(!l.html("https://x").contains("<img") && l.html("https://x").contains("&lt;img"));
    }
}

mod admin;
mod ai;
mod assignments;
mod attempts;
mod auth;
mod classes;
mod claude_code;
mod db;
mod error;
mod exams;
mod feedback;
mod grading;
mod images;
mod mail;
mod practice;
mod session;
mod stats;

use axum::{
    Json, Router,
    extract::DefaultBodyLimit,
    routing::{delete, get, post, put},
};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{
    collections::HashMap,
    env,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use tower_http::{compression::CompressionLayer, trace::TraceLayer};
use uuid::Uuid;

#[derive(Clone)]
pub struct App {
    pub db: PgPool,
    pub ai: Option<anthropic::Client>,
    /// Gọi Claude Code đang đăng nhập trên máy này thay cho API; chỉ phục vụ giáo viên.
    pub claude_code: bool,
    pub gen_model: Arc<str>,
    pub chat_model: Arc<str>,
    /// Argon2 tốn khoảng 19 MB mỗi lần băm, máy free chỉ có 512 MB.
    pub hashing: Arc<Semaphore>,
    pub gen_slots: Arc<Semaphore>,
    pub login_fails: Arc<Mutex<HashMap<String, (u32, Instant)>>>,
    pub dummy_hash: String,
    pub cookie_secure: bool,
    pub sessions: Option<session::Sessions>,
    pub mail: Option<mail::Mailer>,
}

impl App {
    pub fn runner(&self) -> &'static str {
        if self.claude_code { "claude-code" } else { "api" }
    }
}

fn var(key: &str) -> Option<String> {
    env::var(key).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

#[tokio::main]
async fn main() {
    // Không có .env là bình thường (trên Render); có mà sai thì các dòng sau chỗ sai bị bỏ qua, nên phải dừng.
    if let Err(e) = dotenvy::dotenv() && !e.not_found() {
        // Không in nội dung dòng lỗi vì có thể chứa mật khẩu.
        panic!("File .env sai cú pháp, giá trị có khoảng trắng phải đặt trong ngoặc kép");
    }
    // Cây thư viện có cả ring lẫn aws-lc nên rustls không tự chọn được, kết nối Redis sẽ sập nếu thiếu dòng này.
    rustls::crypto::aws_lc_rs::default_provider().install_default().expect("rustls");
    tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).init();
    let url = var("DATABASE_URL").expect("Thiếu DATABASE_URL, xem backend/.env.example");
    let db = PgPoolOptions::new()
        .max_connections(8)
        // Neon ngủ khi rảnh, lần kết nối đầu có thể mất vài giây.
        .acquire_timeout(Duration::from_secs(30))
        .idle_timeout(Duration::from_secs(240))
        .connect(&url)
        .await
        .expect("Không kết nối được cơ sở dữ liệu, hãy kiểm tra DATABASE_URL");
    sqlx::migrate!().run(&db).await.expect("Không tạo được bảng dữ liệu");

    let claude_code = match var("AI_PROVIDER").as_deref() {
        None | Some("api") => false,
        Some("claude-code") => true,
        Some(other) => panic!("AI_PROVIDER phải là api hoặc claude-code, không phải {other}"),
    };
    let mut app = App {
        db,
        claude_code,
        ai: var("ANTHROPIC_API_KEY").or(var("ANTHROPIC_AUTH_TOKEN")).filter(|_| !claude_code).map(|_| anthropic::Client::from_env().expect("Cấu hình Claude API không hợp lệ")),
        gen_model: var("AI_MODEL_GENERATE").unwrap_or("claude-opus-5-6".into()).into(),
        chat_model: var("AI_MODEL_CHAT").unwrap_or("claude-haiku-5-5".into()).into(),
        hashing: Arc::new(Semaphore::new(2)),
        gen_slots: Arc::new(Semaphore::new(3)),
        login_fails: Default::default(),
        dummy_hash: String::new(),
        cookie_secure: var("COOKIE_SECURE").as_deref() != Some("false"),
        sessions: var("REDIS_URL").map(|r| session::Sessions::new(&r, &url).expect("REDIS_URL không đúng dạng rediss://default:MAT_KHAU@MAY_CHU:6379")),
        mail: var("SMTP_PASSWORD").map(|p| mail::Mailer::new(&p, &var("APP_URL").unwrap_or("https://frontend-ontap-toan.vercel.app".into()))),
    };
    app.dummy_hash = auth::hash_password(&app, "khong-co-tai-khoan".into()).await.map_err(|e| e.1).expect("argon2");
    let admin = auth::bootstrap_admin(&app).await.map_err(|e| e.1).expect("Không tạo được tài khoản quản trị");
    if let Some(admin) = admin {
        seed_bank(&app.db, admin).await.expect("Không nạp được câu hỏi mẫu");
    }
    // Đề đang tạo dở khi máy chủ tắt sẽ không bao giờ xong.
    sqlx::query("update ai_jobs set status = 'failed', error = 'Máy chủ vừa khởi động lại, hãy tạo lại đề' where status = 'running' and runner = $1").bind(app.runner()).execute(&app.db).await.expect("ai_jobs");

    tokio::spawn(session::watch(app.clone()));

    let port = var("PORT").and_then(|p| p.parse().ok()).unwrap_or(8080);
    // Claude Code dùng tài khoản riêng của thầy nên không mở cho máy khác gọi vào.
    let host = if app.claude_code { "127.0.0.1" } else { "0.0.0.0" };
    let listener = tokio::net::TcpListener::bind((host, port)).await.expect("Cổng đang được dùng");
    tracing::info!("Chạy tại http://localhost:{port}, AI: {}", if app.claude_code { "Claude Code trên máy này" } else if app.ai.is_some() { "API" } else { "tắt" });
    axum::serve(listener, router(app)).with_graceful_shutdown(shutdown()).await.expect("server");
}
async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
    tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
}

fn router(app: App) -> Router {
    let api = Router::new()
        .route("/health", get(|| async { Json(json!({ "ok": true })) }))
        .route("/topics", get(exams::topics))
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/me", get(auth::me).put(auth::update_me))
        .route("/me/password", put(auth::change_password))
        .route("/admin/users", get(admin::users).post(admin::create_user))
        .route("/admin/users/{id}", put(admin::edit_user))
        .route("/admin/users/{id}/decision", post(admin::decide))
        .route("/admin/mail-test", post(mail::test))
        .route("/cron/streaks", post(mail::streaks))
        .route("/admin/classes", get(admin::classes))
        .route("/admin/classes/{id}", put(admin::set_class_teachers))
        .route("/admin/overview", get(admin::overview))
        .route("/admin/settings", get(admin::settings).put(admin::save_settings))
        .route("/admin/feedback", get(feedback::list))
        .route("/admin/feedback/{id}", put(feedback::mark))
        .route("/teacher/home", get(stats::teacher_home))
        .route("/teacher/students/{id}", get(stats::of_student))
        .route("/teacher/attempts/{id}", get(attempts::teacher_view))
        .route("/classes", get(classes::list))
        .route("/classes/{id}", get(classes::info))
        .route("/classes/{id}/members/{student}", delete(classes::remove_member))
        .route("/bank", get(exams::bank).post(exams::bank_add))
        .route("/bank/{id}", put(exams::bank_update).delete(exams::bank_delete))
        .route("/exams", get(exams::list).post(exams::create))
        .route("/exams/import", post(ai::import))
        .route("/exams/{id}", get(exams::info).put(exams::update).delete(exams::delete))
        .route("/exams/{id}/duplicate", post(exams::duplicate))
        .route("/exams/{id}/publish", post(exams::publish))
        .route("/exams/{id}/order", put(exams::reorder))
        .route("/exams/{id}/from-bank", post(exams::add_from_bank))
        .route("/exams/{id}/to-bank", post(exams::save_to_bank))
        .route("/exams/{id}/assign", post(assignments::create))
        .route("/exams/{id}/questions", post(exams::add_question))
        .route("/exams/{id}/questions/{qid}", put(exams::update_question).delete(exams::delete_question))
        .route("/exams/{id}/questions/{qid}/confirm", post(exams::confirm_question))
        .route("/assignments/{id}", get(assignments::results).put(assignments::update).delete(assignments::delete))
        .route("/student/classes", get(classes::mine))
        .route("/student/assignments", get(attempts::assignments))
        .route("/student/assignments/{id}/start", post(attempts::start))
        .route("/student/assignments/{id}/practice", post(attempts::practise))
        .route("/student/survey", get(feedback::due).post(feedback::send))
        .route("/student/survey/later", post(feedback::later))
        .route("/student/history", get(attempts::history))
        .route("/student/stats", get(stats::mine))
        .route("/student/mistakes", get(practice::mistakes).post(practice::retry))
        .route("/student/practice", post(practice::create))
        .route("/student/practice/{exam}/start", post(practice::again))
        .route("/attempts/{id}", get(attempts::view).put(attempts::save))
        .route("/attempts/{id}/submit", post(attempts::submit))
        .route("/attempts/{id}/leave", post(attempts::leave_tab))
        .route("/attempts/{id}/questions/{qid}/chat", get(ai::chat_history).post(ai::chat))
        .route("/attempts/{id}/questions/{qid}/suggestions", get(ai::starters))
        .route("/images", post(images::upload))
        .route("/images/{id}", get(images::show))
        .route("/ai/status", get(ai::status))
        .route("/ai/exams", post(ai::generate))
        .route("/ai/jobs/{id}", get(ai::job))
        .route("/ai/question", post(ai::one_question))
        .route("/ai/manual-prompt", post(ai::manual_prompt))
        .fallback(|| async { error::not_found() });
    Router::new()
        .nest("/api", api)
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
        .with_state(app)
}

/// Câu hỏi khởi đầu để học sinh luyện được ngay khi web còn trống.
async fn seed_bank(db: &PgPool, owner: Uuid) -> sqlx::Result<()> {
    let has: bool = sqlx::query_scalar("select exists(select 1 from bank_questions)").fetch_one(db).await?;
    if has {
        return Ok(());
    }
    let seed: Value = serde_json::from_str(include_str!("../seed.json")).expect("seed.json");
    sqlx::query("insert into bank_questions (owner_id, kind, grade, topic, level, stem, options, answer, solution, is_public)
        select $1, kind, grade, topic, level, stem, coalesce(options, '[]'), answer, solution, true
        from jsonb_to_recordset($2) q(kind text, grade int, topic text, level text, stem text, options jsonb, answer jsonb, solution text)")
        .bind(owner).bind(seed).execute(db).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    #[test]
    fn seed_questions_are_valid() {
        let seed: Vec<Value> = serde_json::from_str(include_str!("../seed.json")).unwrap();
        for q in seed {
            let s = |k: &str| q[k].as_str().unwrap_or_default().to_owned();
            let options: Vec<String> = serde_json::from_value(q["options"].clone()).unwrap_or_default();
            crate::grading::check_question(&s("kind"), &s("level"), &s("topic"), &s("stem"), &options, &q["answer"]).unwrap_or_else(|e| panic!("{e}: {}", s("stem")));
            let topics = crate::exams::TOPICS.iter().find(|(g, _)| q["grade"] == *g).unwrap().1;
            assert!(topics.contains(&s("topic").as_str()), "{}", s("topic"));
        }
    }
}

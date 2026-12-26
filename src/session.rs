//! Phiên thi có tính giờ trong Redis: mỗi lượt một khóa tự hết hạn, cộng một danh sách xếp theo giờ hết.
//! Nhờ danh sách này máy chủ biết lúc nào phải nộp hộ mà không phải hỏi Neon liên tục.
//! Giờ hết và câu trả lời vẫn ghi ở PostgreSQL, nên Redis lỗi thì bài thi không mất, chỉ nộp hộ chậm hơn.
use crate::{App, attempts};
use chrono::{DateTime, Utc};
use redis::{AsyncCommands, RedisResult, aio::{ConnectionManager, ConnectionManagerConfig}};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;
use uuid::Uuid;

const IDLE: Duration = Duration::from_secs(600);

#[derive(Clone)]
pub struct Sessions {
    conn: ConnectionManager,
    prefix: Arc<str>,
    wake: Arc<Notify>,
}
/// Mỗi cơ sở dữ liệu một vùng khóa riêng, để máy chạy thử không đụng phiên thi thật khi dùng chung Redis.
fn prefix(database_url: &str) -> String {
    let place = database_url.rsplit('@').next().unwrap_or_default().split('?').next().unwrap_or_default().replace("-pooler", "");
    format!("ontoan:{}", &hex::encode(Sha256::digest(place.as_bytes()))[..8])
}
impl Sessions {
    pub fn new(redis_url: &str, database_url: &str) -> RedisResult<Self> {
        let config = ConnectionManagerConfig::new()
            .set_connection_timeout(Some(Duration::from_secs(3)))
            .set_response_timeout(Some(Duration::from_secs(3)))
            .set_number_of_retries(1);
        Ok(Self { conn: ConnectionManager::new_lazy_with_config(redis::Client::open(redis_url)?, config)?, prefix: prefix(database_url).into(), wake: Arc::default() })
    }
    fn key(&self, id: Uuid) -> String {
        format!("{}:thi:{id}", self.prefix)
    }
    fn queue(&self) -> String {
        format!("{}:han-nop", self.prefix)
    }
    async fn put(&self, id: Uuid, student: Uuid, deadline: DateTime<Utc>) -> RedisResult<()> {
        let end = deadline.timestamp();
        let secs = (deadline - Utc::now()).num_seconds().max(0) as u64 + attempts::LATE_SECS as u64;
        redis::pipe().atomic()
            .set_ex(self.key(id), json!({ "student": student, "deadline": deadline }).to_string(), secs).ignore()
            .zadd(self.queue(), id.to_string(), end).ignore()
            .exec_async(&mut self.conn.clone()).await
    }
    async fn drop(&self, id: Uuid) -> RedisResult<()> {
        redis::pipe().atomic().del(self.key(id)).ignore().zrem(self.queue(), id.to_string()).ignore().exec_async(&mut self.conn.clone()).await
    }
    async fn due(&self) -> RedisResult<Vec<String>> {
        self.conn.clone().zrangebyscore_limit(self.queue(), "-inf", Utc::now().timestamp() - attempts::LATE_SECS, 0, 100).await
    }
    async fn next(&self) -> RedisResult<Option<i64>> {
        let first: Vec<(String, f64)> = self.conn.clone().zrange_withscores(self.queue(), 0, 0).await?;
        Ok(first.first().map(|(_, end)| *end as i64))
    }
}

pub async fn open(app: &App, id: Uuid, student: Uuid, deadline: DateTime<Utc>) {
    if let Some(s) = &app.sessions {
        match s.put(id, student, deadline).await {
            Ok(()) => s.wake.notify_one(),
            Err(e) => tracing::warn!("Redis, mở phiên thi {id}: {e}"),
        }
    }
}
pub async fn close(app: &App, id: Uuid) {
    if let Some(s) = &app.sessions && let Err(e) = s.drop(id).await {
        tracing::warn!("Redis, đóng phiên thi {id}: {e}");
    }
}

/// Chạy nền suốt đời máy chủ: ngủ tới đúng giờ hết của bài gần nhất rồi nộp hộ.
pub async fn watch(app: App) {
    let Some(s) = app.sessions.clone() else { return };
    // Nạp lại các bài đang làm, phòng khi Redis vừa bị xóa hoặc mới được bật.
    let mut loaded = false;
    loop {
        let wait = match round(&app, &s, &mut loaded).await {
            Ok(wait) => wait,
            Err(e) => {
                tracing::warn!("Không nộp hộ được, 30 giây nữa thử lại: {e}");
                Duration::from_secs(30)
            }
        };
        tokio::select! { _ = tokio::time::sleep(wait) => {}, _ = s.wake.notified() => {} }
    }
}
async fn round(app: &App, s: &Sessions, loaded: &mut bool) -> Result<Duration, String> {
    let text = |e: redis::RedisError| e.to_string();
    if !*loaded {
        attempts::finalize_overdue(app).await.map_err(|e| e.1)?;
        for (id, student, deadline) in attempts::running(app).await.map_err(|e| e.1)? {
            s.put(id, student, deadline).await.map_err(text)?;
        }
        *loaded = true;
    }
    for id in s.due().await.map_err(text)? {
        let Ok(id) = id.parse::<Uuid>() else { continue };
        if attempts::finalize_one(app, id).await.map_err(|e| e.1)? {
            tracing::info!("Hết giờ, đã nộp hộ bài {id}");
        }
        s.drop(id).await.map_err(text)?;
    }
    Ok(s.next().await.map_err(text)?.map_or(IDLE, |end| {
        let left = end + attempts::LATE_SECS - Utc::now().timestamp();
        Duration::from_secs(left.clamp(0, IDLE.as_secs() as i64) as u64 + 1)
    }))
}

#[cfg(test)]
mod tests {
    use super::prefix;
    #[test]
    fn prefix_depends_on_place_not_on_credentials() {
        let a = prefix("postgresql://u:p@ep-x.neon.tech/neondb?sslmode=require");
        assert_eq!(a, prefix("postgresql://v:q@ep-x-pooler.neon.tech/neondb"));
        assert_ne!(a, prefix("postgresql://u:p@localhost:5432/neondb"));
    }
}

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

pub struct AppError(pub StatusCode, pub String);
pub type Res<T> = Result<T, AppError>;
pub type JsonRes = Res<Json<serde_json::Value>>;

pub fn bad(msg: impl Into<String>) -> AppError {
    AppError(StatusCode::BAD_REQUEST, msg.into())
}
pub fn not_found() -> AppError {
    AppError(StatusCode::NOT_FOUND, "Không tìm thấy nội dung này".into())
}
pub fn forbidden(msg: &str) -> AppError {
    AppError(StatusCode::FORBIDDEN, msg.into())
}
pub fn conflict(msg: &str) -> AppError {
    AppError(StatusCode::CONFLICT, msg.into())
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        if matches!(e, sqlx::Error::RowNotFound) {
            return not_found();
        }
        tracing::error!("database: {e}");
        AppError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Hệ thống đang gặp lỗi, vui lòng thử lại".into(),
        )
    }
}
impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

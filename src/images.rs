use crate::{App, auth::{Teacher, User}, error::*};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    response::{IntoResponse, Response},
};
use serde_json::json;
use uuid::Uuid;

const MAX: usize = 1024 * 1024;

/// Xem nội dung thật của tệp, không tin tên hay kiểu do trình duyệt gửi.
fn sniff(b: &[u8]) -> Option<&'static str> {
    match b {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}
async fn insert(app: &App, owner: Uuid, mime: &str, data: &[u8]) -> Res<String> {
    let id: Uuid = sqlx::query_scalar("insert into images (owner_id, mime, data) values ($1,$2,$3) returning id")
        .bind(owner).bind(mime).bind(data).fetch_one(&app.db).await?;
    Ok(format!("![Hình](/api/images/{id})"))
}
pub async fn upload(State(app): State<App>, Teacher(t): Teacher, body: Bytes) -> JsonRes {
    let mime = sniff(&body).ok_or_else(|| bad("Chỉ nhận hình PNG, JPG hoặc WebP"))?;
    if body.len() > MAX {
        return Err(bad("Hình quá lớn, tối đa 1 MB"));
    }
    Ok(Json(json!({ "markdown": insert(&app, t.id, mime, &body).await? })))
}
/// Hình SVG do AI vẽ. Trả về None nếu không phải SVG hợp lệ.
pub fn clean_svg(raw: &str) -> Option<String> {
    let start = raw.find("<svg")?;
    let end = raw.rfind("</svg>")? + 6;
    let svg = raw.get(start..end)?;
    if svg.len() > 60_000 || !svg.contains("viewBox") {
        return None;
    }
    // Thiếu xmlns thì thẻ <img> không vẽ được.
    Some(if svg.contains("xmlns=") { svg.to_owned() } else { svg.replacen("<svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"", 1) })
}
pub async fn insert_svg(app: &App, owner: Uuid, svg: &str) -> Res<String> {
    insert(app, owner, "image/svg+xml", svg.as_bytes()).await
}
pub async fn show(State(app): State<App>, _: User, Path(id): Path<Uuid>) -> Res<Response> {
    let (mime, data): (String, Vec<u8>) = sqlx::query_as("select mime, data from images where id = $1").bind(id).fetch_optional(&app.db).await?.ok_or_else(not_found)?;
    Ok((
        [
            ("content-type", mime.as_str()),
            ("cache-control", "private, max-age=31536000, immutable"),
            ("x-content-type-options", "nosniff"),
            // SVG mở trực tiếp cũng không chạy được mã.
            ("content-security-policy", "default-src 'none'; style-src 'unsafe-inline'; sandbox"),
        ],
        data,
    )
        .into_response())
}
/// Các hình được nhắc tới trong một đoạn nội dung, tối đa 4.
pub async fn referenced(app: &App, text: &str) -> Res<Vec<(String, Vec<u8>)>> {
    let ids: Vec<Uuid> = text.split("/api/images/").skip(1).filter_map(|s| s.get(..36)?.parse().ok()).take(4).collect();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    Ok(sqlx::query_as("select mime, data from images where id = any($1)").bind(ids).fetch_all(&app.db).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn svg_is_extracted_and_made_displayable() {
        assert_eq!(clean_svg("```svg\n<svg viewBox=\"0 0 1 1\"></svg>\n```").unwrap(), "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"></svg>");
        assert!(clean_svg("không có hình").is_none());
        assert!(clean_svg("</svg><svg viewBox>").is_none());
    }
    #[test]
    fn only_raster_images_can_be_uploaded() {
        assert_eq!(sniff(b"\x89PNG\r\n"), Some("image/png"));
        assert_eq!(sniff(b"<svg onload=alert(1)>"), None);
    }
}

//! Để Postgres dựng JSON trực tiếp, khỏi khai báo struct cho từng truy vấn đọc.
#[macro_export]
macro_rules! rows {
    ($db:expr, $sql:literal $(, $b:expr)* $(,)?) => {
        sqlx::query_scalar::<_, serde_json::Value>(concat!("select coalesce(json_agg(t), '[]'::json) from (", $sql, ") t"))
            $(.bind($b))*.fetch_one($db).await?
    };
}
#[macro_export]
macro_rules! row {
    ($db:expr, $sql:literal $(, $b:expr)* $(,)?) => {
        sqlx::query_scalar::<_, serde_json::Value>(concat!("select row_to_json(t) from (", $sql, ") t"))
            $(.bind($b))*.fetch_optional($db).await?.ok_or_else($crate::error::not_found)?
    };
}

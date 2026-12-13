use serde::Serialize;

pub struct Lane;
pub fn plain(sqlx_code: u8) { let _ = sqlx_code; }
pub struct Boxed(pub Row<T>);
pub fn other(_sqlx: u8) {}

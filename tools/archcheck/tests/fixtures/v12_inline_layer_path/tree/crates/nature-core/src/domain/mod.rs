use crate::contracts::models::Lane;

pub fn build() {
    let _ = crate::adapters::storage::SqliteRepo::new();
}

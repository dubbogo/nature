use serde::Serialize;

pub struct Lane;

pub fn encode() -> String {
    serde_json::json!({}).to_string()
}

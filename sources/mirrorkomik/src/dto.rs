#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadMoreDto {
    pub html: Option<String>,
    pub last_id: Option<serde_json::Value>,
    pub last_score: Option<serde_json::Value>,
}

pub fn primitive_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

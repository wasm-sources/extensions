use ext_common::api::{SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub(crate) struct Series {
    f: i64,
    #[serde(rename = "n")]
    pub name: String,
    #[serde(default)]
    s: Option<String>,
    #[serde(rename = "g", default)]
    pub category: Option<String>,
    #[serde(default)]
    c: Option<String>,
    #[serde(default)]
    d: Option<String>,
    #[serde(rename = "u", default)]
    pub last_thread_id: i64,
    #[serde(rename = "v", default)]
    pub views: i64,
    #[serde(rename = "r", default)]
    pub rating: f64,
    #[serde(rename = "rc", default)]
    pub votes: i64,
    #[serde(default)]
    e: i64,
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    pub img: Vec<String>,
}

impl Series {
    pub(crate) fn is_ended(&self) -> bool {
        self.e != 0
    }

    pub(crate) fn search_text(&self) -> String {
        format!(
            "{} {} {} {}",
            self.name,
            self.s.as_deref().unwrap_or_default(),
            self.category.as_deref().unwrap_or_default(),
            self.d.as_deref().unwrap_or_default()
        )
        .to_lowercase()
    }

    pub(crate) fn to_manga(&self) -> SManga {
        SManga {
            url: self.f.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: self.c.clone(),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

pub(crate) fn string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

pub(crate) fn int(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(number)) => number.as_i64().unwrap_or_default(),
        Some(Value::String(text)) => text.parse().unwrap_or_default(),
        _ => 0,
    }
}

pub(crate) fn long(value: Option<&Value>) -> i64 {
    int(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_numbers_from_strings_and_numbers() {
        let text: Value = serde_json::json!("64");
        let number: Value = serde_json::json!(64);
        assert_eq!(string(Some(&text)), "64");
        assert_eq!(int(Some(&text)), 64);
        assert_eq!(int(Some(&number)), 64);
        assert_eq!(long(Some(&Value::Null)), 0);
    }

    #[test]
    fn builds_the_search_text_from_every_field() {
        let series: Series =
            serde_json::from_str(r#"{"f":7,"n":"Wu Ni","s":"武逆","g":"Manhua","d":"Desc"}"#)
                .expect("series");
        assert_eq!(series.search_text(), "wu ni 武逆 manhua desc");
        assert!(!series.is_ended());
        assert_eq!(series.to_manga().url, "7");
    }
}

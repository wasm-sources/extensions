use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::SourceError;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub(crate) struct StoriesDto {
    pub result: String,
}

#[derive(Deserialize)]
pub(crate) struct PageFilesDto {
    #[serde(rename = "result")]
    pub result: Value,
}

impl PageFilesDto {
    pub(crate) fn files(&self) -> Result<Vec<(i32, String)>, SourceError> {
        let mut files: Vec<(i32, String)> = match &self.result {
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    out.push((i32::try_from(index).unwrap_or(i32::MAX), decode(item)?));
                }
                out
            }
            Value::Object(entries) => {
                let mut out = Vec::with_capacity(entries.len());
                for (index, item) in entries {
                    let position = index
                        .parse::<i32>()
                        .map_err(|error| SourceError::Other(error.to_string()))?;
                    out.push((position, decode(item)?));
                }
                out
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
        };
        files.sort_by_key(|(index, _)| *index);
        Ok(files)
    }
}

fn decode(value: &Value) -> Result<String, SourceError> {
    let raw = value
        .as_str()
        .ok_or_else(|| SourceError::Other("invalid page file".to_owned()))?;
    let bytes = STANDARD
        .decode(raw.as_bytes())
        .map_err(|error| SourceError::Other(error.to_string()))?;
    String::from_utf8(bytes).map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_page_files_from_lists_and_objects() {
        let encoded = STANDARD.encode("/a/1.jpg");
        let list: PageFilesDto =
            serde_json::from_str(&format!(r#"{{"result":["{encoded}","{encoded}"]}}"#)).unwrap();
        assert_eq!(list.files().unwrap().len(), 2);
        let object: PageFilesDto = serde_json::from_str(&format!(
            r#"{{"result":{{"6":"{encoded}","2":"{encoded}"}}}}"#
        ))
        .unwrap();
        let files = object.files().unwrap();
        assert_eq!(files.first().map(|(index, _)| *index), Some(2));
        assert_eq!(files.last().map(|(index, _)| *index), Some(6));
    }
}

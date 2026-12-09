use serde::Deserialize;

#[derive(Deserialize)]
pub struct SearchDto {
    #[serde(rename = "num_pages")]
    pub num_pages: i64,
    pub result: Vec<GalleryDto>,
}

#[derive(Deserialize)]
pub struct GalleryDto {
    id: i64,
    title: TitleDto,
    #[serde(default)]
    cover: Option<ImageDto>,
}

impl GalleryDto {
    pub fn id(&self) -> i64 {
        self.id
    }

    pub fn title(&self) -> &TitleDto {
        &self.title
    }

    pub fn thumbnail(&self) -> Option<&str> {
        self.cover.as_ref().map(|cover| cover.t.as_str())
    }
}

#[derive(Deserialize)]
pub struct BookDto {
    id: i64,
    title: TitleDto,
    images: ImagesDto,
    #[serde(default)]
    scanlator: Option<String>,
    #[serde(rename = "upload_date", default)]
    upload_date: Option<serde_json::Value>,
    #[serde(default)]
    tags: Vec<TagDto>,
    #[serde(rename = "num_pages")]
    num_pages: i64,
}

impl BookDto {
    pub fn id(&self) -> i64 {
        self.id
    }

    pub fn title(&self) -> &TitleDto {
        &self.title
    }

    pub fn thumbnail(&self) -> Option<&str> {
        self.images.cover.as_ref().map(|cover| cover.t.as_str())
    }

    pub fn artist(&self) -> Option<String> {
        join(&self.tag_names("artist"))
    }

    pub fn author(&self) -> Option<String> {
        self.artist().or_else(|| join(&self.tag_names("group")))
    }

    pub fn genre(&self) -> Option<String> {
        join(&self.tag_names("tag"))
    }

    pub fn tag_names(&self, kind: &str) -> Vec<String> {
        self.tags
            .iter()
            .filter(|tag| tag.kind == kind)
            .map(|tag| tag.name.clone())
            .collect()
    }

    pub fn num_pages(&self) -> i64 {
        self.num_pages
    }

    pub fn scanlator(&self) -> Option<String> {
        self.scanlator
            .as_ref()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    }

    pub fn date_upload(&self) -> i64 {
        let Some(content) = self.upload_date.as_ref().and_then(primitive_content) else {
            return 0;
        };
        content.parse::<i64>().map_or(0, |seconds| {
            if seconds < 10_000_000_000 {
                seconds.saturating_mul(1000)
            } else {
                seconds
            }
        })
    }

    pub fn pages(&self) -> &[ImageDto] {
        &self.images.pages
    }
}

fn primitive_content(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn join(values: &[String]) -> Option<String> {
    let joined = values.join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

#[derive(Deserialize)]
pub struct TitleDto {
    #[serde(default)]
    english: Option<String>,
    #[serde(default)]
    japanese: Option<String>,
    #[serde(default)]
    pretty: Option<String>,
}

impl TitleDto {
    fn all(&self) -> Vec<&str> {
        let mut values: Vec<&str> = Vec::new();
        for value in [&self.english, &self.japanese, &self.pretty]
            .into_iter()
            .flatten()
        {
            if !value.trim().is_empty() && !values.contains(&value.as_str()) {
                values.push(value);
            }
        }
        values
    }

    pub fn main(&self) -> Result<&str, ext_common::api::SourceError> {
        self.all()
            .first()
            .copied()
            .ok_or_else(|| ext_common::api::SourceError::Other("missing title".to_owned()))
    }

    pub fn others(&self) -> Vec<String> {
        self.all().into_iter().skip(1).map(str::to_owned).collect()
    }
}

#[derive(Deserialize)]
pub struct ImagesDto {
    #[serde(default)]
    cover: Option<ImageDto>,
    pub pages: Vec<ImageDto>,
}

#[derive(Deserialize)]
pub struct ImageDto {
    pub t: String,
}

#[derive(Deserialize)]
pub struct TagDto {
    #[serde(rename = "type")]
    kind: String,
    name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_keep_the_first_non_blank_name() {
        let title: TitleDto =
            serde_json::from_str(r#"{"english":"  ","japanese":"Japanese","pretty":"Pretty"}"#)
                .expect("title");
        assert_eq!(title.main().ok(), Some("Japanese"));
        assert_eq!(title.others(), vec!["Pretty".to_owned()]);
    }

    #[test]
    fn upload_dates_are_seconds_or_milliseconds() {
        let book: BookDto = serde_json::from_str(
            r#"{"id":1,"title":{},"images":{"pages":[]},"num_pages":3,"upload_date":"1700000000"}"#,
        )
        .expect("book");
        assert_eq!(book.date_upload(), 1_700_000_000_000);
        let book: BookDto = serde_json::from_str(
            r#"{"id":1,"title":{},"images":{"pages":[]},"num_pages":3,"upload_date":1700000000000}"#,
        )
        .expect("book");
        assert_eq!(book.date_upload(), 1_700_000_000_000);
    }
}

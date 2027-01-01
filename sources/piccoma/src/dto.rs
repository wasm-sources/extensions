use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

#[derive(Deserialize)]
pub(crate) struct SearchResponseDto {
    pub data: SearchDataDto,
}

#[derive(Deserialize)]
pub(crate) struct SearchDataDto {
    pub products: Vec<SearchProductDto>,
    #[serde(rename = "total_page")]
    pub total_page: i32,
}

#[derive(Deserialize)]
pub(crate) struct SearchProductDto {
    id: i64,
    title: String,
    img: Option<String>,
    #[serde(rename = "is_audio", default)]
    is_audio: Option<i32>,
    #[serde(rename = "is_anime", default)]
    is_anime: Option<i32>,
}

#[derive(Deserialize)]
pub(crate) struct PDataDto {
    #[serde(default)]
    img: Option<Vec<PDataImageDto>>,
    #[serde(default)]
    contents: Option<Vec<PDataImageDto>>,
    #[serde(rename = "isScrambled", default)]
    is_scrambled: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct PDataImageDto {
    path: String,
}

pub(crate) fn to_cover_url(value: &str) -> String {
    let Ok(mut url) = Url::parse(value) else {
        return value.to_owned();
    };
    let Some(mut segments) = url
        .path_segments()
        .map(|segments| segments.map(str::to_owned).collect::<Vec<_>>())
    else {
        return value.to_owned();
    };
    if segments.len() <= 4 {
        return value.to_owned();
    }
    if let Some(cover) = segments.get_mut(4) {
        "cover_x3".clone_into(cover);
    }
    url.set_path(&format!("/{}", segments.join("/")));
    url.to_string()
}

#[must_use]
pub(crate) fn is_playable(product: &SearchProductDto) -> bool {
    product.is_audio != Some(1) && product.is_anime != Some(1)
}

impl SearchProductDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .img
                .as_deref()
                .map(|img| to_cover_url(&format!("https:{img}"))),
            ..SManga::default()
        }
    }
}

impl PDataDto {
    pub(crate) fn image_urls(&self) -> Vec<String> {
        let scrambled = if self.is_scrambled == Some(true) {
            "#scrambled"
        } else {
            ""
        };
        let images = self.img.as_ref().or(self.contents.as_ref());
        images.map_or_else(Vec::new, |images| {
            images
                .iter()
                .filter(|image| !image.path.is_empty())
                .map(|image| format!("https:{}{scrambled}", image.path))
                .collect()
        })
    }
}

pub(crate) fn chapter_slug(chapter: &SChapter) -> Result<String, String> {
    chapter
        .memo
        .get("productId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "missing product id in chapter memo".to_owned())
}

pub(crate) fn chapter_with_memo(url: String, name: String, product_id: String) -> SChapter {
    let mut memo = Map::new();
    memo.insert("productId".to_owned(), Value::String(product_id));
    SChapter {
        url,
        name,
        memo,
        ..SChapter::default()
    }
}

#[must_use]
pub(crate) fn strip_title(title: &str, manga_title: Option<&str>) -> String {
    manga_title.map_or_else(
        || title.to_owned(),
        |manga_title| title.replace(manga_title, "").trim().to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_replace_the_fifth_path_segment() {
        assert_eq!(
            to_cover_url(
                "https://piccoma.kakaocdn.net/dn/dyqT5Y/dJMcabUaaXv/P6BQK29oMUx9aYKojelg51/cover_x1"
            ),
            "https://piccoma.kakaocdn.net/dn/dyqT5Y/dJMcabUaaXv/P6BQK29oMUx9aYKojelg51/cover_x3"
        );
        assert_eq!(
            to_cover_url("https://piccoma.kakaocdn.net/a/b.jpg"),
            "https://piccoma.kakaocdn.net/a/b.jpg"
        );
    }

    #[test]
    fn products_are_kept_unless_they_are_audio_or_anime() {
        let product = |extra: &str| -> SearchProductDto {
            serde_json::from_str(&format!(r#"{{"id":1,"title":"T","img":null{extra}}}"#)).unwrap()
        };
        assert!(is_playable(&product("")));
        assert!(is_playable(&product(r#","is_audio":0,"is_anime":0"#)));
        assert!(!is_playable(&product(r#","is_audio":1"#)));
        assert!(!is_playable(&product(r#","is_anime":1"#)));
    }

    #[test]
    fn pdata_images_carry_the_scrambled_fragment() {
        let pdata: PDataDto = serde_json::from_str(
            r#"{"img":[{"path":"//cdn/a.jpg"},{"path":""}],"isScrambled":true}"#,
        )
        .unwrap();
        assert_eq!(pdata.image_urls(), vec!["https://cdn/a.jpg#scrambled"]);
        let plain: PDataDto =
            serde_json::from_str(r#"{"contents":[{"path":"//cdn/b.jpg"}],"isScrambled":false}"#)
                .unwrap();
        assert_eq!(plain.image_urls(), vec!["https://cdn/b.jpg"]);
        let empty: PDataDto = serde_json::from_str(r#"{"isScrambled":false}"#).unwrap();
        assert_eq!(empty.image_urls(), Vec::<String>::new());
    }

    #[test]
    fn titles_lose_the_manga_prefix() {
        assert_eq!(strip_title("タイトル 第1話", Some("タイトル")), "第1話");
        assert_eq!(strip_title(" 第1話 ", None), " 第1話 ");
    }
}

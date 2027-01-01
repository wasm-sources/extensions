use ext_common::api::SManga;
use serde::Deserialize;

fn one() -> i32 {
    1
}

#[derive(Deserialize)]
pub(crate) struct ListResponseDto {
    #[serde(default)]
    pub data: Vec<ItemDto>,
    #[serde(default)]
    pub meta: Option<MetaDto>,
}

#[derive(Deserialize, Default)]
pub(crate) struct ItemDto {
    title: Option<String>,
    slug: Option<String>,
    detail_link: Option<String>,
    link: Option<String>,
    image: Option<String>,
    cover_url: Option<String>,
    source: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct MetaDto {
    #[serde(rename = "currentPage", default = "one")]
    pub current_page: i32,
    #[serde(rename = "totalPages", default = "one")]
    pub total_pages: i32,
}

impl ItemDto {
    pub(crate) fn to_smanga(&self, default_source: &str) -> Option<SManga> {
        let slug = self
            .slug
            .as_deref()
            .filter(|slug| !slug.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| Self::slug_from(self.detail_link.as_deref()))
            .or_else(|| Self::slug_from(self.link.as_deref()))?;
        let source = self
            .source
            .as_deref()
            .filter(|source| !source.trim().is_empty())
            .unwrap_or(default_source);
        let title = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())?;
        Some(SManga {
            url: format!("/komik/{source}/{slug}"),
            title: Some(title.to_owned()),
            thumbnail_url: self.image.clone().or_else(|| self.cover_url.clone()),
            ..SManga::default()
        })
    }

    fn slug_from(link: Option<&str>) -> Option<String> {
        let link = link?;
        let trimmed = link.trim_end_matches('/');
        let slug = trimmed.rsplit('/').next().unwrap_or_default();
        (!slug.trim().is_empty()).then(|| slug.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(json: &str) -> ItemDto {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn list_items_fall_back_from_slug_to_detail_link_to_link() {
        let from_slug = item(r#"{"title":"A","slug":"a","detail_link":"https://x/b/"}"#);
        assert_eq!(
            from_slug.to_smanga("komiku").unwrap().url,
            "/komik/komiku/a"
        );
        let from_detail = item(r#"{"title":"A","detail_link":"https://x/manga/b/"}"#);
        assert_eq!(
            from_detail.to_smanga("kiryuu").unwrap().url,
            "/komik/kiryuu/b"
        );
        let from_link = item(r#"{"title":"A","link":"https://x/manga/c/"}"#);
        assert_eq!(
            from_link.to_smanga("komiku").unwrap().url,
            "/komik/komiku/c"
        );
    }

    #[test]
    fn list_items_need_a_title_and_a_source_slug() {
        assert!(
            item(r#"{"link":"https://x/manga/c/"}"#)
                .to_smanga("komiku")
                .is_none()
        );
        assert!(item(r#"{"title":"A"}"#).to_smanga("komiku").is_none());
        let sourced = item(r#"{"title":"A","slug":"a","source":"josei"}"#);
        assert_eq!(sourced.to_smanga("komiku").unwrap().url, "/komik/josei/a");
    }

    #[test]
    fn missing_meta_pages_default_to_one() {
        let response: ListResponseDto = serde_json::from_str(r#"{"data":[]}"#).unwrap();
        assert!(response.meta.is_none());
        let response: ListResponseDto =
            serde_json::from_str(r#"{"meta":{"currentPage":2}}"#).unwrap();
        let meta = response.meta.unwrap();
        assert_eq!((meta.current_page, meta.total_pages), (2, 1));
    }
}

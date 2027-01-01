use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    #[serde(default)]
    slug: String,
    title: RenderedDto,
    #[serde(rename = "_embedded", default)]
    embedded: Option<EmbeddedDto>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn slug(&self) -> String {
        self.slug.clone()
    }

    #[must_use]
    pub(crate) fn rendered_title(&self) -> String {
        self.title.rendered.clone()
    }

    #[must_use]
    pub(crate) fn thumbnail(&self) -> Option<String> {
        self.embedded
            .as_ref()
            .and_then(|embedded| embedded.featured_media.as_ref())
            .and_then(|media| media.first())
            .and_then(|media| media.source_url.clone())
    }
}

#[derive(Deserialize)]
pub(crate) struct RenderedDto {
    #[serde(default)]
    pub rendered: String,
}

#[derive(Deserialize)]
pub(crate) struct EmbeddedDto {
    #[serde(rename = "wp:featuredmedia", default)]
    pub featured_media: Option<Vec<MediaDto>>,
}

#[derive(Deserialize)]
pub(crate) struct MediaDto {
    #[serde(rename = "source_url", default)]
    pub source_url: Option<String>,
}

pub(crate) fn unescape_entities(text: &str) -> String {
    let fragment =
        scraper::Html::parse_fragment(&format!("<textarea>_{}", text.replace('<', "&lt;")));
    let joined = fragment.root_element().text().collect::<String>();
    joined.strip_prefix('_').unwrap_or(&joined).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_decode_html_entities() {
        assert_eq!(unescape_entities("A &amp; B &#39;C&#39;"), "A & B 'C'");
        assert_eq!(unescape_entities("Túmulo"), "Túmulo");
    }

    #[test]
    fn mangas_deserialize_from_the_api_shape() {
        let raw = r#"[
            {"slug":"one","title":{"rendered":"One &amp; Two"},
             "_embedded":{"wp:featuredmedia":[{"source_url":"https://a/b.png"}]}},
            {"slug":"two","title":{"rendered":"Two"}}
        ]"#;
        let items: Vec<MangaDto> = serde_json::from_str(raw).unwrap_or_default();
        assert_eq!(items.len(), 2);
        assert_eq!(
            items.first().unwrap().thumbnail().as_deref(),
            Some("https://a/b.png")
        );
        assert_eq!(
            unescape_entities(&items.first().unwrap().rendered_title()),
            "One & Two"
        );
        assert_eq!(items.get(1).unwrap().thumbnail(), None);
    }
}

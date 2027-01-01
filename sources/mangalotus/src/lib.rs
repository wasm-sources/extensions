mod date;
mod html;
mod markdown;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{base_url_of, encode_component};
use crate::parse::{is_series_post, parse_chapters, parse_details, parse_listing, parse_page_list};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangalotus.com";
const SITE_HOST: &str = "mangalotus.com";
const SOURCE_NAME: &str = "Manga Lotus (unoriginal)";

const LANGS: &[(&str, i64); 5] = &[
    ("all", 3_924_233_836_113_798_269),
    ("en", 2_494_989_395_865_456_034),
    ("ja", 2_588_058_543_256_741_171),
    ("ko", 6_509_838_713_522_720_941),
    ("zh", 2_267_928_987_067_042_626),
];

const LANGUAGE_TAGS: &[(&str, &str)] = &[
    ("en", "english"),
    ("ja", "japanese"),
    ("zh", "chinese"),
    ("ko", "korean"),
];

pub struct MangaLotus {
    info: SourceInfo,
    lang: String,
    net: Net,
}

impl MangaLotus {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = LANGS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(LANGS[0].1, |(_, id)| *id);
        Self {
            info: SourceInfo {
                id,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
        }
    }

    fn language_tag(&self) -> Option<&'static str> {
        LANGUAGE_TAGS
            .iter()
            .find(|(code, _)| *code == self.lang)
            .map(|(_, tag)| *tag)
    }

    fn collection_url(&self, page: i32) -> String {
        let mut url = format!("{BASE_URL}/");
        if let Some(tag) = self.language_tag() {
            url.push_str("tag/");
            url.push_str(tag);
            url.push('/');
        }
        if page > 1 {
            url.push_str("page/");
            url.push_str(&page.to_string());
            url.push('/');
        }
        url
    }

    fn search_url(&self, page: i32, query: &str) -> String {
        let mut url = format!("{BASE_URL}/page/{page}/?s={}", encode_component(query));
        if let Some(tag) = self.language_tag() {
            url.push_str("&tag=");
            url.push_str(tag);
        }
        url
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url_of(&response.url)?;
        Ok((doc, base))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(SITE_HOST) {
            return Ok(None);
        }
        let segments: Vec<String> = url.path_segments().map_or_else(Vec::new, |segments| {
            segments
                .filter(|segment| !segment.is_empty())
                .map(str::to_owned)
                .collect()
        });
        let slug = match segments.as_slice() {
            [slug] => slug.clone(),
            [slug, number] if number.parse::<i32>().is_ok() => slug.clone(),
            _ => return Ok(None),
        };
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/{slug}/")))
            .await?;
        let doc = Html::parse_document(&response.text());
        if !is_series_post(&doc) {
            return Ok(None);
        }
        let mut manga = parse_details(&doc)?;
        manga.url = format!("/{slug}/");
        manga.initialized = true;
        Ok(Some(manga))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "es" => "Pulse 'Restablecer' para cargar los filtros",
        "ja" => "「リセット」をタップしてフィルターを読み込む",
        "pt-BR" => "Toque em 'Redefinir' para carregar os filtros",
        _ => "Tap 'Reset' to load filters",
    }
}

#[async_trait]
impl Source for MangaLotus {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: filter_hint(&self.lang).to_owned(),
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&self.collection_url(page)).await?;
        parse_listing(&doc, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other(
            "kotlin.UnsupportedOperationException".to_owned(),
        ))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let (doc, base) = self.get_doc(&self.search_url(page, query)).await?;
        parse_listing(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = parse_details(&doc)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        parse_page_list(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(lang: &str) -> MangaLotus {
        MangaLotus::new(lang, Net::Tape("unused".into()), Arc::new(|| 0))
    }

    #[test]
    fn collection_urls_follow_the_language_tag_and_page() {
        assert_eq!(
            source("en").collection_url(1),
            "https://mangalotus.com/tag/english/"
        );
        assert_eq!(
            source("ja").collection_url(2),
            "https://mangalotus.com/tag/japanese/page/2/"
        );
        assert_eq!(source("all").collection_url(1), "https://mangalotus.com/");
        assert_eq!(
            source("all").collection_url(2),
            "https://mangalotus.com/page/2/"
        );
    }

    #[test]
    fn search_urls_keep_the_recorded_parameter_order() {
        assert_eq!(
            source("en").search_url(1, "love"),
            "https://mangalotus.com/page/1/?s=love&tag=english"
        );
        assert_eq!(
            source("all").search_url(2, "a b"),
            "https://mangalotus.com/page/2/?s=a%20b"
        );
    }
}

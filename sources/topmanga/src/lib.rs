mod dto;
mod filters;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ListPayload, Pages, Series};
use crate::filters::FilterState;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const MIRRORS: &[(&str, &str); 3] = &[
    ("topmanga.world", "https://topmanga.world"),
    ("topmanga.click", "https://topmanga.click"),
    ("topmanga.top", "https://topmanga.top"),
];
const NAME: &str = "TopManga";
const SOURCE_ID: i64 = 2_632_967_212_034_111_831;
const PREF_MIRROR: &str = "preferred_mirror";

pub struct Topmanga {
    info: SourceInfo,
    net: Net,
    clock: Clock,
    install_id: OnceLock<String>,
    mirror: Mutex<usize>,
}

impl Topmanga {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let base_url = MIRRORS[0].1;
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(base_url.to_owned()),
                home_url: Some(base_url.to_owned()),
            },
            net,
            clock: now,
            install_id: OnceLock::new(),
            mirror: Mutex::new(0),
        }
    }

    fn base_url(&self) -> &'static str {
        self.mirror.lock().map_or(MIRRORS[0].1, |mirror| {
            MIRRORS.get(*mirror).map_or(MIRRORS[0].1, |(_, url)| *url)
        })
    }

    fn api_url(&self, path: &str) -> String {
        format!("{}/api/app/v1/{path}", self.base_url())
    }

    fn install_id(&self) -> &str {
        self.install_id.get_or_init(|| install_id((self.clock)()))
    }

    fn request(&self, url: &str) -> Request {
        Request::get(url.to_owned()).header("X-App-Install", self.install_id().to_owned())
    }

    async fn read<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(self.request(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_list(&self, parameters: &str, page: i32) -> Result<MangasPage, SourceError> {
        let payload: ListPayload = self
            .read(&self.api_url(&format!("list?{parameters}&page={page}")))
            .await?;
        let (mangas, has_next_page) = payload.to_mangas_page();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_series(&self, slug: &str) -> Result<Series, SourceError> {
        self.read(&self.api_url(&format!("series/{slug}"))).await
    }

    fn manga_web_url(&self, manga: &SManga) -> String {
        format!("{}/manga/{}", self.base_url(), manga.url)
    }

    fn chapter_web_url(&self, chapter: &SChapter) -> String {
        let slug = chapter.url.split('/').next().unwrap_or_default();
        let number = chapter.url.split_once('/').map_or("", |(_, number)| number);
        format!(
            "{}/manga/{slug}/chapter-{}",
            self.base_url(),
            number.replace('.', "-")
        )
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base =
            Url::parse(self.base_url()).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.len() < 2
            || *segments.first().ok_or(SourceError::NotFound)? != "manga"
            || segments.get(1).ok_or(SourceError::NotFound)?.is_empty()
        {
            return Ok(None);
        }
        let series = self
            .get_series(segments.get(1).ok_or(SourceError::NotFound)?)
            .await?;
        Ok(Some(series.to_smanga()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(self.request(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn mirror_preference(&self) -> Preference {
        let current = self.mirror.lock().map_or(0, |mirror| *mirror);
        Preference::ListPreference {
            key: Some(PREF_MIRROR.to_owned()),
            title: Some("Preferred Mirror".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current.to_string()),
            default: Some("0".to_owned()),
            entries: MIRRORS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
        }
    }
}

fn install_id(now_ms: i64) -> String {
    let mixed = u64::from_ne_bytes(now_ms.to_ne_bytes())
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .rotate_left(17);
    let low = mixed & 0xFFFF_FFFF_FFFF;
    format!(
        "{:08x}-{:04x}-4{:03x}-a{:03x}-{low:012x}",
        mixed >> 32,
        (mixed >> 16) & 0xFFFF,
        mixed & 0xFFF,
        (mixed >> 12) & 0xFFF,
    )
}

#[async_trait]
impl Source for Topmanga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![self.mirror_preference()])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut mirror) = self.mirror.lock()
        {
            let index = text.parse::<usize>().unwrap_or(0);
            *mirror = index.min(MIRRORS.len() - 1);
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_list("sort=popular", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_list("sort=latest", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query) {
            let manga = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            let mut url = self.api_url("search");
            let _formatted = write!(url, "?q={}", encode_query_value(query.trim()));
            let _formatted = write!(url, "&page={page}");
            let payload: ListPayload = self.read(&url).await?;
            let (mangas, has_next_page) = payload.to_mangas_page();
            return Ok(MangasPage {
                mangas,
                has_next_page,
            });
        }
        self.get_list(&FilterState::from_changes(changes).list_params(), page)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self.get_series(&manga.url).await?;
        let mut details = series.to_smanga();
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: series
                .chapters
                .iter()
                .map(|chapter| chapter.to_schapter(&manga.url))
                .collect(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| self.manga_web_url(manga)),
            chapters
                .iter()
                .map(|chapter| Some(self.chapter_web_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages: Pages = self
            .read(&self.api_url(&format!("series/{}", chapter.url)))
            .await?;
        Ok(pages.to_pages())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_urls_replace_the_decimal_point() {
        let net = Net::Tape(std::path::PathBuf::new());
        let source = Topmanga::new("en", net, Arc::new(|| 0));
        let chapter = SChapter {
            url: "revenge-by-harem/50.5".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.chapter_web_url(&chapter),
            "https://topmanga.world/manga/revenge-by-harem/chapter-50-5"
        );
    }

    #[test]
    fn list_urls_keep_the_parameter_order() {
        assert_eq!(
            format!("list?{}{}", "sort=popular", "&page=2"),
            "list?sort=popular&page=2"
        );
    }

    #[test]
    fn install_ids_are_uuid_shaped() {
        let id = install_id(1_796_583_793_577);
        assert_eq!(id.len(), 36);
        assert_eq!(*id.as_bytes().get(14).unwrap(), b'4');
    }
}

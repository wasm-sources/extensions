mod dto;
mod filters;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{DataDto, EpisodeDto, EpisodePagesDto, LOCK, LatestEpisodeDto, ListDto, ToonDto};
use crate::filters::{GENRES, SORTS, STATUSES, filters};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://master.toonspace.io/api";
const BASE_URL: &str = "https://toon.space";
const PAGE_SIZE: i32 = 24;
const POPULAR_SORT: &str = "viewsCount:desc";

pub struct ToonSpace {
    info: SourceInfo,
    lang: String,
    net: Net,
}

impl ToonSpace {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = match lang {
            "ar" => 1_599_588_948_828_389_059,
            "de" => 2_376_621_202_371_548_440,
            "en" => 1_664_744_658_092_918_162,
            "es" => 1_549_886_612_483_247_633,
            "fr" => 3_722_538_334_199_058_834,
            "it" => 2_322_482_969_267_268_972,
            "ja" => 2_881_599_016_959_747_917,
            "ko" => 1_488_301_455_445_452_024,
            "pt" => 1_019_725_162_419_810_738,
            "ru" => 1_621_033_175_199_357_788,
            "tr" => 252_822_661_917_673_438,
            "uk" => 7_837_548_554_751_679_394,
            "zh" => 8_326_536_148_744_976_349,
            _ => 0,
        };
        Self {
            info: SourceInfo {
                id,
                name: "ToonSpace".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ToonSpace ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
        }
    }

    fn api_url(&self, path: &str) -> String {
        format!("{API_URL}/{path}?locale={}", encode_query(&self.lang))
    }

    fn toons_url(&self, page: i32) -> String {
        let mut url = self.api_url("toons");
        push_param(&mut url, "fields%5B0%5D", "title");
        push_param(&mut url, "fields%5B1%5D", "urlSlug");
        push_param(&mut url, "populate%5Bimage%5D%5Bfields%5D%5B0%5D", "url");
        push_param(&mut url, "pagination%5Bpage%5D", &page.to_string());
        push_param(&mut url, "pagination%5BpageSize%5D", &PAGE_SIZE.to_string());
        url
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid JSON: {error}")))
    }

    async fn get_toons(&self, url: &str) -> Result<MangasPage, SourceError> {
        let result: ListDto<ToonDto> = self.get_json(url).await?;
        let has_next_page = result.has_next_page();
        Ok(MangasPage {
            mangas: result
                .data
                .iter()
                .filter(|toon| toon.episodes_count != Some(0))
                .map(ToonDto::to_s_manga)
                .collect(),
            has_next_page,
        })
    }

    async fn get_toon(&self, field: &str, value: &str) -> Result<Option<ToonDto>, SourceError> {
        let mut url = self.api_url("toons");
        push_param(&mut url, &format!("filters%5B{field}%5D%5B%24eq%5D"), value);
        push_param(&mut url, "populate%5Bimage%5D%5Bfields%5D%5B0%5D", "url");
        push_param(&mut url, "populate%5Bgenres%5D%5Bfields%5D%5B0%5D", "type");
        let result: ListDto<ToonDto> = self.get_json(&url).await?;
        Ok(result.data.into_iter().next())
    }

    async fn get_chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let mut url = self.api_url("episodes");
            push_param(&mut url, "filters%5Btoon%5D%5BurlSlug%5D%5B%24eq%5D", slug);
            push_param(&mut url, "filters%5Bindex%5D%5B%24gte%5D", "0");
            push_param(&mut url, "fields%5B0%5D", "index");
            push_param(&mut url, "fields%5B1%5D", "title");
            push_param(&mut url, "fields%5B2%5D", "releasedAt");
            push_param(&mut url, "populate%5Bpages%5D%5Bfields%5D%5B0%5D", "url");
            push_param(
                &mut url,
                "populate%5Btoon%5D%5Bfields%5D%5B0%5D",
                "documentId",
            );
            push_param(&mut url, "populate%5Btoon%5D%5Bfields%5D%5B1%5D", "title");
            push_param(&mut url, "sort%5B0%5D", "index:desc");
            push_param(&mut url, "pagination%5Bpage%5D", &page.to_string());
            push_param(&mut url, "pagination%5BpageSize%5D", "100");
            let result: ListDto<EpisodeDto> = self.get_json(&url).await?;
            chapters.extend(result.data.iter().map(EpisodeDto::to_s_chapter));
            if !result.has_next_page() {
                break;
            }
            page += 1;
        }
        Ok(chapters)
    }

    fn chapter_episode_id(chapter: &SChapter) -> Result<String, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}{}", chapter.url))
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        url.path_segments()
            .and_then(|mut segments| segments.nth(2))
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("chapter url has no episode id".to_owned()))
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

fn push_param(url: &mut String, name: &str, value: &str) {
    url.push('&');
    url.push_str(name);
    url.push('=');
    url.push_str(&encode_query(value));
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(b"0123456789ABCDEF"[usize::from(byte >> 4)]));
            out.push(char::from(b"0123456789ABCDEF"[usize::from(byte & 0x0f)]));
        }
    }
    out
}

fn select_state(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

fn search_url(query: &str, changes: &[FilterChange], toons: String) -> String {
    let mut url = toons;
    if !query.trim().is_empty() {
        push_param(
            &mut url,
            "filters%5Btitle%5D%5B%24containsi%5D",
            query.trim(),
        );
    }
    if let Some(value) = STATUSES
        .get(select_state(changes, 1))
        .and_then(|(_, value)| *value)
    {
        push_param(&mut url, "filters%5BisComplete%5D%5B%24eq%5D", value);
    }
    let genre_state = select_state(changes, 2);
    if genre_state > 0
        && let Some((api_type, _)) = GENRES.get(genre_state - 1)
    {
        push_param(
            &mut url,
            "filters%5Bgenres%5D%5Btype%5D%5B%24eq%5D",
            api_type,
        );
    }
    let sort_state = select_state(changes, 0);
    let sort = SORTS
        .get(sort_state)
        .map_or(POPULAR_SORT, |(_, value)| *value);
    push_param(&mut url, "sort%5B0%5D", sort);
    url
}

#[async_trait]
impl Source for ToonSpace {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.toons_url(page);
        push_param(&mut url, "sort%5B0%5D", POPULAR_SORT);
        self.get_toons(&url).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.api_url("episodes");
        push_param(&mut url, "fields%5B0%5D", "index");
        push_param(&mut url, "populate%5Btoon%5D%5Bfields%5D%5B0%5D", "title");
        push_param(&mut url, "populate%5Btoon%5D%5Bfields%5D%5B1%5D", "urlSlug");
        push_param(
            &mut url,
            "populate%5Btoon%5D%5Bpopulate%5D%5Bimage%5D%5Bfields%5D%5B0%5D",
            "url",
        );
        push_param(&mut url, "sort%5B0%5D", "releasedAt:desc");
        push_param(&mut url, "pagination%5BpageSize%5D", "100");
        let result: ListDto<LatestEpisodeDto> = self.get_json(&url).await?;
        let mut seen = std::collections::HashSet::new();
        let mangas = result
            .data
            .iter()
            .filter_map(|episode| episode.toon.as_ref())
            .map(ToonDto::to_s_manga)
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = search_url(query, changes, self.toons_url(page));
        self.get_toons(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if fetch_details {
            let toon = self
                .get_toon("urlSlug", &manga.url)
                .await?
                .ok_or_else(|| SourceError::Other("toon not found".to_owned()))?;
            let mut details = toon.to_s_manga();
            details.initialized = true;
            details
        } else {
            let mut kept = manga.clone();
            kept.initialized = true;
            kept
        };
        let updated_chapters = if fetch_chapters {
            self.get_chapters(&manga.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/t/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.name.starts_with(LOCK) {
            return Ok(Vec::new());
        }
        let episode_id = Self::chapter_episode_id(chapter)?;
        let mut url = format!(
            "{API_URL}/episodes/{episode_id}?locale={}",
            encode_query(&self.lang)
        );
        push_param(&mut url, "populate%5Bpages%5D%5Bfields%5D%5B0%5D", "url");
        let result: DataDto<EpisodePagesDto> = self.get_json(&url).await?;
        Ok(result
            .data
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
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

    #[test]
    fn builds_the_toons_url_in_parameter_order() {
        let source = ToonSpace::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.toons_url(2),
            "https://master.toonspace.io/api/toons?locale=en&fields%5B0%5D=title&fields%5B1%5D=urlSlug&populate%5Bimage%5D%5Bfields%5D%5B0%5D=url&pagination%5Bpage%5D=2&pagination%5BpageSize%5D=24"
        );
    }

    #[test]
    fn appends_search_filters_before_the_sort() {
        let source = ToonSpace::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        let url = search_url(
            "love",
            &[FilterChange {
                position: 1,
                select_state: Some(2),
                ..FilterChange::default()
            }],
            source.toons_url(1),
        );
        assert!(url.ends_with(
            "&filters%5Btitle%5D%5B%24containsi%5D=love&filters%5BisComplete%5D%5B%24eq%5D=true&sort%5B0%5D=viewsCount%3Adesc"
        ));
    }

    #[test]
    fn reads_the_episode_id_from_a_reader_url() {
        let chapter = SChapter {
            url: "/r/k12v2i19ktb7m47p3b89aygl/i7qawamwcq4rc2jx8fxuvk4i/19".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            ToonSpace::chapter_episode_id(&chapter).unwrap(),
            "i7qawamwcq4rc2jx8fxuvk4i"
        );
    }
}

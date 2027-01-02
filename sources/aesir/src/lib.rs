mod dto;
mod nextjs;
mod preferences;
mod scramble;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChallengeDto, ChapterDto, ComicDto, ComicListDto, GenreDto, GenresDto, ManifestRequestDto,
    ReaderDto, ResponseDto,
};
use crate::nextjs::extract_nextjs_response;
use crate::preferences::{Settings, http_url};
use crate::scramble::{decrypt_seed, descramble_jpeg, percent_decode};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const DEFAULT_SORT: usize = 2;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Terbaru", "latest"),
    ("Terlama", "oldest"),
    ("Populer", "popular"),
    ("A-Z", "az"),
    ("Z-A", "za"),
    ("Bookmark", "bookmarks"),
    ("Tahun", "year"),
    ("Jumlah Chapter", "chapters"),
];

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Manga", "MANGA"),
    ("Manhwa", "MANHWA"),
    ("Manhua", "MANHUA"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Ongoing", "ONGOING"),
    ("End Season", "END_SEASON"),
    ("Tamat", "END"),
    ("Drop", "DROP"),
];

pub struct Aesir {
    config: Site,
    info: SourceInfo,
    settings: Settings,
    net: Net,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl Aesir {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let settings = Settings::new(&config);
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: config.custom_base_url,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            settings,
            net,
            genres: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn has_quirk(&self, quirk: Quirk) -> bool {
        self.config.quirks.contains(&quirk)
    }

    fn comics_url(&self, page: i32) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/comics", self.config.api_url))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("limit", "24");
        Ok(url)
    }

    async fn get_comic_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let parsed: ResponseDto<ComicListDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid comic list json: {error}")))?;
        let mangas = parsed
            .data
            .data
            .iter()
            .map(|comic| comic.to_smanga(&self.config.cdn_url))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: parsed.data.has_next_page(),
        })
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn format_chapter_url(&self, comic_slug: &str, chapter: &ChapterDto) -> String {
        if self.has_quirk(Quirk::ChapterIdInFragment) {
            format!(
                "/comic/{comic_slug}/chapter/{}#{}",
                chapter.number.trim(),
                chapter.id
            )
        } else {
            format!("/comic/{comic_slug}/chapter/{}", chapter.id)
        }
    }

    fn chapter_id<'a>(&self, chapter: &'a SChapter) -> Result<&'a str, SourceError> {
        if self.has_quirk(Quirk::ChapterIdInFragment) {
            chapter
                .url
                .rsplit_once('#')
                .map(|(_, id)| id)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| SourceError::Other("Please refresh chapter list".to_owned()))
        } else {
            Ok(chapter
                .url
                .rsplit_once('/')
                .map_or(chapter.url.as_str(), |(_, id)| id))
        }
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        if self.has_quirk(Quirk::ChapterIdInFragment) {
            let id = self.chapter_id(chapter)?;
            let prefix = chapter
                .url
                .rsplit_once('/')
                .map_or(chapter.url.as_str(), |(before, _)| before);
            Ok(format!("{}{prefix}/{id}", self.base_url()))
        } else {
            Ok(format!("{}{}", self.base_url(), chapter.url))
        }
    }

    async fn fetch_update(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .rsplit_once('/')
            .map_or(manga.url.as_str(), |(_, tail)| tail);
        let url = format!("{}/comics/{slug}", self.config.api_url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let comic = serde_json::from_slice::<ResponseDto<ComicDto>>(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid comic json: {error}")))?
            .data;
        let mut details = comic.to_smanga(&self.config.cdn_url);
        details.initialized = true;
        let chapters = comic
            .chapters
            .iter()
            .map(|ch| ch.to_schapter(self.format_chapter_url(&comic.slug, ch)))
            .collect();
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    fn is_site_host(&self, host: &str) -> bool {
        if let Ok(base) = Url::parse(&self.base_url())
            && base.host_str() == Some(host)
        {
            return true;
        }
        self.config
            .extra_hosts
            .iter()
            .any(|extra| extra.as_str() == host)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(host) = url.host_str() else {
            return Ok(None);
        };
        if !self.is_site_host(host) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("comic") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/comic/{slug}"),
            ..SManga::default()
        };
        Ok(Some(self.fetch_update(&manga).await?.manga))
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        if let Some(cached) = self.cached_genres() {
            return Ok(cached);
        }
        let genres = if self.has_quirk(Quirk::NextJsGenres) {
            let response = self
                .net
                .send(Request::get(format!("{}/comics", self.base_url())))
                .await?
                .success()?;
            let value =
                extract_nextjs_response(content_type(&response), &response.text(), &|el| {
                    el.as_object().is_some_and(|obj| {
                        obj.contains_key("pageKey") && obj.contains_key("genres")
                    })
                })?
                .ok_or_else(|| SourceError::Other("Genres payload not found".to_owned()))?;
            let dto: GenresDto = serde_json::from_value(value)
                .map_err(|error| SourceError::Other(format!("invalid genres payload: {error}")))?;
            dto.genres
        } else {
            let response = self
                .net
                .send(Request::get(format!("{}/genres", self.config.api_url)))
                .await?
                .success()?;
            serde_json::from_slice::<ResponseDto<Vec<GenreDto>>>(&response.body)
                .map_err(|error| SourceError::Other(format!("invalid genres json: {error}")))?
                .data
        };
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn base_filters() -> Vec<Filter> {
        vec![
            select_filter("Urutkan", SORT_OPTIONS, DEFAULT_SORT),
            select_filter("Tipe", TYPE_OPTIONS, 0),
            select_filter("Status", STATUS_OPTIONS, 0),
        ]
    }

    async fn build_filters(&self) -> Vec<Filter> {
        let mut filters = Self::base_filters();
        if let Some(genres) = self.cached_genres() {
            filters.push(Filter::Group {
                name: "Genre".to_owned(),
                filters: genres
                    .into_iter()
                    .map(|genre| Filter::CheckBox {
                        name: genre.name,
                        default: false,
                    })
                    .collect(),
            });
            return filters;
        }
        let _preload = self.load_genres().await;
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        filters
    }

    async fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let mut sort_idx = DEFAULT_SORT;
        let mut type_idx = 0_usize;
        let mut status_idx = 0_usize;
        let mut genre_states: Vec<(usize, bool)> = Vec::new();

        for change in filters {
            match change.position {
                0 => {
                    if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                        sort_idx = idx;
                    }
                }
                1 => {
                    if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                        type_idx = idx;
                    }
                }
                2 => {
                    if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                        status_idx = idx;
                    }
                }
                3 => {
                    if let Some(inner) = change.group_change.as_deref()
                        && let Some(checked) = inner.check_box_state
                        && let Ok(pos) = usize::try_from(inner.position)
                    {
                        genre_states.push((pos, checked));
                    }
                }
                _ => {}
            }
        }

        let mut url = self.comics_url(page)?;
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            url.query_pairs_mut().append_pair("search", trimmed);
        }
        if let Some((_, value)) = SORT_OPTIONS.get(sort_idx).filter(|(_, v)| !v.is_empty()) {
            url.query_pairs_mut().append_pair("sort", value);
        }
        if let Some((_, value)) = TYPE_OPTIONS.get(type_idx).filter(|(_, v)| !v.is_empty()) {
            url.query_pairs_mut().append_pair("type", value);
        }
        if let Some((_, value)) = STATUS_OPTIONS
            .get(status_idx)
            .filter(|(_, v)| !v.is_empty())
        {
            url.query_pairs_mut().append_pair("status", value);
        }
        if !genre_states.is_empty() {
            let genres = self.load_genres().await?;
            let mut flags = vec![false; genres.len()];
            for (pos, checked) in genre_states {
                if let Some(slot) = flags.get_mut(pos) {
                    *slot = checked;
                }
            }
            let selected: Vec<&str> = genres
                .iter()
                .zip(flags)
                .filter_map(|(genre, checked)| checked.then_some(genre.slug.as_str()))
                .collect();
            if !selected.is_empty() {
                url.query_pairs_mut()
                    .append_pair("genre", &selected.join(","));
            }
        }
        if let Some(query) = url.query().map(|query| query.replace('+', "%20")) {
            url.set_query(Some(&query));
        }
        Ok(url)
    }
}

fn select_filter(name: &str, options: &[(&str, &str)], default: usize) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: i32::try_from(default).unwrap_or(0),
    }
}

fn content_type(response: &Response) -> &str {
    response
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map_or("", |(_, v)| v.as_str())
}

#[async_trait]
impl Source for Aesir {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.comics_url(page)?;
        url.query_pairs_mut().append_pair("sort", "popular");
        self.get_comic_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.comics_url(page)?;
        url.query_pairs_mut().append_pair("sort", "latest");
        self.get_comic_list(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let url = self.search_url(page, query, filters).await?;
        self.get_comic_list(&url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters().await)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(&manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(self.chapter_url(chapter)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = self.chapter_id(chapter)?;
        let chapter_url = self.chapter_url(chapter)?;
        let challenge_url = format!("{}/api/reader/challenge", self.base_url());
        let challenge_res = self
            .net
            .send(Request::get(challenge_url).header("Referer", chapter_url.as_str()))
            .await?
            .success()?;
        let challenge = serde_json::from_slice::<ResponseDto<ChallengeDto>>(&challenge_res.body)
            .map_err(|error| SourceError::Other(format!("invalid challenge json: {error}")))?
            .data;
        let nonce = challenge
            .solve()
            .ok_or_else(|| SourceError::Other("failed to solve reader challenge".to_owned()))?;
        let manifest_body = serde_json::to_vec(&ManifestRequestDto {
            chapter_id,
            challenge: &challenge.challenge,
            pow_nonce: &nonce,
        })
        .map_err(|error| SourceError::Other(format!("invalid manifest body: {error}")))?;
        let manifest_url = format!("{}/api/reader/manifest", self.base_url());
        let manifest_res = self
            .net
            .send(
                Request::post(manifest_url, manifest_body)
                    .header("Referer", chapter_url.as_str())
                    .header("Content-Type", "application/json"),
            )
            .await?
            .success()?;
        let dto = serde_json::from_slice::<ResponseDto<ReaderDto>>(&manifest_res.body)
            .map_err(|error| SourceError::Other(format!("invalid reader json: {error}")))?
            .data;
        if dto.locked {
            return Ok(Vec::new());
        }

        let mut pages = dto.pages;
        pages.sort_by_key(|page| page.order);
        let mut result = Vec::with_capacity(pages.len());
        for (index, page) in pages.into_iter().enumerate() {
            let mut image_url = Url::parse(&format!("{}/api/reader/media", self.base_url()))
                .map_err(|error| SourceError::Other(format!("invalid media url: {error}")))?;
            image_url
                .query_pairs_mut()
                .append_pair("token", &page.token);
            if let Some(seed) = &page.scramble_seed {
                let decrypted = decrypt_seed(seed, &dto.reader_ticket, chapter_id)?;
                image_url.set_fragment(Some(&decrypted));
            }
            result.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter_url.clone(),
                image_url: Some(image_url.into()),
                music_key: None,
            });
        }
        Ok(result)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let raw_url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let parsed = Url::parse(&raw_url).ok();
        let seed = parsed.as_ref().and_then(Url::fragment).map(percent_decode);
        let request_url = match parsed {
            Some(mut url) if seed.is_some() => {
                url.set_fragment(None);
                url.into()
            }
            _ => raw_url,
        };
        let response = self.net.send(Request::get(request_url)).await?.success()?;
        let fetched = match seed {
            Some(seed) => Fetched {
                content_type: "image/jpeg".to_owned(),
                body: descramble_jpeg(&response.body, &seed)?,
            },
            None => response.into_fetched(),
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_source(stem: &str) -> Aesir {
        Aesir::new(
            sites::site(stem).unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        )
    }

    #[test]
    fn chapter_urls_and_ids_respect_fragment_quirk() {
        let kaguya = make_source("kaguya");
        let kumopoi = make_source("kumopoi");
        let ch_dto: ChapterDto =
            serde_json::from_str(r#"{"id":"cid123","number":" 42 ","title":null}"#).unwrap();

        let kaguya_rel = kaguya.format_chapter_url("slug", &ch_dto);
        assert_eq!(kaguya_rel, "/comic/slug/chapter/cid123");
        let kaguya_ch = ch_dto.to_schapter(kaguya_rel);
        assert_eq!(kaguya.chapter_id(&kaguya_ch).unwrap(), "cid123");
        assert_eq!(
            kaguya.chapter_url(&kaguya_ch).unwrap(),
            "https://01.kaguya.re/comic/slug/chapter/cid123"
        );

        let kumopoi_rel = kumopoi.format_chapter_url("slug", &ch_dto);
        assert_eq!(kumopoi_rel, "/comic/slug/chapter/42#cid123");
        let kumopoi_ch = ch_dto.to_schapter(kumopoi_rel);
        assert_eq!(kumopoi.chapter_id(&kumopoi_ch).unwrap(), "cid123");
        assert_eq!(
            kumopoi.chapter_url(&kumopoi_ch).unwrap(),
            "https://beta.kumopoi.com/comic/slug/chapter/cid123"
        );
    }

    #[test]
    fn site_hosts_include_extra_hosts() {
        let kumopoi = make_source("kumopoi");
        assert!(kumopoi.is_site_host("beta.kumopoi.com"));
        assert!(kumopoi.is_site_host("kumopoi.com"));
        assert!(!kumopoi.is_site_host("other.com"));
    }

    #[tokio::test]
    async fn search_url_applies_default_sort_and_query() {
        let kumopoi = make_source("kumopoi");
        let url = kumopoi.search_url(1, " love ", &[]).await.unwrap();
        assert_eq!(
            url.as_str(),
            "https://api.kumopoi.com/api/v1/comics?page=1&limit=24&search=love&sort=popular"
        );
        let spaced = kumopoi.search_url(2, "a b", &[]).await.unwrap();
        assert_eq!(
            spaced.as_str(),
            "https://api.kumopoi.com/api/v1/comics?page=2&limit=24&search=a%20b&sort=popular"
        );
    }
}

mod description;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    ChapterStats, ContentAccess, ContentRating, Fetched, Filter, FilterChange, MangaStats,
    MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter, SManga, Source, SourceError,
    SourceInfo,
};
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::description::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kairatoon.net";
const SOURCE_ID: i64 = 3_759_878_972_130_438_558;
const LIMIT: i64 = 24;
const GENRE_HINT: &str = "Türleri yüklemek için 'Sıfırla'ya dokunun";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORTS: [(&str, &str); 5] = [
    ("En yeni bölümler", "newest"),
    ("En popüler", "popular"),
    ("En yüksek puan", "top_rated"),
    ("En çok yorumlanan", "most_commented"),
    ("Alfabetik", "title"),
];

const STATUSES: [(&str, &str); 5] = [
    ("Tümü", ""),
    ("Devam Ediyor", "ongoing"),
    ("Tamamlandı", "completed"),
    ("Mola", "hiatus"),
    ("Sezon Finali", "season_end"),
];

const TYPES: [(&str, &str); 4] = [
    ("Tümü", ""),
    ("Manhwa", "manhwa"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
];

#[derive(Deserialize)]
struct WebtoonDto {
    slug: String,
    title: String,
    #[serde(default)]
    title_en: Option<String>,
    #[serde(default)]
    title_aliases: Vec<String>,
    #[serde(default)]
    alternative_titles: Vec<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    synopsis: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    cover_image_path: Option<String>,
    #[serde(default)]
    hero_background_path: Option<String>,
    #[serde(default)]
    adult_rating: Option<String>,
    #[serde(default)]
    adult_login_required: bool,
    #[serde(default)]
    rating_avg: Option<f64>,
    #[serde(default)]
    rating_count: i32,
    #[serde(default)]
    views: Option<i64>,
    #[serde(default)]
    favorite_count: Option<i64>,
    #[serde(default)]
    is_hidden: bool,
}

#[derive(Deserialize)]
struct DetailDto {
    webtoon: WebtoonDto,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
    #[serde(default)]
    related: Vec<WebtoonDto>,
    #[serde(default)]
    same_author: Vec<WebtoonDto>,
}

#[derive(Deserialize)]
struct CountDto {
    total: i64,
}

#[derive(Deserialize)]
struct ChapterDto {
    number: f64,
    title: String,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    is_premium_active: bool,
    #[serde(default)]
    premium_until: Option<String>,
    #[serde(default)]
    view_count: Option<i64>,
}

#[derive(Deserialize)]
struct ReadDto {
    pages: Vec<String>,
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

pub struct Kairatoon {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<String>>>,
}

#[derive(Default, Clone)]
struct Query {
    q: Option<String>,
    genre: Option<String>,
    status: Option<String>,
    kind: Option<String>,
}

fn parse_instant(value: Option<&String>) -> i64 {
    let Some(text) = value else {
        return 0;
    };
    DateTime::parse_from_rfc3339(text).map_or(0, |datetime| datetime.timestamp_millis())
}

fn number_text(number: f64) -> String {
    chapter_number_string(number)
}

impl WebtoonDto {
    fn is_comic(&self) -> bool {
        self.kind != "novel" && !self.is_hidden
    }

    fn genres(&self) -> String {
        let mut genres: Vec<String> = Vec::new();
        let mut capitalized = self.kind.clone();
        if let Some(first) = capitalized.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        genres.push(capitalized);
        for genre in self.genres.iter().chain(self.tags.iter()) {
            if !genres.contains(genre) {
                genres.push(genre.clone());
            }
        }
        genres.join(", ")
    }

    fn status(&self) -> i32 {
        match self.status.as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus" | "season_end") => 6,
            _ => 0,
        }
    }

    fn to_smanga(&self, base: &Url) -> SManga {
        let title = self.title.trim().to_owned();
        let mut description = MarkdownDescription::default();
        description.description(self.synopsis.as_deref());
        let mut alt_titles: Vec<String> = Vec::new();
        for candidate in self
            .title_en
            .iter()
            .chain(self.alternative_titles.iter())
            .chain(self.title_aliases.iter())
        {
            if !candidate.trim().is_empty()
                && *candidate != title
                && !alt_titles.contains(candidate)
            {
                alt_titles.push(candidate.clone());
            }
        }
        let content_rating = match self.adult_rating.as_deref() {
            Some("adult") => Some(ContentRating::Adults),
            Some("mild") => Some(ContentRating::Mature),
            _ => None,
        };
        let rating = self
            .rating_avg
            .filter(|_| self.rating_count > 0)
            .and_then(|avg| rating_from_scale(avg, 5.0, Some(self.rating_count)));

        SManga {
            url: format!("/webtoon/{}", self.slug),
            title: Some(title),
            alt_titles,
            thumbnail_url: self
                .cover_image_path
                .as_deref()
                .and_then(|path| base.join(path).ok())
                .map(Into::into),
            banner: self
                .hero_background_path
                .as_deref()
                .filter(|path| !path.is_empty())
                .and_then(|path| base.join(path).ok())
                .map(Into::into),
            author: self
                .author
                .as_deref()
                .map(str::trim)
                .filter(|author| !author.is_empty())
                .map(str::to_owned),
            artist: self
                .artist
                .as_deref()
                .map(str::trim)
                .filter(|artist| !artist.is_empty())
                .map(str::to_owned),
            genre: Some(self.genres()),
            status: self.status(),
            original_language: comic_type_language(&self.kind).map(str::to_owned),
            content_rating,
            rating,
            description: description.build(),
            stats: MangaStats {
                views: self.views,
                likes: None,
                followers: self.favorite_count,
            },
            ..SManga::default()
        }
    }
}

impl ChapterDto {
    fn to_schapter(&self, manga_url: &str, login_required: bool) -> SChapter {
        let number = number_text(self.number);
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is legacy f32 alongside string number"
        )]
        let chapter_number = self.number as f32;
        let content_access = if self.is_premium_active
            && let Some(until) = self
                .premium_until
                .as_deref()
                .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        {
            ContentAccess::Scheduled {
                unlock_at_ms: until.timestamp_millis(),
            }
        } else if self.is_premium_active || login_required {
            ContentAccess::Locked
        } else {
            ContentAccess::Open
        };
        SChapter {
            url: format!("{manga_url}/bolum-{number}"),
            name: self.title.clone(),
            chapter_number,
            number: Some(number),
            scanlator: None,
            date_upload: parse_instant(self.created_at.as_ref()),
            content_access,
            stats: ChapterStats {
                views: self.view_count,
                likes: None,
            },
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

fn api_url() -> Result<Url, SourceError> {
    Url::parse(&format!("{BASE_URL}/api/"))
        .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))
}

fn with_path(base: &Url, path: &str) -> Result<Url, SourceError> {
    base.join(path)
        .map_err(|error| SourceError::Other(format!("invalid url {path}: {error}")))
}

fn filter_state(filters: &[FilterChange], position: i32, default: usize) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default)
}

fn option_value(state: usize, options: &[(&str, &str)]) -> String {
    options
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn search_query(query: &str, filters: &[FilterChange], genres: &[String]) -> (Query, String) {
    let sort = option_value(filter_state(filters, 0, 1), &SORTS);
    let status = option_value(filter_state(filters, 1, 0), &STATUSES);
    let kind = option_value(filter_state(filters, 2, 0), &TYPES);
    let mut selected: Vec<String> = Vec::new();
    for change in filters.iter().filter(|change| change.position == 3) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state != Some(true) {
            continue;
        }
        if let Ok(position) = usize::try_from(inner.position)
            && let Some(name) = genres.get(position)
        {
            selected.push(name.clone());
        }
    }
    let query = Query {
        q: (!query.trim().is_empty()).then(|| query.trim().to_owned()),
        genre: (!selected.is_empty()).then(|| selected.join(",")),
        status: (!status.is_empty()).then_some(status),
        kind: (!kind.is_empty()).then_some(kind),
    };
    let sort = if sort.is_empty() {
        "popular".to_owned()
    } else {
        sort
    };
    (query, sort)
}

fn apply_params(url: &mut Url, query: &Query) {
    let mut params: Vec<(&str, String)> = Vec::new();
    if let Some(q) = &query.q {
        params.push(("q", q.clone()));
    }
    if let Some(genre) = &query.genre {
        params.push(("genre", genre.clone()));
    }
    if let Some(status) = &query.status {
        params.push(("status", status.clone()));
    }
    if let Some(kind) = &query.kind {
        params.push(("type", kind.clone()));
    }
    if !params.is_empty() {
        url.query_pairs_mut().extend_pairs(params);
    }
}

impl Kairatoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("Kairatoon ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Kairatoon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn base() -> Result<Url, SourceError> {
        Url::parse(&format!("{BASE_URL}/"))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let request = Request::get(url).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn fetch_webtoons(
        &self,
        page: i32,
        sort: &str,
        query: &Query,
    ) -> Result<MangasPage, SourceError> {
        let api = api_url()?;
        let mut count_url = with_path(&api, "webtoons/count")?;
        apply_params(&mut count_url, query);
        let count: CountDto = self.get_json(count_url.as_str()).await?;

        let mut list_url = with_path(&api, "webtoons")?;
        {
            let mut params: Vec<(&str, String)> = Vec::new();
            if let Some(q) = &query.q {
                params.push(("q", q.clone()));
            }
            if let Some(genre) = &query.genre {
                params.push(("genre", genre.clone()));
            }
            if let Some(status) = &query.status {
                params.push(("status", status.clone()));
            }
            if let Some(kind) = &query.kind {
                params.push(("type", kind.clone()));
            }
            params.push(("sort", sort.to_owned()));
            params.push(("limit", LIMIT.to_string()));
            params.push(("page", page.to_string()));
            list_url.query_pairs_mut().extend_pairs(params);
        }
        let entries: Vec<WebtoonDto> = self.get_json(list_url.as_str()).await?;
        let base = Self::base()?;
        let mangas = entries
            .iter()
            .filter(|entry| entry.is_comic())
            .map(|entry| entry.to_smanga(&base))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: i64::from(page) * LIMIT < count.total,
        })
    }

    fn build_filters(genres: Option<&[String]>) -> Vec<Filter> {
        let mut filters = vec![
            Filter::Select {
                name: "Sırala".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 1,
            },
            Filter::Select {
                name: "Durum".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Tip".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
        ];
        if let Some(genres) = genres {
            filters.push(Filter::Group {
                name: "Tür".to_owned(),
                filters: genres
                    .iter()
                    .map(|name| Filter::CheckBox {
                        name: name.clone(),
                        default: false,
                    })
                    .collect(),
            });
        }
        filters
    }

    fn cached_genres(&self) -> Vec<String> {
        self.genres
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_default()
    }

    async fn load_genres(&self) -> Result<Vec<String>, SourceError> {
        let api = api_url()?;
        let url = with_path(&api, "genres")?;
        let genres: Vec<GenreDto> = self.get_json(url.as_str()).await?;
        Ok(genres.into_iter().map(|genre| genre.name).collect())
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

#[async_trait]
impl Source for Kairatoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.cached_genres();
        if !cached.is_empty() {
            return Ok(Self::build_filters(Some(&cached)));
        }
        if let Ok(genres) = self.load_genres().await
            && let Ok(mut guard) = self.genres.lock()
        {
            *guard = Some(genres);
        }
        let mut out = Self::build_filters(None);
        out.push(Filter::Header {
            name: GENRE_HINT.to_owned(),
        });
        out.push(Filter::Separator {
            name: String::new(),
        });
        out.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(out)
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
        self.fetch_webtoons(page, "popular", &Query::default())
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_webtoons(page, "newest", &Query::default()).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.cached_genres();
        let (params, sort) = search_query(query, filters, &genres);
        self.fetch_webtoons(page, &sort, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let api = api_url()?;
        let slug = manga
            .url
            .rsplit('/')
            .next()
            .ok_or_else(|| SourceError::Other("missing slug".to_owned()))?
            .to_owned();
        let detail_url = with_path(&api, &format!("webtoons/{slug}/detail"))?;
        let base = Self::base()?;
        let detail: DetailDto = self.get_json(detail_url.as_str()).await?;
        let mut details = detail.webtoon.to_smanga(&base);
        details.initialized = true;
        let login_required = detail.webtoon.adult_login_required;
        let mut mapped: Vec<SChapter> = detail
            .chapters
            .iter()
            .map(|entry| entry.to_schapter(&manga.url, login_required))
            .collect();
        mapped.reverse();
        let mut related = Vec::new();
        for item in detail
            .same_author
            .iter()
            .chain(detail.related.iter())
            .filter(|item| item.is_comic())
        {
            let m = item.to_smanga(&base);
            if !related
                .iter()
                .any(|existing: &SManga| existing.url == m.url)
            {
                related.push(m);
            }
        }
        Ok(MangaUpdate {
            manga: details,
            chapters: mapped,
            related: (!related.is_empty()).then_some(related),
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let rest = chapter
            .url
            .strip_prefix("/webtoon/")
            .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
        let mut parts = rest.split('/');
        let slug = parts
            .next()
            .ok_or_else(|| SourceError::Other("missing slug".to_owned()))?;
        let chapter_slug = parts
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter".to_owned()))?;
        let number = chapter_slug.strip_prefix("bolum-").unwrap_or(chapter_slug);
        let api = api_url()?;
        let url = with_path(&api, &format!("webtoons/{slug}/read/{number}"))?;
        let referer = format!("{BASE_URL}{}", chapter.url);
        let response = self
            .net
            .send(
                Request::get(url.as_str())
                    .header("Referer", referer)
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?;
        let code = response.code;
        match code {
            401 => {
                if response.text().contains("premium_until") {
                    Ok(Vec::new())
                } else {
                    Err(SourceError::Other(
                        "Bu bölümü okumak için WebView üzerinden giriş yapın".to_owned(),
                    ))
                }
            }
            code if !(200..300).contains(&code) => Err(SourceError::Http { code }),
            _ => {
                let parsed: ReadDto = serde_json::from_str(&response.text())
                    .map_err(|error| SourceError::Other(format!("invalid reader json: {error}")))?;
                let base = Self::base()?;
                Ok(parsed
                    .pages
                    .iter()
                    .enumerate()
                    .map(|(index, path)| Page {
                        index: i32::try_from(index).unwrap_or(i32::MAX),
                        url: String::new(),
                        image_url: base.join(path).ok().map(Into::into),
                        music_key: None,
                    })
                    .collect())
            }
        }
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

    #[test]
    fn search_uses_the_selected_sort_and_filters() {
        let change = FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        };
        let (query, sort) = search_query(" love ", &[change], &[]);
        assert_eq!(sort, "top_rated");
        assert_eq!(query.q.as_deref(), Some("love"));
        assert_eq!(query.status, None);
        assert_eq!(query.kind, None);
    }

    #[test]
    fn filters_default_to_the_popular_sort() {
        let (_, sort) = search_query("", &[], &[]);
        assert_eq!(sort, "popular");
    }

    #[test]
    fn list_urls_carry_the_paging() {
        let api = api_url().ok();
        let mut url = api.and_then(|api| with_path(&api, "webtoons").ok());
        if let Some(url) = url.as_mut() {
            url.query_pairs_mut().extend_pairs([
                ("sort", "popular"),
                ("limit", "24"),
                ("page", "2"),
            ]);
        }
        assert_eq!(
            url.map(|url| url.to_string()).as_deref(),
            Some("https://kairatoon.net/api/webtoons?sort=popular&limit=24&page=2")
        );
    }

    #[test]
    fn chapter_urls_use_the_site_slugs() {
        let chapter = ChapterDto {
            number: 43.0,
            title: "Bölüm 43".to_owned(),
            created_at: None,
            is_premium_active: true,
            premium_until: None,
            view_count: Some(120),
        };
        let mapped = chapter.to_schapter("/webtoon/x", false);
        assert_eq!(mapped.url, "/webtoon/x/bolum-43");
        assert_eq!(mapped.name, "Bölüm 43");
        assert_eq!(mapped.number.as_deref(), Some("43"));
        assert_eq!(mapped.content_access, ContentAccess::Locked);
        assert_eq!(mapped.stats.views, Some(120));
        assert_eq!(
            parse_instant(Some(&"2026-08-01T10:00:00.000Z".to_owned())),
            1_785_578_400_000
        );
    }
}

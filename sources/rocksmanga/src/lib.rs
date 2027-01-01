#[cfg(target_arch = "wasm32")]
mod wasm;

mod nextjs;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    ContentRating, ExtraInfo, Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage,
    Page, PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo, TriState,
    UpdateStrategy,
};
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use scraper::{ElementRef, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::nextjs::extract_nextjs_html;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rocksmanga.com";
const API_URL: &str = "https://api.rocksmanga.com";
const SOURCE_ID: i64 = 3_301_038_340_499_911_137;
const FILTER_HINT: &str = "اضغط على 'إعادة تعيين' لتحميل الفلاتر";
const SORT_FILTER_POSITION: i32 = 0;
const TYPE_FILTER_POSITION: i32 = 1;
const STATUS_FILTER_POSITION: i32 = 2;
const GENRE_FILTER_POSITION: i32 = 3;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const CANCELLED_STATUS: i32 = 5;
const ON_HIATUS_STATUS: i32 = 6;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("آخر التحديثات", "recently_updated"),
    ("الأكثر مشاهدة", "most_viewed"),
    ("الأعلى تقييماً", "highest_rated"),
    ("أبجدياً", "alphabetical"),
    ("الأحدث", "new"),
];
const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("الكل", ""),
    ("مانجا", "manga"),
    ("مانهوا", "manhwa"),
    ("مانها", "manhua"),
    ("كوميك", "comic"),
    ("رواية", "novel"),
];
const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("الكل", ""),
    ("مستمر", "releasing"),
    ("مكتمل", "completed"),
    ("ملغي", "canceled"),
    ("متوقف", "on_hold"),
];

#[derive(Clone, Deserialize)]
struct GenreDto {
    name: String,
    slug: String,
}

#[derive(Deserialize)]
struct GenresDto {
    genres: Vec<GenreDto>,
}

#[derive(Deserialize)]
struct DetailsDto {
    manga: MangaDto,
}

#[derive(Deserialize)]
struct MangaDto {
    title: String,
    #[serde(rename = "alternative_titles")]
    alternative_titles: Option<String>,
    synopsis: Option<String>,
    #[serde(rename = "cover_url")]
    cover_url: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    status: Option<String>,
    #[serde(default)]
    is_nsfw: bool,
    #[serde(default)]
    release_year: Option<i32>,
    #[serde(default)]
    view_count: Option<i64>,
    #[serde(default)]
    average_rating: Option<f64>,
    #[serde(default)]
    ratings_count: i32,
    #[serde(default)]
    authors: Vec<NameDto>,
    #[serde(default)]
    artists: Vec<NameDto>,
    #[serde(default)]
    genres: Vec<NameDto>,
    slug: String,
}

#[derive(Deserialize)]
struct NameDto {
    name: String,
}

#[derive(Deserialize)]
struct AltTitleDto {
    title: String,
}

#[derive(Deserialize)]
struct ChapterListDto {
    #[serde(rename = "mangaSlug")]
    manga_slug: String,
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: i64,
    number: String,
    title: Option<String>,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct ReaderDto {
    chapter: ReaderChapterDto,
}

#[derive(Deserialize)]
struct ReaderChapterDto {
    pages: Vec<String>,
}

fn resolve_api_url(path: &str) -> String {
    Url::parse(API_URL)
        .and_then(|base| base.join(path))
        .map_or_else(|_| format!("{API_URL}{path}"), Into::into)
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        let rating = (self.ratings_count > 0)
            .then(|| {
                self.average_rating
                    .and_then(|avg| rating_from_scale(avg, 10.0, Some(self.ratings_count)))
            })
            .flatten();
        let extra_info = self.release_year.map_or_default(|year| {
            vec![ExtraInfo {
                label: "سنة الإصدار".to_owned(),
                value: year.to_string(),
            }]
        });
        SManga {
            url: format!("/manga/{}", self.slug),
            title: Some(self.title.clone()),
            alt_titles: self.alternative_titles(),
            thumbnail_url: self.cover_url.as_deref().map(resolve_api_url),
            author: joined_names(&self.authors),
            artist: joined_names(&self.artists),
            description: self.description(),
            genre: joined_names(&self.genres),
            genres: self.genres.iter().map(|entry| entry.name.clone()).collect(),
            original_language: self
                .kind
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            content_rating: self.is_nsfw.then_some(ContentRating::Adults),
            rating,
            extra_info,
            stats: MangaStats {
                views: self.view_count,
                likes: None,
                followers: None,
            },
            status: match self.status.as_deref() {
                Some("RELEASING") => ONGOING_STATUS,
                Some("COMPLETED") => COMPLETED_STATUS,
                Some("CANCELED") => CANCELLED_STATUS,
                Some("ON_HOLD") => ON_HIATUS_STATUS,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn description(&self) -> Option<String> {
        let mut out = String::new();
        if let Some(synopsis) = &self.synopsis {
            out.push_str(synopsis);
        }
        let alternatives = self.alternative_titles();
        if !alternatives.is_empty() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str("أسماء أخرى:\n");
            out.push_str(&alternatives.join("\n"));
        }
        (!out.is_empty()).then_some(out)
    }

    fn alternative_titles(&self) -> Vec<String> {
        let Some(titles) = self
            .alternative_titles
            .as_deref()
            .filter(|titles| !titles.trim().is_empty())
        else {
            return Vec::new();
        };
        if titles.starts_with('[') {
            return serde_json::from_str::<Vec<AltTitleDto>>(titles).map_or_else(
                |_| Vec::new(),
                |titles| titles.into_iter().map(|entry| entry.title).collect(),
            );
        }
        vec![titles.to_owned()]
    }
}

impl ChapterDto {
    fn to_schapter(&self, slug: &str) -> SChapter {
        let mut name = format!("الفصل {}", self.number);
        if let Some(title) = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            name.push_str(" - ");
            name.push_str(title);
        }
        SChapter {
            url: format!("/manga/{slug}/chapter/{}", self.number),
            name,
            chapter_number: self.number.parse::<f32>().unwrap_or(-1.0),
            number: self.number.parse::<f64>().ok().map(chapter_number_string),
            scanlator: None,
            date_upload: self.created_at.as_deref().map_or(0, parse_instant),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn joined_names(names: &[NameDto]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    Some(
        names
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    )
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

pub struct RocksManga {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl RocksManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Rocks Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Rocks Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    async fn document(&self, url: &str) -> Result<(String, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((response.text(), base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        if let Some(cached) = self.cached_genres() {
            return Ok(cached);
        }
        let (html, _base) = self.document(&format!("{BASE_URL}/browse")).await?;
        let value = extract_nextjs_html(&html, &|element| {
            element.as_object().is_some_and(|object| {
                object.contains_key("genres") && object.contains_key("filters")
            })
        })?
        .ok_or_else(|| SourceError::Other("Genres payload not found".to_owned()))?;
        let dto: GenresDto = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid genres payload: {error}")))?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(dto.genres.clone());
        }
        Ok(dto.genres)
    }

    async fn browse(
        &self,
        page: i32,
        sort: Option<&str>,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let type_value = selected(filters, TYPE_FILTER_POSITION, TYPE_OPTIONS);
        let status_value = selected(filters, STATUS_FILTER_POSITION, STATUS_OPTIONS);
        let genres = self.cached_genres().unwrap_or_default();
        let (include, exclude) = split_genres(filters, &genres);

        let mut url = format!("{BASE_URL}/browse");
        let mut pairs: Vec<(String, String)> = Vec::new();
        if page > 1 {
            pairs.push(("page".to_owned(), page.to_string()));
        }
        if let Some(sort) = sort.filter(|sort| !sort.is_empty()) {
            pairs.push(("sort".to_owned(), sort.to_owned()));
            if sort == "alphabetical" {
                pairs.push(("direction".to_owned(), "asc".to_owned()));
            }
        }
        if !query.trim().is_empty() {
            pairs.push(("search".to_owned(), query.trim().to_owned()));
        }
        if !type_value.is_empty() {
            pairs.push(("type".to_owned(), type_value));
        }
        if !status_value.is_empty() {
            pairs.push(("status".to_owned(), status_value));
        }
        if !include.is_empty() {
            pairs.push(("genre".to_owned(), include.join(",")));
        }
        if !exclude.is_empty() {
            pairs.push(("genre_exclude".to_owned(), exclude.join(",")));
        }
        if !pairs.is_empty() {
            url.push('?');
            url.push_str(&encode_pairs(&pairs));
        }
        let (html, base) = self.document(&url).await?;
        let doc = scraper::Html::parse_document(&html);
        let units = parse_selector(".catalog-grid-compact .unit, main .unit")?;
        let mut mangas = Vec::new();
        for unit in doc.select(&units) {
            mangas.push(unit_to_manga(unit, &base)?);
        }
        let next = parse_selector("li.page-item > a.page-link[rel=next]")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }
}

fn encode_pairs(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", query_encode(key), query_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn query_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let character = char::from(byte);
        if byte.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/?".contains(character) {
            out.push(character);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn unit_to_manga(unit: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = unit
        .select(&parse_selector(".info > a[href]")?)
        .next()
        .ok_or_else(|| SourceError::Other("Missing manga link".to_owned()))?;
    let href = base
        .join(link.attr("href").unwrap_or_default())
        .map_err(|error| SourceError::Other(format!("invalid manga url: {error}")))?;
    let thumbnail_url = unit
        .select(&parse_selector("img")?)
        .next()
        .and_then(|image| {
            let src = image.attr("src").unwrap_or_default();
            base.join(src).ok().map(String::from)
        });
    Ok(SManga {
        url: href.path().to_owned(),
        title: Some(jsoup_text(link)),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn selected(filters: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let state = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn split_genres(filters: &[FilterChange], genres: &[GenreDto]) -> (Vec<String>, Vec<String>) {
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    for change in filters
        .iter()
        .filter(|change| change.position == GENRE_FILTER_POSITION)
    {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(state) = inner.tri_state else {
            continue;
        };
        let Ok(position) = usize::try_from(inner.position) else {
            continue;
        };
        let Some(genre) = genres.get(position) else {
            continue;
        };
        match state {
            TriState::Include => include.push(genre.slug.clone()),
            TriState::Exclude => exclude.push(genre.slug.clone()),
            TriState::Ignore => {}
        }
    }
    (include, exclude)
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw = element.text().collect::<String>();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[async_trait]
impl Source for RocksManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![
            Filter::Select {
                name: "ترتيب حسب".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "النوع".to_owned(),
                values: TYPE_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "الحالة".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ];
        let cached = self.cached_genres().filter(|genres| !genres.is_empty());
        if let Some(genres) = cached {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Group {
                name: "التصنيفات".to_owned(),
                filters: genres
                    .into_iter()
                    .map(|genre| Filter::TriState {
                        name: genre.name,
                        default: TriState::Ignore,
                    })
                    .collect(),
            });
            return Ok(filters);
        }
        let _preload = self.load_genres().await;
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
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
        self.browse(page, Some("most_viewed"), "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, None, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = selected(filters, SORT_FILTER_POSITION, SORT_OPTIONS);
        self.browse(page, Some(sort.as_str()), query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (html, _base) = self.document(&Self::manga_url(&manga)).await?;
        let details_value = require_payload(&html, &|element| {
            element
                .as_object()
                .is_some_and(|object| object.contains_key("readHref"))
        })?;
        let details: DetailsDto = serde_json::from_value(details_value)
            .map_err(|error| SourceError::Other(format!("invalid details payload: {error}")))?;
        let list_value = require_payload(&html, &|element| {
            element.as_object().is_some_and(|object| {
                object.contains_key("mangaSlug") && object.contains_key("chapters")
            })
        })?;
        let list: ChapterListDto = serde_json::from_value(list_value)
            .map_err(|error| SourceError::Other(format!("invalid chapter list: {error}")))?;
        let mut chapters = list.chapters;
        chapters.sort_by_key(|chapter| std::cmp::Reverse(chapter.id));
        Ok(MangaUpdate {
            manga: details.manga.to_smanga(),
            chapters: chapters
                .iter()
                .map(|chapter| chapter.to_schapter(&list.manga_slug))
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
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (html, _base) = self.document(&Self::chapter_url(chapter)).await?;
        let value = require_payload(&html, &|element| {
            element.as_object().is_some_and(|object| {
                object.contains_key("chapter") && object.contains_key("manga")
            })
        })?;
        let reader: ReaderDto = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid reader payload: {error}")))?;
        Ok(reader
            .chapter
            .pages
            .iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(resolve_api_url(path)),
                music_key: None,
            })
            .collect())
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
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
}

fn require_payload(html: &str, predicate: &dyn Fn(&Value) -> bool) -> Result<Value, SourceError> {
    extract_nextjs_html(html, predicate)?
        .ok_or_else(|| SourceError::Other("Next.js payload not found".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_chapter_names_and_numbers() {
        let dto = ChapterDto {
            id: 1720,
            number: "201".to_owned(),
            title: None,
            created_at: Some("2026-10-02T00:05:04.999Z".to_owned()),
        };
        let chapter = dto.to_schapter("juujika-no-rokunin");
        assert_eq!(chapter.url, "/manga/juujika-no-rokunin/chapter/201");
        assert_eq!(chapter.name, "الفصل 201");
        assert_eq!(chapter.chapter_number, 201.0);
        assert_eq!(chapter.date_upload, 1_790_899_504_999);

        let titled = ChapterDto {
            title: Some("البداية".to_owned()),
            number: "1.5".to_owned(),
            ..dto
        };
        let chapter = titled.to_schapter("slug");
        assert_eq!(chapter.name, "الفصل 1.5 - البداية");
        assert_eq!(chapter.chapter_number, 1.5);
    }

    #[test]
    fn reads_alternative_titles_from_json_and_plain_text() {
        let mut dto = MangaDto {
            title: "Juujika no Rokunin".to_owned(),
            alternative_titles: Some(r#"[{"title":"Cross of Six Men"},{"title":"X6"}]"#.to_owned()),
            synopsis: Some("synopsis".to_owned()),
            cover_url: Some("/cover.jpg".to_owned()),
            kind: None,
            status: Some("COMPLETED".to_owned()),
            is_nsfw: false,
            release_year: None,
            view_count: None,
            average_rating: None,
            ratings_count: 0,
            authors: Vec::new(),
            artists: Vec::new(),
            genres: Vec::new(),
            slug: "juujika-no-rokunin".to_owned(),
        };
        assert_eq!(
            dto.description().as_deref(),
            Some("synopsis\n\nأسماء أخرى:\nCross of Six Men\nX6")
        );
        let manga = dto.to_smanga();
        assert_eq!(manga.url, "/manga/juujika-no-rokunin");
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://api.rocksmanga.com/cover.jpg")
        );
        assert_eq!(manga.status, COMPLETED_STATUS);

        dto.alternative_titles = Some("plain".to_owned());
        dto.synopsis = None;
        assert_eq!(dto.description().as_deref(), Some("أسماء أخرى:\nplain"));
    }

    #[test]
    fn encodes_query_pairs_like_okhttp() {
        let pairs = [
            ("page".to_owned(), "2".to_owned()),
            ("sort".to_owned(), "most_viewed".to_owned()),
            ("search".to_owned(), "a b".to_owned()),
        ];
        assert_eq!(encode_pairs(&pairs), "page=2&sort=most_viewed&search=a%20b");
    }

    #[test]
    fn reads_tri_state_genre_changes() {
        let genres = [
            GenreDto {
                name: "دراما".to_owned(),
                slug: "drama".to_owned(),
            },
            GenreDto {
                name: "نفسي".to_owned(),
                slug: "psychological".to_owned(),
            },
        ];
        let change = |position: i32, state: TriState| FilterChange {
            position: GENRE_FILTER_POSITION,
            group_change: Some(Box::new(FilterChange {
                position,
                tri_state: Some(state),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let (include, exclude) = split_genres(
            &[change(0, TriState::Include), change(1, TriState::Exclude)],
            &genres,
        );
        assert_eq!(include, vec!["drama".to_owned()]);
        assert_eq!(exclude, vec!["psychological".to_owned()]);
    }

    #[test]
    fn picks_selected_sort_values() {
        assert_eq!(
            selected(&[], SORT_FILTER_POSITION, SORT_OPTIONS),
            "recently_updated"
        );
        let filters = [FilterChange {
            position: SORT_FILTER_POSITION,
            select_state: Some(3),
            ..FilterChange::default()
        }];
        assert_eq!(
            selected(&filters, SORT_FILTER_POSITION, SORT_OPTIONS),
            "alphabetical"
        );
        assert_eq!(selected(&filters, TYPE_FILTER_POSITION, TYPE_OPTIONS), "");
    }
}

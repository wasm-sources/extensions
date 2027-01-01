mod markdown;
pub mod sites;
mod unscramble;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    ContentAccess, ExtraInfo, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page,
    PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownBuilder;
use crate::sites::{Quirk, Site};
use crate::unscramble::{ScrambleKey, unscramble_image};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

static BARE_CHAPTER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^ch\w*\.?\s*[\d.]+$").ok());
static BLOGGER_QUERY_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)=[swh]\d+[^/?]*($|\?)").ok());
static BLOGGER_PATH_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)/[swh]\d+[^/]*/").ok());
static AINZ_AD_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:99[5-9](?:-\d+)?\.\w+|00\.[01]\.jpg)$").ok());

const SORT_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Latest", Some("latest")),
    ("New", Some("new")),
    ("Top Views", Some("views")),
    ("Top Rate", Some("rate")),
    ("Top Bookmark", Some("bookmark")),
    ("Title A-Z", Some("az")),
    ("Title Z-A", Some("za")),
];
const ORDER_OPTIONS: &[(&str, Option<&str>)] =
    &[("Descending", Some("desc")), ("Ascending", Some("asc"))];
const STATUS_OPTIONS: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Ongoing", Some("ONGOING")),
    ("Completed", Some("COMPLETED")),
    ("Hiatus", Some("HIATUS")),
];
const TYPE_OPTIONS: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Manga", Some("MANGA")),
    ("Manhwa", Some("MANHWA")),
    ("Manhua", Some("MANHUA")),
];
const COLOR_OPTIONS: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Full Color", Some("FULL_COLOR")),
    ("B&W", Some("BW")),
];
const READING_OPTIONS: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Vertical Scroll", Some("VERTICAL_SCROLL")),
    ("Page", Some("PAGE")),
];
const SERIES_TAG_OPTIONS: &[(&str, Option<&str>)] =
    &[("All", None), ("ST8", Some("ST8")), ("BL", Some("BL"))];
const ORIENTATION_OPTIONS: &[(&str, Option<&str>)] =
    &[("All", None), ("BL", Some("BL")), ("Straight", Some("ST"))];

type GenreOptions = Vec<(String, Option<String>)>;

#[derive(Deserialize)]
struct SearchResponseDto {
    data: Vec<MangaDto>,
    limit: i32,
    total: i32,
}

#[derive(Deserialize)]
struct MangaDto {
    title: String,
    slug: String,
    poster_image_url: Option<String>,
}

#[derive(Clone, Deserialize)]
struct GenreDto {
    name: String,
    slug: String,
}

#[derive(Deserialize)]
struct SeriesDetailDto {
    title: String,
    slug: String,
    synopsis: Option<String>,
    poster_image_url: Option<String>,
    comic_status: Option<String>,
    author_name: Option<String>,
    artist_name: Option<String>,
    primary_genre: Option<String>,
    comic_subtype: Option<String>,
    alternative_titles: Option<Value>,
    rating_average: Option<Value>,
    rating_count: Option<Value>,
    age_rating: Option<String>,
    release_year: Option<Value>,
    publisher_name: Option<String>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    #[serde(default)]
    units: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    slug: String,
    number: Value,
    title: Option<String>,
    created_at: Option<String>,
    #[serde(default)]
    is_locked: bool,
}

#[derive(Deserialize)]
struct ChapterPagesResponseDto {
    #[serde(default)]
    chapter: ChapterPagesDto,
}

#[derive(Default, Deserialize)]
struct ChapterPagesDto {
    #[serde(default)]
    is_scrambled: Option<Value>,
    #[serde(default)]
    pages: Vec<PageDto>,
}

impl ChapterPagesDto {
    fn is_scrambled(&self) -> bool {
        match &self.is_scrambled {
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_i64() == Some(1),
            _ => false,
        }
    }
}

#[derive(Deserialize)]
struct PageDto {
    image_url: String,
    scramble_data: Option<String>,
}

#[derive(Deserialize)]
struct HomeSectionsDto {
    #[serde(default)]
    latest_comic_updates: Vec<LatestComicUpdateDto>,
}

#[derive(Deserialize)]
struct LatestComicUpdateDto {
    series_title: String,
    series_slug: String,
    poster_image_url: Option<String>,
}

pub struct LoneSeal {
    config: Site,
    api_url: String,
    info: SourceInfo,
    net: Net,
    _now: Arc<dyn Fn() -> i64 + Send + Sync>,
    genres: Mutex<Option<GenreOptions>>,
}

impl LoneSeal {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let api_url = site.resolved_api_url();
        let display_name = format!("{} ({})", site.name, site.lang.to_uppercase());
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name,
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            config: site,
            api_url,
            info,
            net,
            _now: now,
            genres: Mutex::new(None),
        }
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: String) -> Result<T, SourceError> {
        let req = Request::get(url).header(
            "Referer",
            format!("{}/", self.config.base_url.trim_end_matches('/')),
        );
        let resp = self.net.send(req).await?.success()?;
        serde_json::from_str(&resp.text())
            .map_err(|e| SourceError::Other(format!("invalid json: {e}")))
    }

    fn search_url(&self, page: i32) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/search", self.api_url))
            .map_err(|e| SourceError::Other(format!("invalid api url: {e}")))?;
        url.query_pairs_mut()
            .append_pair("type", "COMIC")
            .append_pair("limit", "20")
            .append_pair("page", &page.to_string());
        Ok(url)
    }

    fn detail_to_smanga(&self, detail: &SeriesDetailDto) -> SManga {
        let subtype = detail.comic_subtype.as_deref().map(capitalize_first);
        let year = json_as_i32(detail.release_year.as_ref()).map(|y| y.to_string());
        let mut md = MarkdownBuilder::new();
        let rating_count = json_as_i32(detail.rating_count.as_ref());
        let rating = json_as_f64(detail.rating_average.as_ref())
            .filter(|&r| r > 0.0 && rating_count.unwrap_or(0) > 0);
        let alt_titles = parse_alt_titles(detail.alternative_titles.as_ref());
        md.rating(rating, rating_count)
            .info(&[subtype, detail.age_rating.clone(), year])
            .field("Publisher", detail.publisher_name.as_deref())
            .separator()
            .description_html(detail.synopsis.as_deref(), true)
            .alt_titles(&alt_titles);

        let mut seen = HashSet::new();
        let mut genres = Vec::new();
        if let Some(pg) = &detail.primary_genre
            && seen.insert(pg.clone())
        {
            genres.push(pg.clone());
        }
        for g in &detail.genres {
            if seen.insert(g.name.clone()) {
                genres.push(g.name.clone());
            }
        }
        let genre = if genres.is_empty() {
            None
        } else {
            Some(genres.join(", "))
        };
        let extra_info = detail
            .publisher_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|value| ExtraInfo {
                label: "Publisher".to_owned(),
                value: value.to_owned(),
            })
            .into_iter()
            .collect();

        SManga {
            url: format!("{}{}", self.config.manga_url_prefix, detail.slug),
            title: Some(detail.title.trim().to_owned()),
            author: detail.author_name.clone(),
            artist: detail.artist_name.clone(),
            description: md.build(),
            genre,
            status: parse_status(detail.comic_status.as_deref()),
            thumbnail_url: detail
                .poster_image_url
                .as_deref()
                .map(|u| to_image_url(u, &self.api_url)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: serde_json::Map::new(),
            alt_titles,
            rating: rating.and_then(|r| rating_from_scale(r, 10.0, rating_count)),
            extra_info,
            original_language: detail
                .comic_subtype
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            ..Default::default()
        }
    }

    fn chapter_to_schapter(&self, series_slug: &str, ch: &ChapterDto) -> SChapter {
        let mut name = String::new();
        let number = json_as_f32(&ch.number);
        let number_f64 = json_as_f64(Some(&ch.number)).unwrap_or(0.0);
        let num_str = chapter_number_string(number_f64);
        name.push_str("Chapter ");
        name.push_str(&num_str);
        if self.config.include_chapter_title
            && let Some(title) = &ch.title
            && !is_bare_chapter_label(title)
        {
            name.push_str(" - ");
            name.push_str(title);
        }
        SChapter {
            url: format!("/comic/{series_slug}/chapter/{}", ch.slug),
            name,
            date_upload: parse_iso_timestamp(ch.created_at.as_deref()),
            chapter_number: number,
            number: Some(num_str),
            content_access: if ch.is_locked {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            scanlator: None,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }

    async fn load_genres(&self) -> Result<Vec<(String, Option<String>)>, SourceError> {
        if let Ok(guard) = self.genres.lock()
            && let Some(g) = guard.as_ref()
        {
            return Ok(g.clone());
        }
        let raw: Vec<GenreDto> = self.get_json(format!("{}/genres", self.api_url)).await?;
        let mut opts = Vec::new();
        if !raw.is_empty() {
            opts.push(("All".to_owned(), None));
            for g in raw {
                if !g.slug.is_empty() && !self.config.overloaded_genres.contains(&g.slug) {
                    opts.push((g.name, Some(g.slug)));
                }
            }
        }
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(opts.clone());
        }
        Ok(opts)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Ok(base) = Url::parse(&self.config.base_url) else {
            return Ok(None);
        };
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segs: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segs.first().copied() != Some("comic") || segs.get(2).copied() == Some("chapter") {
            return Ok(None);
        }
        let Some(slug) = segs.get(1).copied().filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let detail: SeriesDetailDto = self
            .get_json(format!("{}/series/comic/{slug}", self.api_url))
            .await?;
        Ok(Some(self.detail_to_smanga(&detail)))
    }
}

#[async_trait]
impl Source for LoneSeal {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.search_url(page)?;
        url.query_pairs_mut()
            .append_pair("sort", "views")
            .append_pair("order", "desc");
        let dto: SearchResponseDto = self.get_json(url.into()).await?;
        Ok(MangasPage {
            mangas: dto
                .data
                .into_iter()
                .map(|m| SManga {
                    url: format!("{}{}", self.config.manga_url_prefix, m.slug),
                    title: Some(m.title.trim().to_owned()),
                    thumbnail_url: m
                        .poster_image_url
                        .as_deref()
                        .map(|u| to_image_url(u, &self.api_url)),
                    ..SManga::default()
                })
                .collect(),
            has_next_page: page * dto.limit < dto.total,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/comic/home-sections", self.api_url))
            .map_err(|e| SourceError::Other(format!("invalid api url: {e}")))?;
        url.query_pairs_mut()
            .append_pair("sections", "latest_comic_updates")
            .append_pair("updateLimit", "240");
        let dto: HomeSectionsDto = self.get_json(url.into()).await?;
        Ok(MangasPage {
            mangas: dto
                .latest_comic_updates
                .into_iter()
                .map(|m| SManga {
                    url: format!("{}{}", self.config.manga_url_prefix, m.series_slug),
                    title: Some(m.series_title.trim().to_owned()),
                    thumbnail_url: m
                        .poster_image_url
                        .as_deref()
                        .map(|u| to_image_url(u, &self.api_url)),
                    ..SManga::default()
                })
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
        {
            return match self.get_manga_by_url(&parsed).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }

        let mut url = self.search_url(page)?;
        {
            let mut qp = url.query_pairs_mut();
            if !query.trim().is_empty() {
                qp.append_pair("q", query);
            }
            let cached_genres = self.genres.lock().ok().and_then(|g| g.clone());
            apply_filters(&mut qp, &self.config, cached_genres.as_deref(), filters);
        }
        let dto: SearchResponseDto = self.get_json(url.into()).await?;
        Ok(MangasPage {
            mangas: dto
                .data
                .into_iter()
                .map(|m| SManga {
                    url: format!("{}{}", self.config.manga_url_prefix, m.slug),
                    title: Some(m.title.trim().to_owned()),
                    thumbnail_url: m
                        .poster_image_url
                        .as_deref()
                        .map(|u| to_image_url(u, &self.api_url)),
                    ..SManga::default()
                })
                .collect(),
            has_next_page: page * dto.limit < dto.total,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.genres.lock().ok().and_then(|g| g.clone());
        let genres_loaded = cached.is_some();
        if !genres_loaded {
            let _preload = self.load_genres().await;
        }
        let mut out = vec![
            select_filter("Sort", SORT_OPTIONS, 2),
            select_filter("Order", ORDER_OPTIONS, 0),
            select_filter("Status", STATUS_OPTIONS, 0),
        ];
        if let Some(genres) = cached.filter(|g| !g.is_empty()) {
            out.push(Filter::Select {
                name: "Genre".to_owned(),
                values: genres.into_iter().map(|(n, _)| n).collect(),
                default: 0,
            });
        }
        out.push(select_filter("Type", TYPE_OPTIONS, 0));
        out.push(select_filter("Color", COLOR_OPTIONS, 0));
        out.push(select_filter("Reading", READING_OPTIONS, 0));
        if self.config.include_series_tag_filter {
            out.push(select_filter("Tag", SERIES_TAG_OPTIONS, 0));
        }
        if self.config.include_orientation_filter {
            out.push(select_filter("Orientation", ORIENTATION_OPTIONS, 0));
        }
        if self.config.include_project_only_filter {
            out.push(Filter::CheckBox {
                name: "Project Only".to_owned(),
                default: false,
            });
        }
        out.push(Filter::Text {
            name: "Author".to_owned(),
            default: String::new(),
        });
        out.push(Filter::Text {
            name: "Artist".to_owned(),
            default: String::new(),
        });
        out.push(Filter::Text {
            name: "Publisher".to_owned(),
            default: String::new(),
        });
        if !genres_loaded {
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            });
        }
        Ok(out)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga_slug(&manga.url);
        let detail: SeriesDetailDto = self
            .get_json(format!("{}/series/comic/{slug}", self.api_url))
            .await?;
        let details = self.detail_to_smanga(&detail);
        let chapters = detail
            .units
            .iter()
            .map(|ch| self.chapter_to_schapter(&detail.slug, ch))
            .collect();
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
        let base = self.config.base_url.trim_end_matches('/');
        let manga_url = manga.map(|m| format!("{base}/comic/{}", manga_slug(&m.url)));
        let chapter_urls = chapters
            .iter()
            .map(|c| Some(format!("{base}{}", c.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (series_slug, chapter_slug) = chapter_parts(&chapter.url)?;
        let dto: ChapterPagesResponseDto = self
            .get_json(format!(
                "{}/series/comic/{series_slug}/chapter/{chapter_slug}",
                self.api_url
            ))
            .await?;
        if dto.chapter.is_scrambled()
            && !dto.chapter.pages.is_empty()
            && dto.chapter.pages.iter().all(|p| p.scramble_data.is_none())
        {
            return Err(SourceError::Other(
                "Gambar bab ini diacak tanpa kunci dari situs".to_owned(),
            ));
        }
        let filter_ads = self.config.has_quirk(Quirk::FilterAinzAds);
        let mut pages = Vec::new();
        for (idx, p) in dto.chapter.pages.into_iter().enumerate() {
            let full_url = to_full_resolution_image_url(&to_image_url(&p.image_url, &self.api_url));
            let image_url = match p.scramble_data {
                Some(data) => {
                    if let Ok(mut u) = Url::parse(&full_url) {
                        u.set_fragment(Some(&data));
                        u.into()
                    } else {
                        full_url
                    }
                }
                None => full_url,
            };
            if filter_ads && is_ainz_ad(&image_url) {
                continue;
            }
            pages.push(Page {
                index: i32::try_from(idx).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        Ok(pages)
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
        let url = match &page.image_url {
            Some(u) if !u.is_empty() => u.clone(),
            _ => self.image_url(page).await?,
        };
        let key = Url::parse(&url)
            .ok()
            .and_then(|u| u.fragment().and_then(ScrambleKey::parse));
        let mut resp = self.net.send(Request::get(&url)).await?.success()?;
        if let Some(scramble) = key {
            let (bytes, content_type) = unscramble_image(&resp.body, &scramble)?;
            resp.body = bytes;
            resp.headers
                .retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
            resp.headers.push(("Content-Type".to_owned(), content_type));
        }
        let fetched = resp.into_fetched();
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

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

fn select_filter(name: &str, opts: &[(&str, Option<&str>)], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: opts.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default,
    }
}

fn apply_select(
    qp: &mut url::form_urlencoded::Serializer<'_, url::UrlQuery<'_>>,
    pos: &mut i32,
    changes: &[FilterChange],
    field: &str,
    opts: &[(&str, Option<&str>)],
    default: usize,
) {
    let idx = changes
        .iter()
        .find(|c| c.position == *pos)
        .and_then(|c| c.select_state)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(default);
    if let Some((_, Some(val))) = opts.get(idx) {
        qp.append_pair(field, val);
    }
    *pos += 1;
}

fn apply_filters(
    qp: &mut url::form_urlencoded::Serializer<'_, url::UrlQuery<'_>>,
    config: &Site,
    genres: Option<&[(String, Option<String>)]>,
    changes: &[FilterChange],
) {
    let mut pos = 0i32;

    apply_select(qp, &mut pos, changes, "sort", SORT_OPTIONS, 2);
    apply_select(qp, &mut pos, changes, "order", ORDER_OPTIONS, 0);
    apply_select(qp, &mut pos, changes, "status", STATUS_OPTIONS, 0);

    if let Some(genre_opts) = genres.filter(|g| !g.is_empty()) {
        let idx = changes
            .iter()
            .find(|c| c.position == pos)
            .and_then(|c| c.select_state)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        if let Some((_, Some(val))) = genre_opts.get(idx) {
            qp.append_pair("genre", val);
        }
        pos += 1;
    }

    apply_select(qp, &mut pos, changes, "comic_type", TYPE_OPTIONS, 0);
    apply_select(qp, &mut pos, changes, "color_format", COLOR_OPTIONS, 0);
    apply_select(qp, &mut pos, changes, "reading_format", READING_OPTIONS, 0);

    if config.include_series_tag_filter {
        apply_select(qp, &mut pos, changes, "series_tag", SERIES_TAG_OPTIONS, 0);
    }
    if config.include_orientation_filter {
        apply_select(qp, &mut pos, changes, "orientation", ORIENTATION_OPTIONS, 0);
    }
    if config.include_project_only_filter {
        let checked = changes
            .iter()
            .find(|c| c.position == pos)
            .and_then(|c| c.check_box_state)
            .unwrap_or(false);
        if checked {
            qp.append_pair("project_only", "1");
        }
        pos += 1;
    }

    for key in ["author", "artist", "publisher"] {
        if let Some(text) = changes
            .iter()
            .find(|c| c.position == pos)
            .and_then(|c| c.text_state.as_deref())
            .filter(|s| !s.trim().is_empty())
        {
            qp.append_pair(key, text);
        }
        pos += 1;
    }
}

fn manga_slug(url: &str) -> &str {
    let trimmed = url.trim_matches('/');
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

fn chapter_parts(url: &str) -> Result<(&str, &str), SourceError> {
    let trimmed = url.trim_matches('/');
    let (left, right) = trimmed
        .split_once("/chapter/")
        .ok_or_else(|| SourceError::Other(format!("invalid chapter url: {url}")))?;
    let series = left.rsplit('/').next().unwrap_or(left);
    Ok((series, right))
}

fn capitalize_first(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut chars = lower.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = first.to_uppercase().to_string();
    out.push_str(chars.as_str());
    out
}

fn json_as_f64(val: Option<&Value>) -> Option<f64> {
    match val {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn json_as_i32(val: Option<&Value>) -> Option<i32> {
    match val {
        Some(Value::Number(n)) => n.as_i64().and_then(|v| i32::try_from(v).ok()),
        Some(Value::String(s)) => s.trim().parse::<i32>().ok(),
        _ => None,
    }
}

fn json_as_f32(val: &Value) -> f32 {
    match val {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "Preserve the upstream numeric rounding and conversion rules"
        )]
        Value::Number(n) => n.as_f64().unwrap_or(0.0) as f32,
        Value::String(s) => s.trim().parse::<f32>().unwrap_or(0.0),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => 0.0,
    }
}

fn is_bare_chapter_label(title: &str) -> bool {
    BARE_CHAPTER_RE
        .as_ref()
        .is_some_and(|re| re.is_match(title))
}

fn parse_status(s: Option<&str>) -> i32 {
    match s.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_iso_timestamp(s: Option<&str>) -> i64 {
    let Some(raw) = s else {
        return 0;
    };
    DateTime::parse_from_rfc3339(raw).map_or(0, |dt| dt.timestamp_millis())
}

fn parse_alt_titles(val: Option<&Value>) -> Vec<String> {
    match val {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str().map(ToOwned::to_owned))
            .collect(),
        Some(Value::String(s)) => serde_json::from_str::<Vec<String>>(s).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn to_image_url(raw: &str, api_url: &str) -> String {
    let Ok(api) = Url::parse(api_url) else {
        return raw.to_owned();
    };
    let Ok(mut url) = api.join(raw) else {
        return raw.to_owned();
    };
    if url.path().ends_with("/agc-mirror/image-proxy") {
        if let Some((_, target)) = url.query_pairs().find(|(k, _)| k == "url") {
            return target.into_owned();
        }
        return raw.to_owned();
    }
    if !url.path().starts_with("/api/uploads/") {
        return raw.to_owned();
    }
    if url.set_scheme(api.scheme()).is_err()
        || url.set_host(api.host_str()).is_err()
        || url.set_port(api.port()).is_err()
    {
        return raw.to_owned();
    }
    url.to_string()
}

fn to_full_resolution_image_url(url: &str) -> String {
    if !url.contains("googleusercontent.com") && !url.contains("bp.blogspot.com") {
        return url.to_owned();
    }
    let stage1 = BLOGGER_QUERY_RE.as_ref().map_or_else(
        || url.to_owned(),
        |re| re.replace_all(url, "=s0$1").into_owned(),
    );
    BLOGGER_PATH_RE.as_ref().map_or_else(
        || stage1.clone(),
        |re| re.replace_all(&stage1, "/s0/").into_owned(),
    )
}

fn is_ainz_ad(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    let last = parsed
        .path_segments()
        .and_then(Iterator::last)
        .unwrap_or_default();
    AINZ_AD_RE.as_ref().is_some_and(|re| re.is_match(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_blogger_urls_to_full_resolution() {
        assert_eq!(
            to_full_resolution_image_url("https://lh3.googleusercontent.com/abc=s1600"),
            "https://lh3.googleusercontent.com/abc=s0"
        );
        assert_eq!(
            to_full_resolution_image_url("https://1.bp.blogspot.com/a/s1600/img.jpg"),
            "https://1.bp.blogspot.com/a/s0/img.jpg"
        );
    }

    #[test]
    fn filters_ainz_ad_images() {
        assert!(is_ainz_ad("https://cdn.example/995.jpg"));
        assert!(is_ainz_ad("https://cdn.example/00.1.jpg"));
        assert!(!is_ainz_ad("https://cdn.example/01.jpg"));
    }
}

mod nextjs;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::nextjs::extract_nextjs_html;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://webtoonclub.com";
const SOURCE_ID: i64 = 5_827_665_338_810_887_442;
const PREF_RATING: &str = "pref_rating";
const COMIC_ID: &str = "comicId";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Default", ""),
    ("Latest", "latest"),
    ("Popular", "popular"),
    ("Top rated", "rating"),
    ("A-Z", "a-z"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Any", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
    ("Cancelled", "cancelled"),
];

const RATING_OPTIONS: &[(&str, &str)] = &[
    ("Default (all)", ""),
    ("Up to Safe", "safe"),
    ("Up to Suggestive", "suggestive"),
    ("Up to Erotica", "erotica"),
];

const TYPES: &[(&str, &str)] = &[
    ("Manhwa", "manhwa"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Comic", "comic"),
];

pub struct Webtoonclub {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    rating: Mutex<String>,
}

impl Webtoonclub {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "WebtoonClub".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("WebtoonClub ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            rating: Mutex::new(String::new()),
        }
    }

    fn rating(&self) -> String {
        self.rating
            .lock()
            .map_or_else(|_| String::new(), |rating| rating.clone())
    }

    async fn get_page(&self, url: String) -> Result<(Html, Url, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = response.text();
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&body), base, body))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::ListPreference {
            key: Some(PREF_RATING.to_owned()),
            title: Some("Content rating".to_owned()),
            summary: Some(
                "Used for popular, latest and search. The Content rating filter overrides it.\nCurrent: %s"
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.rating()),
            default: Some(String::new()),
            entries: RATING_OPTIONS
                .iter()
                .map(|(entry, _)| (*entry).to_owned())
                .collect(),
            entry_values: RATING_OPTIONS
                .iter()
                .map(|(_, value)| (*value).to_owned())
                .collect(),
        }]
    }

    fn build_filters(&self) -> Vec<Filter> {
        let rating = self.rating();
        let default = RATING_OPTIONS
            .iter()
            .position(|(_, value)| *value == rating)
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or(0);
        vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(entry, _)| (*entry).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(entry, _)| (*entry).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Content rating".to_owned(),
                values: RATING_OPTIONS
                    .iter()
                    .map(|(entry, _)| (*entry).to_owned())
                    .collect(),
                default,
            },
            Filter::Group {
                name: "Type".to_owned(),
                filters: TYPES
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ]
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            _ => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn whole_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.trim().to_owned()
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn encode(part: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn select_value(changes: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn checked_types(changes: &[FilterChange]) -> Vec<&'static str> {
    let mut types = Vec::new();
    for change in changes.iter().filter(|change| change.position == 3) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state != Some(true) {
            continue;
        }
        if let Ok(index) = usize::try_from(inner.position)
            && let Some((_, value)) = TYPES.get(index)
        {
            types.push(*value);
        }
    }
    types
}

fn grouped_values(changes: &[FilterChange], position: i32, state: TriState) -> Vec<usize> {
    let mut indexes = Vec::new();
    for change in changes.iter().filter(|change| change.position == position) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.tri_state != Some(state) {
            continue;
        }
        if let Ok(index) = usize::try_from(inner.position) {
            indexes.push(index);
        }
    }
    indexes
}

fn list_url(
    page: i32,
    query: &str,
    changes: &[FilterChange],
    rating: &str,
    genres: Option<&[(String, String)]>,
) -> String {
    let mut pairs: Vec<(&str, String)> = Vec::new();
    let trimmed = query.trim();
    if !trimmed.is_empty() {
        pairs.push(("search", trimmed.to_owned()));
    }
    let sort = select_value(changes, 0, SORT_OPTIONS);
    if !sort.is_empty() {
        pairs.push(("sort", sort));
    }
    let status = select_value(changes, 1, STATUS_OPTIONS);
    if !status.is_empty() {
        pairs.push(("status", status));
    }
    let selected_rating = if changes.iter().any(|change| change.position == 2) {
        select_value(changes, 2, RATING_OPTIONS)
    } else {
        RATING_OPTIONS
            .iter()
            .find(|(_, value)| *value == rating)
            .map_or_else(String::new, |(_, value)| (*value).to_owned())
    };
    if !selected_rating.is_empty() {
        pairs.push(("rating", selected_rating));
    }
    let types = checked_types(changes);
    if !types.is_empty() {
        pairs.push(("types", types.join(",")));
    }
    if let Some(genres) = genres {
        let included: Vec<String> = grouped_values(changes, 4, TriState::Include)
            .into_iter()
            .filter_map(|index| genres.get(index).map(|(_, value)| value.clone()))
            .collect();
        if !included.is_empty() {
            pairs.push(("genres", included.join(",")));
        }
        let excluded: Vec<String> = grouped_values(changes, 4, TriState::Exclude)
            .into_iter()
            .filter_map(|index| genres.get(index).map(|(_, value)| value.clone()))
            .collect();
        if !excluded.is_empty() {
            pairs.push(("excludeGenres", excluded.join(",")));
        }
    }
    if page > 1 {
        pairs.push(("page", page.to_string()));
    }
    let query: Vec<String> = pairs
        .iter()
        .map(|(name, value)| format!("{name}={}", encode(value)))
        .collect();
    if query.is_empty() {
        format!("{BASE_URL}/webtoons")
    } else {
        format!("{BASE_URL}/webtoons?{}", query.join("&"))
    }
}

fn parse_cards(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector("a[href^=\"/webtoon/\"]")?;
    let cover_sel = parse_selector("img[data-cover]")?;
    let title_sel = parse_selector("h3")?;
    let next_sel = parse_selector("a[aria-label=\"Go to next page\"]")?;
    let mut mangas = Vec::new();
    for element in doc.select(&card_sel) {
        let Some(cover) = element.select(&cover_sel).next() else {
            continue;
        };
        let href = abs_url(base, element, "href");
        let slug = Url::parse(&href).ok().and_then(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.nth(1).map(str::to_owned))
        });
        let Some(slug) = slug else {
            continue;
        };
        let title = element
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
        let thumbnail_url = cover
            .attr("srcset")
            .and_then(|srcset| srcset.rsplit(", ").next())
            .and_then(|entry| entry.split(' ').next())
            .and_then(|reference| base.join(reference).ok())
            .map(Into::into);
        mangas.push(SManga {
            url: slug,
            title: Some(title),
            thumbnail_url,
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

#[derive(Deserialize)]
struct LdGraphDto {
    #[serde(rename = "@graph")]
    graph: Vec<LdBookDto>,
}

#[derive(Deserialize)]
struct LdBookDto {
    #[serde(rename = "@type")]
    kind: String,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "alternateName")]
    alternate_name: Vec<String>,
    #[serde(default)]
    author: Vec<LdNameDto>,
    #[serde(default)]
    character: Vec<LdNameDto>,
    #[serde(default)]
    genre: Vec<String>,
}

#[derive(Deserialize)]
struct LdNameDto {
    name: String,
}

#[derive(Deserialize)]
struct ChaptersDto {
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    #[serde(rename = "chapterNumber")]
    chapter_number: String,
    slug: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    date: Option<String>,
}

#[derive(Deserialize)]
struct ReaderChapterDto {
    images: Vec<ImageDto>,
    #[serde(default, rename = "comicId")]
    _comic_id: i64,
}

#[derive(Deserialize)]
struct ImageDto {
    filename: String,
    #[serde(rename = "sortOrder")]
    sort_order: i32,
}

fn fact(doc: &Html, name: &str) -> Result<Option<String>, SourceError> {
    let dt_sel = parse_selector("dt")?;
    let value_sel = parse_selector("dd")?;
    let needle = name.to_lowercase();
    for term in doc.select(&dt_sel) {
        if own_text(term).to_lowercase() != needle {
            continue;
        }
        let next = term
            .next_siblings()
            .filter_map(ElementRef::wrap)
            .find(|sibling| sibling.value().name() == "dd")
            .or_else(|| term.select(&value_sel).next());
        return Ok(next.map(jsoup_text).filter(|text| !text.is_empty()));
    }
    Ok(None)
}

fn rating_stars(rating: f64, max: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the half-star count is a small integer"
    )]
    let halves = ((rating * 10.0 / max - 0.5).ceil() as i32).clamp(0, 10);
    let full = halves / 2;
    let half = halves % 2;
    let empty = 5 - (halves + 1) / 2;
    "★".repeat(usize::try_from(full).unwrap_or(0))
        + &"✬".repeat(usize::try_from(half).unwrap_or(0))
        + &"☆".repeat(usize::try_from(empty).unwrap_or(0))
}

fn parse_instant(text: Option<&str>) -> i64 {
    text.and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn distinct(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

fn book_from(doc: &Html) -> Result<LdBookDto, SourceError> {
    let ld_sel = parse_selector("script[type=\"application/ld+json\"]")?;
    let ld = doc
        .select(&ld_sel)
        .next()
        .map(|script| script.text().collect::<String>())
        .ok_or_else(|| SourceError::Other("missing ld+json".to_owned()))?;
    let graph: LdGraphDto = serde_json::from_str(&ld)
        .map_err(|error| SourceError::Other(format!("ld+json: {error}")))?;
    graph
        .graph
        .into_iter()
        .find(|entry| entry.kind == "Book")
        .ok_or_else(|| SourceError::Other("missing Book".to_owned()))
}

fn detail_status(doc: &Html) -> Result<i32, SourceError> {
    Ok(
        match fact(doc, "Status")?.as_deref().map(str::to_lowercase) {
            Some(status) if status == "ongoing" => 1,
            Some(status) if status == "completed" => 2,
            Some(status) if status == "hiatus" => 6,
            Some(status) if status == "cancelled" => 5,
            _ => 0,
        },
    )
}

fn rating_line(body: &str) -> Option<String> {
    let value = extract_nextjs_html(body, &|candidate| {
        candidate.is_object()
            && candidate.get("ratingAvg").is_some()
            && candidate.get("ratingCount").is_some()
    })
    .ok()
    .flatten()?;
    let average = value.get("ratingAvg")?.as_f64()?;
    let count = value.get("ratingCount")?.as_i64()?;
    if count <= 0 {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the rating average is a Float in the original"
    )]
    let printed = (average as f32).to_string();
    Some(format!(
        "{} {printed} ({count})",
        rating_stars(average, 5.0)
    ))
}

fn detail_description(
    doc: &Html,
    book: &LdBookDto,
    title: &str,
    rating: Option<String>,
) -> Result<String, SourceError> {
    let synopsis_sel = parse_selector("p.whitespace-pre-line")?;
    let alternate_titles = distinct(
        book.alternate_name
            .iter()
            .filter(|name| name.as_str() != "None" && name.as_str() != title)
            .cloned()
            .collect(),
    );
    let mut extra: Vec<String> = Vec::new();
    if !alternate_titles.is_empty() {
        extra.push(format!("**Alt titles:** {}", alternate_titles.join(" · ")));
    }
    let characters = book
        .character
        .iter()
        .map(|character| character.name.clone())
        .collect::<Vec<_>>()
        .join(" · ");
    if !characters.is_empty() {
        extra.push(format!("**Characters:** {characters}"));
    }
    let mut parts: Vec<String> = Vec::new();
    let head = [rating, fact(doc, "Released")?, fact(doc, "Origin")?]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    if !head.is_empty() {
        parts.push(head);
    }
    if book.description.is_some()
        && let Some(element) = doc.select(&synopsis_sel).next()
    {
        let synopsis = whole_text(element);
        if !synopsis.is_empty() {
            parts.push(synopsis);
        }
    }
    let extra = extra.join(
        "
",
    );
    if !extra.is_empty() {
        parts.push(extra);
    }
    Ok(parts.join(
        "

",
    ))
}

fn parse_details(manga: &SManga, doc: &Html, body: &str) -> Result<(SManga, i64), SourceError> {
    let title_sel = parse_selector("h1")?;
    let comic_id_sel = parse_selector("[data-comic-id]")?;
    let book = book_from(doc)?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let author = book
        .author
        .iter()
        .map(|author| author.name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let mut genre_source = Vec::new();
    genre_source.extend(fact(doc, "Type")?);
    genre_source.extend(book.genre.clone());
    let genre = distinct(genre_source).join(", ");
    let status = detail_status(doc)?;
    let description = detail_description(doc, &book, &title, rating_line(body))?;
    let comic_id = doc
        .select(&comic_id_sel)
        .next()
        .and_then(|element| element.attr("data-comic-id"))
        .and_then(|value| value.trim().parse::<i64>().ok())
        .ok_or_else(|| SourceError::Other("missing comic id".to_owned()))?;
    let mut memo = Map::new();
    memo.insert(COMIC_ID.to_owned(), Value::from(comic_id));
    Ok((
        SManga {
            url: manga.url.clone(),
            title: Some(title),
            thumbnail_url: book.image.clone(),
            artist: None,
            author: (!author.is_empty()).then_some(author),
            description: (!description.is_empty()).then_some(description),
            genre: (!genre.is_empty()).then_some(genre),
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo,
        },
        comic_id,
    ))
}

fn chapter_number_of(slug: &str) -> &str {
    slug.strip_prefix("chapter-").unwrap_or(slug)
}

fn chapter_from(dto: &ChapterDto, manga_url: &str) -> Result<SChapter, SourceError> {
    let number = chapter_number_of(&dto.slug);
    let name = match &dto.title {
        Some(title) => format!("Chapter {number}: {title}"),
        None => format!("Chapter {number}"),
    };
    Ok(SChapter {
        url: format!("{manga_url}/chapter/{number}"),
        name,
        chapter_number: dto
            .chapter_number
            .trim()
            .parse::<f32>()
            .map_err(|error| SourceError::Other(format!("chapter number: {error}")))?,
        scanlator: None,
        date_upload: parse_instant(dto.date.as_deref()),
        memo: Map::new(),
    })
}

#[async_trait]
impl Source for Webtoonclub {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut rating) = self.rating.lock()
        {
            *rating = text;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let changes = [FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        let url = list_url(page, "", &changes, &self.rating(), None);
        let (doc, base, _) = self.get_page(url).await?;
        parse_cards(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let changes = [FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        let url = list_url(page, "", &changes, &self.rating(), None);
        let (doc, base, _) = self.get_page(url).await?;
        parse_cards(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = list_url(page, query, filters, &self.rating(), None);
        let (doc, base, _) = self.get_page(url).await?;
        parse_cards(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let known_id = manga.memo.get(COMIC_ID).and_then(Value::as_i64);
        let mut details = manga.clone();
        let mut parsed_id = known_id;
        if fetch_details || known_id.is_none() {
            let (doc, _, body) = self
                .get_page(format!("{BASE_URL}/webtoon/{}", manga.url))
                .await?;
            let (parsed, comic_id) = parse_details(&manga, &doc, &body)?;
            details = parsed;
            parsed_id = Some(comic_id);
        }
        let updated = if fetch_chapters {
            let comic_id = known_id
                .or(parsed_id)
                .ok_or_else(|| SourceError::Other("missing comic id".to_owned()))?;
            self.fetch_chapters(comic_id, &manga.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: updated,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/webtoon/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/webtoon/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (_, _, body) = self
            .get_page(format!("{BASE_URL}/webtoon/{}", chapter.url))
            .await?;
        let reader = extract_nextjs_html(&body, &|value| {
            value.is_object() && value.get("images").is_some() && value.get("comicId").is_some()
        })?
        .ok_or_else(|| SourceError::Other("missing reader payload".to_owned()))?;
        let dto: ReaderChapterDto = serde_json::from_value(reader)
            .map_err(|error| SourceError::Other(format!("reader: {error}")))?;
        let mut images = dto.images;
        images.sort_by_key(|image| image.sort_order);
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}/uploads/{}", image.filename)),
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
            let _ = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

impl Webtoonclub {
    async fn fetch_chapters(
        &self,
        comic_id: i64,
        manga_url: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/api/comics/{comic_id}/chapters"
            )))
            .await?
            .success()?;
        let dto: ChaptersDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("chapters: {error}")))?;
        dto.chapters
            .iter()
            .map(|chapter| chapter_from(chapter, manga_url))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_matches_the_extension() {
        let source = Webtoonclub::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert!(source.info().is_configurable);
        assert_eq!(source.info().display_name, "WebtoonClub (EN)");
    }

    #[test]
    fn list_urls_match_the_recorded_requests() {
        assert_eq!(
            list_url(1, "", &[], "", None),
            "https://webtoonclub.com/webtoons"
        );
        assert_eq!(
            list_url(2, "", &[], "", None),
            "https://webtoonclub.com/webtoons?page=2"
        );
        assert_eq!(
            list_url(1, "love", &[], "", None),
            "https://webtoonclub.com/webtoons?search=love"
        );
        let sort = [FilterChange {
            position: 0,
            select_state: Some(3),
            ..FilterChange::default()
        }];
        assert_eq!(
            list_url(1, "", &sort, "", None),
            "https://webtoonclub.com/webtoons?sort=rating"
        );
    }

    #[test]
    fn type_and_rating_filters_reach_the_query() {
        let types = [
            FilterChange {
                position: 2,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            list_url(1, "", &types, "", None),
            "https://webtoonclub.com/webtoons?rating=suggestive&types=manhwa"
        );
    }

    #[test]
    fn chapter_urls_and_names_follow_the_slug() {
        let dto = ChapterDto {
            chapter_number: "4.10".to_owned(),
            slug: "chapter-4.1".to_owned(),
            title: Some("The End".to_owned()),
            date: Some("2026-12-04T15:50:14.000Z".to_owned()),
        };
        let chapter = chapter_from(&dto, "overgeared").unwrap();
        assert_eq!(chapter.url, "overgeared/chapter/4.1");
        assert_eq!(chapter.name, "Chapter 4.1: The End");
        assert!((chapter.chapter_number - 4.1).abs() < f32::EPSILON);
        assert_eq!(chapter.date_upload, 1_796_399_414_000);
    }

    #[test]
    fn rating_stars_round_to_the_nearest_half() {
        assert_eq!(rating_stars(3.15, 5.0), "★★★☆☆");
        assert_eq!(rating_stars(5.0, 5.0), "★★★★★");
        assert_eq!(rating_stars(0.0, 5.0), "☆☆☆☆☆");
        assert_eq!(rating_stars(4.6, 5.0), "★★★★✬");
    }
}

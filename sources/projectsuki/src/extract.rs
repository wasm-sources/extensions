use std::collections::{HashMap, VecDeque};
use std::sync::LazyLock;

use ext_common::api::SourceError;
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::htmlutil::{
    attr_abs, attribute_contains_display_none, has_class, jsoup_abs, jsoup_text, own_text,
    selector, whole_text,
};
use crate::paths::{book_pattern, chapter_pattern, genre_pattern, thumbnail_pattern};

pub(crate) const BASE_URL: &str = "https://projectsuki.com";
pub(crate) const UNKNOWN_LANGUAGE: &str = "unknown";

const IMAGE_EXTENSIONS: &[&str] = &[".jpg", ".png", ".jpeg", ".webp", ".gif", ".avif", ".tiff"];

#[derive(Clone)]
pub(crate) struct Book {
    pub thumbnail: Url,
    pub raw_title: String,
    pub url: Url,
}

pub(crate) struct Processed {
    pub label: String,
    pub data: String,
}

pub(crate) struct BookDetails {
    pub book: Book,
    pub details: Vec<(BookDetail, Processed)>,
    pub alerts: Vec<String>,
    pub description: String,
}

#[derive(Clone)]
pub(crate) struct BookChapter {
    pub url: Url,
    pub title: String,
    pub number: Option<ChapterNumber>,
    pub group: String,
    pub date_added: i64,
    pub language: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChapterNumber {
    pub main: u32,
    pub sub: u32,
}

impl PartialOrd for ChapterNumber {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ChapterNumber {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.main, self.sub).cmp(&(other.main, other.sub))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BookDetail {
    AltTitle,
    Author,
    Artist,
    Status,
    Origin,
    ReleaseYear,
    UserRating,
    Views,
    Official,
    Purchase,
    Genre,
}

const ALL_DETAILS: &[BookDetail] = &[
    BookDetail::AltTitle,
    BookDetail::Author,
    BookDetail::Artist,
    BookDetail::Status,
    BookDetail::Origin,
    BookDetail::ReleaseYear,
    BookDetail::UserRating,
    BookDetail::Views,
    BookDetail::Official,
    BookDetail::Purchase,
    BookDetail::Genre,
];

impl BookDetail {
    fn from_label(label: &str) -> Option<Self> {
        ALL_DETAILS
            .iter()
            .copied()
            .find(|detail| detail.matches_label(label))
    }

    fn matches_label(self, label: &str) -> bool {
        let pattern = match self {
            Self::AltTitle => r"(?:alternative|alt\.?) titles?:?",
            Self::Author => r"authors?:?",
            Self::Artist => r"artists?:?",
            Self::Status => r"status:?",
            Self::Origin => r"origin:?",
            Self::ReleaseYear => r"release(?: year):?",
            Self::UserRating => r"user ratings?:?",
            Self::Views => r"views?:?",
            Self::Official => r"official:?",
            Self::Purchase => r"purchase:?",
            Self::Genre => r"genre(?:\(s\))?:?",
        };
        full_match(pattern, label)
    }

    fn label(self) -> &'static str {
        match self {
            Self::AltTitle => "Alt titles:",
            Self::Author => "Authors:",
            Self::Artist => "Artists:",
            Self::Status => "Status:",
            Self::Origin => "Origin:",
            Self::ReleaseYear => "Release year:",
            Self::UserRating => "User rating:",
            Self::Views => "Views:",
            Self::Official => "Official:",
            Self::Purchase => "Purchase:",
            Self::Genre => "Genres:",
        }
    }

    fn process(self, element: ElementRef<'_>) -> Processed {
        let data = match self {
            Self::UserRating => {
                let rates = if element.value().attr("id") == Some("ratings") {
                    element
                        .children()
                        .filter_map(ElementRef::wrap)
                        .filter(|child| has_class(*child, "text-warning"))
                        .count()
                } else {
                    0
                };
                if (1..=5).contains(&rates) {
                    format!("{rates}/5")
                } else {
                    "?/5".to_owned()
                }
            }
            Self::AltTitle
            | Self::Author
            | Self::Artist
            | Self::Status
            | Self::Origin
            | Self::ReleaseYear
            | Self::Views
            | Self::Official
            | Self::Purchase
            | Self::Genre => jsoup_text(element),
        };
        Processed {
            label: self.label().to_owned(),
            data,
        }
    }
}

fn full_match(pattern: &str, text: &str) -> bool {
    Regex::new(&format!("(?i)^{pattern}$")).is_ok_and(|regex| regex.is_match(text))
}

pub(crate) fn image_src(base: &Url, element: ElementRef<'_>) -> Option<Url> {
    for attribute in ["src", "data-src", "data-lazy-src"] {
        if element.value().attr(attribute).is_some() {
            return attr_abs(base, element, attribute);
        }
    }
    if let Some(srcset) = element.value().attr("srcset") {
        let first = srcset.split_whitespace().next().unwrap_or_default();
        return jsoup_abs(base, first);
    }
    for (key, value) in element.value().attrs() {
        if key.contains("src")
            && IMAGE_EXTENSIONS
                .iter()
                .any(|extension| value.contains(extension))
        {
            return element.attr(key).and_then(|raw| {
                jsoup_abs(base, raw.split_whitespace().next().unwrap_or_default())
            });
        }
    }
    None
}

pub(crate) fn book_thumbnail_url(book_id: &str, extension: &str) -> Option<Url> {
    let name = if extension.is_empty() {
        "thumb".to_owned()
    } else {
        format!("thumb.{extension}")
    };
    Url::parse(&format!("{BASE_URL}/images/gallery/{book_id}/{name}")).ok()
}

pub(crate) fn book_url(book_id: &str) -> Option<Url> {
    Url::parse(&format!("{BASE_URL}/book/{book_id}")).ok()
}

pub(crate) struct Extractor {
    document: Html,
    base: Url,
    now: i64,
}

impl Extractor {
    pub(crate) fn new(document: Html, base: Url, now: i64) -> Self {
        Self {
            document,
            base,
            now,
        }
    }

    fn anchors(&self) -> Vec<(ElementRef<'_>, Url)> {
        self.document
            .select(&selector("a[href]"))
            .filter_map(|anchor| {
                let url = attr_abs(&self.base, anchor, "href")?;
                Some((anchor, url))
            })
            .collect()
    }

    fn ps_anchors(&self) -> Vec<(ElementRef<'_>, Url)> {
        self.anchors()
            .into_iter()
            .filter(|(_, url)| {
                url.host_str()
                    .is_some_and(|host| host.ends_with("projectsuki.com"))
            })
            .collect()
    }

    pub(crate) fn books(&self) -> Result<Vec<Book>, SourceError> {
        let mut groups: Vec<(String, Vec<ElementRef<'_>>)> = Vec::new();
        for (anchor, url) in self.ps_anchors() {
            let matched = book_pattern().matches(&url);
            if !matched.does_match() {
                continue;
            }
            let Some(book_id) = matched.group(1, 1) else {
                continue;
            };
            match groups.iter_mut().find(|(id, _)| id == book_id) {
                Some((_, containers)) => containers.push(anchor),
                None => groups.push((book_id.to_owned(), vec![anchor])),
            }
        }

        let mut books = Vec::with_capacity(groups.len());
        let image_selector = selector("img");
        for (book_id, containers) in groups {
            let extension = containers
                .iter()
                .flat_map(|container| container.select(&image_selector))
                .find_map(|image| {
                    let src = image_src(&self.base, image)?;
                    let matched = thumbnail_pattern().matches(&src);
                    if matched.does_match() {
                        matched.group(3, 2).map(str::to_owned)
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            let raw_title = containers
                .iter()
                .find_map(|container| container_title(*container))
                .ok_or_else(|| {
                    SourceError::Other(format!("Could not determine title for {book_id}"))
                })?;
            books.push(Book {
                thumbnail: book_thumbnail_url(&book_id, &extension)
                    .ok_or_else(|| SourceError::Other("invalid thumbnail url".to_owned()))?,
                raw_title,
                url: book_url(&book_id)
                    .ok_or_else(|| SourceError::Other("invalid book url".to_owned()))?,
            });
        }
        Ok(books)
    }

    pub(crate) fn book_details(&self) -> Result<BookDetails, SourceError> {
        let matched = book_pattern().matches(&self.base);
        if !matched.does_match() {
            return Err(SourceError::Other(format!(
                "cannot extract book details: {}",
                self.base
            )));
        }
        let book_id = matched
            .group(1, 1)
            .ok_or_else(|| SourceError::Other("missing book id".to_owned()))?
            .to_owned();

        let anchors = self.ps_anchors();
        let found = self.found_details(&anchors);
        let mut detail_elements: Vec<ElementRef<'_>> = found.values().flatten().copied().collect();
        detail_elements.dedup_by_key(|element| element.id());
        let details_table = nearest_common_parent(&detail_elements);
        let rows: Vec<ElementRef<'_>> = details_table.map_or_else(Vec::new, |table| {
            table.children().filter_map(ElementRef::wrap).collect()
        });

        let mut details: Vec<(BookDetail, Processed)> = Vec::new();
        for row in rows {
            let columns: Vec<ElementRef<'_>> =
                row.children().filter_map(ElementRef::wrap).collect();
            let (Some(type_element), Some(value_element)) = (columns.first(), columns.get(1))
            else {
                continue;
            };
            let Some(detail) = BookDetail::from_label(&jsoup_text(*type_element)) else {
                continue;
            };
            details.push((detail, detail.process(*value_element)));
        }

        Self::merge_origin_genre(&mut details);

        let title = self
            .document
            .select(&selector("h2[itemprop=title]"))
            .next()
            .or_else(|| self.document.select(&selector("h2")).next())
            .map(jsoup_text)
            .ok_or_else(|| {
                SourceError::Other(format!("could not determine title for {book_id}"))
            })?;

        let alerts: Vec<String> = self
            .document
            .select(&selector(".alert, .alert-info"))
            .filter(|alert| {
                !attribute_contains_display_none(*alert)
                    && alert
                        .ancestors()
                        .filter_map(ElementRef::wrap)
                        .all(|parent| !attribute_contains_display_none(parent))
            })
            .map(alert_text)
            .collect();

        let description = self.description();

        let extension = self
            .document
            .select(&selector("img"))
            .find_map(|image| {
                let src = image_src(&self.base, image)?;
                let matched = thumbnail_pattern().matches(&src);
                if matched.does_match() {
                    matched.group(3, 2).map(str::to_owned)
                } else {
                    None
                }
            })
            .unwrap_or_default();

        Ok(BookDetails {
            book: Book {
                thumbnail: book_thumbnail_url(&book_id, &extension)
                    .ok_or_else(|| SourceError::Other("invalid thumbnail url".to_owned()))?,
                raw_title: title,
                url: self.base.clone(),
            },
            details,
            alerts,
            description,
        })
    }

    fn found_details<'a>(
        &'a self,
        anchors: &[(ElementRef<'a>, Url)],
    ) -> HashMap<BookDetail, Vec<ElementRef<'a>>> {
        let mut found: HashMap<BookDetail, Vec<ElementRef<'a>>> = HashMap::new();
        for (detail, key) in [
            (BookDetail::Author, "author"),
            (BookDetail::Artist, "artist"),
            (BookDetail::Status, "status"),
            (BookDetail::Origin, "origin"),
        ] {
            let elements: Vec<ElementRef<'a>> = anchors
                .iter()
                .filter(|(_, url)| url.query_pairs().any(|(name, _)| name == key))
                .map(|(element, _)| *element)
                .collect();
            if !elements.is_empty() {
                found.insert(detail, elements);
            }
        }
        let ratings: Vec<ElementRef<'a>> = self.document.select(&selector("#ratings")).collect();
        if !ratings.is_empty() {
            found.insert(BookDetail::UserRating, ratings);
        }
        let genres: Vec<ElementRef<'a>> = anchors
            .iter()
            .filter(|(_, url)| genre_pattern().matches(url).does_match())
            .map(|(element, _)| *element)
            .collect();
        if !genres.is_empty() {
            found.insert(BookDetail::Genre, genres);
        }
        found
    }

    pub(crate) fn origin_language(origin: &str) -> Option<&'static str> {
        if full_match(r"kr|korea\s*(?:\(south\))?", origin) {
            Some("ko")
        } else if full_match(r"cn|china?", origin) {
            Some("zh")
        } else if full_match(r"jp|japan?", origin) {
            Some("ja")
        } else {
            None
        }
    }

    fn merge_origin_genre(details: &mut Vec<(BookDetail, Processed)>) {
        let origin = details
            .iter()
            .find(|(detail, _)| *detail == BookDetail::Origin)
            .map(|(_, processed)| processed.data.clone());
        let Some(origin) = origin else {
            return;
        };
        let origin_genre = if full_match(r"kr|korea\s*(?:\(south\))?", &origin) {
            Some("Manhwa")
        } else if full_match(r"cn|china?", &origin) {
            Some("Manhua")
        } else if full_match(r"jp|japan?", &origin) {
            Some("Manga")
        } else {
            None
        };
        let Some(origin_genre) = origin_genre else {
            return;
        };
        match details
            .iter_mut()
            .find(|(detail, _)| *detail == BookDetail::Genre)
        {
            Some((_, processed)) => {
                if processed.data.is_empty() {
                    origin_genre.clone_into(&mut processed.data);
                } else {
                    processed.data = format!("{}, {origin_genre}", processed.data);
                }
            }
            None => details.push((
                BookDetail::Genre,
                Processed {
                    label: BookDetail::Genre.label().to_owned(),
                    data: origin_genre.to_owned(),
                },
            )),
        }
    }

    fn description(&self) -> String {
        if let Some(element) = self
            .document
            .select(&selector("#descriptionCollapse"))
            .next()
        {
            return whole_text(element);
        }
        let texts: Vec<String> = self
            .document
            .select(&selector(".description"))
            .map(whole_text)
            .collect();
        if texts.is_empty() {
            return "\n".to_owned();
        }
        format!("{}\n", texts.join("\n\n"))
    }

    pub(crate) fn book_chapters(&self) -> Result<Vec<(String, Vec<BookChapter>)>, SourceError> {
        let mut merged: Vec<(String, Vec<BookChapter>)> = Vec::new();
        for table in self.document.select(&selector("table")) {
            let (Some(thead), Some(tbody)) = (
                table.select(&selector("thead")).next(),
                table.select(&selector("tbody")).next(),
            ) else {
                continue;
            };
            let Some(column_types) = thead.select(&selector("tr")).find_map(|row| {
                let headers: Vec<ElementRef<'_>> = row.select(&selector("td")).collect();
                let types = extract_data_types(&headers);
                required_present(&types).then_some(types)
            }) else {
                continue;
            };
            let data_rows: Vec<Vec<ElementRef<'_>>> = tbody
                .select(&selector("tr"))
                .map(|row| row.children().filter_map(ElementRef::wrap).collect())
                .filter(|columns: &Vec<ElementRef<'_>>| columns.len() == column_types.len())
                .collect();
            let mut by_group: Vec<(String, Vec<BookChapter>)> = Vec::new();
            for columns in data_rows {
                let group_element = *column_types
                    .get(&ColumnType::Group)
                    .and_then(|&index| columns.get(index))
                    .ok_or_else(|| SourceError::Other("missing group column".to_owned()))?;
                let group = jsoup_text(group_element);
                let mut chapter = parse_row(&self.base, &column_types, &columns, self.now)?;
                chapter.group.clone_from(&group);
                match by_group.iter_mut().find(|(name, _)| name == &group) {
                    Some((_, chapters)) => chapters.push(chapter),
                    None => by_group.push((group, vec![chapter])),
                }
            }
            for (group, mut chapters) in by_group {
                infer_missing(&mut chapters)?;
                match merged.iter_mut().find(|(name, _)| name == &group) {
                    Some((_, existing)) => existing.extend(chapters),
                    None => merged.push((group, chapters)),
                }
            }
        }
        Ok(merged)
    }
}

fn container_title(container: ElementRef<'_>) -> Option<String> {
    if container.select(&selector("img")).next().is_some() {
        return None;
    }
    if container
        .ancestors()
        .filter_map(ElementRef::wrap)
        .any(|parent| parent.value().name() == "small")
    {
        return None;
    }
    let text = own_text(container);
    if text.eq_ignore_ascii_case("show more") {
        None
    } else {
        Some(text)
    }
}

fn alert_text(alert: ElementRef<'_>) -> String {
    let mut text = String::new();
    let mut appended = false;
    let headers: Vec<ElementRef<'_>> = alert.select(&selector("h4")).collect();
    if let [header] = headers.as_slice() {
        text.push_str(&whole_text(*header));
        text.push('\n');
        appended = true;
    }
    let paragraphs: Vec<ElementRef<'_>> = alert.select(&selector("p")).collect();
    if let [paragraph] = paragraphs.as_slice() {
        text.push_str(&whole_text(*paragraph));
        text.push('\n');
        appended = true;
    }
    if !appended {
        text.push_str(&whole_text(alert));
        text.push('\n');
    }
    text
}

fn nearest_common_parent<'a>(elements: &[ElementRef<'a>]) -> Option<ElementRef<'a>> {
    if elements.len() < 2 {
        return None;
    }
    let first = *elements.first()?;
    first
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find(|candidate| {
            elements.iter().all(|element| {
                element
                    .ancestors()
                    .any(|ancestor| ancestor.id() == candidate.id())
            })
        })
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ColumnType {
    Chapter,
    Group,
    Added,
    Language,
    Views,
}

const REQUIRED_COLUMNS: &[ColumnType] =
    &[ColumnType::Chapter, ColumnType::Group, ColumnType::Added];

fn extract_data_types(headers: &[ElementRef<'_>]) -> HashMap<ColumnType, usize> {
    let mut types = HashMap::new();
    for (index, header) in headers.iter().enumerate() {
        let text = jsoup_text(*header);
        for data_type in [
            ColumnType::Chapter,
            ColumnType::Group,
            ColumnType::Added,
            ColumnType::Language,
            ColumnType::Views,
        ] {
            if column_matches(data_type, &text) {
                types.insert(data_type, index);
            }
        }
    }
    types
}

fn column_matches(data_type: ColumnType, text: &str) -> bool {
    let pattern = match data_type {
        ColumnType::Chapter => r"chapters?",
        ColumnType::Group => r"groups?",
        ColumnType::Added => r"added|date",
        ColumnType::Language => r"language",
        ColumnType::Views => r"views?(?:\s*count)?",
    };
    full_match(pattern, text)
}

fn required_present(types: &HashMap<ColumnType, usize>) -> bool {
    REQUIRED_COLUMNS
        .iter()
        .all(|column| types.contains_key(column))
}

fn parse_row(
    base: &Url,
    column_types: &HashMap<ColumnType, usize>,
    columns: &[ElementRef<'_>],
    now: i64,
) -> Result<BookChapter, SourceError> {
    let chapter_element = *column_types
        .get(&ColumnType::Chapter)
        .and_then(|&index| columns.get(index))
        .ok_or_else(|| SourceError::Other("missing Chapter column".to_owned()))?;
    let added_element = *column_types
        .get(&ColumnType::Added)
        .and_then(|&index| columns.get(index))
        .ok_or_else(|| SourceError::Other("missing Added column".to_owned()))?;
    let language_element = column_types
        .get(&ColumnType::Language)
        .and_then(|index| columns.get(*index))
        .copied();

    let anchor = chapter_element
        .select(&selector("a[href]"))
        .next()
        .ok_or_else(|| {
            SourceError::Other(format!(
                "Could not determine chapter url for {}",
                jsoup_text(chapter_element)
            ))
        })?;
    let chapter_url = attr_abs(base, anchor, "href")
        .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
    if !chapter_pattern().matches(&chapter_url).does_match() {
        return Err(SourceError::Other("invalid chapter url".to_owned()));
    }
    let chapter_number = analyze_chapter_number(&jsoup_text(chapter_element));
    let chapter_date_added = analyze_chapter_date(&jsoup_text(added_element), now);
    let chapter_language = language_element.map_or_else(
        || UNKNOWN_LANGUAGE.to_owned(),
        |element| jsoup_text(element).trim().to_lowercase(),
    );
    Ok(BookChapter {
        url: chapter_url,
        title: jsoup_text(chapter_element),
        number: chapter_number,
        group: String::new(),
        date_added: chapter_date_added,
        language: chapter_language,
    })
}

fn chapter_number_regex() -> &'static Regex {
    static REGEX: LazyLock<Regex> = LazyLock::new(|| {
        #[expect(clippy::expect_used, reason = "constant valid chapter regex")]
        Regex::new(r"(?i)(?:chapter|ch\.?)\s*(\d+)(?:\s*[.,-]\s*(\d+)?)?")
            .expect("static chapter regex")
    });
    &REGEX
}

pub(crate) fn analyze_chapter_number(text: &str) -> Option<ChapterNumber> {
    let captures = chapter_number_regex().captures(text)?;
    let main = captures.get(1)?.as_str().parse::<u32>().ok()?;
    let sub = captures
        .get(2)
        .filter(|m| !m.as_str().is_empty())
        .and_then(|m| m.as_str().parse::<u32>().ok())
        .unwrap_or(0);
    Some(ChapterNumber { main, sub })
}

pub(crate) fn chapter_number_value(number: ChapterNumber) -> f32 {
    if number.sub == 0 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "chapter main numbers are small"
        )]
        let value = number.main as f32;
        return value;
    }
    let sub = f64::from(number.sub);
    let digits = 1.0 + sub.log10().floor();
    let fractional = sub / 10.0_f64.powf(digits);
    let main = f64::from(number.main);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.number is f32"
    )]
    let value = (main + fractional) as f32;
    value
}

fn relative_date_regex() -> &'static Regex {
    static REGEX: LazyLock<Regex> = LazyLock::new(|| {
        #[expect(clippy::expect_used, reason = "constant valid relative date regex")]
        Regex::new(
            r"(?i)^(\d+)\s+(years?|months?|weeks?|days?|hours?|mins?|minutes?|seconds?|sec)\s+ago$",
        )
        .expect("static relative date regex")
    });
    &REGEX
}

pub(crate) fn analyze_chapter_date(text: &str, now: i64) -> i64 {
    let trimmed = text.trim();
    if let Some(captures) = relative_date_regex().captures(trimmed) {
        let count = captures
            .get(1)
            .and_then(|m| m.as_str().parse::<i64>().ok())
            .unwrap_or(0);
        let unit = captures.get(2).map_or("", |m| m.as_str());
        return relative_timestamp(unit, count, now);
    }
    parse_absolute_date(trimmed)
}

fn relative_timestamp(unit: &str, count: i64, now: i64) -> i64 {
    use chrono::{Months, TimeZone};
    let Some(local) = chrono::Local.timestamp_millis_opt(now).single() else {
        return 0;
    };
    let lower = unit.to_lowercase();
    let result = if lower.starts_with("year") {
        local.checked_sub_months(Months::new(u32::try_from(count * 12).unwrap_or(u32::MAX)))
    } else if lower.starts_with("month") {
        local.checked_sub_months(Months::new(u32::try_from(count).unwrap_or(u32::MAX)))
    } else if lower.starts_with("week") {
        local.checked_sub_days(chrono::Days::new(
            u64::try_from(count * 7).unwrap_or(u64::MAX),
        ))
    } else if lower.starts_with("day") {
        local.checked_sub_days(chrono::Days::new(u64::try_from(count).unwrap_or(u64::MAX)))
    } else if lower.starts_with("hour") {
        local.checked_sub_signed(chrono::TimeDelta::hours(count))
    } else if lower.starts_with("min") {
        local.checked_sub_signed(chrono::TimeDelta::minutes(count))
    } else if lower.starts_with("sec") {
        local.checked_sub_signed(chrono::TimeDelta::seconds(count))
    } else {
        Some(local)
    };
    result.map_or(0, |date| date.timestamp_millis())
}

fn parse_absolute_date(text: &str) -> i64 {
    for format in ["%B %d, %Y", "%b %d, %Y"] {
        if let Ok(date) = chrono::NaiveDate::parse_from_str(text, format) {
            return date
                .and_hms_opt(0, 0, 0)
                .map_or(0, |datetime| datetime.and_utc().timestamp_millis());
        }
    }
    0
}

#[derive(Clone, Copy)]
struct SwitchingPoint {
    left: usize,
    right: usize,
    left_known: bool,
    right_known: bool,
}

fn switching_points(chapters: &[BookChapter]) -> Vec<SwitchingPoint> {
    let Some(first) = chapters.first() else {
        return Vec::new();
    };
    let mut state = first.number.is_some();
    let mut points = Vec::new();
    for (index, chapter) in chapters.iter().enumerate().skip(1) {
        let current = chapter.number.is_some();
        if state != current {
            points.push(SwitchingPoint {
                left: index - 1,
                right: index,
                left_known: state,
                right_known: current,
            });
            state = current;
        }
    }
    points
}

#[derive(Clone, Copy)]
struct Edge {
    index: usize,
    above_known: bool,
    below_known: bool,
}

fn infer_missing(chapters: &mut [BookChapter]) -> Result<(), SourceError> {
    if chapters.is_empty() {
        return Ok(());
    }
    let points = switching_points(chapters);
    if points.is_empty() {
        return if chapters
            .first()
            .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
            .number
            .is_none()
        {
            Err(SourceError::Other(
                "No chapter numbers could be inferred!".to_owned(),
            ))
        } else {
            Ok(())
        };
    }
    let mut edges: VecDeque<Edge> = VecDeque::new();
    for point in points {
        if point.left_known && !point.right_known {
            edges.push_back(Edge {
                index: point.right,
                above_known: true,
                below_known: false,
            });
        } else if let Some(last) = edges.back_mut()
            && last.index == point.left
        {
            last.above_known = true;
            last.below_known = true;
        } else {
            edges.push_back(Edge {
                index: point.left,
                above_known: false,
                below_known: true,
            });
        }
    }

    while let Some(edge) = edges.pop_front() {
        match (edge.above_known, edge.below_known) {
            (true, true) => resolve_both(chapters, edge)?,
            (true, false) => fill_above(chapters, &mut edges, edge)?,
            (false, true) => fill_below(chapters, &mut edges, edge)?,
            (false, false) => {
                return Err(SourceError::Other(
                    "Chapter number inference failed (case 4)!".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

fn resolve_both(chapters: &mut [BookChapter], edge: Edge) -> Result<(), SourceError> {
    let above = chapters
        .get(edge.index - 1)
        .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
        .number
        .ok_or_else(|| SourceError::Other("inference failed".to_owned()))?;
    let below = chapters
        .get(edge.index + 1)
        .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
        .number
        .ok_or_else(|| SourceError::Other("inference failed".to_owned()))?;
    let decreasing = predict_below(above);
    let increasing = predict_above(below);
    if above == below {
        return Err(SourceError::Other(
            "Chapter number inference failed (case 0)!".to_owned(),
        ));
    }
    if above < below {
        return Err(SourceError::Other(
            "Chapter number inference failed (case 1)!".to_owned(),
        ));
    }
    if decreasing == increasing {
        chapters
            .get_mut(edge.index)
            .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
            .number = Some(decreasing);
    } else if increasing >= above || decreasing <= below {
        return Err(SourceError::Other(
            "Chapter number inference failed (case 2)!".to_owned(),
        ));
    } else if decreasing > increasing {
        chapters
            .get_mut(edge.index)
            .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
            .number = Some(increasing);
    } else {
        return Err(SourceError::Other(
            "Chapter number inference failed (case 3)!".to_owned(),
        ));
    }
    Ok(())
}

fn fill_above(
    chapters: &mut [BookChapter],
    edges: &mut VecDeque<Edge>,
    edge: Edge,
) -> Result<(), SourceError> {
    let above = chapters
        .get(edge.index - 1)
        .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
        .number
        .ok_or_else(|| SourceError::Other("inference failed".to_owned()))?;
    chapters
        .get_mut(edge.index)
        .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
        .number = Some(predict_below(above));
    if edges
        .front()
        .is_some_and(|next| next.index == edge.index + 1)
    {
        if let Some(mut next) = edges.pop_front() {
            next.above_known = true;
            next.below_known = false;
            edges.push_front(next);
        }
    } else {
        edges.push_back(Edge {
            index: edge.index + 1,
            above_known: true,
            below_known: false,
        });
    }
    Ok(())
}

fn fill_below(
    chapters: &mut [BookChapter],
    edges: &mut VecDeque<Edge>,
    edge: Edge,
) -> Result<(), SourceError> {
    let below = chapters
        .get(edge.index + 1)
        .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
        .number
        .ok_or_else(|| SourceError::Other("inference failed".to_owned()))?;
    chapters
        .get_mut(edge.index)
        .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
        .number = Some(predict_above(below));
    if edges
        .back()
        .is_some_and(|previous| previous.index == edge.index - 1)
    {
        if let Some(mut previous) = edges.pop_back() {
            previous.above_known = true;
            previous.below_known = true;
            edges.push_back(previous);
        }
    } else {
        edges.push_back(Edge {
            index: edge.index - 1,
            above_known: false,
            below_known: true,
        });
    }
    Ok(())
}

fn predict_below(number: ChapterNumber) -> ChapterNumber {
    match number.sub {
        0 => ChapterNumber {
            main: number.main.wrapping_sub(1),
            sub: 0,
        },
        5 => ChapterNumber {
            main: number.main,
            sub: 0,
        },
        _ => ChapterNumber {
            main: number.main,
            sub: number.sub - 1,
        },
    }
}

fn predict_above(number: ChapterNumber) -> ChapterNumber {
    match number.sub {
        0 | 5 => ChapterNumber {
            main: number.main.wrapping_add(1),
            sub: 0,
        },
        _ => ChapterNumber {
            main: number.main,
            sub: number.sub + 1,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_chapter_numbers_and_sub_numbers() {
        assert_eq!(
            analyze_chapter_number("Chapter 36"),
            Some(ChapterNumber { main: 36, sub: 0 })
        );
        assert_eq!(
            analyze_chapter_number("Ch. 123.05"),
            Some(ChapterNumber { main: 123, sub: 5 })
        );
        assert_eq!(analyze_chapter_number("Prologue"), None);
        assert!((chapter_number_value(ChapterNumber { main: 36, sub: 0 }) - 36.0).abs() < 0.001);
        assert!((chapter_number_value(ChapterNumber { main: 123, sub: 5 }) - 123.5).abs() < 0.001);
    }

    #[test]
    fn parses_absolute_chapter_dates() {
        assert_eq!(parse_absolute_date("Feb 17, 2025"), 1_739_750_400_000);
        assert_eq!(parse_absolute_date("February 17, 2025"), 1_739_750_400_000);
        assert_eq!(parse_absolute_date("yesterday"), 0);
    }

    #[test]
    fn predicts_chapter_numbers_around_gaps() {
        assert_eq!(
            predict_below(ChapterNumber { main: 5, sub: 0 }),
            ChapterNumber { main: 4, sub: 0 }
        );
        assert_eq!(
            predict_below(ChapterNumber { main: 5, sub: 5 }),
            ChapterNumber { main: 5, sub: 0 }
        );
        assert_eq!(
            predict_above(ChapterNumber { main: 5, sub: 0 }),
            ChapterNumber { main: 6, sub: 0 }
        );
    }
}

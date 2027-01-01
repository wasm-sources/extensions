#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{ExtraInfo, ResolvedResource};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, TriState,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::rating_from_scale;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Element, ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://mangapoisk.dev";
const SOURCE_ID: i64 = 4_092_015_241_327_675_443;
const PREF_BASE_URL: &str = "overrideBaseUrl";
const MISSING_INFO: &str = "Не получилось найти информацию о манге";
const LICENSED_CHAPTERS: &str = "Лицензировано - Нет глав";
const LICENSED_PAGES: &str = "Лицензировано - Глава удалена по требованию правообладателя.";

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

const SORTS: &[(&str, &str); 6] = &[
    ("Год", "year"),
    ("Популярность", "popular"),
    ("Алфавит", "name"),
    ("Дата добавления", "published_at"),
    ("Дата обновления", "last_chapter_at"),
    ("Количество глав", "chapters_count"),
];

const STATUSES: &[(&str, &str)] = &[("Выпускается", "0"), ("Завершена", "1")];

const GENRES: &[(&str, &str)] = &[
    ("Арт", "7332"),
    ("Боевик", "3"),
    ("Боевые искусства", "31"),
    ("Вампиры", "10"),
    ("Гарем", "29"),
    ("Гендерная интрига", "172"),
    ("Героическое фэнтези", "30"),
    ("Детектив", "121"),
    ("Дзёсэй", "230"),
    ("Додзинси", "1785"),
    ("Драма", "6"),
    ("Игра", "105"),
    ("Исэкай", "8120"),
    ("Исторя", "123"),
    ("Киберпанк", "355"),
    ("Комедия", "4"),
    ("Кодомо", "1789"),
    ("Махо-сёдзё", "1472"),
    ("Меха", "356"),
    ("Музыка", "34948"),
    ("Научная фантастика", "171"),
    ("Образование", "987"),
    ("Омегаверс", "7514"),
    ("Пародия", "34402"),
    ("Повседневность", "18"),
    ("Повседневность", "10163"),
    ("Постапокалиптика", "310"),
    ("Постапокалиптика", "44805"),
    ("Приключения", "1"),
    ("Психология", "38"),
    ("Романтика", "2"),
    ("Самурайский боевик", "916"),
    ("Сверхъестественное", "5"),
    ("Сёдзё", "57"),
    ("Сёдзё-ай", "147"),
    ("Сёнэн", "8"),
    ("Сэйнэн", "12"),
    ("Спорт", "160"),
    ("Триллер", "120"),
    ("Трагедия", "122"),
    ("Уся", "10128"),
    ("Ужасы", "260"),
    ("Фэнтези", "7"),
    ("Школа", "11"),
    ("Щанься", "9321"),
];

static CHAPTER_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)Глава\s(\d+)").ok());

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn strip_domain(raw_url: &str) -> String {
    raw_url.split_once("://").map_or_else(
        || raw_url.to_owned(),
        |(_, rest)| {
            rest.find('/')
                .map_or_else(|| "/".to_owned(), |index| rest[index..].to_owned())
        },
    )
}

fn abs_url(base: &Url, el: ElementRef<'_>, attribute: &str) -> String {
    match el.value().attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    if el.value().attr("data-src").is_some() && !abs_url(base, el, "data-src").is_empty() {
        abs_url(base, el, "data-src")
    } else {
        abs_url(base, el, "src")
    }
}

fn sanitized_base_url(value: &str, default: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return default.to_owned();
    }
    let Ok(url) = Url::parse(trimmed) else {
        return default.to_owned();
    };
    if !matches!(url.scheme(), "http" | "https") {
        return default.to_owned();
    }
    let Some(host) = url.host_str() else {
        return default.to_owned();
    };
    let mut out = format!("{}://{host}", url.scheme());
    if let Some(port) = url.port() {
        let _formatted = write!(out, ":{port}");
    }
    out
}

fn parse_status(value: &str) -> i32 {
    if value.contains("Завершена") {
        STATUS_COMPLETED
    } else if value.contains("Выпускается") {
        STATUS_ONGOING
    } else {
        STATUS_UNKNOWN
    }
}

fn parse_date(value: &str, now: i64) -> i64 {
    let amount = value
        .split(' ')
        .next()
        .and_then(|first| first.parse::<i64>().ok());
    if let Some(amount) = amount {
        if value.contains("минут") {
            return now - amount * 60_000;
        }
        if value.contains("час") {
            return now - amount * 3_600_000;
        }
        if value.contains("день") || value.contains("дня") || value.contains("дней") {
            return now - amount * 86_400_000;
        }
    }
    parse_absolute_date(value).unwrap_or(0)
}

fn parse_absolute_date(value: &str) -> Option<i64> {
    let mut parts = value.split_whitespace();
    let day_text = parts.next()?;
    if day_text.is_empty() || day_text.len() > 2 {
        return None;
    }
    let day = day_text.parse::<u32>().ok()?;
    let month = month_number(parts.next()?)?;
    let year = parts.next()?.parse::<i32>().ok()?;
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(0, 0, 0)?;
    Some(date.and_utc().timestamp_millis())
}

fn month_number(name: &str) -> Option<u32> {
    Some(match name {
        "января" => 1,
        "февраля" => 2,
        "марта" => 3,
        "апреля" => 4,
        "мая" => 5,
        "июня" => 6,
        "июля" => 7,
        "августа" => 8,
        "сентября" => 9,
        "октября" => 10,
        "ноября" => 11,
        "декабря" => 12,
        _ => return None,
    })
}

fn chapter_from_element(
    element: ElementRef<'_>,
    now: i64,
) -> Result<Option<SChapter>, SourceError> {
    let Some(title_element) = element
        .select(&parse_selector("span.chapter-title")?)
        .next()
    else {
        return Err(SourceError::NotFound);
    };
    let Some(url_element) = element.select(&parse_selector("a")?).next() else {
        return Err(SourceError::NotFound);
    };
    let title = jsoup_text(title_element);
    let href = url_element.value().attr("href").unwrap_or_default();
    let url = if href.starts_with("http") {
        strip_domain(href)
    } else {
        href.to_owned()
    };
    let chapter_number = CHAPTER_NUMBER
        .as_ref()
        .and_then(|regex| regex.captures(&title))
        .and_then(|captures| captures.get(1))
        .and_then(|number| number.as_str().parse::<f32>().ok())
        .unwrap_or(-1.0);
    let date_upload = element
        .select(&parse_selector("span.chapter-date")?)
        .next()
        .map_or(0, |date| parse_date(&jsoup_text(date), now));
    Ok(Some(SChapter {
        url,
        name: jsoup_text(url_element),
        chapter_number,
        date_upload,
        ..SChapter::default()
    }))
}

fn manga_from_element(
    element: ElementRef<'_>,
    base: &Url,
    is_search: bool,
) -> Result<Option<SManga>, SourceError> {
    let url_selector = if is_search { "a.card-about" } else { "a" };
    let Some(url_element) = element.select(&parse_selector(url_selector)?).next() else {
        return Err(SourceError::NotFound);
    };
    let title = if is_search {
        let card_title = element
            .select(&parse_selector("div.post-description p.card-title")?)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.trim().is_empty());
        let entry_title = element
            .select(&parse_selector("a > h2.entry-title")?)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.trim().is_empty());
        match card_title.or(entry_title) {
            Some(title) => title,
            None => return Err(SourceError::NotFound),
        }
    } else {
        match url_element
            .value()
            .attr("title")
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            Some(title) => title.to_owned(),
            None => return Err(SourceError::NotFound),
        }
    };
    let title = title.split('/').next().unwrap_or_default().to_owned();
    let thumbnail = element
        .select(&parse_selector("a > img")?)
        .next()
        .map_or_else(String::new, |image| img_attr(base, image));
    let href = url_element.value().attr("href").unwrap_or_default();
    let url = if href.starts_with("http") {
        strip_domain(href)
    } else {
        href.to_owned()
    };
    Ok(Some(SManga {
        url,
        title: Some(title),
        thumbnail_url: Some(thumbnail),
        ..SManga::default()
    }))
}

fn parse_manga_list(
    document: &Html,
    base: &Url,
    is_search: bool,
) -> Result<MangasPage, SourceError> {
    let has_next_page = if is_search {
        document
            .select(&parse_selector(
                "ul.pagination li a[aria-label*=\"Вперёд\"]:not([aria-disabled=\"true\"])",
            )?)
            .next()
            .is_some()
    } else {
        let list_selector = parse_selector("ul li")?;
        let link_selector = parse_selector("a")?;
        document.select(&list_selector).any(|item| {
            jsoup_text(item).contains("Вперёд") && item.select(&link_selector).next().is_some()
        })
    };
    let card_selector = parse_selector(if is_search {
        "article.card"
    } else {
        ".manga-card"
    })?;
    let mut mangas = Vec::new();
    for element in document.select(&card_selector) {
        if let Some(manga) = manga_from_element(element, base, is_search)? {
            mangas.push(manga);
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_rating(info: ElementRef<'_>) -> Result<Option<ext_common::api::MangaRating>, SourceError> {
    let votes = info
        .select(&parse_selector("small")?)
        .find(|small| jsoup_text(*small).contains("голосов"))
        .and_then(|small| {
            let span_sel = parse_selector("span").ok()?;
            let text = small.select(&span_sel).next().map(jsoup_text)?;
            let digits: String = text.chars().filter(char::is_ascii_digit).collect();
            digits.parse::<i32>().ok()
        });
    let score = info
        .select(&parse_selector("b")?)
        .find(|b| {
            b.next_sibling_element().is_some_and(|sib| {
                sib.value().name() == "small" && jsoup_text(sib).contains("голосов")
            })
        })
        .and_then(|b| jsoup_text(b).replace(',', ".").parse::<f64>().ok())
        .filter(|v| *v > 0.0);
    Ok(score.and_then(|v| rating_from_scale(v, 5.0, votes)))
}

fn parse_details(document: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let card_selector = parse_selector("div.card")?;
    let header_selector = parse_selector("header")?;
    let info = document
        .select(&card_selector)
        .find(|card| card.select(&header_selector).next().is_some())
        .ok_or_else(|| SourceError::Other(MISSING_INFO.to_owned()))?;
    let title = info
        .select(&parse_selector(".text-base span")?)
        .next()
        .map_or_default(jsoup_text);
    let mut genre = Vec::new();
    for span in info.select(&parse_selector("span")?) {
        if jsoup_text(span).contains("Жанр:") {
            genre.extend(
                span.select(&parse_selector("a")?)
                    .map(|link| jsoup_text(link)),
            );
        }
    }
    let mut md = MarkdownDescription::default();
    if let Some(desc_el) = info.select(&parse_selector(".manga-description")?).next() {
        md.description_html(&desc_el.inner_html(), base.as_str(), false);
    }
    let description = md.build();
    let title_trimmed = title.trim();
    let mut alt_titles = Vec::new();
    for raw_alt in [
        info.select(&parse_selector(".text-base span + span")?)
            .next()
            .map(jsoup_text),
        info.select(&parse_selector("h2")?).next().map(jsoup_text),
    ]
    .into_iter()
    .flatten()
    {
        for part in raw_alt.split('/') {
            let trimmed = part.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(title_trimmed)
                && !alt_titles
                    .iter()
                    .any(|existing: &String| existing == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }
    }
    let rating = parse_rating(info)?;
    let mut extra_info = Vec::new();
    if let Some(year) = info
        .select(&parse_selector("a[href^=\"/year/\"]")?)
        .next()
        .map(jsoup_text)
        .filter(|y| !y.is_empty())
    {
        extra_info.push(ExtraInfo {
            label: "Год".to_owned(),
            value: year,
        });
    }
    let status = info
        .select(&parse_selector("span")?)
        .find(|span| jsoup_text(*span).contains("Статус:"))
        .map_or(STATUS_UNKNOWN, |span| parse_status(&jsoup_text(span)));
    let thumbnail = info
        .select(&parse_selector("img.w-full")?)
        .next()
        .map(|image| abs_url(base, image, "src"))
        .filter(|url| !url.is_empty());
    let genre_joined = genre.join(", ");
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        alt_titles,
        genre: Some(genre_joined),
        genres: genre,
        description,
        rating,
        extra_info,
        status,
        thumbnail_url: thumbnail,
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html, now: i64) -> Result<(Vec<SChapter>, usize), SourceError> {
    let item_selector = parse_selector(".chapter-item")?;
    let mut chapters = Vec::new();
    for item in document.select(&item_selector) {
        if let Some(chapter) = chapter_from_element(item, now)? {
            chapters.push(chapter);
        }
    }
    let page_selector = parse_selector("li.page-item")?;
    let last_page = document
        .select(&page_selector)
        .filter_map(|item| jsoup_text(item).parse::<usize>().ok())
        .max()
        .unwrap_or(1);
    Ok((chapters, last_page))
}

pub struct MangaPoisk {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
}

impl MangaPoisk {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaPoisk".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MangaPoisk ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            now,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_BASE_URL.to_owned()),
            title: Some("Домен".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Домен".to_owned()),
            dialog_message: Some(
                "Оставьте пустым, чтобы использовать домен по умолчанию".to_owned(),
            ),
            text: None,
        }]
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    async fn fetch_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn catalog_url(
        &self,
        page: i32,
        changes: Option<&[FilterChange]>,
        sort_by: Option<&str>,
    ) -> String {
        let mut params: Vec<(String, String)> = Vec::new();
        if let Some(changes) = changes {
            let mut sort = default_sort();
            let mut checked_statuses: Vec<&str> = Vec::new();
            let mut included: Vec<&str> = Vec::new();
            let mut excluded: Vec<&str> = Vec::new();
            for change in changes {
                match change.position {
                    0 => {
                        if let Some(state) = change.sort_state {
                            sort = state;
                        }
                    }
                    1 => {
                        if let Some(inner) = change.group_change.as_deref()
                            && let Some(state) = inner.tri_state
                            && let Some((_, value)) =
                                GENRES.get(usize::try_from(inner.position).unwrap_or(usize::MAX))
                        {
                            match state {
                                TriState::Include => included.push(value),
                                TriState::Exclude => excluded.push(value),
                                TriState::Ignore => {}
                            }
                        }
                    }
                    2 => {
                        if let Some(inner) = change.group_change.as_deref()
                            && inner.check_box_state == Some(true)
                            && let Some((_, value)) =
                                STATUSES.get(usize::try_from(inner.position).unwrap_or(usize::MAX))
                        {
                            checked_statuses.push(value);
                        }
                    }
                    _ => {}
                }
            }
            params.push(("sortBy".to_owned(), sort_value(sort)));
            if !included.is_empty() {
                params.push(("genres".to_owned(), format!("[{}]", included.join(","))));
            }
            if !excluded.is_empty() {
                params.push((
                    "genres-exclude".to_owned(),
                    format!("[{}]", excluded.join(",")),
                ));
            }
            if !checked_statuses.is_empty() {
                params.push((
                    "translated".to_owned(),
                    format!("[{}]", checked_statuses.join(",")),
                ));
            }
        } else if let Some(sort_by) = sort_by {
            params.push(("sortBy".to_owned(), sort_by.to_owned()));
        }
        params.push(("page".to_owned(), page.to_string()));
        let mut url = format!("{}/manga", self.base_url());
        for (index, (key, value)) in params.iter().enumerate() {
            url.push(if index == 0 { '?' } else { '&' });
            let _formatted = write!(url, "{}={}", query_encode(key), query_encode(value));
        }
        url
    }

    async fn fetch_catalog(
        &self,
        page: i32,
        changes: Option<&[FilterChange]>,
        sort_by: Option<&str>,
        is_search: bool,
    ) -> Result<MangasPage, SourceError> {
        let url = self.catalog_url(page, changes, sort_by);
        let (document, base) = self.fetch_document(&url).await?;
        parse_manga_list(&document, &base, is_search)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let host = Url::parse(&self.base_url())
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned));
        if host.as_deref() != url.host_str() {
            return Err(SourceError::NotFound);
        }
        if url.path_segments().and_then(|mut segments| segments.next()) != Some("manga") {
            return Err(SourceError::NotFound);
        }
        let update = self
            .manga_update_inner(
                &SManga {
                    url: url.path().to_owned(),
                    ..SManga::default()
                },
                true,
                false,
            )
            .await?;
        Ok(Some(update.manga))
    }

    async fn manga_update_inner(
        &self,
        manga: &SManga,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            let (document, base) = self.fetch_document(&self.manga_url(manga)).await?;
            parse_details(&document, &base, &manga.url)?
        } else {
            manga.clone()
        };
        details.initialized = fetch_details;
        let chapters = if fetch_chapters {
            let removed = {
                let (document, _) = self
                    .fetch_document(&format!("{}?tab=chapters", self.manga_url(manga)))
                    .await?;
                let removed_selector = parse_selector(".text-md")?;
                document.select(&removed_selector).any(|item| {
                    jsoup_text(item).contains("Главы удалены по требованию правообладателя")
                })
            };
            if removed {
                return Err(SourceError::Other(LICENSED_CHAPTERS.to_owned()));
            }
            let (mut chapters, last_page) = {
                let (first, _) = self
                    .fetch_document(&format!("{}/chaptersList", self.manga_url(manga)))
                    .await?;
                parse_chapters(&first, (self.now)())?
            };
            for page in 2..=last_page {
                let (document, _) = self
                    .fetch_document(&format!(
                        "{}/chaptersList?page={page}",
                        self.manga_url(manga)
                    ))
                    .await?;
                let (more, _) = parse_chapters(&document, (self.now)())?;
                chapters.extend(more);
            }
            chapters
        } else {
            Vec::new()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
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

fn default_sort() -> SortSelection {
    SortSelection {
        index: 1,
        ascending: false,
    }
}

fn sort_value(sort: SortSelection) -> String {
    let index = usize::try_from(sort.index)
        .unwrap_or(0)
        .min(SORTS.len() - 1);
    let (_, key) = *SORTS.get(index).unwrap_or(&SORTS[0]);
    let prefix = if matches!(key, "name" | "popular") {
        if sort.ascending { "-" } else { "" }
    } else if sort.ascending {
        ""
    } else {
        "-"
    };
    format!("{prefix}{key}")
}

#[async_trait]
impl Source for MangaPoisk {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Sort {
                name: "Сортировка".to_owned(),
                values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: Some(default_sort()),
            },
            Filter::Group {
                name: "Жанры".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|(name, _)| Filter::TriState {
                        name: (*name).to_owned(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            },
            Filter::Group {
                name: "Статус".to_owned(),
                filters: STATUSES
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ])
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
        {
            let sanitized = sanitized_base_url(&text, DEFAULT_BASE_URL);
            if let Ok(mut guard) = self.base_url.lock() {
                *guard = sanitized;
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_catalog(page, None, Some("popular"), false).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/manga?sortBy=-last_chapter_at&page={page}",
            self.base_url()
        );
        let (document, base) = self.fetch_document(&url).await?;
        parse_manga_list(&document, &base, false)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas: Vec<SManga> = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            if query.len() < 3 {
                return Err(SourceError::Other(
                    "Запрос должен содержать не менее 3 символов. / The query must contain at least 3 characters"
                        .to_owned(),
                ));
            }
            let url = format!(
                "{}/search?q={}&page={page}",
                self.base_url(),
                query_encode(query)
            );
            let (document, base) = self.fetch_document(&url).await?;
            return parse_manga_list(&document, &base, true);
        }
        self.fetch_catalog(page, Some(filters), None, false).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut update = self
            .manga_update_inner(&manga, fetch_details, fetch_chapters)
            .await?;
        if !fetch_chapters {
            update.chapters = chapters;
        }
        if !fetch_details {
            update.manga = manga;
        }
        update.manga.initialized = true;
        Ok(update)
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| self.manga_url(manga)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{}{}", self.base_url(), chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self
            .fetch_document(&format!("{}{}", self.base_url(), chapter.url))
            .await?;
        if document.html().contains("text-error-500-400-token") {
            return Err(SourceError::Other(LICENSED_PAGES.to_owned()));
        }
        let image_selector = parse_selector("img.page-image")?;
        Ok(document
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(img_attr(&base, image)),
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
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        let base_host = Url::parse(&self.base_url())
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned));
        if parsed.host_str() != base_host.as_deref() {
            return Ok(false);
        }
        let Some(mut segs) = parsed.path_segments() else {
            return Ok(false);
        };
        Ok(segs.next() == Some("manga") && segs.next().is_some_and(|slug| !slug.is_empty()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Err(SourceError::NotFound);
        };
        let base_host = Url::parse(&self.base_url())
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned));
        if parsed.host_str() != base_host.as_deref() {
            return Err(SourceError::NotFound);
        }
        let Some(mut segs) = parsed.path_segments() else {
            return Err(SourceError::NotFound);
        };
        if segs.next() != Some("manga") {
            return Err(SourceError::NotFound);
        }
        let Some(slug) = segs.next().filter(|s| !s.is_empty()) else {
            return Err(SourceError::NotFound);
        };
        let stub = SManga {
            url: format!("/manga/{slug}"),
            title: Some(String::new()),
            ..SManga::default()
        };
        let update = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(ResolvedResource::Manga {
            manga: update.manga,
            chapter: None,
        })
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_sort_values_like_the_original() {
        let state = |index| SortSelection {
            index,
            ascending: false,
        };
        assert_eq!(sort_value(state(0)), "-year");
        assert_eq!(sort_value(state(1)), "popular");
        assert_eq!(sort_value(state(2)), "name");
        assert_eq!(sort_value(state(5)), "-chapters_count");
        assert_eq!(
            sort_value(SortSelection {
                index: 2,
                ascending: true
            }),
            "-name"
        );
    }

    #[test]
    fn parses_russian_dates() {
        assert_eq!(
            parse_absolute_date("01 ноября 2026"),
            Some(1_793_491_200_000)
        );
        assert_eq!(
            parse_absolute_date("1 ноября 2026"),
            Some(1_793_491_200_000)
        );
        assert_eq!(parse_absolute_date("31 февраля 2026"), None);
        assert_eq!(parse_date("2 дня назад", 1_000_000_000), 827_200_000);
        assert_eq!(parse_date("5 часов назад", 1_000_000_000), 982_000_000);
        assert_eq!(parse_date("40 минут назад", 1_000_000_000), 997_600_000);
    }

    #[test]
    fn strips_domains_from_absolute_links() {
        assert_eq!(
            strip_domain("https://mangapoisk.me/manga/read-prophecies"),
            "/manga/read-prophecies"
        );
        assert_eq!(strip_domain("/manga/after"), "/manga/after");
    }
}

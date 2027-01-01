#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://narasininja.net";
const SOURCE_ID: i64 = 4_748_581_925_941_451_102;

const ORDERS: &[(&str, &str)] = &[
    ("Update", "update"),
    ("Added", "added"),
    ("A-Z", "title"),
    ("Z-A", "titlereverse"),
];
const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
];
const TYPES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Comic", "comic"),
    ("Novel", "novel"),
];

const GENRES: &[(&str, &str)] = &[
    ("4-Koma", "92"),
    ("Action", "2"),
    ("Adaptation", "74"),
    ("Adult", "67"),
    ("Adventure", "3"),
    ("Animals", "117"),
    ("Anthology", "158"),
    ("Antihero", "125"),
    ("apocalypse", "87"),
    ("Award Winning", "149"),
    ("Beasts", "97"),
    ("Bodyswap", "132"),
    ("Boys' Love", "94"),
    ("Bully", "114"),
    ("Cartoon", "133"),
    ("Childhood Friends", "113"),
    ("Comedy", "4"),
    ("Comic", "78"),
    ("Cooking", "5"),
    ("Crime", "6"),
    ("Crossdressing", "62"),
    ("Dance", "146"),
    ("Dark Fantasy", "105"),
    ("Delinquent", "115"),
    ("Delinquents", "91"),
    ("Dementia", "134"),
    ("Demon", "64"),
    ("Demons", "8"),
    ("Doujinshi", "119"),
    ("Drama", "9"),
    ("Dungeons", "135"),
    ("Ecchi", "12"),
    ("Emperor's daughter", "127"),
    ("Entertainment", "89"),
    ("Fan-Colored", "128"),
    ("Fantas", "80"),
    ("Fantasy", "13"),
    ("Fetish", "136"),
    ("Full Color", "75"),
    ("Game", "14"),
    ("Games", "163"),
    ("Gang", "122"),
    ("Gender Bender", "15"),
    ("Genderswap", "106"),
    ("Ghosts", "129"),
    ("Girls", "82"),
    ("Girls' Love", "69"),
    ("gore", "68"),
    ("gorre", "154"),
    ("Gyaru", "111"),
    ("Harem", "17"),
    ("Hentai", "112"),
    ("Hero", "99"),
    ("Historical", "18"),
    ("Horror", "19"),
    ("Imageset", "137"),
    ("Incest", "126"),
    ("Isekai", "20"),
    ("Josei", "21"),
    ("Josei(W)", "118"),
    ("Kids", "130"),
    ("Leveling", "164"),
    ("Loli", "150"),
    ("Lolicon", "73"),
    ("Long Strip", "76"),
    ("Mafia", "151"),
    ("Magi", "152"),
    ("Magic", "23"),
    ("Magical Girls", "116"),
    ("Martial Art", "101"),
    ("Martial Arts", "26"),
    ("Mature", "27"),
    ("Mecha", "28"),
    ("Medical", "29"),
    ("Military", "30"),
    ("Mirror", "110"),
    ("Modern", "159"),
    ("Monster Girls", "153"),
    ("Monsters", "96"),
    ("Murim", "79"),
    ("Music", "31"),
    ("Mystery", "32"),
    ("Necromancer", "160"),
    ("Ninja", "138"),
    ("Non-human", "139"),
    ("Office Workers", "103"),
    ("Official Colored", "156"),
    ("One-Shot", "84"),
    ("Oneshot", "147"),
    ("Overpowered", "161"),
    ("Parody", "140"),
    ("Pets", "162"),
    ("Philosophical", "102"),
    ("Police", "36"),
    ("Post-Apocalyptic", "104"),
    ("Project", "66"),
    ("Psychological", "37"),
    ("Regression", "70"),
    ("Reincarnation", "39"),
    ("Revenge", "65"),
    ("Reverse Harem", "71"),
    ("Reverse Isekai", "141"),
    ("Romance", "40"),
    ("Royalty", "142"),
    ("School", "41"),
    ("School life", "42"),
    ("Sci-fi", "44"),
    ("Seinen", "45"),
    ("Seinen(M)", "148"),
    ("Seinin", "123"),
    ("Sexual Violence", "85"),
    ("Shotacon", "46"),
    ("Shoujo", "47"),
    ("Shoujo Ai", "48"),
    ("Shoujo(G)", "121"),
    ("Shounen", "49"),
    ("Shounen Ai", "50"),
    ("Shounen(B)", "98"),
    ("Shounn", "165"),
    ("Showbiz", "143"),
    ("Slice of Life", "51"),
    ("Smut", "72"),
    ("Space", "144"),
    ("Sport", "52"),
    ("Sports", "53"),
    ("Super Power", "54"),
    ("Superhero", "93"),
    ("Supernatural", "55"),
    ("Supranatural", "95"),
    ("Survival", "63"),
    ("System", "88"),
    ("Thriller", "56"),
    ("Time Travel", "83"),
    ("Traditional Games", "145"),
    ("Tragedy", "57"),
    ("Transmigration", "131"),
    ("Vampire", "59"),
    ("Vampires", "107"),
    ("Video Games", "108"),
    ("Villainess", "100"),
    ("Violence", "157"),
    ("Virtual Reality", "109"),
    ("Web Comic", "77"),
    ("Webtoon", "90"),
    ("Webtoons", "60"),
    ("Wuxia", "81"),
    ("Xianxia", "124"),
    ("Xuanhuan", "120"),
    ("Yaoi", "155"),
    ("Yuri", "61"),
    ("Zombies", "86"),
];

static CHAPTER_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([0-9]+)(?:[._-]([0-9]+))?").ok());

static STATUS_ONGOING: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)ongoing").ok());
static STATUS_COMPLETED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)completed|finished|tamat").ok());
static STATUS_HIATUS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)hiatus|on.hold").ok());
static STATUS_CANCELLED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)cancelled|canceled").ok());
static STATUS_DROPPED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)dropped").ok());

#[derive(Deserialize)]
struct FilterResponse {
    data: Vec<MangaDto>,
    meta: MetaDto,
}

#[derive(Deserialize)]
struct MangaDto {
    title: String,
    slug: String,
    detail: Option<DetailDto>,
}

#[derive(Deserialize)]
struct DetailDto {
    description: Option<String>,
    status: Option<String>,
    author: Option<String>,
    artist: Option<String>,
}

#[derive(Deserialize)]
struct MetaDto {
    #[serde(rename = "current_page")]
    current_page: i32,
    #[serde(rename = "last_page")]
    last_page: i32,
}

pub struct NarasiNinja {
    info: SourceInfo,
    net: Net,
    csrf_token: Mutex<Option<String>>,
}

fn error(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn matches(regex: &LazyLock<Option<Regex>>, text: &str) -> bool {
    regex.as_ref().is_some_and(|regex| regex.is_match(text))
}

fn to_status(status: Option<&str>) -> i32 {
    let Some(status) = status else {
        return 0;
    };
    if matches(&STATUS_ONGOING, status) {
        1
    } else if matches(&STATUS_COMPLETED, status) {
        2
    } else if matches(&STATUS_HIATUS, status) {
        6
    } else if matches(&STATUS_CANCELLED, status) {
        5
    } else if matches(&STATUS_DROPPED, status) {
        7
    } else {
        0
    }
}

fn clean_credit(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "-")
        .map(str::to_owned)
}

fn parse_chapter_number(raw: &str) -> f32 {
    let Some(regex) = CHAPTER_NUMBER.as_ref() else {
        return -1.0;
    };
    let Some(captures) = regex.captures(raw.trim()) else {
        return -1.0;
    };
    let Some(major) = captures
        .get(1)
        .and_then(|major| major.as_str().parse::<i64>().ok())
    else {
        return -1.0;
    };
    match captures.get(2) {
        Some(minor) => format!("{major}.{}", minor.as_str())
            .parse::<f32>()
            .unwrap_or(-1.0),
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "chapter numbers are small"
        )]
        None => major as f32,
    }
}

fn parse_chapter_number_f64(raw: &str) -> Option<f64> {
    let regex = CHAPTER_NUMBER.as_ref()?;
    let captures = regex.captures(raw.trim())?;
    let major = captures.get(1)?.as_str().parse::<i64>().ok()?;
    match captures.get(2) {
        Some(minor) => format!("{major}.{}", minor.as_str()).parse::<f64>().ok(),
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "chapter numbers are small"
        )]
        None => Some(major as f64),
    }
}

fn parse_chapter_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text, "%B %d, %Y") else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(7 * 60 * 60) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| zone.from_local_datetime(&time).single())
        .map_or(0, |date| date.timestamp_millis())
}

fn selected(changes: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let index = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn checked_genres(changes: &[FilterChange]) -> Vec<String> {
    let mut genres = Vec::new();
    for change in changes {
        if change.position != 4 {
            continue;
        }
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state != Some(true) {
            continue;
        }
        if let Some((_, value)) = usize::try_from(inner.position)
            .ok()
            .and_then(|index| GENRES.get(index))
        {
            genres.push((*value).to_owned());
        }
    }
    genres
}

fn form_body(query: &str, status: &str, kind: &str, order: &str, genres: &[String]) -> Vec<u8> {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("search", query);
    serializer.append_pair("status", status);
    serializer.append_pair("type", kind);
    serializer.append_pair("order", order);
    for genre in genres {
        serializer.append_pair("genre[]", genre);
    }
    serializer.finish().into_bytes()
}

fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let rows = parse_selector(".infotable tr")?;
    for row in doc.select(&rows) {
        if jsoup_text(row).contains(label) {
            let cells = parse_selector("td:last-child")?;
            return Ok(row.select(&cells).next().map(jsoup_text));
        }
    }
    Ok(None)
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        let detail = self.detail.as_ref();
        SManga {
            url: format!("/komik/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: Some(format!(
                "{BASE_URL}/storage/comic/image-bg/{}.jpg",
                self.slug
            )),
            description: detail.and_then(|detail| detail.description.clone()),
            status: detail.map_or(0, |detail| to_status(detail.status.as_deref())),
            author: detail.and_then(|detail| clean_credit(detail.author.as_deref())),
            artist: detail.and_then(|detail| clean_credit(detail.artist.as_deref())),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl NarasiNinja {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "NarasiNinja".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("NarasiNinja ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            csrf_token: Mutex::new(None),
        }
    }

    async fn csrf_token(&self) -> Result<String, SourceError> {
        if let Ok(guard) = self.csrf_token.lock()
            && let Some(token) = guard.clone()
        {
            return Ok(token);
        }
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/komik")))
            .await?
            .success()?;
        let doc = Html::parse_document(&String::from_utf8_lossy(&response.body));
        let selector = parse_selector("meta[name='csrf-token']")?;
        let token = doc
            .select(&selector)
            .next()
            .and_then(|meta| meta.attr("content"))
            .map(str::to_owned)
            .ok_or_else(|| error("CSRF token tidak ditemukan"))?;
        if let Ok(mut guard) = self.csrf_token.lock() {
            *guard = Some(token.clone());
        }
        Ok(token)
    }

    async fn post_filter(&self, page: i32, body: Vec<u8>) -> Result<FilterResponse, SourceError> {
        let url = format!("{BASE_URL}/komik/filter?page={page}");
        let mut response = self.post_once(&url, &body).await?;
        if response.code == 419 {
            if let Ok(mut guard) = self.csrf_token.lock() {
                *guard = None;
            }
            response = self.post_once(&url, &body).await?;
        }
        if !(200..300).contains(&response.code) {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("filter: {error}")))
    }

    async fn post_once(&self, url: &str, body: &[u8]) -> Result<ext_common::Response, SourceError> {
        let token = self.csrf_token().await?;
        let request = Request::post(url.to_owned(), body.to_vec())
            .header("X-CSRF-TOKEN", token)
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Referer", format!("{BASE_URL}/komik"));
        self.net.send(request).await
    }

    async fn fetch_document(&self, url: &str) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&String::from_utf8_lossy(
            &response.body,
        )))
    }

    fn parse_mangas(result: &FilterResponse) -> MangasPage {
        MangasPage {
            mangas: result.data.iter().map(MangaDto::to_smanga).collect(),
            has_next_page: result.meta.current_page < result.meta.last_page,
        }
    }

    fn parse_details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
        let title =
            text_of(doc, "h1.entry-title")?.ok_or_else(|| error("Judul komik tidak ditemukan"))?;
        let thumbnail_url = {
            let selector = parse_selector(".thumb img")?;
            doc.select(&selector)
                .next()
                .and_then(|image| abs_attr(image, "src"))
        };
        let description = text_of(doc, ".entry-content.entry-content-single p")?;
        let status = info_value(doc, "Status")?.map_or(0, |text| to_status(Some(&text)));
        let genre_selector = parse_selector(".seriestugenre a")?;
        let genre = doc
            .select(&genre_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let author = info_value(doc, "Author")?;
        let artist = info_value(doc, "Artist")?;
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title),
            thumbnail_url,
            description,
            status,
            genre: Some(genre),
            author: clean_credit(author.as_deref()),
            artist: clean_credit(artist.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        })
    }

    fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let rows = parse_selector("#chapterlist li, .eplister li")?;
        let links = parse_selector("a")?;
        let names = parse_selector(".chapternum")?;
        let dates = parse_selector(".chapterdate")?;
        let mut chapters: Vec<SChapter> = Vec::new();
        for row in doc.select(&rows) {
            let Some(link) = row.select(&links).next() else {
                continue;
            };
            let name = row
                .select(&names)
                .next()
                .map(jsoup_text)
                .filter(|name| !name.is_empty())
                .or_else(|| {
                    let text = jsoup_text(link);
                    (!text.is_empty()).then_some(text)
                });
            let Some(name) = name else {
                continue;
            };
            let date = row.select(&dates).next().map(jsoup_text);
            let number_source = row
                .attr("data-num")
                .filter(|value| !value.is_empty())
                .map_or_else(
                    || {
                        name.rsplit_once(' ')
                            .map_or_else(|| name.clone(), |(_, last)| last.to_owned())
                    },
                    str::to_owned,
                );
            let raw_number = parse_chapter_number_f64(&number_source);
            let chapter = SChapter {
                url: abs_path(base, link, "href").unwrap_or_default(),
                name,
                date_upload: parse_chapter_date(date.as_deref()),
                chapter_number: parse_chapter_number(&number_source),
                number: raw_number.map(ext_common::metadata::chapter_number_string),
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            };
            if !chapters.iter().any(|existing| existing.url == chapter.url) {
                chapters.push(chapter);
            }
        }
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        Ok(chapters)
    }

    async fn manga_by_url(&self, url: &Url) -> Option<SManga> {
        let base = Url::parse(BASE_URL).ok()?;
        let host = url.host_str()?.trim_start_matches("www.");
        let base_host = base.host_str()?.trim_start_matches("www.");
        if !host.eq_ignore_ascii_case(base_host) {
            return None;
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        let index = segments.iter().position(|segment| *segment == "komik")?;
        let slug = segments.get(index + 1).filter(|slug| !slug.is_empty())?;
        let manga = SManga {
            url: format!("/komik/{slug}"),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        };
        self.manga_update(manga, Vec::new(), true, false)
            .await
            .ok()
            .map(|update| update.manga)
    }
}

fn text_of(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(doc.select(&selector).next().map(jsoup_text))
}

fn abs_attr(element: ElementRef<'_>, attribute: &str) -> Option<String> {
    let value = element.attr(attribute)?.trim();
    if value.is_empty() {
        return None;
    }
    Url::parse(BASE_URL)
        .ok()?
        .join(value)
        .ok()
        .map(|url| url.to_string())
}

fn abs_path(base: &Url, element: ElementRef<'_>, attribute: &str) -> Option<String> {
    let value = element.attr(attribute)?.trim();
    if value.is_empty() {
        return None;
    }
    base.join(value).ok().map(|url| url.path().to_owned())
}

#[async_trait]
impl Source for NarasiNinja {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Order".to_owned(),
                values: ORDERS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Group {
                name: "Genre".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ])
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
        let body = form_body("", "", "", "update", &[]);
        let result = self.post_filter(page, body).await?;
        Ok(Self::parse_mangas(&result))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.manga_by_url(&url).await.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let order = selected(filters, 0, ORDERS);
        let status = selected(filters, 1, STATUSES);
        let kind = selected(filters, 2, TYPES);
        let genres = checked_genres(filters);
        let body = form_body(query, &status, &kind, &order, &genres);
        let result = self.post_filter(page, body).await?;
        Ok(Self::parse_mangas(&result))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let doc = self.fetch_document(&url).await?;
        let details = Self::parse_details(&doc, &manga)?;
        let base = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        let chapters = Self::parse_chapters(&doc, &base)?;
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}{}", chapter.url);
        let doc = self.fetch_document(&url).await?;
        let selector = parse_selector("#readerarea img.ts-main-image, #readerarea img")?;
        let mut urls: Vec<String> = Vec::new();
        for image in doc.select(&selector) {
            let source = image
                .attr("src")
                .filter(|value| !value.is_empty())
                .or_else(|| image.attr("data-src").filter(|value| !value.is_empty()));
            if let Some(source) = source
                && !urls.iter().any(|url| url == source)
            {
                urls.push(source.to_owned());
            }
        }
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| error("missing image url"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(response.into_fetched())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_chapter_numbers_from_attributes_or_names() {
        assert_eq!(parse_chapter_number("5"), 5.0);
        assert_eq!(parse_chapter_number("12.5"), 12.5);
        assert_eq!(parse_chapter_number("Chapter 3"), 3.0);
        assert_eq!(parse_chapter_number("1-2"), 1.2);
        assert_eq!(parse_chapter_number("extra"), -1.0);
    }

    #[test]
    fn parses_chapter_dates_in_jakarta() {
        assert_eq!(
            parse_chapter_date(Some("November 26, 2026")),
            1_795_626_000_000
        );
        assert_eq!(
            parse_chapter_date(Some("December 7, 2026")),
            1_796_576_400_000
        );
        assert_eq!(parse_chapter_date(Some("  ")), 0);
        assert_eq!(parse_chapter_date(Some("26/11/2026")), 0);
    }

    #[test]
    fn maps_status_words() {
        assert_eq!(to_status(Some("Ongoing")), 1);
        assert_eq!(to_status(Some("Tamat")), 2);
        assert_eq!(to_status(Some("On Hold")), 6);
        assert_eq!(to_status(Some("Dropped")), 7);
        assert_eq!(to_status(Some("?")), 0);
        assert_eq!(to_status(None), 0);
    }

    #[test]
    fn builds_form_bodies_in_kotlin_order() {
        assert_eq!(
            form_body("", "", "", "update", &[]),
            b"search=&status=&type=&order=update"
        );
        assert_eq!(
            form_body(
                "love",
                "ongoing",
                "manga",
                "added",
                &["2".to_owned(), "9".to_owned()]
            ),
            b"search=love&status=ongoing&type=manga&order=added&genre%5B%5D=2&genre%5B%5D=9"
        );
    }

    #[test]
    fn reads_selected_values_and_checked_genres() {
        let order = FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        };
        assert_eq!(selected(&[order], 0, ORDERS), "title");
        assert_eq!(selected(&[], 1, STATUSES), "");
        let genre = FilterChange {
            position: 4,
            group_change: Some(Box::new(FilterChange {
                position: 1,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(checked_genres(&[genre]), vec!["2".to_owned()]);
    }

    #[test]
    fn strips_www_and_credits() {
        assert_eq!(clean_credit(Some(" - ")), None);
        assert_eq!(clean_credit(Some("Rayasi")), Some("Rayasi".to_owned()));
        assert_eq!(
            "www.narasininja.net".trim_start_matches("www."),
            "narasininja.net"
        );
    }
}

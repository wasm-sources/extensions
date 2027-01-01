#[cfg(target_arch = "wasm32")]
mod wasm;

mod messages;
use base64::{Engine, engine::general_purpose::STANDARD};
use ext_common::api::{ChapterThumbnail, ContentAccess, ContentRating, ReadingMode};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://global.toomics.com";
const SOURCE_NAME: &str = "Toomics";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

static UNICODE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\\u([0-9A-Fa-f]{4})|\\U([0-9A-Fa-f]{8})").ok());
static ESCAPE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(\\n)|(\\r)|(\\)").ok());

const MONTHS_EN: &[&str] = &[
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const MONTHS_ES: &[&str] = &[
    "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic",
];
const MONTHS_IT: &[&str] = &[
    "gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic",
];
const MONTHS_DE: &[&str] = &[
    "jan.", "feb.", "märz", "apr.", "mai", "juni", "juli", "aug.", "sept.", "okt.", "nov.", "dez.",
];
const MONTHS_PT: &[&str] = &[
    "jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.", "dez.",
];

#[derive(Deserialize)]
struct SearchDto {
    webtoon: SearchHtml,
}

#[derive(Deserialize)]
struct SearchHtml {
    #[serde(rename = "sHtml")]
    html: String,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(rename = "searchResult")]
    result: SearchResult,
}
#[derive(Deserialize)]
struct SearchResult {
    hits: Hits,
}
#[derive(Deserialize)]
struct Hits {
    total: Total,
    hits: Vec<Hit>,
}
#[derive(Deserialize)]
struct Total {
    value: i32,
}
#[derive(Deserialize)]
struct Hit {
    #[serde(rename = "_source")]
    series: Series,
}
#[derive(Deserialize)]
struct Series {
    toon_idx: i64,
    title: String,
    image: Cover,
}
#[derive(Deserialize)]
struct Cover {
    adult_thumbnail: Option<String>,
    general_thumbnail: Option<String>,
}

const SOURCE_IDS: &[(&str, i64)] = &[
    ("de", 4_230_797_637_510_582_729),
    ("en", 7_004_582_542_854_505_662),
    ("es", 4_863_693_274_136_077_953),
    ("es-419", 7_362_369_816_539_610_504),
    ("fr", 2_289_891_939_341_407_590),
    ("it", 7_652_402_685_655_897_221),
    ("pt-BR", 4_488_498_756_724_948_818),
    ("zh-Hans", 2_191_753_978_421_234_924),
    ("zh-Hant", 371_640_888_113_435_809),
    ("ja", 7_668_741_560_632_802_530),
    ("ko", 1_505_271_077_777_572_704),
    ("th", 3_677_217_552_690_782_373),
];

pub struct ToomicsGlobal {
    info: SourceInfo,
    net: Net,
    show_locked: AtomicBool,
}

impl ToomicsGlobal {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = SOURCE_IDS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(371_640_888_113_435_809, |(_, id)| *id);
        Self {
            info: SourceInfo {
                id,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_locked: AtomicBool::new(false),
        }
    }

    fn site_lang(&self) -> &str {
        match self.info.lang.as_str() {
            "zh-Hans" => "sc",
            "zh-Hant" => "tc",
            "ko" => "kr",
            "es" | "es-419" => "esp",
            "pt-BR" => "por",
            other => other,
        }
    }

    fn request(&self, url: &str) -> Request {
        Request::get(url)
            .header("Referer", format!("{BASE_URL}/{}", self.site_lang()))
            .header("User-Agent", USER_AGENT)
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(self.request(url)).await?.success()
    }

    async fn document(&self, path: &str) -> Result<Response, SourceError> {
        let response = self.get(&format!("{BASE_URL}{path}")).await?;
        if !has_element(
            &Html::parse_document(&response.text()),
            r#"a[onclick*="setFamilyMode('N'"]"#,
        ) {
            return Ok(response);
        }
        let mut url = Url::parse(&format!(
            "{BASE_URL}/{}/index/set_display/",
            self.site_lang()
        ))
        .map_err(|e| SourceError::Other(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("display", "A")
            .append_pair("return", path);
        self.get(url.as_str()).await
    }

    async fn manga_list(&self, path: &str) -> Result<MangasPage, SourceError> {
        let response = self
            .document(&format!("/{}/webtoon/{path}", self.site_lang()))
            .await?;
        let doc = Html::parse_document(&response.text());
        let base = page_base(&response)?;
        Ok(MangasPage {
            mangas: parse_manga_list(&doc, &base, self.site_lang())?,
            has_next_page: false,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }
}

#[async_trait]
impl Source for ToomicsGlobal {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: messages::filter_hint(&self.info.lang).into(),
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let text = messages::localized(&self.info.lang);
        Ok(vec![Preference::SwitchPreference {
            key: Some("pref_show_locked".into()),
            title: Some(text.title.into()),
            summary: Some(text.summary.into()),
            visible: true,
            enabled: true,
            current_value: Some(self.show_locked.load(Ordering::Relaxed)),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(show) = value
        {
            self.show_locked.store(show, Ordering::Relaxed);
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("ranking").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("new_comics").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.is_empty() {
            return self.popular(page).await;
        }
        let lang = self.site_lang();
        let mut url = Url::parse(&format!("{BASE_URL}/{lang}/webtoon/get_search_data_v2"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("keyword", query)
            .append_pair("page", &page.to_string());
        let request = self
            .request(url.as_str())
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        if let Ok(dto) = serde_json::from_slice::<SearchResponse>(&response.body) {
            let hits = dto.result.hits;
            let mangas = hits
                .hits
                .into_iter()
                .map(|hit| {
                    let series = hit.series;
                    let image = series.image;
                    SManga {
                        url: format!("/{lang}/webtoon/episode/toon/{}/search/Y", series.toon_idx),
                        title: Some(series.title),
                        thumbnail_url: image
                            .adult_thumbnail
                            .into_iter()
                            .chain(image.general_thumbnail)
                            .find(|url| {
                                !std::path::Path::new(url)
                                    .extension()
                                    .is_some_and(|ext| ext.eq_ignore_ascii_case("webm"))
                            }),
                        ..SManga::default()
                    }
                })
                .collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: page.saturating_mul(20) < hits.total.value,
            });
        }
        let dto: SearchDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let html = clear_html(&dto.webtoon.html);
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_fragment(&html);
        Ok(MangasPage {
            mangas: parse_search_results(&doc, &base, self.site_lang())?,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let response = self.get(&url).await?;
        let doc = Html::parse_document(&response.text());
        let header = detail_header(&doc)?;
        let title = first_in(header, "h2")
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("Could not find manga title".to_owned()))?;
        manga.title = Some(title);
        let creators: Vec<String> = select_text(header, "a[href*='searchtype=author']");
        manga.author = creators.first().cloned();
        manga.artist = creators.last().cloned();
        manga.status = if has_element(&doc, "#all-step1 h1 span") {
            1
        } else {
            2
        };
        manga.reading_mode = Some(ReadingMode::LongStrip);
        manga.content_rating =
            first_in(header, "a[data-toon-adult-yn=Y]").map(|_| ContentRating::Adults);
        let base = page_base(&response)?;
        manga.banner = header
            .select(&selector("img.object-cover")?)
            .last()
            .map(|img| abs_url(&base, img, "src"));
        let genres: Vec<String> = first_in(header, "h2 + div li:nth-child(2)")
            .map(jsoup_text)
            .map_or_else(Vec::new, |text| {
                text.split('·').map(|part| part.trim().to_owned()).collect()
            });
        let tags = attribute_values(header, "a[data-tag-name]", "data-tag-name");
        manga.genre = join_distinct(genres.into_iter().chain(tags));
        manga.genres = manga.effective_genres();
        manga.description = first_in(header, ".break-noraml.text-xs")
            .map(jsoup_text)
            .filter(|t| !t.is_empty())
            .map(|t| ext_common::markdown::escape_markdown(&t));
        manga.thumbnail_url = first(&doc, "head meta[property='og:image']")
            .and_then(|meta| meta.attr("content"))
            .map(str::to_owned);
        manga.initialized = true;
        let mut chapters = parse_chapter_list(
            &doc,
            &self.info.lang,
            self.site_lang(),
            self.show_locked.load(Ordering::Relaxed),
            &base,
        )?;
        chapters.reverse();
        Ok(MangaUpdate {
            manga,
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
        let messages = messages::localized(&self.info.lang);
        if chapter
            .memo
            .get("locked")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        {
            return Err(SourceError::Other(messages.locked.into()));
        }
        if chapter
            .memo
            .get("pass")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        {
            let id = chapter
                .url
                .rsplit('/')
                .next()
                .and_then(|v| v.parse::<i64>().ok())
                .ok_or(SourceError::NotFound)?;
            let response = self
                .net
                .send(
                    self.request(&format!(
                        "{BASE_URL}/{}/webtoon/episode/toon/{id}/search/Y",
                        self.site_lang()
                    ))
                    .header("Cache-Control", "no-cache"),
                )
                .await?
                .success()?;
            let available = Html::parse_document(&response.text())
                .select(&selector("a.js-episode-link")?)
                .filter_map(|a| a.attr("onclick"))
                .any(|s| s.contains("location.href=") && s.contains(&chapter.url));
            if !available {
                return Err(SourceError::Other(messages.locked.into()));
            }
        }
        let response = self.document(&chapter.url).await?;
        let doc = Html::parse_document(&response.text());
        if has_element(&doc, "div.section_age_verif") {
            return Err(SourceError::Other(messages.age.into()));
        }
        let base = page_base(&response)?;
        let pages: Vec<_> = doc
            .select(&selector("div[id^=load_image_] img[data-src]")?)
            .enumerate()
            .map(|(i, img)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "data-src")),
                music_key: None,
            })
            .collect();
        if pages.is_empty() {
            return Err(SourceError::Other(messages.locked.into()));
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let request = self.request(&url);
        let fetched = self.net.send(request).await?.success()?.into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn first_in<'a>(root: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
    let sel = selector(css).ok()?;
    root.select(&sel).next()
}

fn first<'a>(doc: &'a Html, css: &str) -> Option<ElementRef<'a>> {
    let sel = selector(css).ok()?;
    doc.select(&sel).next()
}

fn select_text(root: ElementRef<'_>, css: &str) -> Vec<String> {
    let Ok(sel) = Selector::parse(css) else {
        return Vec::new();
    };
    root.select(&sel).map(jsoup_text).collect()
}

fn attribute_values(root: ElementRef<'_>, css: &str, attr: &str) -> Vec<String> {
    let Ok(sel) = Selector::parse(css) else {
        return Vec::new();
    };
    root.select(&sel)
        .filter_map(|element| element.attr(attr).map(str::to_owned))
        .collect()
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    use scraper::Node;
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(tag) if tag.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn page_base(response: &Response) -> Result<Url, SourceError> {
    Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid url {}: {error}", response.url)))
}

fn parse_manga_list(doc: &Html, base: &Url, lang: &str) -> Result<Vec<SManga>, SourceError> {
    let cards = selector("li > div.visual a[href^=\"/\"]")?;
    let images = selector("img")?;
    let titles = selector("h4.title")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        if card.select(&images).next().is_none() {
            continue;
        }
        let Some(title_element) = card.select(&titles).next() else {
            continue;
        };
        let thumbnail = card.select(&images).next().map(|img| image_url(base, img));
        let href = abs_url(base, card, "href");
        let Some(id) = href.rsplit('/').next().and_then(|v| v.parse::<i64>().ok()) else {
            continue;
        };
        mangas.push(SManga {
            url: format!("/{lang}/webtoon/episode/toon/{id}/search/Y"),
            title: Some(own_text(title_element)),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_search_results(
    doc: &Html,
    base: &Url,
    site_lang: &str,
) -> Result<Vec<SManga>, SourceError> {
    let items = selector("#search-list-items li")?;
    let strongs = selector("strong")?;
    let anchors = selector("a.relative")?;
    let images = selector("img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&items) {
        let Some(title) = item.select(&strongs).next().map(jsoup_text) else {
            continue;
        };
        let Some(anchor) = item.select(&anchors).next() else {
            continue;
        };
        let thumbnail = item
            .select(&images)
            .next()
            .map(|image| abs_url(base, image, "src"));
        let href = anchor.attr("href").unwrap_or_default();
        let href = href
            .split_once("Base.setFamilyMode('N', '")
            .map_or(href, |(_, rest)| rest);
        let href = href.split('\'').next().unwrap_or(href);
        let decoded = percent_decode(href);
        let full = if decoded.to_lowercase().contains(&BASE_URL.to_lowercase()) {
            decoded
        } else {
            format!("{BASE_URL}{decoded}")
        };
        let Ok(url) = Url::parse(&full) else {
            continue;
        };
        let Some(toon) = url
            .query_pairs()
            .find(|(key, _)| key == "toon")
            .map(|(_, value)| value.into_owned())
        else {
            continue;
        };
        mangas.push(SManga {
            url: format!("/{site_lang}/webtoon/episode/toon/{toon}/search/Y"),
            title: Some(title),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn detail_header(doc: &Html) -> Result<ElementRef<'_>, SourceError> {
    let sections = selector("#glo_contents section.relative")?;
    let image = selector("img[src*=thumb]")?;
    doc.select(&sections)
        .find(|section| section.select(&image).next().is_some())
        .ok_or_else(|| SourceError::Other("Could not find manga details header".to_owned()))
}

fn image_url(base: &Url, img: ElementRef<'_>) -> String {
    abs_url(
        base,
        img,
        if img.attr("data-original").is_some() {
            "data-original"
        } else {
            "src"
        },
    )
}

fn decoded(link: ElementRef<'_>, key: &str) -> Result<String, SourceError> {
    link.attr(key)
        .and_then(|v| STANDARD.decode(v).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| SourceError::Other(format!("Missing or invalid {key}")))
}

fn parse_chapter_list(
    doc: &Html,
    lang: &str,
    site: &str,
    show_locked: bool,
    base: &Url,
) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for item in doc.select(&selector("li.normal_ep")?) {
        let link = first_in(item, "a.js-episode-link").ok_or(SourceError::NotFound)?;
        let locked = !link
            .attr("onclick")
            .is_some_and(|v| v.contains("location.href="));
        if locked && !show_locked {
            continue;
        }
        let label = first_in(item, "div.cell-num").map_or_else(String::new, jsoup_text);
        let title = first_in(item, "div.cell-title strong").map_or_else(String::new, own_text);
        let number = decoded(link, "data-v")?;
        let code = decoded(link, "data-c")?;
        let series = decoded(link, "data-e")?;
        let date = first_in(item, "div.cell-time time").map_or_else(String::new, jsoup_text);
        let mut memo = serde_json::Map::new();
        memo.insert("locked".into(), locked.into());
        memo.insert(
            "pass".into(),
            first_in(item, "[data-event-countdown-end-date]")
                .is_some()
                .into(),
        );
        chapters.push(SChapter {
            url: format!("/{site}/webtoon/detail/code/{code}/ep/{number}/toon/{series}"),
            name: if label.is_empty() {
                title
            } else {
                format!("{label} - {title}")
            },
            chapter_number: number
                .parse()
                .map_err(|_error| SourceError::Other("Invalid episode number".into()))?,
            number: Some(number),
            scanlator: Some("Toomics".into()),
            scanlators: vec!["Toomics".into()],
            date_upload: episode_date(lang, &date),
            memo,
            thumbnail: first_in(item, "div.thumb img").map(|i| ChapterThumbnail {
                url: image_url(base, i),
                aspect_ratio: 5.0 / 3.0,
            }),
            content_access: if locked {
                ContentAccess::Locked
            } else if first_in(item, ".coin-type1").is_some() {
                ContentAccess::Open
            } else {
                ContentAccess::Unlocked
            },
            note: if locked {
                item.select(&selector("div.cell-coin :not(em)")?)
                    .last()
                    .map(own_text)
            } else {
                None
            },
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn episode_date(lang: &str, text: &str) -> i64 {
    let parts = match lang {
        "de" => day_dot_month_year(
            text,
            &[
                "jan", "feb", "mär", "apr", "mai", "jun", "jul", "aug", "sep", "okt", "nov", "dez",
            ],
        ),
        "fr" => day_month_dot_year(
            text,
            &[
                "jan", "fév", "mars", "avr", "mai", "juin", "juil", "août", "sept", "oct", "nov",
                "déc",
            ],
        ),
        "pt-BR" => day_de_month_de_year(
            text,
            &[
                "jan", "fev", "mar", "abr", "maio", "jun", "jul", "ago", "set", "out", "nov", "dez",
            ],
        ),
        "es" | "es-419" => day_month_comma_year(
            text,
            &[
                "en", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
            ],
        ),
        "ja" | "th" => numeric_date(text),
        _ => None,
    };
    parts
        .and_then(|(y, m, d)| Local.with_ymd_and_hms(y, m, d, 0, 0, 0).earliest())
        .map_or_else(|| parse_date(lang, text), |t| t.timestamp_millis())
}

fn has_element(doc: &Html, css: &str) -> bool {
    let Ok(sel) = Selector::parse(css) else {
        return false;
    };
    doc.select(&sel).next().is_some()
}

fn join_distinct(values: impl Iterator<Item = String>) -> Option<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_owned()) {
            continue;
        }
        out.push(trimmed.to_owned());
    }
    (!out.is_empty()).then(|| out.join(", "))
}

fn clear_html(html: &str) -> String {
    let unicode = UNICODE_RE.as_ref().map_or_else(
        || html.to_owned(),
        |pattern| {
            pattern
                .replace_all(html, |captures: &regex::Captures<'_>| {
                    let hex = captures
                        .get(1)
                        .or_else(|| captures.get(2))
                        .map_or("", |value| value.as_str());
                    u32::from_str_radix(hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map_or_else(String::new, |c| c.to_string())
                })
                .into_owned()
        },
    );
    let Some(pattern) = ESCAPE_RE.as_ref() else {
        return unicode;
    };
    pattern.replace_all(&unicode, "").into_owned()
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'%' if index + 2 < bytes.len() => {
                if let Some(hex) = value.get(index + 1..index + 3)
                    && let Ok(decoded) = u8::from_str_radix(hex, 16)
                {
                    out.push(decoded);
                    index += 3;
                } else {
                    out.push(b'%');
                    index += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_date(lang: &str, text: &str) -> i64 {
    let Some((year, month, day)) = date_parts(lang, text.trim()) else {
        return 0;
    };
    Local
        .with_ymd_and_hms(year, month, day, 0, 0, 0)
        .earliest()
        .map_or(0, |time| time.timestamp_millis())
}

fn date_parts(lang: &str, text: &str) -> Option<(i32, u32, u32)> {
    match lang {
        "zh-Hans" | "zh-Hant" => numeric_date(text),
        "de" => day_dot_month_year(text, MONTHS_DE),
        "fr" => day_month_dot_year(text, MONTHS_EN),
        "pt-BR" => day_de_month_de_year(text, MONTHS_PT),
        "es" | "es-419" => day_month_comma_year(text, MONTHS_ES),
        "it" => day_month_comma_year(text, MONTHS_IT),
        _ => month_day_comma_year(text, MONTHS_EN),
    }
}

fn numeric_date(text: &str) -> Option<(i32, u32, u32)> {
    let mut parts = text.split('.');
    let year = parts.next()?.parse::<i32>().ok()?;
    let month = parts.next()?.parse::<u32>().ok()?;
    let day = parts.next()?.parse::<u32>().ok()?;
    validate(year, month, day)
}

fn month_number(name: &str, months: &[&str]) -> Option<u32> {
    let lower = name.to_lowercase();
    let index = months.iter().position(|month| *month == lower)?;
    u32::try_from(index + 1).ok()
}

fn day_month_comma_year(text: &str, months: &[&str]) -> Option<(i32, u32, u32)> {
    let (left, year) = text.split_once(", ")?;
    let (day, month) = left.split_once(' ')?;
    validate(
        year.parse().ok()?,
        month_number(month, months)?,
        day.parse().ok()?,
    )
}

fn month_day_comma_year(text: &str, months: &[&str]) -> Option<(i32, u32, u32)> {
    let (left, year) = text.split_once(", ")?;
    let (month, day) = left.split_once(' ')?;
    validate(
        year.parse().ok()?,
        month_number(month, months)?,
        day.parse().ok()?,
    )
}

fn day_dot_month_year(text: &str, months: &[&str]) -> Option<(i32, u32, u32)> {
    let (day, rest) = text.split_once(' ')?;
    let (month, year) = rest.split_once(' ')?;
    validate(
        year.parse().ok()?,
        month_number(month, months)?,
        day.strip_suffix('.')?.parse().ok()?,
    )
}

fn day_month_dot_year(text: &str, months: &[&str]) -> Option<(i32, u32, u32)> {
    let (day, rest) = text.split_once(' ')?;
    let (month, year) = rest.rsplit_once(' ')?;
    validate(
        year.parse().ok()?,
        month_number(month.strip_suffix('.')?, months)?,
        day.parse().ok()?,
    )
}

fn day_de_month_de_year(text: &str, months: &[&str]) -> Option<(i32, u32, u32)> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() != 5 || *parts.get(1)? != "de" || *parts.get(3)? != "de" {
        return None;
    }
    validate(
        parts.get(4)?.parse().ok()?,
        month_number(parts.get(2)?, months)?,
        parts.first()?.parse().ok()?,
    )
}

fn validate(year: i32, month: u32, day: u32) -> Option<(i32, u32, u32)> {
    NaiveDate::from_ymd_opt(year, month, day)?;
    Some((year, month, day))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_midnight(year: i32, month: u32, day: u32) -> i64 {
        Local
            .with_ymd_and_hms(year, month, day, 0, 0, 0)
            .earliest()
            .map_or(0, |time| time.timestamp_millis())
    }

    #[test]
    fn each_language_parses_its_pattern() {
        assert_eq!(
            parse_date("en", "Jun 30, 2018"),
            local_midnight(2018, 6, 30)
        );
        assert_eq!(
            parse_date("es", "27 Dic, 2019"),
            local_midnight(2019, 12, 27)
        );
        assert_eq!(
            parse_date("it", "23 Feb, 2026"),
            local_midnight(2026, 2, 23)
        );
        assert_eq!(
            parse_date("zh-Hans", "2023.03.28"),
            local_midnight(2023, 3, 28)
        );
    }

    #[test]
    fn patterns_with_unmatched_month_names_fall_back_to_zero() {
        assert_eq!(parse_date("de", "9. Jul 2025"), 0);
        assert_eq!(parse_date("fr", "5 Sept. 2019"), 0);
        assert_eq!(parse_date("pt-BR", "4 de Jan de 2020"), 0);
        assert_eq!(parse_date("en", "nonsense"), 0);
    }

    #[test]
    fn german_and_french_dates_parse_with_their_own_months() {
        assert_eq!(parse_date("de", "9. Juli 2025"), local_midnight(2025, 7, 9));
        assert_eq!(parse_date("fr", "5 Sep. 2019"), local_midnight(2019, 9, 5));
        assert_eq!(
            parse_date("pt-BR", "4 de jan. de 2020"),
            local_midnight(2020, 1, 4)
        );
    }

    #[test]
    fn text_is_normalized_and_own_text_skips_children() {
        let doc = Html::parse_fragment(r#"<h4 class="title">A <span>x</span> B</h4>"#);
        let sel = selector("h4").expect("selector");
        let element = doc.select(&sel).next().expect("element");
        assert_eq!(jsoup_text(element), "A x B");
        assert_eq!(own_text(element), "A B");
    }

    #[test]
    fn escapes_are_cleared_from_the_search_html() {
        assert_eq!(clear_html(r"a\nb\u0041c\d"), "abAcd");
    }
}

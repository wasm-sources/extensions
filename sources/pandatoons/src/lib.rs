mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::Builder as MarkdownBuilder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://pandatoons.com";
const SITE_HOST: &str = "pandatoons.com";
const SOURCE_ID: i64 = 5_549_546_483_135_185_817;
const RATINGS: [&str; 4] = ["0", "1", "2", "3"];
const KOREA_OFFSET_SECS: i32 = 9 * 3600;

const SORTS: [(&str, Option<&str>); 4] = [
    ("실시간 랭킹", Some("ranking")),
    ("최근 업데이트", Some("updated")),
    ("인기작", Some("popular")),
    ("새로 추가됨", Some("new")),
];

const RATING_OPTIONS: [(&str, Option<&str>); 2] = [("일반", None), ("성인", Some("adult"))];

const GENRES: [(&str, Option<&str>); 17] = [
    ("전체", None),
    ("액션", Some("1")),
    ("모험", Some("2")),
    ("코미디", Some("3")),
    ("드라마", Some("4")),
    ("판타지", Some("5")),
    ("역사", Some("13")),
    ("공포", Some("6")),
    ("무협", Some("15")),
    ("성인", Some("16")),
    ("미스터리", Some("7")),
    ("심리", Some("14")),
    ("로맨스", Some("8")),
    ("SF", Some("9")),
    ("일상", Some("10")),
    ("스포츠", Some("11")),
    ("스릴러", Some("12")),
];

const STATUSES: [(&str, Option<&str>); 6] = [
    ("전체", None),
    ("연재중", Some("0")),
    ("완결", Some("1")),
    ("휴재", Some("2")),
    ("중단", Some("3")),
    ("공개 예정", Some("4")),
];

static READER_PAGES: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"READER_PAGES\s*=\s*(\[.*?])\s*;").ok());

pub struct PandaToons {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn el_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|node| match node.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    let raw = element.attr(attr)?.trim();
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok().map(String::from)
}

fn without_domain(base: &Url, element: ElementRef<'_>) -> String {
    let Some(resolved) = abs_url(base, element, "href") else {
        return String::new();
    };
    Url::parse(&resolved).map_or(resolved, |url| {
        let mut out = url.path().to_owned();
        if let Some(query) = url.query() {
            out.push('?');
            out.push_str(query);
        }
        if let Some(fragment) = url.fragment() {
            out.push('#');
            out.push_str(fragment);
        }
        out
    })
}

fn parse_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_sel = selector(r#"main .grid a.card[href^="/manhwa/"]"#)?;
    let title_sel = selector(".title")?;
    let cover_sel = selector("img.cover")?;
    doc.select(&card_sel)
        .map(|card| {
            let title = card
                .select(&title_sel)
                .next()
                .map(el_text)
                .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
            let thumbnail_url = card
                .select(&cover_sel)
                .next()
                .and_then(|img| abs_url(base, img, "src"));
            Ok(SManga {
                url: without_domain(base, card),
                title: Some(title),
                thumbnail_url,
                ..SManga::default()
            })
        })
        .collect()
}

fn fact<'a>(detail: ElementRef<'a>, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let key_sel = selector("table.facts td.k")?;
    for cell in detail.select(&key_sel) {
        if own_text(cell).contains(label) {
            let next_td = cell
                .next_siblings()
                .filter_map(ElementRef::wrap)
                .find(|sibling| sibling.value().name() == "td");
            if next_td.is_some() {
                return Ok(next_td);
            }
        }
    }
    Ok(None)
}

fn people(detail: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let Some(cell) = fact(detail, label)? else {
        return Ok(None);
    };
    let person_sel = selector(".person-name")?;
    let joined = cell
        .select(&person_sel)
        .map(el_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok((!joined.is_empty()).then_some(joined))
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("연재중") => 1,
        Some("완결") => 2,
        Some("휴재") => 6,
        Some("중단") => 5,
        _ => 0,
    }
}

fn parse_details(
    mut manga: SManga,
    detail: ElementRef<'_>,
    base: &Url,
) -> Result<SManga, SourceError> {
    let h1_sel = selector("h1")?;
    let cover_sel = selector(".detail-cover img")?;
    let tag_sel = selector(".genre-tags .tag")?;
    let synopsis_sel = selector(".synopsis")?;
    let alt_sel = selector(".alt-title")?;

    let title = detail
        .select(&h1_sel)
        .next()
        .map(el_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    manga.title = Some(title);
    manga.thumbnail_url = detail
        .select(&cover_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src"));
    manga.author = people(detail, "작가")?;
    manga.artist = people(detail, "그림")?;
    let genres = detail
        .select(&tag_sel)
        .map(el_text)
        .collect::<Vec<_>>()
        .join(", ");
    manga.genres = genres
        .split(", ")
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    manga.genre = (!genres.is_empty()).then_some(genres);
    let status_text = fact(detail, "상태")?.map(el_text);
    manga.status = parse_status(status_text.as_deref());

    let mut md = MarkdownBuilder::new();
    let work_type = fact(detail, "유형")?.map(el_text);
    let rating = fact(detail, "등급")?.map(el_text);
    manga.original_language = work_type
        .as_deref()
        .and_then(ext_common::metadata::comic_type_language)
        .map(str::to_owned);
    manga.content_rating = rating.as_deref().and_then(|s| {
        use ext_common::api::ContentRating;
        if s == "전체" {
            Some(ContentRating::Everyone)
        } else if s.contains("12") || s.contains("15") {
            Some(ContentRating::Teen)
        } else if s.contains("19") || s.contains("성인") {
            Some(ContentRating::Adults)
        } else {
            None
        }
    });
    md.info(&[work_type, rating]);
    md.description_element(detail.select(&synopsis_sel).next(), base, true);
    let alt_titles: Vec<String> = detail
        .select(&alt_sel)
        .next()
        .map(el_text)
        .filter(|text| !text.is_empty())
        .into_iter()
        .collect();
    md.alt_titles(&alt_titles, "다른 제목");
    manga.alt_titles = alt_titles;
    manga.description = md.build();
    manga.initialized = true;
    Ok(manga)
}

fn parse_korea_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(KOREA_OFFSET_SECS) else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = selector("ul.chapters a.chapter-row")?;
    let name_sel = selector(".chapter-name")?;
    let when_sel = selector(".when")?;
    let mut chapters: Vec<SChapter> = doc
        .select(&row_sel)
        .map(|row| {
            let name = row
                .select(&name_sel)
                .next()
                .map(el_text)
                .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
            let when = row.select(&when_sel).next().map(el_text);
            Ok(SChapter {
                url: without_domain(base, row),
                name,
                chapter_number: -1.0,
                scanlator: None,
                date_upload: parse_korea_date(when.as_deref()),
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect::<Result<Vec<_>, SourceError>>()?;
    chapters.reverse();
    Ok(chapters)
}

fn select_value(
    filters: &[FilterChange],
    position: i32,
    options: &[(&str, Option<&'static str>)],
) -> Option<&'static str> {
    let index = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    options.get(index).and_then(|(_, value)| *value)
}

fn select_filter(name: &str, options: &[(&str, Option<&str>)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

impl PandaToons {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "PandaToons".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("PandaToons ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let effective = if response.url.is_empty() {
            url
        } else {
            response.url.as_str()
        };
        let base = Url::parse(effective)
            .or_else(|_| Url::parse(BASE_URL))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_browse(
        &self,
        page: i32,
        params: &[(&str, &str)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/browse"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut query = url.query_pairs_mut();
            for (name, value) in params {
                query.append_pair(name, value);
            }
            query.append_pair("page", &page.to_string());
        }
        let (doc, base) = self.get_doc(url.as_str()).await?;
        let pager_sel = selector(".pager .current")?;
        let has_next_page = doc
            .select(&pager_sel)
            .next()
            .map(el_text)
            .and_then(|text| {
                let nums: Vec<i32> = text
                    .split('/')
                    .filter_map(|part| part.trim().parse::<i32>().ok())
                    .collect();
                if let [a, b] = nums.as_slice() {
                    Some(a < b)
                } else {
                    None
                }
            })
            .unwrap_or(false);
        Ok(MangasPage {
            mangas: parse_cards(&doc, &base)?,
            has_next_page,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let host = url.host_str().map(|h| h.strip_prefix("www.").unwrap_or(h));
        if host != Some(SITE_HOST) {
            return Ok(None);
        }
        let first = url.path_segments().and_then(|mut s| s.next());
        let path = match first {
            Some("manhwa") => Some(url.path().to_owned()),
            Some("read") => {
                let (doc, _) = self.get_doc(url.as_str()).await?;
                let sel = selector(r#".reader-toolbar a[href^="/manhwa/"]"#)?;
                doc.select(&sel)
                    .next()
                    .and_then(|el| el.attr("href"))
                    .map(str::to_owned)
            }
            _ => None,
        };
        let Some(path) = path else {
            return Ok(None);
        };
        let stub = SManga {
            url: path,
            ..SManga::default()
        };
        let update = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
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
impl Source for PandaToons {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "검색어가 있으면 필터는 적용되지 않습니다".to_owned(),
            },
            select_filter("정렬", &SORTS),
            select_filter("등급", &RATING_OPTIONS),
            select_filter("장르", &GENRES),
            select_filter("상태", &STATUSES),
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
        self.get_browse(page, &[("sort", "popular")]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_browse(page, &[("sort", "updated")]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if let Ok(parsed) = Url::parse(trimmed)
            && matches!(parsed.scheme(), "http" | "https")
            && let Some(manga) = self.manga_by_url(&parsed).await?
        {
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        if !trimmed.is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/search"))
                .map_err(|e| SourceError::Other(e.to_string()))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("searched", "1");
                pairs.append_pair("q", trimmed);
                for rating in RATINGS {
                    pairs.append_pair("rating[]", rating);
                }
            }
            let (doc, base) = self.get_doc(url.as_str()).await?;
            return Ok(MangasPage {
                mangas: parse_cards(&doc, &base)?,
                has_next_page: false,
            });
        }
        let mut params = Vec::new();
        if let Some(sort) = select_value(filters, 1, &SORTS) {
            params.push(("sort", sort));
        }
        if let Some(rating) = select_value(filters, 2, &RATING_OPTIONS) {
            params.push(("rating", rating));
        }
        if let Some(genre) = select_value(filters, 3, &GENRES) {
            params.push(("genre", genre));
        }
        if let Some(status) = select_value(filters, 4, &STATUSES) {
            params.push(("status", status));
        }
        self.get_browse(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let page_url = Self::manga_url(&manga);
        let (doc, base) = self.get_doc(&page_url).await?;
        let manga = if fetch_details {
            let detail_sel = selector(".detail")?;
            let detail = doc
                .select(&detail_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing detail element".to_owned()))?;
            parse_details(manga, detail, &base)?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            parse_chapters(&doc, &base)?
        } else {
            chapters
        };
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let (doc, _) = self.get_doc(&chapter_url).await?;
        let script_sel = selector("script")?;
        let Some(script) = doc
            .select(&script_sel)
            .map(|el| el.text().collect::<String>())
            .find(|text| text.contains("READER_PAGES"))
        else {
            return Ok(Vec::new());
        };
        let Some(re) = READER_PAGES.as_ref() else {
            return Ok(Vec::new());
        };
        let Some(json) = re.captures(&script).and_then(|caps| caps.get(1)) else {
            return Ok(Vec::new());
        };
        let urls: Vec<String> = serde_json::from_str(json.as_str())
            .map_err(|error| SourceError::Other(format!("invalid reader pages json: {error}")))?;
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
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

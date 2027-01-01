mod settings;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://truyenqqko.com";
const SOURCE_ID: i64 = 2_553_532_324_170_433_933;
const UTC_PLUS_7_MS: i64 = 7 * 3_600 * 1_000;
const DAY_MS: i64 = 86_400 * 1_000;
const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

const COUNTRIES: [(&str, &str); 6] = [
    ("Tất cả", "0"),
    ("Trung Quốc", "1"),
    ("Việt Nam", "2"),
    ("Hàn Quốc", "3"),
    ("Nhật Bản", "4"),
    ("Mỹ", "5"),
];

const STATUSES: [(&str, &str); 3] = [
    ("Tất cả", "-1"),
    ("Đang tiến hành", "0"),
    ("Hoàn thành", "2"),
];

const CHAPTER_COUNTS: [(&str, &str); 6] = [
    ("0", "0"),
    (">= 100", "100"),
    (">= 200", "200"),
    (">= 300", "300"),
    (">= 400", "400"),
    (">= 500", "500"),
];

const SORTS: [&str; 3] = ["Ngày đăng", "Ngày cập nhật", "Lượt xem"];

const GENRES: [(&str, &str); 45] = [
    ("Action", "26"),
    ("Adventure", "27"),
    ("Anime", "62"),
    ("Chuyển Sinh", "91"),
    ("Cổ Đại", "90"),
    ("Comedy", "28"),
    ("Comic", "60"),
    ("Demons", "99"),
    ("Detective", "100"),
    ("Doujinshi", "96"),
    ("Drama", "29"),
    ("Fantasy", "30"),
    ("Gender Bender", "45"),
    ("Harem", "47"),
    ("Historical", "51"),
    ("Horror", "44"),
    ("Huyền Huyễn", "468"),
    ("Isekai", "85"),
    ("Josei", "54"),
    ("Mafia", "69"),
    ("Magic", "58"),
    ("Manhua", "35"),
    ("Manhwa", "49"),
    ("Martial Arts", "41"),
    ("Military", "101"),
    ("Mystery", "39"),
    ("Ngôn Tình", "87"),
    ("One shot", "95"),
    ("Psychological", "40"),
    ("Romance", "36"),
    ("School Life", "37"),
    ("Sci-fi", "43"),
    ("Seinen", "42"),
    ("Shoujo", "38"),
    ("Shoujo Ai", "98"),
    ("Shounen", "31"),
    ("Shounen Ai", "86"),
    ("Slice of life", "46"),
    ("Sports", "57"),
    ("Supernatural", "32"),
    ("Tragedy", "52"),
    ("Trọng Sinh", "82"),
    ("Truyện Màu", "92"),
    ("Webtoon", "55"),
    ("Xuyên Không", "88"),
];

pub struct TruyenQQ {
    info: SourceInfo,
    net: Net,
    settings: Settings,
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

fn whole_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in element.descendants() {
        match node.value() {
            scraper::node::Node::Text(text) => out.push_str(text),
            scraper::node::Node::Element(el) if el.name().eq_ignore_ascii_case("br") => {
                out.push('\n');
            }
            scraper::node::Node::Document
            | scraper::node::Node::Fragment
            | scraper::node::Node::Doctype(_)
            | scraper::node::Node::Comment(_)
            | scraper::node::Node::Element(_)
            | scraper::node::Node::ProcessingInstruction(_) => {}
        }
    }
    out.trim().to_owned()
}

fn attr_non_empty<'a>(element: ElementRef<'a>, name: &str) -> Option<&'a str> {
    element
        .attr(name)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    let raw = attr_non_empty(element, attr)?;
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(raw.to_owned());
    }
    base.join(raw).ok().map(String::from)
}

fn path_without_domain(raw: &str) -> String {
    Url::parse(raw).map_or_else(
        |_| raw.split(['?', '#']).next().unwrap_or(raw).to_owned(),
        |url| url.path().to_owned(),
    )
}

fn join_base(base_url: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        path.to_owned()
    } else {
        format!("{base_url}{path}")
    }
}

fn parse_status(status: &str) -> i32 {
    let lower = status.to_lowercase();
    if lower.contains("đang tiến hành")
        || lower.contains("đang cập nhật")
        || lower.contains("đang ra")
    {
        STATUS_ONGOING
    } else if lower.contains("hoàn thành") || lower.contains("đã hoàn thành") {
        STATUS_COMPLETED
    } else if lower.contains("tạm ngưng") || lower.contains("tạm hoãn") {
        STATUS_ON_HIATUS
    } else {
        STATUS_UNKNOWN
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_dd_mm_yyyy(raw: &str) -> i64 {
    let mut parts = raw.trim().split('/');
    let (Some(day), Some(month), Some(year), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return 0;
    };
    let (Ok(d), Ok(m), Ok(y)) = (
        day.parse::<i64>(),
        month.parse::<i64>(),
        year.parse::<i64>(),
    ) else {
        return 0;
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return 0;
    }
    days_from_civil(y, m, d) * DAY_MS - UTC_PLUS_7_MS
}

fn manga_slug_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        #[expect(clippy::expect_used, reason = "static regex pattern")]
        Regex::new(r"^.+-\d+$").expect("static manga slug regex")
    })
}

fn chapter_slug_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        #[expect(clippy::expect_used, reason = "static regex pattern")]
        Regex::new(r"^(.+-\d+)-chap-.+$").expect("static chapter slug regex")
    })
}

fn parse_manga_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = selector("ul.grid > li")?;
    let anchor_sel = selector(".book_info .qtip a")?;
    let img_sel = selector(".book_avatar img")?;
    let next_sel = selector(".page_redirect > a:nth-last-child(2) > p:not(.active)")?;

    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        let Some(anchor) = element.select(&anchor_sel).next() else {
            continue;
        };
        let href = anchor.attr("href").unwrap_or_default();
        let thumbnail_url = element
            .select(&img_sel)
            .next()
            .and_then(|img| abs_url(base, img, "src"));
        mangas.push(SManga {
            url: path_without_domain(href),
            title: Some(el_text(anchor)),
            thumbnail_url,
            ..SManga::default()
        });
    }

    let has_next_page = doc.select(&next_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info_sel = selector(".list-info")?;
    let h1_sel = selector("h1")?;
    let org_sel = selector(".org")?;
    let genre_sel = selector(".list01 li")?;
    let desc_sel = selector(".story-detail-info")?;
    let p_sel = selector("p")?;
    let thumb_sel = selector("img[itemprop=image]")?;
    let status_sel = selector(".status > p:last-child")?;

    let info = doc
        .select(&info_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing .list-info".to_owned()))?;
    let title = doc
        .select(&h1_sel)
        .map(el_text)
        .collect::<Vec<_>>()
        .join(" ");
    let author = info
        .select(&org_sel)
        .map(el_text)
        .collect::<Vec<_>>()
        .join(", ");
    let genre = doc
        .select(&genre_sel)
        .map(el_text)
        .collect::<Vec<_>>()
        .join(", ");
    let description = doc
        .select(&desc_sel)
        .map(|container| {
            let blocks: Vec<String> = container.select(&p_sel).map(whole_text).collect();
            if blocks.is_empty() {
                whole_text(container)
            } else {
                blocks.join("\n\n")
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let thumbnail_url = doc
        .select(&thumb_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src"));
    let status_text = info
        .select(&status_sel)
        .map(el_text)
        .collect::<Vec<_>>()
        .join(" ");

    let mut seen = std::collections::HashSet::new();
    let genres: Vec<_> = doc
        .select(&genre_sel)
        .map(el_text)
        .filter(|s| !s.is_empty() && seen.insert(s.clone()))
        .collect();
    let alt_titles = alternative_titles(info, &title)?;
    Ok(SManga {
        title: Some(title),
        author: Some(author),
        alt_titles,
        original_language: genres
            .iter()
            .find_map(|s| ext_common::metadata::comic_type_language(s))
            .map(str::to_owned),
        genres,
        content_rating: match info_value(doc, "Độ tuổi")?.as_deref() {
            Some("18+" | "19+") => Some(ext_common::api::ContentRating::Adults),
            Some("16+" | "13+") => Some(ext_common::api::ContentRating::Teen),
            Some("All") => Some(ext_common::api::ContentRating::Everyone),
            _ => None,
        },
        stats: ext_common::api::MangaStats {
            views: info_value(doc, "Lượt xem")?
                .as_deref()
                .and_then(parse_count),
            likes: info_value(doc, "Lượt thích")?
                .as_deref()
                .and_then(parse_count),
            followers: info_value(doc, "Lượt theo dõi")?
                .as_deref()
                .and_then(parse_count),
        },
        extra_info: extra_info(doc)?,
        genre: Some(genre),
        description: Some(description),
        thumbnail_url,
        status: parse_status(&status_text),
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapter_list(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = selector("div.works-chapter-list div.works-chapter-item")?;
    let anchor_sel = selector("a")?;
    let time_sel = selector(".time-chap")?;

    let teams = scanlators(doc)?;
    let mut chapters = Vec::new();
    for element in doc.select(&item_sel) {
        let Some(anchor) = element.select(&anchor_sel).next() else {
            continue;
        };
        let href = anchor.attr("href").unwrap_or_default();
        let name = element
            .select(&anchor_sel)
            .map(el_text)
            .collect::<Vec<_>>()
            .join(" ");
        let time_text = element
            .select(&time_sel)
            .map(el_text)
            .collect::<Vec<_>>()
            .join(" ");
        chapters.push(SChapter {
            url: path_without_domain(href),
            scanlators: teams.clone(),
            name,
            date_upload: parse_dd_mm_yyyy(&time_text),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn build_search_url(
    base_url: &str,
    page: i32,
    query: &str,
    filters: &[FilterChange],
) -> Result<String, SourceError> {
    let has_query = !query.trim().is_empty();
    let endpoint = if has_query {
        "tim-kiem"
    } else {
        "tim-kiem-nang-cao"
    };
    let page_suffix = if page > 1 {
        format!("/trang-{page}")
    } else {
        String::new()
    };
    let mut url = Url::parse(&format!("{base_url}/{endpoint}{page_suffix}"))
        .map_err(|error| SourceError::Other(error.to_string()))?;

    if has_query {
        url.query_pairs_mut().append_pair("q", query);
        return Ok(url.to_string());
    }

    let mut country = "0";
    let mut status = "-1";
    let mut minchapter = "0";
    let mut sort = "4".to_owned();
    let mut included = Vec::new();
    let mut excluded = Vec::new();

    for change in filters {
        match change.position {
            1 => {
                if let Some((_, value)) = change
                    .select_state
                    .and_then(|idx| usize::try_from(idx).ok())
                    .and_then(|idx| COUNTRIES.get(idx))
                {
                    country = value;
                }
            }
            2 => {
                if let Some((_, value)) = change
                    .select_state
                    .and_then(|idx| usize::try_from(idx).ok())
                    .and_then(|idx| STATUSES.get(idx))
                {
                    status = value;
                }
            }
            3 => {
                if let Some((_, value)) = change
                    .select_state
                    .and_then(|idx| usize::try_from(idx).ok())
                    .and_then(|idx| CHAPTER_COUNTS.get(idx))
                {
                    minchapter = value;
                }
            }
            4 => {
                if let Some(sel) = &change.sort_state {
                    sort = (sel.index * 2 + i32::from(sel.ascending)).to_string();
                }
            }
            5 => {
                if let Some(sub) = &change.group_change
                    && let Some((_, id)) = usize::try_from(sub.position)
                        .ok()
                        .and_then(|idx| GENRES.get(idx))
                {
                    match sub.tri_state {
                        Some(TriState::Include) => included.push(*id),
                        Some(TriState::Exclude) => excluded.push(*id),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    url.query_pairs_mut()
        .append_pair("country", country)
        .append_pair("status", status)
        .append_pair("minchapter", minchapter)
        .append_pair("sort", &sort)
        .append_pair("category", &included.join(","))
        .append_pair("notcategory", &excluded.join(","));
    Ok(url.to_string())
}

impl TruyenQQ {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: "TruyenQQ".to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("TruyenQQ ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self {
            info,
            net,
            settings: Settings::new(BASE_URL),
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .or_else(|_| Url::parse(url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_url = self.settings.base_url();
        let Ok(base) = Url::parse(&base_url) else {
            return Ok(None);
        };
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segs| segs.filter(|s| !s.is_empty()).collect());
        if segments.len() != 2 || *segments.first().ok_or(SourceError::NotFound)? != "truyen-tranh"
        {
            return Ok(None);
        }
        let slug = *segments.get(1).ok_or(SourceError::NotFound)?;
        let manga_slug = chapter_slug_regex()
            .captures(slug)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str())
            .or_else(|| manga_slug_regex().is_match(slug).then_some(slug));
        let Some(manga_slug) = manga_slug else {
            return Ok(None);
        };
        let manga_path = format!("/truyen-tranh/{manga_slug}");
        let (doc, doc_base) = self.get_doc(&format!("{base_url}{manga_path}")).await?;
        let mut manga = parse_manga_details(&doc, &doc_base)?;
        manga.url = manga_path;
        Ok(Some(manga))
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
impl Source for TruyenQQ {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Không dùng chung với tìm kiếm bằng tên".to_owned(),
            },
            Filter::Select {
                name: "Quốc gia".to_owned(),
                values: COUNTRIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Tình trạng".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Số lượng chương".to_owned(),
                values: CHAPTER_COUNTS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Sort {
                name: "Sắp xếp".to_owned(),
                values: SORTS.iter().map(|label| (*label).to_owned()).collect(),
                default: Some(SortSelection {
                    index: 2,
                    ascending: false,
                }),
            },
            Filter::Group {
                name: "Thể loại".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|(label, _)| Filter::TriState {
                        name: (*label).to_owned(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            },
        ])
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base_url = self.settings.base_url();
        let suffix = if page > 1 {
            format!("/trang-{page}")
        } else {
            String::new()
        };
        let (doc, base) = self
            .get_doc(&format!("{base_url}/truyen-yeu-thich{suffix}"))
            .await?;
        parse_manga_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base_url = self.settings.base_url();
        let suffix = if page > 1 {
            format!("/trang-{page}")
        } else {
            String::new()
        };
        let (doc, base) = self
            .get_doc(&format!("{base_url}/truyen-moi-cap-nhat{suffix}"))
            .await?;
        parse_manga_page(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
            && let Some(manga) = self.manga_by_url(&parsed).await?
        {
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }

        let base_url = self.settings.base_url();
        let url = build_search_url(&base_url, page, query, filters)?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_page(&doc, &base)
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
        let base_url = self.settings.base_url();
        let page_url = join_base(&base_url, &manga.url);
        let (doc, base) = self.get_doc(&page_url).await?;
        let manga = if fetch_details {
            SManga {
                memo: manga.memo,
                ..parse_manga_details(&doc, &base)?
            }
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            parse_chapter_list(&doc)?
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
        let base_url = self.settings.base_url();
        let manga_url = manga.map(|item| join_base(&base_url, &item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(join_base(&base_url, &chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base_url = self.settings.base_url();
        let chapter_url = join_base(&base_url, &chapter.url);
        let (doc, base) = self.get_doc(&chapter_url).await?;
        let img_sel = selector(".page-chapter img:not([src*='stress.gif'])")?;
        Ok(doc
            .select(&img_sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: abs_url(&base, element, "src"),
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

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = &text[start..];
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let (digits, suffix) = raw.split_at(end);
    let suffix = suffix
        .trim_start()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next()?;
    let scale = match suffix.to_ascii_uppercase().as_str() {
        "K" => 1000.0,
        "M" => 1_000_000.0,
        "B" => 1_000_000_000.0,
        _ => return digits.replace([',', '.'], "").parse().ok(),
    };
    let value = digits.replace(',', ".").parse::<f64>().ok()? * scale;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "Round a scaled site count to the nearest integer"
    )]
    Some(value.round() as i64)
}

fn scanlators(doc: &Html) -> Result<Vec<String>, SourceError> {
    let raw = info_value(doc, "Nhóm dịch")?.unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    Ok(raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .map(str::to_owned)
        .collect())
}
fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let names = selector("p.name")?;
    let values = selector("p:not(.name)")?;
    Ok(doc
        .select(&selector(".list-info li")?)
        .find(|el| el.select(&names).next().map(el_text).as_deref() == Some(label))
        .and_then(|row| row.select(&values).next())
        .map(el_text)
        .filter(|s| !s.is_empty()))
}
fn alternative_titles(
    info: scraper::ElementRef<'_>,
    title: &str,
) -> Result<Vec<String>, SourceError> {
    let other = info
        .select(&selector("li.othername .other-name")?)
        .next()
        .map_or_default(el_text);
    let mut seen = std::collections::HashSet::new();
    let title = title.to_lowercase();
    Ok(other
        .split([';', ','])
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.to_lowercase() != title && seen.insert(*s))
        .map(str::to_owned)
        .collect())
}
fn extra_info(doc: &Html) -> Result<Vec<ext_common::api::ExtraInfo>, SourceError> {
    Ok([
        ("Nhóm dịch", Some(scanlators(doc)?.join(", "))),
        ("Ngày tạo", info_value(doc, "Ngày tạo")?),
        ("Tổng số chap", info_value(doc, "Tổng số chap")?),
    ]
    .into_iter()
    .filter_map(|(label, value)| {
        value
            .filter(|s| !s.trim().is_empty())
            .map(|value| ext_common::api::ExtraInfo {
                label: label.into(),
                value,
            })
    })
    .collect())
}

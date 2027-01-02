mod settings;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://truyenggvn.com";
const SOURCE_ID: i64 = 3_763_163_116_691_059_571;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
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

const CHAPTER_COUNTS: [(&str, &str); 7] = [
    ("> 0", "0"),
    (">= 50", "50"),
    (">= 100", "100"),
    (">= 200", "200"),
    (">= 300", "300"),
    (">= 400", "400"),
    (">= 500", "500"),
];

const SORTS: [&str; 3] = ["Ngày đăng", "Ngày cập nhật", "Lượt xem"];

pub struct TruyenGGVN {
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
        |_| raw.to_owned(),
        |url| {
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
        },
    )
}

fn join_base(base_url: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        path.to_owned()
    } else {
        format!("{base_url}{path}")
    }
}

fn parse_status(status: Option<&str>) -> i32 {
    let Some(raw) = status else {
        return STATUS_UNKNOWN;
    };
    let lower = raw.to_lowercase();
    if lower.contains("đang cập nhật")
        || lower.contains("đang tiến hành")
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

fn parse_manga_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = selector(".list_grid li")?;
    let anchor_sel = selector(".book_info h3 a")?;
    let img_sel = selector(".book_avatar img")?;
    let next_sel = selector(".page_redirect a")?;

    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        let Some(anchor) = element.select(&anchor_sel).next() else {
            continue;
        };
        let href = abs_url(base, anchor, "href").unwrap_or_default();
        let thumbnail_url = element.select(&img_sel).next().and_then(|img| {
            abs_url(base, img, "src").or_else(|| abs_url(base, img, "data-original"))
        });
        mangas.push(SManga {
            url: path_without_domain(&href),
            title: Some(el_text(anchor)),
            thumbnail_url,
            ..SManga::default()
        });
    }

    let has_next_page = doc
        .select(&next_sel)
        .any(|anchor| el_text(anchor).contains('›'));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn count_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let item_sel = selector(".book-counts li")?;
    let label_sel = selector(".book-counts__label")?;
    let value_sel = selector(".book-counts__value")?;
    for item in doc.select(&item_sel) {
        if item
            .select(&label_sel)
            .next()
            .is_some_and(|el| el_text(el).contains(label))
        {
            return Ok(item.select(&value_sel).next().map(el_text));
        }
    }
    Ok(None)
}

fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = selector("h1[itemprop=name]")?;
    let thumb_sel = selector(".book_avatar img, img[itemprop=image]")?;
    let genre_sel = selector(".book-genres a, .list01 a")?;
    let desc_sel = selector(".story-detail-info.detail-content, .story-detail-info")?;

    let title = doc
        .select(&title_sel)
        .next()
        .map(el_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = doc
        .select(&thumb_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src").or_else(|| abs_url(base, img, "data-original")));
    let author = count_value(doc, "Tác giả")?;
    let status_text = count_value(doc, "Tình trạng")?;
    let genre_list: Vec<String> = doc.select(&genre_sel).map(el_text).collect();

    let original_language = genre_list
        .iter()
        .find_map(|g| ext_common::metadata::comic_type_language(g))
        .map(str::to_owned);
    let desc = doc
        .select(&desc_sel)
        .map(whole_text)
        .collect::<Vec<_>>()
        .join("\n\n");
    let other_sel = selector(".book-othername")?;
    let mut alt_titles: Vec<String> = Vec::new();
    if let Some(other) = doc.select(&other_sel).next().map(el_text) {
        for part in other.split(" - ") {
            let trimmed = part.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(&title)
                && !alt_titles.iter().any(|seen| seen == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }
    }
    let views = count_value(doc, "Lượt xem")?
        .as_deref()
        .and_then(parse_count);
    let likes = count_value(doc, "Lượt thích")?
        .as_deref()
        .and_then(parse_count);
    let followers = count_value(doc, "Theo dõi")?
        .as_deref()
        .and_then(parse_count);

    Ok(SManga {
        title: Some(title),
        alt_titles,
        thumbnail_url,
        author,
        genres: genre_list,
        original_language,
        description: (!desc.is_empty()).then_some(desc),
        stats: ext_common::api::MangaStats {
            views,
            likes,
            followers,
        },
        status: parse_status(status_text.as_deref()),
        initialized: true,
        ..SManga::default()
    })
}

fn parse_count(text: &str) -> Option<i64> {
    let cleaned = text.trim().replace(',', "");
    if cleaned.is_empty() {
        return None;
    }
    let (num_part, multiplier) = match cleaned.chars().last()? {
        'k' | 'K' => (&cleaned[..cleaned.len() - 1], 1_000.0),
        'm' | 'M' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
        'b' | 'B' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
        _ => (cleaned.as_str(), 1.0),
    };
    let parsed = num_part.trim().parse::<f64>().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "counts fit in i64"
    )]
    Some((parsed * multiplier).round() as i64)
}

fn parse_chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = selector(".works-chapter-list .works-chapter-item")?;
    let anchor_sel = selector("a")?;
    let time_sel = selector(".time-chap")?;

    let mut chapters = Vec::new();
    for element in doc.select(&item_sel) {
        let Some(anchor) = element.select(&anchor_sel).next() else {
            continue;
        };
        let href = abs_url(base, anchor, "href").unwrap_or_default();
        let date_upload = element
            .select(&time_sel)
            .next()
            .map_or(0, |el| parse_dd_mm_yyyy(&el_text(el)));
        chapters.push(SChapter {
            url: path_without_domain(&href),
            name: el_text(anchor),
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_genre_ids(doc: &Html) -> Result<Vec<String>, SourceError> {
    let item_sel = selector(".advsearch-form .genre-list .genre-item")?;
    let span_sel = selector("span[data-id]")?;
    let mut ids = Vec::new();
    for element in doc.select(&item_sel) {
        if let Some(id) = element
            .select(&span_sel)
            .next()
            .and_then(|span| span.attr("data-id"))
        {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}

fn collect_genre_filters(filters: &[FilterChange], genre_ids: &[String]) -> (String, String) {
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    for change in filters {
        if change.position == 5
            && let Some(sub) = &change.group_change
        {
            let Some(id) = usize::try_from(sub.position)
                .ok()
                .and_then(|idx| genre_ids.get(idx))
            else {
                continue;
            };
            match sub.tri_state {
                Some(TriState::Include) => included.push(id.as_str()),
                Some(TriState::Exclude) => excluded.push(id.as_str()),
                _ => {}
            }
        }
    }
    (included.join(","), excluded.join(","))
}

impl TruyenGGVN {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: "TruyenGGVN".to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("TruyenGGVN ({})", lang.to_uppercase()),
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
        let manga_slug = segments
            .get(1)
            .ok_or(SourceError::NotFound)?
            .split("-chap-")
            .next()
            .unwrap_or(*segments.get(1).ok_or(SourceError::NotFound)?);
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
impl Source for TruyenGGVN {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Bộ lọc không hoạt động khi tìm kiếm".to_owned(),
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
                    index: 1,
                    ascending: false,
                }),
            },
            Filter::Group {
                name: "Thể loại".to_owned(),
                filters: Vec::new(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        let url = format!(
            "{base_url}/tim-kiem-nang-cao/trang-{page}.html?status=-1&country=0&sort=4&category=&notcategory=&minchapter=0"
        );
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base_url = self.settings.base_url();
        let url = format!(
            "{base_url}/tim-kiem-nang-cao/trang-{page}.html?status=-1&country=0&sort=2&category=&notcategory=&minchapter=0"
        );
        let (doc, base) = self.get_doc(&url).await?;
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
        let url = if query.trim().is_empty() {
            let mut status = "-1";
            let mut country = "0";
            let mut sort = "2".to_owned();
            let mut minchapter = "0";
            let mut needs_genres = false;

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
                    5 if change.group_change.is_some() => {
                        needs_genres = true;
                    }
                    _ => {}
                }
            }

            let (category, notcategory) = if needs_genres {
                let (doc, _) = self
                    .get_doc(&format!("{base_url}/tim-kiem-nang-cao.html"))
                    .await?;
                let genre_ids = parse_genre_ids(&doc)?;
                collect_genre_filters(filters, &genre_ids)
            } else {
                (String::new(), String::new())
            };

            let mut url = Url::parse(&format!("{base_url}/tim-kiem-nang-cao/trang-{page}.html"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut()
                .append_pair("status", status)
                .append_pair("country", country)
                .append_pair("sort", &sort)
                .append_pair("category", &category)
                .append_pair("notcategory", &notcategory)
                .append_pair("minchapter", minchapter);
            url.to_string()
        } else {
            let mut url = Url::parse(&format!("{base_url}/tim-kiem/trang-{page}.html"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut().append_pair("q", query.trim());
            url.to_string()
        };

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
        let mut details = parse_manga_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        let manga = if fetch_details { details } else { manga };
        let chapters = if fetch_chapters {
            parse_chapter_list(&doc, &base)?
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
            .filter_map(|(index, element)| {
                let url = abs_url(&base, element, "data-original")
                    .or_else(|| abs_url(&base, element, "data-cdn"))
                    .or_else(|| abs_url(&base, element, "src"))?;
                Some(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                })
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

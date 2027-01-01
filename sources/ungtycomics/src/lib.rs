mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ungtycomics.net";
const SOURCE_ID: i64 = 6_630_877_766_973_917_674;
const TIMEZONE_OFFSET_SECONDS: i32 = 7 * 60 * 60;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Mới cập nhật", "updated_at"),
    ("Top View", "views"),
    ("Truyện mới", "new"),
];

const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("Tất cả", ""),
    ("Học Đường", "hoc-duong"),
    ("Lãng Mạn", "lang-man"),
    ("School Life", "school-life"),
    ("Romance", "romance"),
    ("Yaoi (BL)", "yaoi-bl"),
    ("Linh Dị", "linh-di"),
    ("Xuyên Không", "xuyen-khong"),
    ("Ngược", "nguoc"),
    ("ABO", "abo"),
    ("Drama", "drama"),
    ("Giới giải trí", "gioi-giai-tri"),
    ("Hài Hước", "hai-huoc"),
    ("19+", "19"),
    ("Manhwa", "manhwa"),
    ("Sủng", "sung"),
    ("Hiện Thực", "hien-thuc"),
    ("Full Trọn Bộ", "full-tron-bo"),
    ("eSports", "esports"),
    ("Niên Hạ", "nien-ha"),
    ("Sư Đồ Luyến", "su-do-luyen"),
    ("Trọng Sinh", "trong-sinh"),
    ("Báo Thù", "bao-thu"),
    ("Tổng Tài", "tong-tai"),
    ("Huyết Tộc", "huyet-toc"),
    ("Võng Du", "vong-du"),
    ("Hắc Bang", "hac-bang"),
    ("Tu Tiên", "tu-tien"),
    ("Ngôn Tình", "ngon-tinh"),
    ("Truyện Màu", "truyen-mau"),
    ("Shoujo", "shoujo"),
    ("Action", "action"),
    ("Fantasy", "fantasy"),
    ("Gender Bender", "gender-bender"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Adventure", "adventure"),
    ("Comedy", "comedy"),
    ("Manga", "manga"),
    ("Slice of Life", "slice-of-life"),
    ("Historical", "historical"),
    ("Martial Arts", "martial-arts"),
    ("Webtoon", "webtoon"),
    ("Chuyển Sinh", "chuyen-sinh"),
    ("Horror", "horror"),
    ("Shounen", "shounen"),
    ("Supernatural", "supernatural"),
    ("Psychological", "psychological"),
    ("Mystery", "mystery"),
    ("Sports", "sports"),
    ("Cổ Đại", "co-dai"),
    ("Sci-fi", "sci-fi"),
    ("Comic", "comic"),
    ("Boys Love", "boys-love"),
    ("Đam Mỹ", "dam-my"),
    ("BL", "bl"),
    ("Cổ Trang", "co-trang"),
    ("Manhua", "manhua"),
    ("Hệ Thống", "he-thong"),
    ("Hiện Đại", "hien-dai"),
    ("Xuyên Nhanh", "xuyen-nhanh"),
];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct UngTyComics {
    info: SourceInfo,
    net: Net,
}

impl UngTyComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Ưng Tỷ Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Ưng Tỷ Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Url, Html), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((base, Html::parse_document(&response.text())))
    }

    async fn get_manga_list(
        &self,
        page: i32,
        query: &str,
        genre: &str,
        sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let (base, doc) = self
            .get_document(list_url(page, query, genre, sort))
            .await?;
        Ok(MangasPage {
            mangas: parse_listing(&doc, &base)?,
            has_next_page: has_next_page(&doc)?,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if !is_site_url(url) {
            return Ok(None);
        }
        let segments = decoded_segments(url);
        if segments.first().map(String::as_str) != Some("truyen") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/truyen/{slug}"),
            ..SManga::default()
        };
        let (base, doc) = self
            .get_document(format!("{BASE_URL}/truyen/{slug}"))
            .await?;
        Ok(Some(manga_details(&doc, &base, &manga.url)?))
    }

    async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        if !is_site_url(url) {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let segments = decoded_segments(url);
        match segments.first().map(String::as_str) {
            Some("tim-truyen") => {
                let keyword = query_parameter(url, "keyword").unwrap_or_default();
                let genre = segments.get(1).map_or("", String::as_str);
                let sort = query_parameter(url, "sort").unwrap_or_else(|| "updated_at".to_owned());
                self.get_manga_list(page, &keyword, genre, &sort).await
            }
            Some("truyen-hot") => self.get_manga_list(page, "", "", "views").await,
            Some("truyen-tranh") => self.get_manga_list(page, "", "", "new").await,
            _ => {
                let mangas = self.get_manga_by_url(url).await?.into_iter().collect();
                Ok(MangasPage {
                    mangas,
                    has_next_page: false,
                })
            }
        }
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select<'a>(doc: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).collect())
}

fn first<'a>(doc: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).next())
}

fn normalize(text: &str) -> String {
    text.split(|character: char| character.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    normalize(&el.text().collect::<String>())
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base
            .join(value)
            .map_or_else(|_| String::new(), String::from),
        _ => String::new(),
    }
}

fn without_domain(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    format!("/{}", decoded_segments(&parsed).join("/"))
}

fn decoded_segments(url: &Url) -> Vec<String> {
    url.path_segments().map_or_else(Vec::new, |segments| {
        segments
            .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
            .collect()
    })
}

fn query_parameter(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn is_site_url(url: &Url) -> bool {
    let Ok(base) = Url::parse(BASE_URL) else {
        return false;
    };
    let base_host = base.host_str().unwrap_or_default();
    let host = url.host_str().unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(host) == base_host
}

fn cover_url(element: ElementRef<'_>, base: &Url, manga_url: &str) -> Option<String> {
    let mut source = abs_url(base, element, "data-src");
    if source.is_empty() {
        source = abs_url(base, element, "src");
    }
    let url = Url::parse(&source).ok()?;
    let base_host = Url::parse(BASE_URL).ok()?.host_str().map(str::to_owned)?;
    if url.host_str() == Some(base_host.as_str()) || !url.path().starts_with("/images/comics/") {
        return Some(url.to_string());
    }
    let slug = manga_url.rsplit('/').next().unwrap_or_default();
    Some(format!("{BASE_URL}/assets/images/covers/{slug}.jpg"))
}

fn parse_listing(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let mut mangas = Vec::new();
    for element in select(doc, ".list-comics .item-comics")? {
        let link = element
            .select(&parse_selector(".content-title a")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let url = without_domain(&abs_url(base, link, "href"));
        let thumbnail_url = element
            .select(&parse_selector(".content-image img")?)
            .next()
            .and_then(|img| cover_url(img, base, &url));
        mangas.push(SManga {
            url,
            title: Some(jsoup_text(link)),
            thumbnail_url,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let marker = parse_selector(".fa-angle-double-right")?;
    Ok(select(doc, ".pagination a")?
        .iter()
        .any(|anchor| anchor.select(&marker).next().is_some()))
}

fn meta_info<'a>(doc: &'a Html, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    for item in select(doc, ".comics-info .meta_item")? {
        let matches = item
            .select(&parse_selector(".meta_label")?)
            .next()
            .is_some_and(|label_element| jsoup_text(label_element).starts_with(label));
        if !matches {
            continue;
        }
        return Ok(item.select(&parse_selector(".meta_info")?).next());
    }
    Ok(None)
}

fn status_code(status: Option<&str>) -> i32 {
    let text = status.map_or_default(str::to_lowercase);
    if text.contains("đang tiến hành") || text.contains("ongoing") {
        STATUS_ONGOING
    } else if text.contains("đã đủ bộ") || text.contains("hoàn thành") || text.contains("completed")
    {
        STATUS_COMPLETED
    } else if text.contains("tạm ngưng") || text.contains("hiatus") {
        6
    } else if text.contains("hủy") || text.contains("huỷ") {
        5
    } else {
        STATUS_UNKNOWN
    }
}

fn manga_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let title = first(doc, "h1.title-heading")?
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(format!("missing title for {manga_url}")))?;
    let thumbnail_url =
        first(doc, ".comics-thumbnail img")?.and_then(|img| cover_url(img, base, manga_url));
    let author = meta_info(doc, "Tác giả")?
        .map(jsoup_text)
        .filter(|author| !author.is_empty() && author != "Đang cập nhật");
    let genres_vec: Vec<String> = match meta_info(doc, "Thể loại")? {
        Some(info) => info.select(&parse_selector("a")?).map(jsoup_text).collect(),
        None => Vec::new(),
    };
    let genre = (!genres_vec.is_empty()).then(|| genres_vec.join(", "));
    let original_language = genres_vec
        .iter()
        .find_map(|g| ext_common::metadata::comic_type_language(g))
        .map(str::to_owned);
    let content_rating = genres_vec
        .iter()
        .any(|g| matches!(g.to_lowercase().as_str(), "adult" | "18+" | "smut" | "nsfw"))
        .then_some(ext_common::api::ContentRating::Adults);
    let status = status_code(meta_info(doc, "Trạng thái")?.map(jsoup_text).as_deref());
    let rating = first(doc, "#averagerate")?
        .map(jsoup_text)
        .and_then(|text| text.parse::<f64>().ok());
    let votes = first(doc, "#countrate")?
        .map(jsoup_text)
        .and_then(|text| text.parse::<i64>().ok());
    let mut description = MarkdownDescription::default();
    description.rating(rating, 5.0, votes);
    description.description_html(first(doc, ".comics-description")?, base);
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        thumbnail_url,
        author,
        genre,
        status,
        update_strategy: if status == STATUS_COMPLETED {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        },
        original_language,
        content_rating,
        rating: rating.and_then(|score| {
            ext_common::metadata::rating_from_scale(
                score,
                5.0,
                votes.and_then(|count| i32::try_from(count).ok()),
            )
        }),
        stats: ext_common::api::MangaStats {
            views: first(doc, ".comics-info .meta .viewer")?
                .map(jsoup_text)
                .as_deref()
                .and_then(parse_count),
            followers: first(doc, ".note-bookmark .number_follow")?
                .map(jsoup_text)
                .as_deref()
                .and_then(parse_count),
            ..Default::default()
        },
        description: description.build(),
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

fn parse_date(text: &str) -> i64 {
    let trimmed = text.trim();
    let Ok(date) = NaiveDate::parse_from_str(trimmed, "%d-%m-%Y") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(TIMEZONE_OFFSET_SECONDS) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    offset
        .from_local_datetime(&midnight)
        .single()
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for element in select(doc, "#chapter_list .item-chapter")? {
        let link = element
            .select(&parse_selector(".episode-title a")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let date_text = element
            .select(&parse_selector(".episode-date > span:not(.view)")?)
            .next()
            .map_or_else(String::new, jsoup_text);
        let chapter_views = element
            .select(&parse_selector(".episode-date span.view")?)
            .next()
            .map(jsoup_text)
            .as_deref()
            .and_then(parse_count);
        chapters.push(SChapter {
            url: without_domain(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_date(&date_text),
            stats: ext_common::api::ChapterStats {
                views: chapter_views,
                ..Default::default()
            },
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn list_url(page: i32, query: &str, genre: &str, sort: &str) -> String {
    let mut url = format!("{BASE_URL}/tim-truyen");
    if !genre.is_empty() {
        url.push('/');
        url.push_str(&encode_query(genre));
    }
    url.push('?');
    if !query.trim().is_empty() {
        url.push_str("keyword=");
        url.push_str(&encode_query(query.trim()));
        url.push('&');
    }
    url.push_str("sort=");
    url.push_str(&encode_query(sort));
    url.push_str("&page=");
    let _formatted = write!(url, "{page}");
    url
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for UngTyComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sắp xếp".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 1,
            },
            Filter::Select {
                name: "Thể loại".to_owned(),
                values: GENRE_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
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
        self.get_manga_list(page, "", "", "views").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list(page, "", "", "updated_at").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            return self.mangas_by_url(&url, page).await;
        }
        let state = |position: i32, options: &[(&str, &str)], default: usize| {
            filters
                .iter()
                .find(|change| change.position == position)
                .and_then(|change| change.select_state)
                .and_then(|state| usize::try_from(state).ok())
                .filter(|state| *state < options.len())
                .unwrap_or(default)
        };
        let genre = GENRE_OPTIONS
            .get(state(1, GENRE_OPTIONS, 0))
            .ok_or_else(|| SourceError::Other("invalid GENRE_OPTIONS index".to_owned()))?
            .1;
        let sort = SORT_OPTIONS
            .get(state(0, SORT_OPTIONS, 1))
            .ok_or_else(|| SourceError::Other("invalid SORT_OPTIONS index".to_owned()))?
            .1;
        self.get_manga_list(page, query, genre, sort).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (base, doc) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: manga_details(&doc, &base, &manga.url)?,
            chapters: chapter_list(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (base, doc) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        Ok(select(&doc, ".content-container img.chapter-img")?
            .into_iter()
            .enumerate()
            .map(|(index, img)| {
                let mut source = abs_url(&base, img, "data-src");
                if source.is_empty() {
                    source = abs_url(&base, img, "src");
                }
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(source),
                    music_key: None,
                }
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_are_midnight_in_vietnam() {
        assert_eq!(parse_date("18-04-2026"), 1_776_445_200_000);
        assert_eq!(parse_date(" 11-04-2026 "), 1_775_840_400_000);
        assert_eq!(parse_date("10-04-2026"), 1_775_754_000_000);
        assert_eq!(parse_date("2026-04-18"), 0);
    }

    #[test]
    fn list_urls_follow_the_search_route() {
        assert_eq!(
            list_url(1, "love", "", "views"),
            "https://ungtycomics.net/tim-truyen?keyword=love&sort=views&page=1"
        );
        assert_eq!(
            list_url(2, "", "dam-my", "views"),
            "https://ungtycomics.net/tim-truyen/dam-my?sort=views&page=2"
        );
        assert_eq!(
            list_url(1, "", "", "new"),
            "https://ungtycomics.net/tim-truyen?sort=new&page=1"
        );
    }

    #[test]
    fn site_urls_ignore_the_www_prefix() {
        let site = |value: &str| is_site_url(&Url::parse(value).unwrap());
        assert!(site("https://ungtycomics.net/truyen/x"));
        assert!(site("https://www.ungtycomics.net/truyen/x"));
        assert!(!site("https://example.org/truyen/x"));
    }

    #[test]
    fn statuses_map_to_the_extension_values() {
        assert_eq!(status_code(Some("Đang tiến hành")), STATUS_ONGOING);
        assert_eq!(status_code(Some("Đã đủ bộ")), STATUS_COMPLETED);
        assert_eq!(status_code(Some("Hoàn thành")), STATUS_COMPLETED);
        assert_eq!(status_code(None), STATUS_UNKNOWN);
    }
}

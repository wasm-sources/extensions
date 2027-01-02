use std::collections::HashMap;
use std::sync::LazyLock;

use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Ho_Chi_Minh;
use ext_common::api::{
    ContentRating, ExtraInfo, MangaStats, MangasPage, Page, SChapter, SManga, SourceError,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static BASE_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("base[href]").ok());
static RATING_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([\d.]+) .* ([1-9]\d*) đánh giá").ok());
static SERIES_PATH_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^/([^/]+)(?:/|/chuong-[^/]+)?$").ok());

const ADULT_TAGS: &[&str] = &["18+", "19+", "21+"];
const PLACEHOLDERS: &[&str] = &["", "đang cập nhật", "chưa cập nhật", "không có"];

#[derive(Clone)]
pub(crate) struct GenreOption {
    pub(crate) name: String,
    pub(crate) path: String,
}

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn document_base(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Some(selector) = BASE_SELECTOR.as_ref()
        && let Some(element) = document.select(selector).next()
        && let Some(href) = element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn whole_text(element: ElementRef<'_>) -> String {
    element.text().collect()
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    let Some(raw) = element.attr(attribute) else {
        return String::new();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return base.as_str().to_owned();
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_owned();
    }
    base.join(trimmed).map_or_default(Into::into)
}

fn cover_url(image: ElementRef<'_>, base_url: &str) -> Option<String> {
    let raw = image
        .attr("data-src")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let after = raw.split_once("/storage/").map_or(raw, |(_, rest)| rest);
    if after.starts_with("http") {
        Some(after.to_owned())
    } else {
        Some(format!("{base_url}/storage/{after}"))
    }
}

fn is_placeholder(text: &str) -> bool {
    let lower = text.to_lowercase();
    PLACEHOLDERS.contains(&lower.as_str())
}

fn remove_surrounding(text: &str, prefix: &str, suffix: &str) -> String {
    if text.len() >= prefix.len() + suffix.len()
        && let Some(rest) = text.strip_prefix(prefix)
        && let Some(inner) = rest.strip_suffix(suffix)
    {
        return inner.to_owned();
    }
    text.to_owned()
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}

fn adjacent_span_text(info: ElementRef<'_>, needle: &str) -> Result<Option<String>, SourceError> {
    let strong_sel = parse_selector("strong")?;
    for strong in info.select(&strong_sel) {
        if !jsoup_text(strong).contains(needle) {
            continue;
        }
        let mut sibling = strong.next_sibling();
        while let Some(node) = sibling {
            if let Some(el) = ElementRef::wrap(node) {
                if el.value().name() == "span" {
                    return Ok(Some(jsoup_text(el)));
                }
                break;
            }
            sibling = node.next_sibling();
        }
    }
    Ok(None)
}

pub(crate) fn manga_from_element(
    element: ElementRef<'_>,
    base: &Url,
    base_url: &str,
) -> Result<SManga, SourceError> {
    let link_sel = parse_selector("a")?;
    let title_sel = parse_selector("h3.comic-title")?;
    let img_sel = parse_selector("img")?;

    let link = element
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let href = abs_url(base, link, "href");
    let parsed = Url::parse(&href)
        .map_err(|error| SourceError::Other(format!("invalid manga url {href}: {error}")))?;
    let first_seg = parsed
        .path_segments()
        .and_then(|mut segs| segs.next())
        .unwrap_or("");
    let title = element
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = element
        .select(&img_sel)
        .next()
        .and_then(|img| cover_url(img, base_url));

    Ok(SManga {
        url: format!("/{first_seg}"),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

pub(crate) fn parse_manga_list(
    document: &Html,
    base: &Url,
    base_url: &str,
) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector(".comic-list .comic-item")?;
    let next_sel = parse_selector("ul.pager li.next:not(.disabled)")?;
    let mut mangas = Vec::new();
    for item in document.select(&item_sel) {
        mangas.push(manga_from_element(item, base, base_url)?);
    }
    let has_next_page = document.select(&next_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_related(
    document: &Html,
    base: &Url,
    base_url: &str,
) -> Result<Vec<SManga>, SourceError> {
    let item_sel = parse_selector(".comic-item")?;
    let mut mangas = Vec::new();
    for item in document.select(&item_sel) {
        mangas.push(manga_from_element(item, base, base_url)?);
    }
    Ok(mangas)
}

fn parse_summary(document: &Html) -> Result<Option<String>, SourceError> {
    let copy_sel = parse_selector(".vivi-copy")?;
    let Some(el) = document.select(&copy_sel).next() else {
        return Ok(None);
    };
    let text = whole_text(el);
    let before = text.split("\n\n").next().unwrap_or("");
    if before.contains("chương trên ViViComi") {
        return Ok(None);
    }
    let trimmed = before.strip_prefix("Giới thiệu ").unwrap_or(before);
    let trimmed = trimmed.strip_suffix(" Xem thêm").unwrap_or(trimmed);
    Ok(Some(trimmed.to_owned()))
}

fn parse_content_rating(genres: &[String]) -> Option<ContentRating> {
    if genres
        .iter()
        .any(|genre| ADULT_TAGS.contains(&genre.as_str()))
    {
        Some(ContentRating::Adults)
    } else if genres.iter().any(|genre| genre == "16+") {
        Some(ContentRating::Mature)
    } else if genres.iter().any(|genre| genre == "15+") {
        Some(ContentRating::Teen)
    } else {
        None
    }
}

fn parse_rating(info: ElementRef<'_>) -> Result<Option<ext_common::api::MangaRating>, SourceError> {
    let vote_sel = parse_selector("#vote-desc")?;
    let rating_re = RATING_RE
        .as_ref()
        .ok_or_else(|| SourceError::Other("rating regex failed to compile".to_owned()))?;
    let Some(el) = info.select(&vote_sel).next() else {
        return Ok(None);
    };
    let text = jsoup_text(el);
    let Some(caps) = rating_re.captures(&text) else {
        return Ok(None);
    };
    let value = caps.get(1).and_then(|m| m.as_str().parse::<f64>().ok());
    let votes = caps.get(2).and_then(|m| m.as_str().parse::<i32>().ok());
    Ok(match (value, votes) {
        (Some(score), Some(count)) => rating_from_scale(score, 10.0, Some(count)),
        _ => None,
    })
}

pub(crate) fn parse_details(
    url: &str,
    document: &Html,
    base_url: &str,
) -> Result<SManga, SourceError> {
    let info_sel = parse_selector(".comic-info")?;
    let tags_sel = parse_selector(".tags a")?;
    let title_sel = parse_selector(".info-title")?;
    let thumb_sel = parse_selector(".comic-intro img.img-thumbnail")?;
    let author_sel = parse_selector("a[href*=\"/tac-gia/\"]")?;
    let status_sel = parse_selector(".comic-stt")?;
    let group_sel = parse_selector("a[href*=\"/nhom-dich/\"]")?;
    let follow_sel = parse_selector(".follow-number")?;

    let info = document
        .select(&info_sel)
        .next()
        .ok_or(SourceError::NotFound)?;
    let genres: Vec<String> = info.select(&tags_sel).map(jsoup_text).collect();
    let title = document
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing info title".to_owned()))?;
    let alt_titles: Vec<String> = adjacent_span_text(info, "Tên khác")?
        .unwrap_or_default()
        .split(';')
        .map(|part| remove_surrounding(part.trim(), "(", ")"))
        .filter(|part| !is_placeholder(part))
        .collect();
    let thumbnail_url = document
        .select(&thumb_sel)
        .next()
        .and_then(|img| cover_url(img, base_url));
    let authors: Vec<String> = info
        .select(&author_sel)
        .map(jsoup_text)
        .filter(|name| !is_placeholder(name))
        .collect();
    let author = (!authors.is_empty()).then(|| authors.join(", "));
    let status = match info.select(&status_sel).next().map(jsoup_text).as_deref() {
        Some("Đang tiến hành") => STATUS_ONGOING,
        Some("Đã hoàn thành") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    };
    let original_language = genres
        .iter()
        .find_map(|genre| comic_type_language(genre))
        .map(str::to_owned);
    let content_rating = parse_content_rating(&genres);
    let rating = parse_rating(info)?;
    let mut desc = MarkdownDescription::default();
    if let Some(summary) = parse_summary(document)? {
        desc.description_text(&summary);
    }
    let description = desc.build();
    let groups: Vec<String> = info
        .select(&group_sel)
        .map(jsoup_text)
        .filter(|name| !is_placeholder(name))
        .collect();
    let extra_info = if groups.is_empty() {
        Vec::new()
    } else {
        vec![ExtraInfo {
            label: "Nhóm dịch".to_owned(),
            value: groups.join(", "),
        }]
    };
    let views = adjacent_span_text(info, "Tổng lượt đọc")?
        .as_deref()
        .and_then(parse_count);
    let followers = document
        .select(&follow_sel)
        .next()
        .and_then(|el| parse_count(&jsoup_text(el)));
    let manga_stats = MangaStats {
        views,
        followers,
        ..MangaStats::default()
    };

    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url,
        author,
        status,
        original_language,
        content_rating,
        rating,
        description,
        genres,
        extra_info,
        stats: manga_stats,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapter_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%d/%m/%Y") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Ho_Chi_Minh
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

pub(crate) fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = parse_selector("tr")?;
    let link_sel = parse_selector("a.text-capitalize")?;
    let span_sel = parse_selector("span")?;
    let td_sel = parse_selector("td")?;

    let mut chapters = Vec::new();
    for row in document.select(&row_sel) {
        let Some(link) = row.select(&link_sel).next() else {
            continue;
        };
        let href = abs_url(base, link, "href");
        let parsed = Url::parse(&href)
            .map_err(|error| SourceError::Other(format!("invalid chapter url {href}: {error}")))?;
        let raw_name = link
            .select(&span_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let after_dash = raw_name
            .rsplit_once("\u{2013} ")
            .map_or(raw_name.as_str(), |(_, after)| after);
        let name = after_dash.replace("Chap Chap", "Chap");
        let date_upload = row
            .select(&td_sel)
            .last()
            .map_or(0, |td| parse_chapter_date(&jsoup_text(td)));
        chapters.push(SChapter {
            url: parsed.path().to_owned(),
            name,
            chapter_number: -1.0,
            number: Some(chapter_number_string(f64::NAN)),
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("img[data-chapter-page]")?;
    let mut pages = Vec::new();
    for (idx, img) in document.select(&img_sel).enumerate() {
        let index = i32::try_from(idx).map_err(|error| SourceError::Other(error.to_string()))?;
        let attr = if img.attr("data-src").is_some() {
            "data-src"
        } else {
            "src"
        };
        pages.push(Page {
            index,
            url: String::new(),
            image_url: Some(abs_url(base, img, attr)),
            music_key: None,
        });
    }
    Ok(pages)
}

pub(crate) fn parse_genres(document: &Html) -> Result<Vec<GenreOption>, SourceError> {
    let link_sel = parse_selector("li a")?;
    let span_sel = parse_selector("span")?;
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<GenreOption> = Vec::new();
    for link in document.select(&link_sel) {
        let has_small_child = link
            .children()
            .any(|child| matches!(child.value(), Node::Element(el) if el.name() == "small"));
        if !has_small_child {
            continue;
        }
        let Some(span) = link.select(&span_sel).next() else {
            continue;
        };
        let name = jsoup_text(span);
        let href = link.attr("href").unwrap_or("");
        let slug = href.rsplit_once('/').map_or(href, |(_, last)| last);
        let path = format!("the-loai/{slug}");
        if let Some(&idx) = by_name.get(&name) {
            if let Some(slot) = out.get_mut(idx) {
                slot.path = path;
            }
        } else {
            by_name.insert(name.clone(), out.len());
            out.push(GenreOption { name, path });
        }
    }
    Ok(out)
}

pub(crate) fn match_series_slug(encoded_path: &str) -> Option<String> {
    let re = SERIES_PATH_RE.as_ref()?;
    re.captures(encoded_path)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
}

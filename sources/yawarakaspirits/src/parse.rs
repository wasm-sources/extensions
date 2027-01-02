use std::collections::HashMap;
use std::sync::LazyLock;

use chrono::NaiveDate;
use ext_common::api::{
    ChapterThumbnail, ExternalLink, ExtraInfo, SChapter, SManga, STATUS_COMPLETED, STATUS_ONGOING,
    SourceError,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::chapter_number_string;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::Url;

const JAPAN_OFFSET_MS: i64 = 9 * 3600 * 1000;
const CHAPTER_THUMB_ASPECT: f64 = 400.0 / 240.0;

static CHAPTER_HREF_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\d_\d+\.html|^index").ok());
static NUMBER_IN_ADDRESS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:第[一二三四五六七八九十百]|最終|\d{4}年)").ok());
static CREDIT_ROLE_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?:^|[\s\u{3000}／/])(原作|原案|漫画|作画)(?:・\S+?)?[\s\u{3000}：:／/]+").ok()
});
static CREDIT_END_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"[\s\u{3000}]*(?:[（(\[［©／/]|[\s\u{3000}](?:原作|漫画|作画|監修|キャラクター))")
        .ok()
});
static RUBY_STRIP_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?is)<(?:rp|rt)\b[^>]*>.*?</(?:rp|rt)>").ok());

pub(crate) fn parse_selector(query: &str) -> Result<Selector, SourceError> {
    Selector::parse(query).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn clean_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

pub(crate) fn abs_url(base: &Url, raw: &str) -> Option<String> {
    base.join(raw.trim()).ok().map(String::from)
}

pub(crate) fn parse_manga_list(
    document: &Html,
    base: &Url,
    section: &str,
) -> Result<Vec<SManga>, SourceError> {
    let link_sel = parse_selector(&format!("{section} li a"))?;
    let img_sel = parse_selector("img")?;
    let strong_sel = parse_selector("strong")?;
    let mut mangas = Vec::new();
    for link in document.select(&link_sel) {
        let Some(img) = link.select(&img_sel).next() else {
            continue;
        };
        let Some(strong) = link.select(&strong_sel).next() else {
            continue;
        };
        let Some(href) = link.attr("href") else {
            continue;
        };
        let Ok(resolved) = base.join(href) else {
            continue;
        };
        let Some(src) = img.attr("src").and_then(|value| abs_url(base, value)) else {
            continue;
        };
        mangas.push(SManga {
            url: resolved.path().to_owned(),
            title: Some(clean_text(strong)),
            thumbnail_url: Some(src),
            ..Default::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn parse_credits(raw: &str) -> HashMap<String, String> {
    let mut people = HashMap::new();
    let Some(role_re) = CREDIT_ROLE_REGEX.as_ref() else {
        return people;
    };
    let end_re = CREDIT_END_REGEX.as_ref();
    let mut offset = 0;
    while let Some(cap) = role_re.captures(&raw[offset..]) {
        let Some(full) = cap.get(0) else {
            break;
        };
        let Some(role) = cap.get(1) else {
            break;
        };
        let value_start = offset + full.end();
        let rest = &raw[value_start..];
        let value_end = end_re
            .and_then(|re| re.find(rest).map(|m| m.start()))
            .unwrap_or(rest.len());
        let name = rest[..value_end].trim();
        if !name.is_empty() {
            people.insert(role.as_str().to_owned(), name.to_owned());
        }
        offset = value_start + value_end;
        if offset >= raw.len() {
            break;
        }
    }
    people
}

fn strip_ruby(html: &str) -> String {
    RUBY_STRIP_REGEX.as_ref().map_or_else(
        || html.to_owned(),
        |re| re.replace_all(html, "").into_owned(),
    )
}

pub(crate) fn parse_details(
    url: &str,
    document: &Html,
    base: &Url,
    card_html: Option<&str>,
    card_img_src: Option<String>,
) -> Result<SManga, SourceError> {
    let header_sel = parse_selector("header.header")?;
    let header = document
        .select(&header_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing header".to_owned()))?;
    let strong_sel = parse_selector("p strong")?;
    let credits = header.select(&strong_sel).next().map(clean_text);
    let people = credits.as_deref().map_or_default(parse_credits);

    let img_sel = parse_selector("img")?;
    let banner = header
        .select(&img_sel)
        .next()
        .and_then(|el| el.attr("src"))
        .and_then(|src| abs_url(base, src));

    let slug_part = url.split('/').nth(1).unwrap_or_default();
    let book_needle = format!("/{slug_part}_");
    let pickup_sel = parse_selector("div.pickup__image img")?;
    let book = document
        .select(&pickup_sel)
        .find(|el| el.attr("src").is_some_and(|src| src.contains(&book_needle)))
        .and_then(|el| el.attr("src"))
        .and_then(|src| abs_url(base, src));

    let h2_sel = parse_selector("h2")?;
    let title = header
        .select(&h2_sel)
        .next()
        .map(clean_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;

    let author = people
        .get("原作")
        .or_else(|| people.get("原案"))
        .cloned()
        .or_else(|| credits.clone());
    let artist = people
        .get("漫画")
        .or_else(|| people.get("作画"))
        .cloned()
        .or_else(|| {
            if people.is_empty() {
                None
            } else {
                credits
                    .as_deref()
                    .map(|value| value.split('／').next().unwrap_or(value).to_owned())
            }
        });

    let msg_sel = parse_selector("section.page__message p")?;
    let desc_html = document
        .select(&msg_sel)
        .next()
        .map(|el| el.html())
        .or_else(|| card_html.map(str::to_owned));
    let mut desc_builder = MarkdownDescription::default();
    if let Some(raw_html) = desc_html {
        desc_builder.description_html(&strip_ruby(&raw_html), base.as_str(), false);
    }

    let final_sel = parse_selector("section.page__read dt")?;
    let has_final = document
        .select(&final_sel)
        .any(|dt| clean_text(dt).contains("最終話"));
    let status = if banner.is_none() || card_html.is_none() && card_img_src.is_none() || has_final {
        STATUS_COMPLETED
    } else {
        STATUS_ONGOING
    };

    let thumbnail_url = book.or_else(|| banner.clone()).or(card_img_src);

    let (external_links, extra_info) = parse_links_and_extra(document)?;

    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        thumbnail_url,
        artist,
        author,
        description: desc_builder.build(),
        status,
        initialized: true,
        banner,
        external_links,
        extra_info,
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(
    url: &str,
    document: &Html,
    base: &Url,
) -> Result<Vec<SChapter>, SourceError> {
    let info_link_sel = parse_selector("section.page__info a")?;
    let dt_sel = parse_selector("dt")?;
    let mut dates = HashMap::new();
    for link in document.select(&info_link_sel) {
        if let (Some(dt), Some(href)) = (link.select(&dt_sel).next(), link.attr("href"))
            && let Some(full) = abs_url(base, href)
        {
            dates.insert(full, clean_text(dt));
        }
    }

    let read_link_sel = parse_selector("section.page__read a")?;
    let dt_dd_sel = parse_selector("dt, dd")?;
    let img_sel = parse_selector("img")?;
    let mut chapters = Vec::new();
    for link in document.select(&read_link_sel) {
        let Some(href) = link.attr("href") else {
            continue;
        };
        if !CHAPTER_HREF_REGEX
            .as_ref()
            .is_some_and(|re| re.is_match(href))
        {
            continue;
        }
        let Ok(resolved) = base.join(href) else {
            continue;
        };
        let name = link
            .select(&dt_dd_sel)
            .map(clean_text)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let file = href.rsplit('/').next().unwrap_or(href);
        let (chapter_number, number) = if file.starts_with("sp") {
            (-1.0, None)
        } else if NUMBER_IN_ADDRESS
            .as_ref()
            .is_some_and(|re| re.is_match(&name))
        {
            let parsed = file.split('_').next().unwrap_or(file).parse::<f64>().ok();
            (
                parsed.map_or(-1.0, f64_to_f32),
                parsed.map(chapter_number_string),
            )
        } else {
            (-1.0, Some(chapter_number_string(f64::NAN)))
        };
        let date_upload = dates
            .get(resolved.as_str())
            .and_then(|raw| parse_japan_date(raw))
            .unwrap_or(0);
        let thumbnail = link
            .select(&img_sel)
            .next()
            .and_then(|img| img.attr("src"))
            .and_then(|src| abs_url(base, src))
            .map(|thumb_url| ChapterThumbnail {
                url: thumb_url,
                aspect_ratio: CHAPTER_THUMB_ASPECT,
            });
        chapters.push(SChapter {
            url: resolved.path().to_owned(),
            name,
            chapter_number,
            date_upload,
            thumbnail,
            number,
            ..Default::default()
        });
    }

    if chapters.is_empty()
        && let Some(oneshot) = parse_oneshot(url, document)?
    {
        chapters.push(oneshot);
    }
    Ok(chapters)
}

fn parse_oneshot(url: &str, document: &Html) -> Result<Option<SChapter>, SourceError> {
    let pages_sel = parse_selector("div.page__detail__vertical img")?;
    let has_pages = document
        .select(&pages_sel)
        .any(|img| img.attr("src").is_some_and(|src| src.contains("//cdn.")));
    if !has_pages {
        return Ok(None);
    }
    let header_sel = parse_selector("header.header")?;
    let Some(header) = document.select(&header_sel).next() else {
        return Ok(None);
    };
    let h3_sel = parse_selector("h3")?;
    let date_sel = parse_selector("span.-date")?;
    let name = header
        .select(&h3_sel)
        .next()
        .map_or_else(|| "読み切り".to_owned(), clean_text);
    let date_upload = header
        .select(&date_sel)
        .next()
        .map(clean_text)
        .and_then(|raw| raw.split_once(": ").map(|(_, rest)| rest.to_owned()))
        .and_then(|raw| parse_japan_date(&raw))
        .unwrap_or(0);
    Ok(Some(SChapter {
        url: url.to_owned(),
        name,
        chapter_number: -1.0,
        date_upload,
        ..Default::default()
    }))
}

pub(crate) fn parse_japan_date(raw: &str) -> Option<i64> {
    let date = NaiveDate::parse_from_str(raw.trim(), "%Y/%m/%d").ok()?;
    let dt = date.and_hms_opt(0, 0, 0)?;
    Some(dt.and_utc().timestamp_millis() - JAPAN_OFFSET_MS)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "chapter numbers fit within f32 precision"
)]
const fn f64_to_f32(value: f64) -> f32 {
    value as f32
}

fn parse_links_and_extra(
    document: &Html,
) -> Result<(Vec<ExternalLink>, Vec<ExtraInfo>), SourceError> {
    let ext_sel = parse_selector("section.page__read a[href^=http]")?;
    let dt_sel = parse_selector("dt")?;
    let mut external_links = Vec::new();
    for link in document.select(&ext_sel) {
        if let (Some(dt), Some(href)) = (link.select(&dt_sel).next(), link.attr("href")) {
            external_links.push(ExternalLink {
                label: clean_text(dt),
                url: href.to_owned(),
                language: None,
            });
        }
    }
    let info_dd_sel = parse_selector("section.page__info dd")?;
    let mut extra_info = Vec::new();
    if let Some(notice) = document
        .select(&info_dd_sel)
        .map(clean_text)
        .find(|text| text.contains("次回更新日"))
    {
        extra_info.push(ExtraInfo {
            label: "お知らせ".to_owned(),
            value: notice,
        });
    }
    Ok((external_links, extra_info))
}

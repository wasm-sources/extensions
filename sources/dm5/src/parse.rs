use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::metadata::rating_from_scale;
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::html::{
    abs_url, encode_query_component, jsoup_text, own_text, parse_selector, strip_domain,
    substring_after, substring_before,
};
use crate::unpacker::unpack;

static CHAPTER_ID_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(\d+)/?$").ok());

pub(crate) fn parse_popular_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let sel_item = parse_selector("ul.mh-list > li > div.mh-item")?;
    let sel_title = parse_selector("h2.title > a")?;
    let sel_cover = parse_selector("p.mh-cover")?;
    let mut mangas = Vec::new();
    for el in doc.select(&sel_item) {
        let link = el
            .select(&sel_title)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title link".to_owned()))?;
        let thumbnail_url = el.select(&sel_cover).next().map(|cover| {
            let style = cover.attr("style").unwrap_or("");
            substring_before(substring_after(style, "url("), ")").to_owned()
        });
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

pub(crate) fn parse_search_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let sel_item = parse_selector("ul.mh-list > li, div.banner_detail_form")?;
    let sel_title = parse_selector(".title > a")?;
    let sel_img = parse_selector("img")?;
    let sel_cover = parse_selector("p.mh-cover")?;
    let mut mangas = Vec::new();
    for el in doc.select(&sel_item) {
        let link = el
            .select(&sel_title)
            .next()
            .ok_or_else(|| SourceError::Other("missing search result title link".to_owned()))?;
        let thumbnail_url = el
            .select(&sel_img)
            .next()
            .map(|img| abs_url(base, img, "src"))
            .or_else(|| {
                el.select(&sel_cover).next().map(|cover| {
                    let style = cover.attr("style").unwrap_or("");
                    substring_before(substring_after(style, "url("), ")").to_owned()
                })
            });
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let sel_next = parse_selector("div.page-pagination a")?;
    Ok(doc.select(&sel_next).any(|el| jsoup_text(el).contains('>')))
}

pub(crate) fn has_details(doc: &Html) -> Result<bool, SourceError> {
    let sel = parse_selector("div.banner_detail_form")?;
    Ok(doc.select(&sel).next().is_some())
}

pub(crate) fn parse_back_url(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let sel = parse_selector("a.back")?;
    Ok(doc.select(&sel).next().map(|el| abs_url(base, el, "href")))
}

pub(crate) fn parse_details(doc: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    let sel_details = parse_selector("div.banner_detail_form")?;
    let sel_title = parse_selector("p.title")?;
    let sel_score = parse_selector("p.title span.score")?;
    let sel_img = parse_selector("img")?;
    let sel_author = parse_selector("p.subtitle > a")?;
    let sel_genre = parse_selector("p.tip a")?;
    let sel_content = parse_selector("p.content")?;
    let sel_span = parse_selector("span")?;
    let sel_status = parse_selector("p.tip > span > span")?;

    let details = doc
        .select(&sel_details)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga details container".to_owned()))?;
    let title_el = details
        .select(&sel_title)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;

    manga.title = Some(own_text(title_el));
    manga.thumbnail_url = details
        .select(&sel_img)
        .next()
        .map(|img| abs_url(base, img, "src"));
    manga.author = details.select(&sel_author).next().map(jsoup_text);
    manga.artist.clone_from(&manga.author);

    let genres: Vec<String> = details
        .select(&sel_genre)
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect();
    manga.genre = None;
    manga.genres = genres;

    let rating = details
        .select(&sel_score)
        .next()
        .and_then(|el| jsoup_text(el).trim_end_matches('分').parse::<f64>().ok());
    let content = details.select(&sel_content).next().map(|el| {
        let mut text = own_text(el);
        if let Some(span) = el.select(&sel_span).next() {
            text.push_str(&own_text(span));
        }
        text
    });
    manga.description = content
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    manga.rating = rating.and_then(|value| rating_from_scale(value, 10.0, None));

    manga.status = match details
        .select(&sel_status)
        .next()
        .map(jsoup_text)
        .as_deref()
    {
        Some("连载中") => 1,
        Some("已完结") => 2,
        _ => 0,
    };
    Ok(())
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    source_name: &str,
    sort_chapter: bool,
) -> Result<Vec<SChapter>, SourceError> {
    let sel_warning = parse_selector(".warning-bar")?;
    if let Some(warning) = doc.select(&sel_warning).next() {
        return Err(SourceError::Other(jsoup_text(warning)));
    }
    let sel_container = parse_selector("div#chapterlistload")?;
    let container = doc.select(&sel_container).next().ok_or_else(|| {
        SourceError::Other(format!(
            "请到 WebView 确认；切换网络环境后可尝试扩展设置里面的\u{201C}（{source_name}专用）清除 Cookie\u{201D}"
        ))
    })?;

    let sel_group_title = parse_selector(".detail-list-title > a.block")?;
    let sel_link = parse_selector("li > a")?;
    let sel_title = parse_selector("p.title")?;
    let sel_lock = parse_selector(".detail-lock, .view-lock")?;
    let sel_tip = parse_selector("p.tip")?;
    let sel_order = parse_selector("div.detail-list-title a.order")?;

    let titles: Vec<String> = doc
        .select(&sel_group_title)
        .map(|el| substring_before(&jsoup_text(el), "（").to_owned())
        .collect();

    let mut chapters = Vec::new();
    for (idx, ul) in container
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|el| el.value().name() == "ul")
        .enumerate()
    {
        for link in ul.select(&sel_link) {
            let mut name = link
                .select(&sel_title)
                .next()
                .map_or_else(|| jsoup_text(link), jsoup_text);
            if link.select(&sel_lock).next().is_some() {
                name = format!("\u{1F512} {name}");
            }
            let date_upload = link
                .select(&sel_tip)
                .next()
                .map_or(0, |el| parse_date(&jsoup_text(el)));
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name,
                scanlator: None,
                scanlators: titles.get(idx).cloned().into_iter().collect(),
                number: Some("nan".to_owned()),
                date_upload,
                ..SChapter::default()
            });
        }
    }

    if sort_chapter {
        chapters.sort_by_key(|chapter| std::cmp::Reverse(chapter_id(&chapter.url)));
        return Ok(chapters);
    }
    if doc
        .select(&sel_order)
        .next()
        .is_some_and(|el| jsoup_text(el) == "正序")
    {
        chapters.reverse();
    }
    Ok(chapters)
}

fn chapter_id(url: &str) -> i64 {
    CHAPTER_ID_REGEX
        .as_ref()
        .and_then(|re| re.captures(url))
        .and_then(|caps| caps.get(1))
        .and_then(|m| m.as_str().parse::<i64>().ok())
        .unwrap_or(0)
}

pub(crate) fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d") else {
        return 0;
    };
    let Some(datetime) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(8 * 3600) else {
        return 0;
    };
    offset
        .from_local_datetime(&datetime)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

pub(crate) fn parse_pages(
    doc: &Html,
    base: &Url,
    chapter_url: &str,
    base_url: &str,
    chapter_comments: bool,
) -> Result<Vec<Page>, SourceError> {
    let sel_images = parse_selector("div#barChapter > img.load-src")?;
    let sel_script = parse_selector("script")?;
    let sel_pay_subtitle = parse_selector("div.view-pay-form p.subtitle")?;

    let script = doc
        .select(&sel_script)
        .map(|el| el.text().collect::<String>())
        .find(|data| data.to_lowercase().contains("dm5_mid"))
        .ok_or_else(|| SourceError::Other("missing DM5_MID script".to_owned()))?;

    if !script.contains("DM5_VIEWSIGN_DT") {
        let message = doc.select(&sel_pay_subtitle).next().map_or_else(
            || "Required viewsign data missing from script".to_owned(),
            jsoup_text,
        );
        return Err(SourceError::Other(message));
    }

    let cid = substring_before(substring_after(&script, "var DM5_CID="), ";");
    let images: Vec<ElementRef<'_>> = doc.select(&sel_images).collect();
    let mut result = if images.is_empty() {
        build_chapterfun_pages(chapter_url, &script, cid)?
    } else {
        images
            .into_iter()
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter_url.to_owned(),
                image_url: Some(abs_url(base, img, "data-src")),
                music_key: None,
            })
            .collect()
    };

    if chapter_comments {
        append_comment_pages(&mut result, chapter_url, base_url, &script, cid)?;
    }
    Ok(result)
}

fn build_chapterfun_pages(
    chapter_url: &str,
    script: &str,
    cid: &str,
) -> Result<Vec<Page>, SourceError> {
    let mid = substring_before(substring_after(script, "var DM5_MID="), ";");
    let dt = substring_before(substring_after(script, "var DM5_VIEWSIGN_DT=\""), "\";");
    let sign = substring_before(substring_after(script, "var DM5_VIEWSIGN=\""), "\";");
    let count: i32 = substring_before(substring_after(script, "var DM5_IMAGE_COUNT="), ";")
        .parse()
        .map_err(|error| SourceError::Other(format!("invalid DM5_IMAGE_COUNT: {error}")))?;

    let mut endpoint = Url::parse(chapter_url)
        .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
    endpoint
        .path_segments_mut()
        .map_err(|()| SourceError::Other("cannot append chapterfun.ashx".to_owned()))?
        .pop_if_empty()
        .push("chapterfun.ashx");

    let chapter_id_q = encode_query_component(cid);
    let manga_id_q = encode_query_component(mid);
    let dt_q = encode_query_component(dt);
    let sign_q = encode_query_component(sign);

    let mut pages = Vec::new();
    for page in 1..=count {
        let mut page_url = endpoint.clone();
        page_url.set_query(Some(&format!(
            "cid={chapter_id_q}&page={page}&key=&language=1&gtk=6&_cid={chapter_id_q}&_mid={manga_id_q}&_dt={dt_q}&_sign={sign_q}"
        )));
        pages.push(Page {
            index: page,
            url: page_url.to_string(),
            image_url: None,
            music_key: None,
        });
    }
    Ok(pages)
}

fn append_comment_pages(
    result: &mut Vec<Page>,
    chapter_url: &str,
    base_url: &str,
    script: &str,
    cid: &str,
) -> Result<(), SourceError> {
    let page_size_str = substring_before(substring_after(script, "var DM5_PAGEPCOUNT = "), ";");
    let tid = substring_before(substring_after(script, "var DM5_TIEBATOPICID='"), "'");
    let page_size: i32 = page_size_str
        .parse()
        .map_err(|error| SourceError::Other(format!("invalid DM5_PAGEPCOUNT: {error}")))?;
    for page_index in 1..=page_size {
        result.push(Page {
            index: i32::try_from(result.len()).unwrap_or(i32::MAX),
            url: chapter_url.to_owned(),
            image_url: Some(format!(
                "{base_url}/m{cid}/pagerdata.ashx?pageindex={page_index}&pagesize={page_size_str}&tid={tid}&cid={cid}&t=9"
            )),
            music_key: None,
        });
    }
    Ok(())
}

pub(crate) fn parse_image_url(body: &str) -> String {
    let script = unpack(body);
    let pix = substring_before(substring_after(&script, "var pix=\""), "\"");
    let pvalue = substring_before(substring_after(&script, "var pvalue=[\""), "\"");
    let query = substring_before(substring_after(&script, "pix+pvalue[i]+\""), "\"");
    format!("{pix}{pvalue}{query}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_date_uses_shanghai_midnight() {
        assert_eq!(parse_date("2024-01-01"), 1_704_038_400_000);
        assert_eq!(parse_date("invalid"), 0);
    }

    #[test]
    fn chapter_id_extracts_trailing_digits() {
        assert_eq!(chapter_id("/m1589375/"), 1_589_375);
        assert_eq!(chapter_id("/ch256-1589375/"), 1_589_375);
        assert_eq!(chapter_id("/no-digits/"), 0);
    }
}

use ext_common::api::{ExtraInfo, MangasPage, Page, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use url::Url;

use crate::decrypt::{decrypt, unpack};
use crate::html::{abs_url_opt, first_attr, jsoup_text, own_text, parse_selector};
use crate::markdown::build_description;

#[derive(Deserialize)]
pub(crate) struct ResponseDto {
    pub data: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    chapterid: String,
    chaptername: String,
}

impl ChapterDto {
    pub(crate) fn into_chapter(self, manga_id: &str) -> SChapter {
        SChapter {
            url: format!("{manga_id}/{}", self.chapterid),
            name: self.chaptername,
            number: Some("nan".to_owned()),
            ..SChapter::default()
        }
    }
}

pub(crate) fn remove_surrounding<'a>(s: &'a str, delimiter: &str) -> &'a str {
    if s.len() >= delimiter.len() * 2 && s.starts_with(delimiter) && s.ends_with(delimiter) {
        &s[delimiter.len()..s.len() - delimiter.len()]
    } else {
        s
    }
}

pub(crate) fn must_remove_surrounding<'a>(
    s: &'a str,
    prefix: &str,
    suffix: &str,
) -> Result<&'a str, SourceError> {
    if s.len() >= prefix.len() + suffix.len() && s.starts_with(prefix) && s.ends_with(suffix) {
        Ok(&s[prefix.len()..s.len() - suffix.len()])
    } else {
        Err(SourceError::Other(format!(
            "string doesn't match {prefix}[...]{suffix}"
        )))
    }
}

pub(crate) fn format_manga_url(id: &str, use_legacy_manga_url: bool) -> String {
    if use_legacy_manga_url {
        format!("/{id}/")
    } else {
        id.to_owned()
    }
}

pub(crate) fn parse_ranking(
    doc: &Html,
    base: &Url,
    use_legacy_manga_url: bool,
) -> Result<MangasPage, SourceError> {
    let sel_item = parse_selector(".likedata")?;
    let sel_a = parse_selector("a")?;
    let sel_title = parse_selector(".le-t")?;
    let sel_author = parse_selector(".likeinfo > p")?;
    let sel_desc = parse_selector(".le-j")?;
    let sel_img = parse_selector("img")?;

    let mut mangas = Vec::new();
    for el in doc.select(&sel_item) {
        let href = first_attr(el, &sel_a, "href");
        let id = must_remove_surrounding(href, "/", "/")?;
        let title_el = el
            .select(&sel_title)
            .next()
            .ok_or_else(|| SourceError::Other("missing .le-t".to_owned()))?;
        let author = el.select(&sel_author).next().map(|node| {
            let text = jsoup_text(node);
            text.strip_prefix("作者：").unwrap_or(&text).to_owned()
        });
        let description = build_description(None, el.select(&sel_desc).next(), base);
        let thumbnail_url = el
            .select(&sel_img)
            .next()
            .and_then(|img| abs_url_opt(base, img, "data-src"));
        mangas.push(SManga {
            url: format_manga_url(id, use_legacy_manga_url),
            title: Some(jsoup_text(title_el)),
            author,
            description,
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_search(
    doc: &Html,
    base: &Url,
    use_legacy_manga_url: bool,
) -> Result<MangasPage, SourceError> {
    let sel_item = parse_selector(".item-data > div")?;
    let sel_a = parse_selector("a")?;
    let sel_title = parse_selector(".e-title, .title")?;
    let sel_tip = parse_selector(".tip")?;
    let sel_img = parse_selector("img")?;

    let mut mangas = Vec::new();
    for el in doc.select(&sel_item) {
        let link = el
            .select(&sel_a)
            .next()
            .ok_or_else(|| SourceError::Other("missing a".to_owned()))?;
        let href = link.attr("href").unwrap_or_default();
        let id = must_remove_surrounding(href, "/", "/")?;
        let title_el = el
            .select(&sel_title)
            .next()
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
        let author = el.select(&sel_tip).next().map(jsoup_text);
        let thumbnail_url = el
            .select(&sel_img)
            .next()
            .and_then(|img| abs_url_opt(base, img, "data-src"));
        mangas.push(SManga {
            url: format_manga_url(id, use_legacy_manga_url),
            title: Some(jsoup_text(title_el)),
            author,
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let sel_info = parse_selector(".comicInfo")?;
    let sel_img = parse_selector("img")?;
    let sel_det = parse_selector(".detinfo")?;
    let sel_h1 = parse_selector("h1")?;
    let sel_span = parse_selector("span")?;
    let sel_content = parse_selector(".content")?;

    let comic_info = doc
        .select(&sel_info)
        .next()
        .ok_or_else(|| SourceError::Other("missing .comicInfo".to_owned()))?;
    let thumbnail_url = comic_info
        .select(&sel_img)
        .next()
        .and_then(|img| abs_url_opt(base, img, "data-src"));

    let container = comic_info
        .select(&sel_det)
        .next()
        .ok_or_else(|| SourceError::Other("missing .detinfo".to_owned()))?;
    let title = jsoup_text(
        container
            .select(&sel_h1)
            .next()
            .ok_or_else(|| SourceError::Other("missing h1".to_owned()))?,
    );

    let mut author = None;
    let mut updated = None;
    let mut genres = Vec::new();
    let mut status = 0;

    for span in container.select(&sel_span) {
        let text = own_text(span);
        let mut chars = text.chars();
        let key: String = chars.by_ref().take(4).collect();
        if key.chars().count() < 4 {
            return Err(SourceError::Other(format!("未知字段：{key}")));
        }
        let value = chars.as_str().trim_start();
        match key.as_str() {
            "作 者：" => author = Some(value.to_owned()),
            "更新时间" => updated = Some(value.strip_prefix('：').unwrap_or(value).to_owned()),
            "标 签：" => {
                genres = value
                    .split(' ')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            "状 态：" => {
                status = match value {
                    "连载中" => 1,
                    "已完结" => 2,
                    _ => 0,
                };
            }
            _ => return Err(SourceError::Other(format!("未知字段：{key}"))),
        }
    }

    let description = build_description(None, container.select(&sel_content).next(), base);
    let mut extra_info = Vec::new();
    if let Some(val) = updated.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        extra_info.push(ExtraInfo {
            label: "更新时间".to_owned(),
            value: val.to_owned(),
        });
    }

    Ok(SManga {
        title: Some(title),
        author,
        genre: None,
        genres,
        status,
        description,
        extra_info,
        thumbnail_url,
        ..SManga::default()
    })
}

pub(crate) fn parse_initial_chapters(doc: &Html) -> Result<(Vec<SChapter>, bool), SourceError> {
    let sel_container = parse_selector(".chapterlistload")?;
    let sel_more = parse_selector(".chaplist-more")?;

    let container = doc
        .select(&sel_container)
        .next()
        .ok_or_else(|| SourceError::Other("missing .chapterlistload".to_owned()))?;
    let list = container
        .children()
        .find_map(ElementRef::wrap)
        .ok_or_else(|| SourceError::Other("missing chapter list child".to_owned()))?;

    let mut chapters = Vec::new();
    for el in list.children().filter_map(ElementRef::wrap) {
        let href = el.attr("href").unwrap_or_default();
        let url = must_remove_surrounding(href, "/", ".html")?.to_owned();
        chapters.push(SChapter {
            url,
            name: jsoup_text(el),
            number: Some("nan".to_owned()),
            ..SChapter::default()
        });
    }
    let has_more = container.select(&sel_more).next().is_some();
    Ok((chapters, has_more))
}

pub(crate) fn parse_pages(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let sel_reader = parse_selector(".readerContainer")?;
    let sel_script = parse_selector("script")?;

    let reader = doc
        .select(&sel_reader)
        .next()
        .ok_or_else(|| SourceError::Other("missing .readerContainer".to_owned()))?;
    let id_str = reader.attr("data-id").unwrap_or_default();
    let id: i32 = id_str
        .parse()
        .map_err(|error| SourceError::Other(format!("invalid data-id {id_str}: {error}")))?;

    let script = doc
        .select(&sel_script)
        .find(|el| {
            el.text()
                .collect::<String>()
                .to_lowercase()
                .contains("eval")
        })
        .ok_or_else(|| SourceError::Other("missing packed script".to_owned()))?;
    let script_data: String = script.text().collect();
    let unpacked = unpack(&script_data);
    let encoded = must_remove_surrounding(&unpacked, "var __c0rst96=\"", "\"")?;
    let decrypted = decrypt(encoded, id)?;
    let urls: Vec<String> = serde_json::from_str(&decrypted)
        .map_err(|error| SourceError::Other(format!("invalid page list json: {error}")))?;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_surrounding_requires_both_ends() {
        assert_eq!(remove_surrounding("/GZOQMZS/", "/"), "GZOQMZS");
        assert_eq!(remove_surrounding("/zzzz-missing", "/"), "/zzzz-missing");
        assert_eq!(remove_surrounding("TRrBrxH", "/"), "TRrBrxH");
        assert_eq!(remove_surrounding("/", "/"), "/");
    }

    #[test]
    fn must_remove_surrounding_validates_prefix_and_suffix() {
        assert_eq!(
            must_remove_surrounding("/TRrBrxH/Xcnnuuuf.html", "/", ".html").unwrap(),
            "TRrBrxH/Xcnnuuuf"
        );
        assert!(must_remove_surrounding("/TRrBrxH", "/", "/").is_err());
    }
}

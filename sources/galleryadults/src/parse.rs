use std::sync::LazyLock;

use ext_common::api::ExtraInfo;
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::metadata::to_manga_language;
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::date::{parse_date, parse_datetime_utc, parse_iso_local_date};
use crate::html::{
    abs_url, elements_text, img_attr, jsoup_text, own_text, parse_selector, shorten_title,
    strip_domain, thumbnail_to_full, unescape_html_entities,
};
use crate::sites::{InfoSelector, InfoTagName, LangExtractor, Quirk, Site};

static PAGES_DIV_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[0-9]+ pages?$").ok());

struct MangaDto {
    title: String,
    url: String,
    thumbnail: Option<String>,
    lang: String,
}

#[derive(Deserialize)]
struct ReaderPage {
    page: i32,
    ext: String,
}

pub(crate) fn extract_csrf(doc: &Html) -> Option<String> {
    let sel = parse_selector("[name=csrf-token]").ok()?;
    doc.select(&sel)
        .find_map(|el| el.attr("content"))
        .map(str::to_owned)
}

pub(crate) fn parse_popular_or_latest(
    doc: &Html,
    base: &Url,
    site: &Site,
    short_title: bool,
) -> Result<MangasPage, SourceError> {
    let thumb_sel = parse_selector(&site.popular_manga_selector)?;
    let next_sel = parse_selector(&site.next_page_selector)?;
    let mut mangas = Vec::new();
    for el in doc.select(&thumb_sel) {
        let title = manga_title(el, &site.manga_title_selector, site, short_title)?
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let url = manga_url(el, base, site)?
            .ok_or_else(|| SourceError::Other("missing manga url".to_owned()))?;
        let thumbnail_url = manga_thumbnail(el, base, site)?;
        mangas.push(make_manga(title, &url, thumbnail_url));
    }
    let has_next_page = doc.select(&next_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_sidebar(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("div.item")?;
    let img_sel = parse_selector("img")?;
    let a_sel = parse_selector("a")?;
    let mut mangas = Vec::new();
    for el in doc.select(&item_sel) {
        let Some(title) = el
            .select(&img_sel)
            .next()
            .map(|img| img.attr("alt").unwrap_or("").to_owned())
        else {
            continue;
        };
        let Some(url) = el.select(&a_sel).next().map(|a| abs_url(base, a, "href")) else {
            continue;
        };
        let thumbnail = el.select(&img_sel).next().map(|img| img_attr(base, img));
        mangas.push(make_manga(title, &url, thumbnail));
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_search(
    doc: &Html,
    base: &Url,
    site: &Site,
    short_title: bool,
) -> Result<MangasPage, SourceError> {
    let login_css = if site.has_quirk(Quirk::LoginButtonGoLogin) {
        "button[name=go_login]"
    } else {
        "input[value=Login]"
    };
    let login_sel = parse_selector(login_css)?;
    if base.as_str().contains("/login/") && doc.select(&login_sel).next().is_some() {
        return Err(SourceError::Other(
            "Log in via WebView to view favorites".to_owned(),
        ));
    }
    let next_sel = parse_selector(&site.next_page_selector)?;
    let has_next_page = doc.select(&next_sel).next().is_some();
    let thumb_sel = parse_selector(&site.popular_manga_selector)?;
    let mut unfiltered = Vec::new();
    for el in doc.select(&thumb_sel) {
        let Some(title) = manga_title(el, &site.manga_title_selector, site, short_title)? else {
            continue;
        };
        let Some(url) = manga_url(el, base, site)? else {
            continue;
        };
        let thumbnail = manga_thumbnail(el, base, site)?;
        let lang = element_manga_lang(el, site)?;
        unfiltered.push(MangaDto {
            title,
            url,
            thumbnail,
            lang,
        });
    }
    let manga_lang = site.manga_lang();
    let filtered: Vec<&MangaDto> = unfiltered
        .iter()
        .filter(|m| manga_lang.is_empty() || m.lang == "speechless" || m.lang == manga_lang)
        .collect();
    let chosen: Vec<&MangaDto> = if filtered.is_empty() && has_next_page {
        unfiltered.first().into_iter().collect()
    } else {
        filtered
    };
    let mangas = chosen
        .into_iter()
        .map(|m| make_manga(m.title.clone(), &m.url, m.thumbnail.clone()))
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_random_entry(
    doc: &Html,
    base: &Url,
    base_url: &str,
    site: &Site,
    short_title: bool,
) -> Result<MangasPage, SourceError> {
    let url_str = base.as_str().trim_end_matches('/');
    let id = url_str.rsplit('/').next().unwrap_or("");
    let title = manga_title(doc.root_element(), "h1", site, short_title)?
        .ok_or_else(|| SourceError::Other("missing random entry title".to_owned()))?;
    let thumbnail = get_cover(doc.root_element(), base, site)?;
    let manga = make_manga(
        title,
        &format!("{base_url}/{}/{id}/", site.id_prefix_uri),
        thumbnail,
    );
    Ok(MangasPage {
        mangas: vec![manga],
        has_next_page: false,
    })
}

pub(crate) fn parse_manga_details(
    doc: &Html,
    base: &Url,
    site: &Site,
    short_title: bool,
) -> Result<SManga, SourceError> {
    let top_sel = parse_selector(&site.manga_detail_info_selector)?;
    let top = doc.select(&top_sel).next().ok_or_else(|| {
        SourceError::Other(format!("missing {}", site.manga_detail_info_selector))
    })?;
    let title = manga_title(top, "h1", site, short_title)?.unwrap_or_default();
    let thumbnail_url = get_cover(top, base, site)?;
    let genre = get_info(top, "Tags", site)?;
    let artists = get_info(top, "Artists", site)?;
    let author = if artists.is_empty() {
        get_info(top, "Groups", site)?
    } else {
        artists
    };
    let description = get_description(top, doc, site, short_title)?;
    let extra_info = get_extra_info(top, doc, site)?;
    let alt_titles = get_alt_titles(top, site, short_title, &title)?;
    let language = if site.lang == "all" {
        let langs = get_info_list(top, "Languages", site)?;
        to_manga_language(langs.iter().filter_map(|name| language_tag(name)))
    } else {
        None
    };
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: None,
        author: Some(author),
        description: Some(description),
        genre: Some(genre),
        status: 2,
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        memo: Map::new(),
        alt_titles,
        language,
        extra_info,
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(
    doc: &Html,
    encoded_path: &str,
    site: &Site,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let top_sel = parse_selector(&site.manga_detail_info_selector)?;
    let scanlator = match doc.select(&top_sel).next() {
        Some(top) => Some(get_info(top, "Groups", site)?),
        None => None,
    };
    let date_upload = get_time(doc, site, now_ms)?;
    let mut url = strip_domain(encoded_path);
    if site.has_quirk(Quirk::NormalizeReadToG) {
        url = url.replace("/read/", "/g/");
    }
    Ok(vec![SChapter {
        url,
        name: "Chapter".to_owned(),
        date_upload,
        chapter_number: -1.0,
        scanlator,
        memo: Map::new(),
        ..Default::default()
    }])
}

pub(crate) fn parse_page_list_json(
    doc: &Html,
    base: &Url,
    base_url: &str,
    site: &Site,
) -> Result<Option<Vec<Page>>, SourceError> {
    let Some(json_str) = extract_parse_json(doc, site)? else {
        return Ok(None);
    };
    let Ok(serde_json::Value::Object(images)) = serde_json::from_str(&json_str) else {
        return Ok(None);
    };
    let load_dir = input_id_value(doc, &site.load_dir_selector)?;
    let load_id = input_id_value(doc, &site.load_id_selector)?;
    let gid = gallery_id(doc, site)?;
    let page_url = format!("{base_url}/{}/{gid}", site.page_uri);
    let server = get_server(doc, base, base_url, site)?;
    let images_uri = format!("https://{server}/{load_dir}/{load_id}");
    let mut pages = Vec::with_capacity(images.len());
    for (key, val) in images {
        let val_str = val.to_string().replace('"', "");
        let ext = val_str.split(',').next().unwrap_or("");
        let image_ext = ext_from_code(ext);
        let idx = key
            .parse::<i32>()
            .map_err(|error| SourceError::Other(format!("invalid page key {key}: {error}")))?;
        pages.push(Page {
            index: idx,
            url: format!("{page_url}/{idx}/"),
            image_url: Some(format!("{images_uri}/{key}.{image_ext}")),
            music_key: None,
        });
    }
    pages.sort_by_key(|p| p.index);
    Ok(Some(pages))
}

pub(crate) fn parse_page_list_hentaiclap(
    doc: &Html,
    base: &Url,
    base_url: &str,
    site: &Site,
) -> Result<Vec<Page>, SourceError> {
    let server = get_server(doc, base, base_url, site)?;
    let load_dir = input_id_value(doc, &site.load_dir_selector)?;
    let load_id = input_id_value(doc, &site.load_id_selector)?;
    let images_uri = format!("https://{server}/{load_dir}/{load_id}");
    let sel = parse_selector("script")?;
    let script_el = doc
        .select(&sel)
        .find(|el| {
            el.text()
                .collect::<String>()
                .to_lowercase()
                .contains("var g_th")
        })
        .ok_or_else(|| SourceError::Other("missing g_th script".to_owned()))?;
    let data: String = script_el.text().collect();
    let json_str = data
        .split_once("var g_th = ")
        .map_or(data.as_str(), |(_, rest)| rest)
        .split_once(';')
        .map_or("", |(head, _)| head)
        .trim();
    let images: std::collections::HashMap<String, String> = serde_json::from_str(json_str)
        .map_err(|error| SourceError::Other(format!("invalid g_th json: {error}")))?;
    let mut entries: Vec<(i32, String, String)> = Vec::with_capacity(images.len());
    for (k, v) in images {
        let num = k
            .parse::<i32>()
            .map_err(|error| SourceError::Other(format!("invalid page key {k}: {error}")))?;
        entries.push((num, k, v));
    }
    entries.sort_by_key(|(num, _, _)| *num);
    Ok(entries
        .into_iter()
        .enumerate()
        .map(|(index, (_, number, info))| {
            let ext = ext_from_code(info.split(',').next().unwrap_or(""));
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{images_uri}/{number}.{ext}")),
                music_key: None,
            }
        })
        .collect())
}

pub(crate) fn parse_page_list_hentairox(
    doc: &Html,
    base: &Url,
    base_url: &str,
    site: &Site,
    gid: &str,
) -> Result<Vec<Page>, SourceError> {
    let script_sel = parse_selector("script#readerPagesJson")?;
    let pages_json: String = doc
        .select(&script_sel)
        .next()
        .ok_or_else(|| SourceError::Other("Failed to load page list".to_owned()))?
        .text()
        .collect();
    let img_sel = parse_selector("img#readerImg")?;
    let img_url = doc
        .select(&img_sel)
        .next()
        .map(|img| img_attr(base, img))
        .filter(|u| !u.is_empty())
        .ok_or_else(|| SourceError::Other("Failed to load page list".to_owned()))?;
    let images_uri = img_url
        .rsplit_once('/')
        .map_or(img_url.as_str(), |(u, _)| u);
    let reader_pages: Vec<ReaderPage> = serde_json::from_str(&pages_json)
        .map_err(|error| SourceError::Other(format!("invalid readerPagesJson: {error}")))?;
    Ok(reader_pages
        .into_iter()
        .map(|p| Page {
            index: p.page - 1,
            url: format!("{base_url}/{}/{gid}/{}/", site.page_uri, p.page),
            image_url: Some(format!("{images_uri}/{}.{}", p.page, p.ext)),
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_page_list_cover_sibling_webp(
    doc: &Html,
    base: &Url,
    site: &Site,
) -> Result<Vec<Page>, SourceError> {
    let cover = get_cover(doc.root_element(), base, site)?
        .ok_or_else(|| SourceError::Other("missing cover image".to_owned()))?;
    let images_url = cover.rsplit_once('/').map_or(cover.as_str(), |(u, _)| u);
    let total = total_pages(doc, site)?
        .trim()
        .parse::<i32>()
        .map_err(|error| SourceError::Other(format!("invalid total pages: {error}")))?;
    Ok((1..=total)
        .map(|n| Page {
            index: n - 1,
            url: String::new(),
            image_url: Some(format!("{images_url}/{n}.webp")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_page_list_page_by_page(
    doc: &Html,
    base_url: &str,
    site: &Site,
) -> Result<Vec<Page>, SourceError> {
    let total = total_pages(doc, site)?
        .trim()
        .parse::<i32>()
        .map_err(|error| SourceError::Other(format!("invalid total pages: {error}")))?;
    let gid = gallery_id(doc, site)?;
    let page_url = format!("{base_url}/{}/{gid}", site.page_uri);
    Ok((1..=total)
        .map(|idx| Page {
            index: idx,
            url: format!("{page_url}/{idx}/"),
            image_url: None,
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_thumb_urls(
    doc: &Html,
    base: &Url,
    selector: &str,
) -> Result<Vec<String>, SourceError> {
    let a_sel = parse_selector(selector)?;
    let img_sel = parse_selector("img")?;
    let mut urls = Vec::new();
    for a in doc.select(&a_sel) {
        if let Some(img) = a.select(&img_sel).next() {
            urls.push(img_attr(base, img));
        }
    }
    Ok(urls)
}

pub(crate) fn parse_page_list_dummy(
    doc: &Html,
    base: &Url,
    base_url: &str,
    site: &Site,
) -> Result<Vec<Page>, SourceError> {
    let load_dir = input_id_value(doc, &site.load_dir_selector)?;
    let load_id = input_id_value(doc, &site.load_id_selector)?;
    let server = get_server(doc, base, base_url, site)?;
    let images_uri = format!("https://{server}/{load_dir}/{load_id}");
    let img_sel = parse_selector(&format!("{} img", site.thumbnail_selector))?;
    let mut thumb_urls: Vec<String> = doc
        .select(&img_sel)
        .map(|img| img_attr(base, img))
        .collect();
    let total = total_pages(doc, site)?;
    if let Ok(total_num) = total.trim().parse::<usize>()
        && total_num > thumb_urls.len()
        && let Some(first) = thumb_urls.first()
    {
        let ext = first.rsplit('.').next().unwrap_or("jpg").to_owned();
        let start = thumb_urls.len() + 1;
        for idx in start..=total_num {
            thumb_urls.push(format!("{images_uri}/{idx}t.{ext}"));
        }
    }
    Ok(thumb_urls_to_pages(&thumb_urls))
}

pub(crate) fn thumb_urls_to_pages(thumb_urls: &[String]) -> Vec<Page> {
    thumb_urls
        .iter()
        .enumerate()
        .map(|(idx, url)| Page {
            index: i32::try_from(idx).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(thumbnail_to_full(url)),
            music_key: None,
        })
        .collect()
}

pub(crate) fn parse_image_url(doc: &Html, base: &Url) -> Result<String, SourceError> {
    let sel = parse_selector("img#gimg, img#fimg, img#readerImg")?;
    Ok(doc
        .select(&sel)
        .next()
        .map_or_default(|img| img_attr(base, img)))
}

pub(crate) fn input_id_value(doc: &Html, id: &str) -> Result<String, SourceError> {
    let sel = parse_selector(&format!("input[id=\"{id}\"]"))?;
    Ok(doc
        .select(&sel)
        .find_map(|el| el.attr("value"))
        .unwrap_or("")
        .to_owned())
}

pub(crate) fn total_pages(doc: &Html, site: &Site) -> Result<String, SourceError> {
    if site.has_quirk(Quirk::DataAttrGalleryMeta) {
        let sel = parse_selector("[data-total-pages]")?;
        return Ok(doc
            .select(&sel)
            .find_map(|el| el.attr("data-total-pages"))
            .unwrap_or("")
            .to_owned());
    }
    if site.has_quirk(Quirk::TotalPagesInfoDiv) {
        let sel = parse_selector("#info > div")?;
        for el in doc.select(&sel) {
            let text = own_text(el);
            if PAGES_DIV_RE.as_ref().is_some_and(|re| re.is_match(&text)) {
                return Ok(text.split(' ').next().unwrap_or("").to_owned());
            }
        }
        return Ok(String::new());
    }
    if site.has_quirk(Quirk::TotalPagesThumbsGrid) {
        let sel = parse_selector("#js-thumbs-grid")?;
        return Ok(doc
            .select(&sel)
            .next()
            .and_then(|el| el.attr("data-total-pages"))
            .unwrap_or("")
            .to_owned());
    }
    if site.has_quirk(Quirk::TotalPagesFromInfo) {
        return get_info(doc.root_element(), "Pages", site);
    }
    input_id_value(doc, &site.total_pages_selector)
}

pub(crate) fn gallery_id(doc: &Html, site: &Site) -> Result<String, SourceError> {
    if site.has_quirk(Quirk::DataAttrGalleryMeta) {
        let sel = parse_selector("[data-gallery-id]")?;
        return Ok(doc
            .select(&sel)
            .find_map(|el| el.attr("data-gallery-id"))
            .unwrap_or("")
            .to_owned());
    }
    input_id_value(doc, &site.gallery_id_selector)
}

fn ext_from_code(ext: &str) -> &'static str {
    match ext {
        "p" => "png",
        "b" => "bmp",
        "g" => "gif",
        "w" => "webp",
        _ => "jpg",
    }
}

fn make_manga(title: String, raw_url: &str, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url: strip_domain(raw_url),
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn manga_full_title(
    el: ElementRef<'_>,
    selector: &str,
    site: &Site,
) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(selector)?;
    let full = el.select(&sel).next().map(jsoup_text);
    Ok(full.map(|t| {
        if site.has_quirk(Quirk::DoubleUnescapeTitle) {
            unescape_html_entities(&t)
        } else {
            t
        }
    }))
}

fn manga_title(
    el: ElementRef<'_>,
    selector: &str,
    site: &Site,
    short_title: bool,
) -> Result<Option<String>, SourceError> {
    let full = manga_full_title(el, selector, site)?;
    Ok(full.map(|t| if short_title { shorten_title(&t) } else { t }))
}

fn manga_url(el: ElementRef<'_>, base: &Url, site: &Site) -> Result<Option<String>, SourceError> {
    let raw = if site.manga_url_selector.is_empty() {
        Some(abs_url(base, el, "href"))
    } else {
        let sel = parse_selector(&site.manga_url_selector)?;
        el.select(&sel).next().map(|a| abs_url(base, a, "href"))
    };
    Ok(raw.map(|u| {
        if site.has_quirk(Quirk::NormalizeReadToG) {
            u.replace("/read/", "/g/")
        } else {
            u
        }
    }))
}

fn img_with_fallback(base: &Url, img: ElementRef<'_>, site: &Site) -> Option<String> {
    let url = img_attr(base, img);
    if !site.has_quirk(Quirk::FallbackImageFragment) {
        return Some(url);
    }
    if url.is_empty() {
        return None;
    }
    let fallbacks = img.attr("data-fallbacks").unwrap_or("");
    if fallbacks.trim().is_empty() {
        Some(url)
    } else {
        Some(format!("{url}#fallback{fallbacks}"))
    }
}

fn manga_thumbnail(
    el: ElementRef<'_>,
    base: &Url,
    site: &Site,
) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(&site.manga_thumbnail_selector)?;
    Ok(el
        .select(&sel)
        .next()
        .and_then(|img| img_with_fallback(base, img, site)))
}

fn get_cover(el: ElementRef<'_>, base: &Url, site: &Site) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(&site.cover_selector)?;
    Ok(el
        .select(&sel)
        .next()
        .and_then(|img| img_with_fallback(base, img, site)))
}

fn last_segment(href: &str) -> String {
    href.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_owned()
}

fn element_manga_lang(el: ElementRef<'_>, site: &Site) -> Result<String, SourceError> {
    let manga_lang = site.manga_lang();
    match &site.lang_extractor {
        LangExtractor::Default => Ok(manga_lang.to_owned()),
        LangExtractor::HrefLastSegment { selector } => {
            let sel = parse_selector(selector)?;
            let href = el.select(&sel).find_map(|e| e.attr("href")).unwrap_or("");
            Ok(last_segment(href))
        }
        LangExtractor::AnchorHasChildHref { child_selector } => {
            let a_sel = parse_selector("a")?;
            let child_sel = parse_selector(child_selector)?;
            let href = el
                .select(&a_sel)
                .find(|a| a.select(&child_sel).next().is_some())
                .and_then(|a| a.attr("href"))
                .unwrap_or("");
            Ok(last_segment(href))
        }
        LangExtractor::HentaiEra => extract_hentaiera_lang(el, manga_lang),
        LangExtractor::DataLanguagesHentaiFox => Ok(extract_hentaifox_lang(el, manga_lang)),
        LangExtractor::DataLanguagesNhentaiXxx => Ok(extract_nhentaixxx_lang(el, manga_lang)),
    }
}

fn extract_hentaiera_lang(el: ElementRef<'_>, manga_lang: &str) -> Result<String, SourceError> {
    let a_sel = parse_selector("a")?;
    let flag_sel = parse_selector(".g_flag")?;
    if let Some(href) = el
        .select(&a_sel)
        .find(|a| a.select(&flag_sel).next().is_some())
        .and_then(|a| a.attr("href"))
    {
        return Ok(last_segment(href));
    }
    if let Some(flag) = el.select(&flag_sel).next() {
        for class in flag.value().classes() {
            if let Some(code) = class.strip_prefix("flag-") {
                let mapped = match code {
                    "en" | "us" => Some("english"),
                    "jp" => Some("japanese"),
                    "es" => Some("spanish"),
                    "fr" => Some("french"),
                    "kr" => Some("korean"),
                    "de" => Some("german"),
                    "ru" => Some("russian"),
                    _ => None,
                };
                if let Some(lang) = mapped {
                    return Ok(lang.to_owned());
                }
            }
        }
    }
    Ok(manga_lang.to_owned())
}

fn extract_hentaifox_lang(el: ElementRef<'_>, manga_lang: &str) -> String {
    let lang_code = match manga_lang {
        "english" => Some("1"),
        "translated" => Some("2"),
        "japanese" => Some("5"),
        "chinese" => Some("6"),
        "korean" => Some("11"),
        _ => None,
    };
    let attr = el.attr("data-languages").unwrap_or("");
    let parts: Vec<&str> = attr.split(' ').collect();
    if let Some(code) = lang_code
        && parts.contains(&code)
    {
        return manga_lang.to_owned();
    }
    if parts.len() > 1 || (matches!(parts.as_slice(), [part] if !part.trim().is_empty())) {
        "other".to_owned()
    } else {
        manga_lang.to_owned()
    }
}

fn extract_nhentaixxx_lang(el: ElementRef<'_>, manga_lang: &str) -> String {
    let lang_code = match manga_lang {
        "english" => Some("1"),
        "japanese" => Some("2"),
        "chinese" => Some("3"),
        _ => None,
    };
    if let Some(code) = lang_code
        && el.attr("data-languages") == Some(code)
    {
        manga_lang.to_owned()
    } else {
        "other".to_owned()
    }
}

fn info_tag_name(el: ElementRef<'_>, rule: &InfoTagName) -> Result<String, SourceError> {
    match rule {
        InfoTagName::OwnText => Ok(own_text(el)),
        InfoTagName::ChildOwnText { selector } => {
            let sel = parse_selector(selector)?;
            Ok(el.select(&sel).next().map_or_default(own_text))
        }
        InfoTagName::ChildText {
            selector,
            fallback_own,
        } => {
            let sel = parse_selector(selector)?;
            if let Some(child) = el.select(&sel).next() {
                Ok(jsoup_text(child))
            } else if *fallback_own {
                Ok(own_text(el))
            } else {
                Ok(String::new())
            }
        }
    }
}

fn select_info_elements<'a>(
    el: ElementRef<'a>,
    tag: &str,
    rule: &InfoSelector,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    match rule {
        InfoSelector::UlLower => {
            let sel = parse_selector(&format!("ul.{} a", tag.to_lowercase()))?;
            Ok(el.select(&sel).collect())
        }
        InfoSelector::Container {
            container,
            label,
            direct_child_label,
            own_text: use_own,
            colon,
            item,
        } => {
            let container_sel = parse_selector(container)?;
            let item_sel = parse_selector(item)?;
            let label_sel = label.as_deref().map(parse_selector).transpose()?;
            let needle = if *colon {
                format!("{tag}:").to_lowercase()
            } else {
                tag.to_lowercase()
            };
            let mut matched = Vec::new();
            for cont in el.select(&container_sel) {
                let is_match = if let Some(ref lsel) = label_sel {
                    if *direct_child_label {
                        cont.children().filter_map(ElementRef::wrap).any(|child| {
                            lsel.matches(&child) && element_contains(child, &needle, *use_own)
                        })
                    } else {
                        cont.select(lsel)
                            .any(|lbl| element_contains(lbl, &needle, *use_own))
                    }
                } else {
                    element_contains(cont, &needle, *use_own)
                };
                if is_match {
                    matched.extend(cont.select(&item_sel));
                }
            }
            Ok(matched)
        }
    }
}

fn element_contains(el: ElementRef<'_>, needle_lower: &str, use_own: bool) -> bool {
    let text = if use_own {
        own_text(el)
    } else {
        jsoup_text(el)
    };
    text.to_lowercase().contains(needle_lower)
}

fn get_info_list(el: ElementRef<'_>, tag: &str, site: &Site) -> Result<Vec<String>, SourceError> {
    let elements = select_info_elements(el, tag, &site.info_selector)?;
    let split_sel = parse_selector(".split_tag")?;
    let mut items = Vec::new();
    for a in elements {
        let name = info_tag_name(a, &site.info_tag_name)?;
        if !name.trim().is_empty() {
            items.push(name);
        }
        let split = elements_text(a.select(&split_sel));
        let split = split.strip_prefix("| ").unwrap_or(&split).trim().to_owned();
        if !split.is_empty() {
            items.push(split);
        }
    }
    items.sort();
    Ok(items)
}

fn get_info(el: ElementRef<'_>, tag: &str, site: &Site) -> Result<String, SourceError> {
    Ok(get_info_list(el, tag, site)?.join(", "))
}

fn language_tag(english_name: &str) -> Option<&'static str> {
    match english_name.trim().to_lowercase().as_str() {
        "english" => Some("en"),
        "japanese" => Some("ja"),
        "chinese" => Some("zh"),
        "korean" => Some("ko"),
        "spanish" => Some("es"),
        "french" => Some("fr"),
        "german" => Some("de"),
        "italian" => Some("it"),
        "portuguese" => Some("pt"),
        "russian" => Some("ru"),
        "vietnamese" => Some("vi"),
        "thai" => Some("th"),
        "indonesian" => Some("id"),
        "polish" => Some("pl"),
        "dutch" => Some("nl"),
        "turkish" => Some("tr"),
        "arabic" => Some("ar"),
        "ukrainian" => Some("uk"),
        "czech" => Some("cs"),
        "hungarian" => Some("hu"),
        "romanian" => Some("ro"),
        "swedish" => Some("sv"),
        "finnish" => Some("fi"),
        "danish" => Some("da"),
        "norwegian" => Some("no"),
        "greek" => Some("el"),
        "hebrew" => Some("he"),
        "hindi" => Some("hi"),
        "tagalog" => Some("tl"),
        "malay" => Some("ms"),
        "catalan" => Some("ca"),
        "esperanto" => Some("eo"),
        "latin" => Some("la"),
        _ => None,
    }
}

fn get_extra_info(
    top: ElementRef<'_>,
    doc: &Html,
    site: &Site,
) -> Result<Vec<ExtraInfo>, SourceError> {
    let mut out = Vec::new();
    for tag in [
        "Parodies",
        "Characters",
        "Groups",
        "Languages",
        "Categories",
        "Category",
    ] {
        let val = get_info(top, tag, site)?;
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            out.push(ExtraInfo {
                label: tag.to_owned(),
                value: trimmed.to_owned(),
            });
        }
    }
    let pages = get_info_pages(top, doc, site)?;
    let trimmed_pages = pages.trim();
    if !trimmed_pages.is_empty() {
        out.push(ExtraInfo {
            label: "Pages".to_owned(),
            value: trimmed_pages.to_owned(),
        });
    }
    Ok(out)
}

fn get_alt_titles(
    top: ElementRef<'_>,
    site: &Site,
    short_title: bool,
    main_title: &str,
) -> Result<Vec<String>, SourceError> {
    let mut out = Vec::new();
    let main = main_title.trim();
    let alt_sel = parse_selector("h1 + h2, .subtitle")?;
    if let Some(alt_el) = top.select(&alt_sel).next() {
        let alt = own_text(alt_el);
        let trimmed = alt.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case(main) {
            out.push(trimmed.to_owned());
        }
    }
    if short_title && let Some(full) = manga_full_title(top, "h1", site)? {
        let trimmed = full.trim();
        if !trimmed.is_empty()
            && !trimmed.eq_ignore_ascii_case(main)
            && !out.iter().any(|existing| existing == trimmed)
        {
            out.push(trimmed.to_owned());
        }
    }
    Ok(out)
}

fn get_info_pages(top: ElementRef<'_>, doc: &Html, site: &Site) -> Result<String, SourceError> {
    if site.has_quirk(Quirk::InfoPagesAsmHentai) {
        let sel = parse_selector(".pages h3")?;
        return Ok(top
            .select(&sel)
            .next()
            .map(own_text)
            .and_then(|t| t.split_once(": ").map(|(_, rest)| rest.to_owned()))
            .unwrap_or_default());
    }
    if site.has_quirk(Quirk::InfoPagesHentaiClap) {
        let sel = parse_selector(".pages")?;
        return Ok(top
            .select(&sel)
            .next()
            .map(own_text)
            .map_or_default(|t| t.strip_prefix("Pages ").unwrap_or(&t).to_owned()));
    }
    total_pages(doc, site)
}

fn get_description(
    top: ElementRef<'_>,
    doc: &Html,
    site: &Site,
    short_title: bool,
) -> Result<String, SourceError> {
    let mut parts = Vec::new();
    for tag in [
        "Parodies",
        "Characters",
        "Groups",
        "Languages",
        "Categories",
        "Category",
    ] {
        let val = get_info(top, tag, site)?;
        if !val.trim().is_empty() {
            parts.push(format!("**{tag}**: {val}"));
        }
    }
    let pages = get_info_pages(top, doc, site)?;
    if !pages.trim().is_empty() {
        parts.push(format!("**Pages**: {pages}"));
    }
    let alt_sel = parse_selector("h1 + h2, .subtitle")?;
    if let Some(alt_el) = top.select(&alt_sel).next() {
        let alt = own_text(alt_el);
        if !alt.trim().is_empty() {
            parts.push(format!("**Alternative title**: {alt}"));
        }
    }
    if short_title
        && let Some(full) = manga_full_title(top, "h1", site)?
        && !full.trim().is_empty()
    {
        parts.push(format!("**Full title**: {full}"));
    }
    Ok(parts.join("\n\n"))
}

fn get_time(doc: &Html, site: &Site, now_ms: i64) -> Result<i64, SourceError> {
    if site.has_quirk(Quirk::TimeHentaiFox) {
        let sel = parse_selector(".pages")?;
        let text = doc
            .select(&sel)
            .find(|el| jsoup_text(*el).to_lowercase().contains("posted:"))
            .map(own_text);
        let trimmed = text
            .as_deref()
            .map(|s| s.strip_prefix("Posted: ").unwrap_or(s));
        return Ok(parse_date(trimmed, now_ms));
    }
    if site.has_quirk(Quirk::TimeHentaiClap) {
        let sel = parse_selector(".added")?;
        let text = doc.select(&sel).next().map(own_text);
        let trimmed = text
            .as_deref()
            .map(|s| s.strip_prefix("Uploaded ").unwrap_or(s));
        return Ok(parse_date(trimmed, now_ms));
    }
    if site.has_quirk(Quirk::TimeIsoLocalDate) {
        let sel = parse_selector("#info time")?;
        let text = doc.select(&sel).next().map(jsoup_text);
        return Ok(parse_iso_local_date(text.as_deref()));
    }
    if site.has_quirk(Quirk::TimeTagsDatetime) {
        let sel = parse_selector(".tags time")?;
        let attr = doc.select(&sel).next().and_then(|el| el.attr("datetime"));
        return Ok(parse_date(attr, now_ms));
    }
    if site.has_quirk(Quirk::TimeInfoDatetime) {
        let sel = parse_selector("#info time[datetime]")?;
        let attr = doc.select(&sel).next().and_then(|el| el.attr("datetime"));
        return Ok(parse_datetime_utc(attr));
    }
    let sel = parse_selector(".uploaded")?;
    let text = doc.select(&sel).next().map(own_text);
    Ok(parse_date(text.as_deref(), now_ms))
}

fn extract_parse_json(doc: &Html, site: &Site) -> Result<Option<String>, SourceError> {
    let sel = parse_selector("script")?;
    let Some(script_el) = doc.select(&sel).find(|el| {
        el.text()
            .collect::<String>()
            .to_lowercase()
            .contains("parsejson")
    }) else {
        return Ok(None);
    };
    let data: String = script_el.text().collect();
    if site.has_quirk(Quirk::ParseJsonFlTh) {
        let after = data
            .split_once("$.parseJSON('{\"fl\":")
            .map_or(data.as_str(), |(_, rest)| rest);
        let before = after.split_once(",\"th\":").map_or(after, |(head, _)| head);
        return Ok(Some(before.trim().to_owned()));
    }
    let after = data
        .split_once("$.parseJSON('")
        .map_or(data.as_str(), |(_, rest)| rest);
    let before = after.split_once("');").map_or(after, |(head, _)| head);
    Ok(Some(before.trim().to_owned()))
}

fn get_server(doc: &Html, base: &Url, base_url: &str, site: &Site) -> Result<String, SourceError> {
    let domain = Url::parse(base_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    let server_num = input_id_value(doc, &site.server_selector)?;
    if !server_num.trim().is_empty() {
        return Ok(format!("{}{server_num}.{domain}", site.server_prefix));
    }
    let cover = get_cover(doc.root_element(), base, site)?
        .ok_or_else(|| SourceError::Other("missing cover for server host".to_owned()))?;
    Url::parse(&cover)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .ok_or_else(|| SourceError::Other(format!("invalid cover url {cover}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::site;

    #[test]
    fn parses_hentaiclap_g_th_page_list() {
        let cfg = site("hentaiclap").unwrap();
        let html = r#"
            <html><body>
                <input id="server_id" value="2">
                <input id="image_dir" value="001">
                <input id="gallery_id" value="99">
                <script>var g_th = {"2":"p,800,1200","1":"j,800,1200","3":"w,800,1200"};</script>
            </body></html>
        "#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://hentaiclap.com/read/99/1/").unwrap();
        let pages =
            parse_page_list_hentaiclap(&doc, &base, "https://hentaiclap.com", &cfg).unwrap();
        assert_eq!(pages.len(), 3);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://m2.hentaiclap.com/001/99/1.jpg")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://m2.hentaiclap.com/001/99/2.png")
        );
        assert_eq!(
            pages.get(2).unwrap().image_url.as_deref(),
            Some("https://m2.hentaiclap.com/001/99/3.webp")
        );
    }

    #[test]
    fn parses_hentairox_reader_pages_json() {
        let cfg = site("hentairox").unwrap();
        let html = r#"
            <html><body>
                <img id="readerImg" src="https://i1.hentairox.com/002/42/1.jpg">
                <script id="readerPagesJson">[{"page":1,"ext":"jpg"},{"page":2,"ext":"png"}]</script>
            </body></html>
        "#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://hentairox.com/g/42/1/").unwrap();
        let pages =
            parse_page_list_hentairox(&doc, &base, "https://hentairox.com", &cfg, "42").unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages.first().unwrap().url, "https://hentairox.com/g/42/1/");
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://i1.hentairox.com/002/42/2.png")
        );
    }

    #[test]
    fn parses_cover_sibling_webp_and_info_div_pages() {
        let cfg = site("hentainame").unwrap();
        let html = r#"
            <html><body>
                <div id="cover"><img src="https://cdn.hentai.name/galleries/10/cover.webp"></div>
                <div id="info"><div>2 pages</div></div>
            </body></html>
        "#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://www.hentai.name/g/10/").unwrap();
        let pages = parse_page_list_cover_sibling_webp(&doc, &base, &cfg).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://cdn.hentai.name/galleries/10/2.webp")
        );
    }

    #[test]
    fn parses_nhentaixxx_fl_th_json() {
        let cfg = site("nhentaixxx").unwrap();
        let html = r#"
            <html><body>
                <input id="load_server" value="3">
                <input id="load_dir" value="007">
                <input id="load_id" value="55">
                <input id="gallery_id" value="123">
                <script>var g_th = $.parseJSON('{"fl":{"1":"j,1,1","2":"g,1,1"},"th":{}}');</script>
            </body></html>
        "#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://nhentai.xxx/g/123/").unwrap();
        let pages = parse_page_list_json(&doc, &base, "https://nhentai.xxx", &cfg)
            .unwrap()
            .unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://i3.nhentai.xxx/007/55/2.gif")
        );
    }
}

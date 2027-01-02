use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::date::parse_date;
use crate::html::{
    abs_url, elements_text, img_attr, jsoup_text, own_text, parse_selector, shorten_title,
    strip_domain, thumbnail_to_full,
};

const NEXT_PAGE_SELECTOR: &str = ".pagination li.active + li:not(.disabled), a[rel='next']";

struct MangaDto {
    title: String,
    url: String,
    thumbnail: Option<String>,
    lang: String,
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
    short_title: bool,
) -> Result<MangasPage, SourceError> {
    let thumb_sel = parse_selector("div.thumb")?;
    let next_sel = parse_selector(NEXT_PAGE_SELECTOR)?;
    let mut mangas = Vec::new();
    for el in doc.select(&thumb_sel) {
        let title = manga_title(el, ".caption", short_title)?
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let url = manga_url(el, base)?
            .ok_or_else(|| SourceError::Other("missing manga url".to_owned()))?;
        let thumbnail_url = manga_thumbnail(el, base)?;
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
    manga_lang: &str,
    lang_code: Option<&str>,
    short_title: bool,
) -> Result<MangasPage, SourceError> {
    let login_sel = parse_selector("input[value=Login]")?;
    if base.as_str().contains("/login/") && doc.select(&login_sel).next().is_some() {
        return Err(SourceError::Other(
            "Log in via WebView to view favorites".to_owned(),
        ));
    }
    let next_sel = parse_selector(NEXT_PAGE_SELECTOR)?;
    let has_next_page = doc.select(&next_sel).next().is_some();
    let thumb_sel = parse_selector("div.thumb")?;
    let mut unfiltered = Vec::new();
    for el in doc.select(&thumb_sel) {
        let Some(title) = manga_title(el, ".caption", short_title)? else {
            continue;
        };
        let Some(url) = manga_url(el, base)? else {
            continue;
        };
        let thumbnail = manga_thumbnail(el, base)?;
        let lang = element_manga_lang(el, manga_lang, lang_code);
        unfiltered.push(MangaDto {
            title,
            url,
            thumbnail,
            lang,
        });
    }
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
    short_title: bool,
) -> Result<MangasPage, SourceError> {
    let url_str = base.as_str().trim_end_matches('/');
    let id = url_str.rsplit('/').next().unwrap_or("");
    let title = manga_title(doc.root_element(), "h1", short_title)?
        .ok_or_else(|| SourceError::Other("missing random entry title".to_owned()))?;
    let thumbnail = get_cover(doc.root_element(), base)?;
    let manga = make_manga(title, &format!("{base_url}/gallery/{id}/"), thumbnail);
    Ok(MangasPage {
        mangas: vec![manga],
        has_next_page: false,
    })
}

pub(crate) fn parse_manga_details(
    doc: &Html,
    base: &Url,
    lang: &str,
    short_title: bool,
) -> Result<SManga, SourceError> {
    let top_sel = parse_selector(".gallery_top")?;
    let top = doc
        .select(&top_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing .gallery_top".to_owned()))?;
    let title = manga_title(top, "h1", short_title)?.unwrap_or_default();
    let thumbnail_url = get_cover(top, base)?;
    let genres = get_info_list(top, "Tags")?;
    let artists = get_info(top, "Artists")?;
    let author = if artists.is_empty() {
        get_info(top, "Groups")?
    } else {
        artists
    };
    let extra_info = get_extra_info(top, doc)?;
    let alt_titles = get_alt_titles(top, short_title)?;
    let language = if lang == "all" {
        ext_common::metadata::to_manga_language(
            get_info_list(top, "Languages")?
                .iter()
                .filter_map(|value| language_tag(value)),
        )
    } else {
        None
    };
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: None,
        author: Some(author),
        description: None,
        genres,
        alt_titles,
        extra_info,
        language,
        status: 2,
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(
    doc: &Html,
    encoded_path: &str,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let top_sel = parse_selector(".gallery_top")?;
    let scanlators = match doc.select(&top_sel).next() {
        Some(top) => get_info_list(top, "Groups")?,
        None => Vec::new(),
    };
    let date_upload = get_time(doc, now_ms)?;
    Ok(vec![SChapter {
        url: strip_domain(encoded_path),
        name: "Chapter".to_owned(),
        date_upload,
        chapter_number: -1.0,
        scanlators,
        memo: Map::new(),
        ..Default::default()
    }])
}

pub(crate) fn parse_page_list_json(
    doc: &Html,
    base: &Url,
    base_url: &str,
) -> Result<Option<Vec<Page>>, SourceError> {
    let Some(json_str) = extract_parse_json(doc)? else {
        return Ok(None);
    };
    let Ok(serde_json::Value::Object(images)) = serde_json::from_str(&json_str) else {
        return Ok(None);
    };
    let load_dir = input_id_value(doc, "load_dir")?;
    let load_id = input_id_value(doc, "load_id")?;
    let gallery_id = input_id_value(doc, "gallery_id")?;
    let page_url = format!("{base_url}/g/{gallery_id}");
    let server = get_server(doc, base, base_url)?;
    let images_uri = format!("https://{server}/{load_dir}/{load_id}");
    let mut pages = Vec::with_capacity(images.len());
    for (key, val) in images {
        let val_str = val.to_string().replace('"', "");
        let ext = val_str.split(',').next().unwrap_or("");
        let image_ext = match ext {
            "p" => "png",
            "b" => "bmp",
            "g" => "gif",
            "w" => "webp",
            _ => "jpg",
        };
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
) -> Result<Vec<Page>, SourceError> {
    let load_dir = input_id_value(doc, "load_dir")?;
    let load_id = input_id_value(doc, "load_id")?;
    let server = get_server(doc, base, base_url)?;
    let images_uri = format!("https://{server}/{load_dir}/{load_id}");
    let img_sel = parse_selector(".gallery_thumb img")?;
    let mut thumb_urls: Vec<String> = doc
        .select(&img_sel)
        .map(|img| img_attr(base, img))
        .collect();
    let total_pages = input_id_value(doc, "load_pages")?;
    if let Ok(total) = total_pages.trim().parse::<usize>()
        && total > thumb_urls.len()
        && let Some(first) = thumb_urls.first()
    {
        let ext = first.rsplit('.').next().unwrap_or("jpg").to_owned();
        let start = thumb_urls.len() + 1;
        for idx in start..=total {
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

fn manga_title(
    el: ElementRef<'_>,
    selector: &str,
    short_title: bool,
) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(selector)?;
    let full = el.select(&sel).next().map(jsoup_text);
    Ok(full.map(|t| if short_title { shorten_title(&t) } else { t }))
}

fn manga_url(el: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(".inner_thumb a")?;
    Ok(el.select(&sel).next().map(|a| abs_url(base, a, "href")))
}

fn manga_thumbnail(el: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(".inner_thumb img")?;
    Ok(el.select(&sel).next().map(|img| img_attr(base, img)))
}

fn element_manga_lang(el: ElementRef<'_>, manga_lang: &str, lang_code: Option<&str>) -> String {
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

fn get_cover(el: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    let sel = parse_selector(".cover img")?;
    Ok(el.select(&sel).next().map(|img| img_attr(base, img)))
}

fn get_info_list(el: ElementRef<'_>, tag: &str) -> Result<Vec<String>, SourceError> {
    let sel = parse_selector(&format!("ul.{} a", tag.to_lowercase()))?;
    let split_sel = parse_selector(".split_tag")?;
    let mut items = Vec::new();
    for a in el.select(&sel) {
        let name = own_text(a);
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

fn get_info(el: ElementRef<'_>, tag: &str) -> Result<String, SourceError> {
    Ok(get_info_list(el, tag)?.join(", "))
}

fn language_tag(name: &str) -> Option<&'static str> {
    match name.trim().to_lowercase().as_str() {
        "english" => Some("en"),
        "japanese" => Some("ja"),
        "chinese" => Some("zh"),
        "korean" => Some("ko"),
        "spanish" => Some("es"),
        "russian" => Some("ru"),
        "french" => Some("fr"),
        "german" => Some("de"),
        "italian" => Some("it"),
        "portuguese" => Some("pt"),
        _ => None,
    }
}

fn get_extra_info(
    top: ElementRef<'_>,
    doc: &Html,
) -> Result<Vec<ext_common::api::ExtraInfo>, SourceError> {
    let mut extra = Vec::new();
    for tag in [
        "Parodies",
        "Characters",
        "Groups",
        "Languages",
        "Categories",
        "Category",
    ] {
        let val = get_info(top, tag)?;
        if !val.trim().is_empty() {
            extra.push(ext_common::api::ExtraInfo {
                label: tag.to_owned(),
                value: val,
            });
        }
    }
    let pages = input_id_value(doc, "load_pages")?;
    if !pages.trim().is_empty() {
        extra.push(ext_common::api::ExtraInfo {
            label: "Pages".to_owned(),
            value: pages,
        });
    }
    Ok(extra)
}

fn get_alt_titles(top: ElementRef<'_>, short_title: bool) -> Result<Vec<String>, SourceError> {
    let mut titles = Vec::new();
    let alt_sel = parse_selector("h1 + h2, .subtitle")?;
    if let Some(alt_el) = top.select(&alt_sel).next() {
        let alt = own_text(alt_el);
        if !alt.trim().is_empty() {
            titles.push(alt);
        }
    }
    if short_title {
        let h1_sel = parse_selector("h1")?;
        if let Some(h1_el) = top.select(&h1_sel).next() {
            let full = jsoup_text(h1_el);
            if !full.trim().is_empty() && !titles.contains(&full) {
                titles.push(full);
            }
        }
    }
    Ok(titles)
}

fn get_time(doc: &Html, now_ms: i64) -> Result<i64, SourceError> {
    let sel = parse_selector(".pages")?;
    let text = doc
        .select(&sel)
        .find(|el| jsoup_text(*el).to_lowercase().contains("posted:"))
        .map(own_text);
    let trimmed = text
        .as_deref()
        .map(|s| s.strip_prefix("Posted: ").unwrap_or(s));
    Ok(parse_date(trimmed, now_ms))
}

fn extract_parse_json(doc: &Html) -> Result<Option<String>, SourceError> {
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
    let after = data
        .split_once("$.parseJSON('")
        .map_or(data.as_str(), |(_, rest)| rest);
    let before = after.split_once("');").map_or(after, |(head, _)| head);
    Ok(Some(before.trim().to_owned()))
}

fn get_server(doc: &Html, base: &Url, base_url: &str) -> Result<String, SourceError> {
    let domain = Url::parse(base_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    let server_num = input_id_value(doc, "load_server")?;
    if !server_num.trim().is_empty() {
        return Ok(format!("m{server_num}.{domain}"));
    }
    let cover = get_cover(doc.root_element(), base)?
        .ok_or_else(|| SourceError::Other("missing cover for server host".to_owned()))?;
    Url::parse(&cover)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .ok_or_else(|| SourceError::Other(format!("invalid cover url {cover}")))
}

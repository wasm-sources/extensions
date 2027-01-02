use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use ext_common::api::{ChapterThumbnail, MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::metadata::comic_type_language;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use url::Url;

use crate::date::parse_date;
use crate::html::{
    abs_url, background_image_url, following_element_siblings, img_attr, is_novel, jsoup_text,
    next_element_sibling, own_text, parse_selector, parse_status, select_first_including_self,
    strip_domain,
};
use crate::markdown::build_description;
use crate::sites::{Quirk, Site};

static CDN_HOST_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"realUrl\s*=\s*`[^`]+//([^/]+)").ok());
static CDN_CLEAN_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\$\{[^}]*\}").ok());
static OLD_IMG_CDN_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(https?:)?//cdn[0-9]*\.keyoapp\.com").ok());
static JS_ITEM_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\{([^{}]*)\}").ok());
static JS_PROP_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"(?m)(value|displayName)\s*:\s*(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)')"#).ok()
});

#[derive(Deserialize)]
struct LivewirePageDto {
    path: String,
}

pub(crate) fn parse_popular_v1(
    doc: &Html,
    base: &Url,
    site: &Site,
) -> Result<MangasPage, SourceError> {
    let elements = if site.has_quirk(Quirk::SplidePopularSelector) {
        let sel = parse_selector(".series-splide .splide__slide:not(.splide__slide--clone)")?;
        doc.select(&sel).collect()
    } else if site.has_quirk(Quirk::TrendingPopularSelector) {
        select_heading_sibling_cards(doc, &["Trending"], ".group.overflow-hidden")?
    } else {
        select_heading_sibling_cards(
            doc,
            &["Popular", "Popularie", "Trending"],
            ".group.overflow-hidden.grid",
        )?
    };
    let mut mangas = Vec::new();
    for el in elements {
        if !is_novel(el) {
            mangas.push(manga_from_element(el, base, false)?);
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn select_heading_sibling_cards<'a>(
    doc: &'a Html,
    headings: &[&str],
    card_css: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let card_sel = parse_selector(card_css)?;
    let lower_headings: Vec<String> = headings.iter().map(|h| h.to_lowercase()).collect();
    let mut cards = Vec::new();
    for card in doc.select(&card_sel) {
        let matches = card
            .ancestors()
            .filter_map(ElementRef::wrap)
            .filter(|anc| anc.value().name() == "div")
            .any(|anc| {
                anc.prev_siblings()
                    .find_map(ElementRef::wrap)
                    .filter(|prev| prev.value().name() == "div")
                    .is_some_and(|prev| {
                        let text = jsoup_text(prev).to_lowercase();
                        lower_headings.iter().any(|h| text.contains(h))
                    })
            });
        if matches {
            cards.push(card);
        }
    }
    Ok(cards)
}

pub(crate) fn parse_latest(
    doc: &Html,
    base: &Url,
    is_livewire: bool,
) -> Result<MangasPage, SourceError> {
    let sel = parse_selector("div.grid > div.group")?;
    let mut mangas = Vec::new();
    for el in doc.select(&sel) {
        if !is_novel(el) {
            mangas.push(manga_from_element(el, base, is_livewire)?);
        }
    }
    let has_next_page = if is_livewire {
        let next_sel = parse_selector("a[href*='?page=']")?;
        doc.select(&next_sel).next().is_some()
    } else {
        false
    };
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_search_v1(
    doc: &Html,
    base: &Url,
    url: &Url,
) -> Result<MangasPage, SourceError> {
    let sel = parse_selector("#searched_series_page > button")?;
    let query: Option<String> = url
        .query_pairs()
        .find(|(k, _)| k == "q")
        .map(|(_, v)| v.into_owned());
    let genres = query_param_values(url, "genre");
    let types = query_param_values(url, "type");
    let statuses = query_param_values(url, "status");

    let mut mangas = Vec::new();
    for entry in doc.select(&sel) {
        if is_novel(entry) {
            continue;
        }
        if let Some(q) = &query
            && !entry
                .attr("title")
                .unwrap_or("")
                .to_lowercase()
                .contains(&q.to_lowercase())
        {
            continue;
        }
        if !genres.is_empty() && !matches_genres(entry, &genres) {
            continue;
        }
        if !types.is_empty() && !matches_attr_any(entry, "data-type", &types) {
            continue;
        }
        if !statuses.is_empty() && !matches_attr_any(entry, "data-status", &statuses) {
            continue;
        }
        mangas.push(manga_from_element(entry, base, false)?);
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_search_livewire(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let main_sel = parse_selector("main#main-content")?;
    let mut entries = Vec::new();
    if let Some(main) = doc.select(&main_sel).next() {
        for el in main.descendants().filter_map(ElementRef::wrap) {
            if el.attr("wire:key").is_some_and(|v| v.contains("serie")) {
                entries.push(el);
            }
        }
    }
    let has_next_page = entries.len() >= 20;
    let mut mangas = Vec::new();
    for entry in entries {
        if !is_novel(entry) {
            mangas.push(manga_from_element(entry, base, true)?);
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn query_param_values(url: &Url, name: &str) -> Vec<String> {
    url.query_pairs()
        .filter(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
        .collect()
}

fn matches_genres(entry: ElementRef<'_>, genres: &[String]) -> bool {
    let raw = entry.attr("tags").unwrap_or("").replace("___", "'");
    let Ok(entry_genres) = serde_json::from_str::<Vec<String>>(&raw) else {
        return false;
    };
    genres.iter().all(|genre| {
        entry_genres
            .iter()
            .any(|tag| tag.eq_ignore_ascii_case(genre))
    })
}

fn matches_attr_any(entry: ElementRef<'_>, attr: &str, values: &[String]) -> bool {
    let current = entry.attr(attr).unwrap_or("");
    values.iter().any(|v| v.eq_ignore_ascii_case(current))
}

fn manga_from_element(
    element: ElementRef<'_>,
    base: &Url,
    is_livewire: bool,
) -> Result<SManga, SourceError> {
    let a_sel = parse_selector("a[href]")?;
    let link = select_first_including_self(element, &a_sel)
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let thumbnail_url =
        element_image_url(element, base, "*[style*=background-image]", is_livewire)?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(link.attr("title").unwrap_or("").to_owned()),
        thumbnail_url,
        ..SManga::default()
    })
}

fn element_image_url(
    element: ElementRef<'_>,
    base: &Url,
    v1_selector: &str,
    is_livewire: bool,
) -> Result<Option<String>, SourceError> {
    if is_livewire {
        let sel = parse_selector("img[alt$=' cover']")?;
        Ok(select_first_including_self(element, &sel).map(|img| abs_url(base, img, "src")))
    } else {
        let sel = parse_selector(v1_selector)?;
        Ok(background_image_url(element, &sel))
    }
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &Url,
    is_livewire: bool,
) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("div.grid > h1")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let thumbnail_url = element_image_url(
        doc.root_element(),
        base,
        "div[class*=photoURL], div[style*=photoURL]",
        is_livewire,
    )?;
    let status_el = if is_livewire {
        let sel = parse_selector("a[aria-label=Status]")?;
        doc.select(&sel).next()
    } else {
        find_div_meta(doc, "Status")?
    };
    let author = if is_livewire {
        find_dt_dd(doc, "Author")?
    } else {
        find_div_meta(doc, "Author")?.map(jsoup_text)
    };
    let artist = if is_livewire {
        find_dt_dd(doc, "Artist")?
    } else {
        find_div_meta(doc, "Artist")?.map(jsoup_text)
    };
    let type_text = if is_livewire {
        let sel = parse_selector("a[aria-label=Type]")?;
        doc.select(&sel).next().map(jsoup_text)
    } else {
        find_div_meta(doc, "Type")?.map(jsoup_text)
    };
    let genres = collect_genres(doc, type_text.as_deref(), is_livewire)?;
    let desc_sel = parse_selector("#expand_content p")?;
    let alt_titles = collect_alt_titles(doc, is_livewire)?;
    let description = build_description(doc.select(&desc_sel).next(), base, false, &[]);
    let main_title = title.trim().to_owned();
    let mut cleaned_alts = Vec::new();
    for alt in alt_titles {
        let trimmed = alt.trim();
        if !trimmed.is_empty()
            && !trimmed.eq_ignore_ascii_case(&main_title)
            && !cleaned_alts.iter().any(|existing| existing == trimmed)
        {
            cleaned_alts.push(trimmed.to_owned());
        }
    }

    Ok(SManga {
        url: strip_domain(base.as_str()),
        title: Some(title),
        thumbnail_url,
        status: parse_status(status_el),
        author,
        artist,
        genre: None,
        genres,
        description,
        alt_titles: cleaned_alts,
        original_language: type_text
            .as_deref()
            .and_then(comic_type_language)
            .map(str::to_owned),
        ..SManga::default()
    })
}

fn find_div_meta<'a>(doc: &'a Html, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let div_sel = parse_selector("div")?;
    let span_sel = parse_selector("span")?;
    let needle = label.to_lowercase();
    for candidate in doc.select(&div_sel) {
        let has_matching_prev = candidate
            .prev_siblings()
            .filter_map(ElementRef::wrap)
            .filter(|sib| sib.value().name() == "div")
            .any(|sib| {
                sib.select(&span_sel)
                    .any(|span| own_text(span).to_lowercase().contains(&needle))
            });
        if has_matching_prev {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn find_dt_dd(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let dt_sel = parse_selector("dt")?;
    let needle = label.to_lowercase();
    for dt in doc.select(&dt_sel) {
        if !jsoup_text(dt).to_lowercase().contains(&needle) {
            continue;
        }
        if let Some(sibling) = next_element_sibling(dt)
            && sibling.value().name() == "dd"
        {
            return Ok(Some(jsoup_text(sibling)));
        }
    }
    Ok(None)
}

fn collect_genres(
    doc: &Html,
    type_text: Option<&str>,
    is_livewire: bool,
) -> Result<Vec<String>, SourceError> {
    let mut items = Vec::new();
    if let Some(t) = type_text {
        let mut chars = t.chars();
        if let Some(first) = chars.next() {
            let titled = format!("{}{}", first.to_uppercase(), chars.as_str());
            if !titled.trim().is_empty() {
                items.push(titled);
            }
        }
    }
    let div_sel = parse_selector("div")?;
    let a_sel = if is_livewire {
        parse_selector("a[href*='/genres/']")?
    } else {
        parse_selector("a[href*='genre=']")?
    };
    let mut seen = HashSet::new();
    for div in doc.select(&div_sel) {
        let has_h1_child = div
            .children()
            .filter_map(ElementRef::wrap)
            .any(|child| child.value().name() == "h1");
        if !has_h1_child {
            continue;
        }
        for a in div.select(&a_sel) {
            if seen.insert(a.id()) {
                let text = jsoup_text(a);
                let trimmed = text.trim_matches(|c| c == ',' || c == ' ');
                if !trimmed.is_empty() {
                    items.push(trimmed.to_owned());
                }
            }
        }
    }
    Ok(items)
}

fn collect_alt_titles(doc: &Html, is_livewire: bool) -> Result<Vec<String>, SourceError> {
    if is_livewire {
        let sel = parse_selector("details[data-testid=series-other-names] li.select-all")?;
        return Ok(doc
            .select(&sel)
            .map(jsoup_text)
            .filter(|t| !t.is_empty() && t != "No alternative titles.")
            .collect());
    }
    let div_sel = parse_selector("div.font-medium")?;
    let span_sel = parse_selector("span")?;
    let mut seen = HashSet::new();
    let mut titles = Vec::new();
    for div in doc.select(&div_sel) {
        if !own_text(div).to_lowercase().contains("alternative titles") {
            continue;
        }
        for sibling in following_element_siblings(div) {
            if sibling.value().name() != "div" {
                continue;
            }
            for span in sibling.select(&span_sel) {
                if seen.insert(span.id()) {
                    let text = jsoup_text(span);
                    if !text.is_empty() && text != "No alternative titles." {
                        titles.push(text);
                    }
                }
            }
        }
    }
    Ok(titles)
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    is_livewire: bool,
    show_paid: bool,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = parse_selector("#chapters > a, #chapters > div")?;
    let upcoming_sel = parse_selector(".text-sm span")?;
    let link_sel = parse_selector("a[href]")?;
    let name_sel = parse_selector(".text-sm")?;
    let date_sel = parse_selector(".text-xs")?;
    let img_sel = parse_selector("img")?;

    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        if row
            .select(&upcoming_sel)
            .any(|span| jsoup_text(span).contains("Upcoming"))
        {
            continue;
        }
        let paid = is_paid_chapter(row, &img_sel, is_livewire);
        if !show_paid && paid {
            continue;
        }
        let link = select_first_including_self(row, &link_sel)
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let raw_name = row
            .select(&name_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let name = if paid {
            format!("🔒 {raw_name}")
        } else {
            raw_name
        };
        let date_upload = row
            .select(&date_sel)
            .next()
            .map_or(0, |el| parse_date(&jsoup_text(el), now_ms));
        let thumbnail = if is_livewire {
            let livewire_thumb_sel = parse_selector("img[class*=aspect-]")?;
            row.select(&livewire_thumb_sel)
                .next()
                .map(|el| abs_url(base, el, "src"))
                .filter(|u| !u.is_empty())
                .and_then(|u| ChapterThumbnail::clamped(u, 4.0 / 3.0))
        } else {
            element_image_url(row, base, "*[style*=background-image]", false)?
                .and_then(|u| ChapterThumbnail::clamped(u, 1.0))
        };
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            date_upload,
            number: Some("nan".to_owned()),
            thumbnail,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn is_paid_chapter(row: ElementRef<'_>, img_sel: &Selector, is_livewire: bool) -> bool {
    row.select(img_sel).any(|img| {
        img.attr("alt").is_some_and(|alt| alt.contains("Coin"))
            || (is_livewire
                && img
                    .attr("src")
                    .is_some_and(|src| src.contains("star-circle")))
    })
}

pub(crate) fn parse_pages_v1(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("#pages > img")?;
    let cdn_url = extract_cdn_url(doc)?;
    let uids: Vec<String> = doc
        .select(&img_sel)
        .filter_map(|el| el.attr("uid"))
        .filter(|uid| !uid.is_empty())
        .map(str::to_owned)
        .collect();
    if !uids.is_empty() {
        let Some(cdn) = cdn_url else {
            return Err(SourceError::Other("Page URL not found".to_owned()));
        };
        return Ok(uids
            .into_iter()
            .enumerate()
            .map(|(index, uid)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: base.as_str().to_owned(),
                image_url: Some(format!("{cdn}/{uid}")),
                music_key: None,
            })
            .collect());
    }
    let pages = doc
        .select(&img_sel)
        .map(|el| img_attr(base, el))
        .filter(|url| OLD_IMG_CDN_RE.as_ref().is_some_and(|re| re.is_match(url)))
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: base.as_str().to_owned(),
            image_url: Some(img),
            music_key: None,
        })
        .collect();
    Ok(pages)
}

fn extract_cdn_url(doc: &Html) -> Result<Option<String>, SourceError> {
    let script_sel = parse_selector("script")?;
    let Some(host_re) = CDN_HOST_RE.as_ref() else {
        return Ok(None);
    };
    let Some(clean_re) = CDN_CLEAN_RE.as_ref() else {
        return Ok(None);
    };
    for script in doc.select(&script_sel) {
        let content: String = script.text().collect();
        if let Some(caps) = host_re.captures(&content)
            && let Some(raw_host) = caps.get(1)
        {
            let cleaned = clean_re.replace_all(raw_host.as_str(), "");
            return Ok(Some(format!("https://{cleaned}/uploads")));
        }
    }
    Ok(None)
}

pub(crate) fn parse_pages_livewire(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let sel = parse_selector("[x-data^=immersiveReader]")?;
    let pages_js = doc
        .select(&sel)
        .next()
        .and_then(|el| el.attr("x-data"))
        .and_then(|data| data.split_once("JSON.parse('"))
        .map(|(_, rest)| rest.split("')").next().unwrap_or(""));
    let Some(pages_js) = pages_js.filter(|s| !s.is_empty()) else {
        return Err(SourceError::Other(
            "Log in via WebView and purchase this chapter to read.".to_owned(),
        ));
    };
    let wrapped = format!("\"{pages_js}\"");
    let unescaped: String = serde_json::from_str(&wrapped)
        .map_err(|error| SourceError::Other(format!("invalid livewire page string: {error}")))?;
    let dtos: Vec<LivewirePageDto> = serde_json::from_str(&unescaped)
        .map_err(|error| SourceError::Other(format!("invalid livewire pages json: {error}")))?;
    Ok(dtos
        .into_iter()
        .enumerate()
        .map(|(index, dto)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(dto.path),
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_genres_v1(doc: &Html) -> Result<BTreeMap<String, String>, SourceError> {
    let script_sel = parse_selector("script")?;
    let script = doc
        .select(&script_sel)
        .map(|el| el.text().collect::<String>())
        .find(|text| text.to_lowercase().contains("initializedropdownmenu"));
    let Some(script) = script else {
        return Ok(BTreeMap::new());
    };
    let after_init = script
        .split_once("initializeDropdownMenu({")
        .map_or(script.as_str(), |(_, rest)| rest);
    let after_type = after_init
        .split_once(r#"type: "genre","#)
        .map_or(after_init, |(_, rest)| rest);
    let after_items = after_type
        .split_once("items:")
        .map_or(after_type, |(_, rest)| rest);
    let items_slice = after_items.split(']').next().unwrap_or(after_items);
    Ok(parse_js_genre_items(items_slice))
}

fn parse_js_genre_items(items_slice: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let (Some(item_re), Some(prop_re)) = (JS_ITEM_RE.as_ref(), JS_PROP_RE.as_ref()) else {
        return map;
    };
    for cap in item_re.captures_iter(items_slice) {
        let body = cap.get(1).map_or("", |m| m.as_str());
        let mut value = None;
        let mut display_name = None;
        for prop in prop_re.captures_iter(body) {
            let key = prop.get(1).map_or("", |m| m.as_str());
            let raw_val = prop
                .get(2)
                .or_else(|| prop.get(3))
                .map_or("", |m| m.as_str());
            let unescaped = unescape_js_string(raw_val);
            if key == "value" {
                value = Some(unescaped);
            } else if key == "displayName" {
                display_name = Some(unescaped);
            }
        }
        if let (Some(name), Some(val)) = (display_name, value) {
            map.insert(name, val);
        }
    }
    map
}

fn unescape_js_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn parse_genres_livewire(doc: &Html) -> Result<BTreeMap<String, String>, SourceError> {
    let option_sel = parse_selector("option")?;
    let mut map = BTreeMap::new();
    for el in doc
        .root_element()
        .descendants()
        .filter_map(ElementRef::wrap)
    {
        if el.attr("wire:model.live") != Some("genre") {
            continue;
        }
        for opt in el.select(&option_sel) {
            let text = jsoup_text(opt);
            if text.to_lowercase().contains("all") {
                continue;
            }
            map.insert(text, opt.attr("value").unwrap_or("").to_owned());
        }
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_js_genre_items_into_sorted_map() {
        let js = r#"[
            { value: "romance", displayName: "Romance" },
            { displayName: "Action", value: "action" },
            { value: "boys\'_love", displayName: "Boys\' Love" }
        ]"#;
        let map = parse_js_genre_items(js);
        assert_eq!(map.get("Action").map(String::as_str), Some("action"));
        assert_eq!(map.get("Romance").map(String::as_str), Some("romance"));
        assert_eq!(
            map.get("Boys' Love").map(String::as_str),
            Some("boys'_love")
        );
    }

    #[test]
    fn parses_livewire_pages_json() -> Result<(), SourceError> {
        let html = Html::parse_document(
            r#"<div x-data="immersiveReader(JSON.parse('[{\&quot;path\&quot;:\&quot;https:\/\/cdn.example.com\/1.jpg\&quot;}]'))"></div>"#,
        );
        let pages = parse_pages_livewire(&html)?;
        assert_eq!(pages.len(), 1);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://cdn.example.com/1.jpg")
        );
        Ok(())
    }
}

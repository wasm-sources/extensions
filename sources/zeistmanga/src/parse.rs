use std::collections::{HashMap, HashSet};

use ext_common::api::{
    ContentRating, ExtraInfo, MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy,
};
use ext_common::metadata::{comic_type_language, rating_from_scale};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use scraper::{ElementRef, Html, Node};
use url::Url;

use crate::feed::Entry;
use crate::html::{
    abs_url, elements_text, first, has_class, jsoup_text, own_text, raw_text, regex, required,
    select, strip_domain,
};
use crate::markdown::{MarkdownBuilder, to_markdown};
use crate::sites::{Quirk, Site};

pub(crate) const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_DROPPED: i32 = 7;

pub(crate) fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

pub(crate) fn api_url(base_url: &str, feed: &str) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{base_url}/feeds/posts/default/"))
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    if !feed.is_empty() {
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build feed path".to_owned()))?
            .pop_if_empty()
            .push("-")
            .push(feed);
    }
    url.set_query(Some("alt=json"));
    Ok(url)
}

pub(crate) fn push_query(url: &mut Url, key: &str, value: &str) {
    let encoded_key = encode_query(key);
    let encoded_value = encode_query(value);
    let next = match url.query() {
        Some(existing) if !existing.is_empty() => {
            format!("{existing}&{encoded_key}={encoded_value}")
        }
        _ => format!("{encoded_key}={encoded_value}"),
    };
    url.set_query(Some(&next));
}

pub(crate) fn set_query_param(url: &mut Url, key: &str, value: &str) {
    let encoded_key = encode_query(key);
    let encoded_value = encode_query(value);
    let mut pairs: Vec<String> = url
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| pair.split_once('=').map_or(*pair, |(k, _)| k) != encoded_key)
        .map(str::to_owned)
        .collect();
    pairs.push(format!("{encoded_key}={encoded_value}"));
    url.set_query(Some(&pairs.join("&")));
}

pub(crate) fn add_path_segments(url: &mut Url, raw: &str) -> Result<(), SourceError> {
    let mut segments = url
        .path_segments_mut()
        .map_err(|()| SourceError::Other("cannot modify url path".to_owned()))?;
    segments.pop_if_empty();
    for segment in raw.split('/') {
        segments.push(segment);
    }
    Ok(())
}

pub(crate) fn add_path_segment(url: &mut Url, segment: &str) -> Result<(), SourceError> {
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("cannot modify url path".to_owned()))?
        .pop_if_empty()
        .push(segment);
    Ok(())
}

pub(crate) fn parse_status(site: &Site, raw: &str) -> i32 {
    let normalized = raw.trim().to_lowercase();
    if site.status_on_going_list.iter().any(|s| s == &normalized) {
        STATUS_ONGOING
    } else if site.status_completed_list.iter().any(|s| s == &normalized) {
        STATUS_COMPLETED
    } else if site.status_hiatus_list.iter().any(|s| s == &normalized) {
        STATUS_ON_HIATUS
    } else if site.status_cancelled_list.iter().any(|s| s == &normalized) {
        STATUS_CANCELLED
    } else if site.status_dropped_list.iter().any(|s| s == &normalized) {
        STATUS_DROPPED
    } else {
        STATUS_UNKNOWN
    }
}

pub(crate) fn parse_popular(
    site: &Site,
    doc: &Html,
    base: &Url,
) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let mut mangas = if site.has(Quirk::LinkedPopularCards) {
        select(root, "div.PopularPosts a.pick-card")?
            .into_iter()
            .map(|el| {
                let thumbnail_url = first(el, "img")?.map(|img| abs_url(base, img, "src"));
                let title = first(el, ".pick-title")?.map_or_default(jsoup_text);
                let url = strip_domain(&abs_url(base, el, "href"));
                Ok(SManga {
                    url,
                    title: Some(title),
                    thumbnail_url,
                    ..SManga::default()
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?
    } else {
        select(root, &site.popular_manga_selector)?
            .into_iter()
            .map(|el| {
                let img = required(first(el, "img")?, "popular thumbnail")?;
                let title_el = required(
                    first(el, &site.popular_manga_selector_title)?,
                    "popular title",
                )?;
                let url_el = required(first(el, &site.popular_manga_selector_url)?, "popular url")?;
                Ok(SManga {
                    url: strip_domain(url_el.attr("href").unwrap_or_default()),
                    title: Some(jsoup_text(title_el)),
                    thumbnail_url: Some(abs_url(base, img, "src")),
                    ..SManga::default()
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?
    };
    if site.has(Quirk::IniOtakuCovers) {
        for manga in &mut mangas {
            if let Some(url) = &manga.thumbnail_url {
                manga.thumbnail_url = Some(ini_otaku_cover_size(url)?);
            }
        }
    }
    if site.has(Quirk::ResizePopularCover) {
        let re = regex(r"([/=])s[0-9]+(/[^/]+)?$")?;
        for manga in &mut mangas {
            if let Some(url) = &manga.thumbnail_url {
                manga.thumbnail_url = Some(re.replace(url, "${1}w600${2}").into_owned());
            }
        }
    }
    if site.has(Quirk::SoloScanlator) {
        for manga in &mut mangas {
            if let Some((path, _)) = manga.url.split_once('?') {
                manga.url = path.to_owned();
            }
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_html_search(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mangas = select(doc.root_element(), "div.grid.gtc-f141a > div")?
        .into_iter()
        .map(|el| {
            let title_el = required(first(el, "a.ck")?, "search title")?;
            let url_el = required(first(el, "a")?, "search url")?;
            let thumbnail_url = first(el, "img")?.map(|img| abs_url(base, img, "src"));
            Ok(SManga {
                url: strip_domain(url_el.attr("href").unwrap_or_default()),
                title: Some(jsoup_text(title_el)),
                thumbnail_url,
                ..SManga::default()
            })
        })
        .collect::<Result<Vec<_>, SourceError>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn ini_otaku_cover_size(url: &str) -> Result<String, SourceError> {
    Ok(regex(r"/[swh][0-9][\w-]*/([^/]+)$")?
        .replace(url, "/w600/$1")
        .into_owned())
}

pub(crate) fn ini_otaku_full_size(url: &str) -> Result<String, SourceError> {
    Ok(regex(r"/[swh][0-9][\w-]*/([^/]+)$")?
        .replace(url, "/s0/$1")
        .into_owned())
}

pub(crate) fn blogger_original_size(url: &str) -> Result<String, SourceError> {
    Ok(regex(r"/[swh][0-9]+[^/]*/([^/]+)$")?
        .replace(url, "/s0/$1")
        .into_owned())
}

fn to_original_size(url: &str) -> Result<String, SourceError> {
    if !regex(r"^https?://[^/]+\.(?:blogspot|googleusercontent)\.com/")?.is_match(url) {
        return Ok(url.to_owned());
    }
    if regex(r"/img/a/[^/=]+$")?.is_match(url) {
        return Ok(format!("{url}=s0"));
    }
    Ok(regex(r"([/=])[swh]\d+(?:-[a-z]+\d*)*(/|/)?([^/]*)$")?
        .replace(url, "${1}s0${2}${3}")
        .into_owned())
}

pub(crate) fn parse_details(site: &Site, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    if site.has(Quirk::ReuoDetails) {
        return parse_reuo_details(doc, base);
    }
    if site.has(Quirk::ReverseDetails) {
        return parse_reverse_details(doc, base);
    }
    if site.has(Quirk::HibonFeed) {
        return parse_hibon_details(doc, base);
    }
    if site.has(Quirk::JenFeed) {
        return parse_jen_details(site, doc, base);
    }
    let mut manga = parse_default_details(site, doc, base)?;
    if site.has(Quirk::TurkishMetaDetails) {
        apply_turkish_meta(site, doc, &mut manga)?;
    }
    if site.has(Quirk::IniOtakuDetails) {
        apply_ini_otaku_details(site, doc, base, &mut manga)?;
    }
    if site.has(Quirk::LightsaberDetails) {
        apply_lightsaber_details(site, doc, base, &mut manga)?;
    }
    if site.has(Quirk::SoloScanlator) {
        apply_solo_scanlator_details(site, doc, base, &mut manga)?;
    }
    if site.has(Quirk::SnscoeurDetails) {
        apply_snscoeur_details(doc, &mut manga)?;
    }
    Ok(manga)
}

fn parse_default_details(site: &Site, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let profile = required(
        first(doc.root_element(), &site.manga_details_selector)?,
        "manga details container",
    )?;
    let thumb = required(
        first(profile, &site.manga_details_selector_thumbnail)?,
        "manga thumbnail",
    )?;
    let description = elements_text(select(profile, &site.manga_details_selector_description)?);
    let mut alt_titles = Vec::new();
    if let Some(alt_el) = first(profile, &site.manga_details_selector_alt_name)? {
        let alt = jsoup_text(alt_el);
        if !alt.trim().is_empty() {
            alt_titles.push(alt);
        }
    }
    let genres: Vec<String> = select(profile, &site.manga_details_selector_genres)?
        .into_iter()
        .map(jsoup_text)
        .collect();
    let original_language = genres
        .iter()
        .find_map(|g| comic_type_language(g))
        .map(str::to_owned);
    let mut author = first(profile, &site.manga_details_selector_author)?.map(jsoup_text);
    let mut artist = first(profile, &site.manga_details_selector_artist)?.map(jsoup_text);
    let status_text =
        first(profile, &site.manga_details_selector_status)?.map_or_default(jsoup_text);
    let mut status = parse_status(site, &status_text);
    for element in select(profile, &site.manga_details_selector_info)? {
        let own = own_text(element);
        let info_text = if own.is_empty() {
            first(element, &site.manga_details_selector_info_title)?.map_or_default(jsoup_text)
        } else {
            own
        };
        let desc_text = elements_text(select(
            element,
            &site.manga_details_selector_info_description,
        )?);
        if status == STATUS_UNKNOWN
            && site
                .status_selector_list
                .iter()
                .any(|key| info_text.contains(key))
        {
            status = parse_status(site, &desc_text);
        } else if author.is_none()
            && site
                .author_selector_list
                .iter()
                .any(|key| info_text.contains(key))
        {
            author = Some(desc_text);
        } else if artist.is_none()
            && site
                .artis_selector_list
                .iter()
                .any(|key| info_text.contains(key))
        {
            artist = Some(desc_text);
        }
    }
    Ok(SManga {
        title: Some(String::new()),
        thumbnail_url: Some(abs_url(base, thumb, "src")),
        description: Some(description.trim().to_owned()),
        genre: None,
        genres,
        alt_titles,
        original_language,
        author,
        artist,
        status,
        ..SManga::default()
    })
}

fn parse_reuo_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let title = jsoup_text(required(first(root, "#post-title")?, "post title")?);
    let thumbnail_url = first(root, "[data-separator] img")?.map(|img| abs_url(base, img, "src"));
    let author = first(root, "#tauther")?.map(jsoup_text);
    let genres: Vec<String> = select(root, "a[rel=tag]")?
        .into_iter()
        .map(jsoup_text)
        .collect();
    let status = if select(root, "span.capitalize")?
        .into_iter()
        .any(|el| jsoup_text(el) == "Completed")
    {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    };
    let release = first(root, "#trelease")?.map(jsoup_text);
    let mut md = MarkdownBuilder::new();
    md.description_html(first(root, "#syn_bod")?, base, false)
        .field("سنة الإصدار", release.as_deref());
    let extra_info = release
        .filter(|s| !s.trim().is_empty())
        .map(|value| ExtraInfo {
            label: "سنة الإصدار".to_owned(),
            value,
        })
        .into_iter()
        .collect();
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        genres,
        status,
        description: md.build(),
        extra_info,
        ..SManga::default()
    })
}

fn parse_reverse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let title = jsoup_text(required(first(root, "#post-title")?, "post title")?);
    let thumbnail_url =
        first(root, "[data-separator] .separator img")?.map(|img| abs_url(base, img, "src"));
    let description = first(root, "#syn_bod")?.map(jsoup_text);
    let mut genres: Vec<String> = select(root, "span[type]")?
        .into_iter()
        .map(jsoup_text)
        .collect();
    genres.extend(select(root, "a[rel=tag]")?.into_iter().map(jsoup_text));
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        description,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        ..SManga::default()
    })
}

fn parse_hibon_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let heading = required(first(root, "h1[itemprop=name]")?, "heading")?;
    let title = jsoup_text(heading);
    let thumbnail_url =
        first(root, "#post-body .tab-content img")?.map(|img| abs_url(base, img, "src"));
    let mut info_order: Vec<(String, String)> = Vec::new();
    let mut info_map: HashMap<String, String> = HashMap::new();
    for row in select(root, "#extra-info dl")? {
        let Some(dt) = first(row, "dt")? else {
            continue;
        };
        let Some(dd) = first(row, "dd")? else {
            continue;
        };
        let name = jsoup_text(dt)
            .strip_suffix(':')
            .map_or_else(|| jsoup_text(dt), str::to_owned);
        let value = jsoup_text(dd);
        if !info_map.contains_key(&name) {
            info_order.push((name.clone(), value.clone()));
        }
        info_map.insert(name, value);
    }
    let author = info_map
        .get("Autor")
        .or_else(|| info_map.get("Mangaka"))
        .cloned();
    let artist = info_map
        .get("Artista")
        .or_else(|| info_map.get("Mangaka"))
        .cloned();
    let genres: Vec<String> = select(root, "#append-info dt:containsOwn(Genero) + dd a")?
        .into_iter()
        .map(jsoup_text)
        .collect();
    let state = first(root, "#append-info dt:containsOwn(Estado) + dd")?.map(jsoup_text);
    let status = match state.as_deref().map(str::to_lowercase).as_deref() {
        Some("activo") => STATUS_ONGOING,
        Some("completado" | "one-shot") => STATUS_COMPLETED,
        Some("pausado") => STATUS_ON_HIATUS,
        Some("cancelado") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    };
    let update_strategy = if state.as_deref() == Some("One-shot") {
        UpdateStrategy::OnlyFetchOnce
    } else {
        UpdateStrategy::AlwaysUpdate
    };
    let alt_titles: Vec<String> = heading
        .prev_siblings()
        .find_map(ElementRef::wrap)
        .and_then(|prev| first(prev, "span:not([data-bg])").ok().flatten())
        .map(jsoup_text)
        .map_or_default(|s| s.split(',').map(str::to_owned).collect());
    let mut md = MarkdownBuilder::new();
    md.description_html(first(root, "#synopsis")?, base, false);
    for (name, value) in &info_order {
        if !matches!(name.as_str(), "Autor" | "Artista" | "Mangaka") {
            md.field(name, Some(value.as_str()));
        }
    }
    md.alt_titles(alt_titles, "Alternative Names");
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author,
        artist,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status,
        update_strategy,
        description: md.build(),
        ..SManga::default()
    })
}

fn parse_jen_details(site: &Site, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let badges = first(root, "#post-title + div")?;
    let title = jsoup_text(required(first(root, "#post-title")?, "post title")?);
    let thumbnail_url = first(root, "[data-separator] .separator img")?
        .map(|img| blogger_original_size(&abs_url(base, img, "src")))
        .transpose()?;
    let release = first(root, "#trelease")?.map(jsoup_text);
    let mut md = MarkdownBuilder::new();
    md.description_html(first(root, "#syn_bod")?, base, true)
        .field("Year", release.as_deref());
    let extra_info = release
        .filter(|s| !s.trim().is_empty())
        .map(|value| ExtraInfo {
            label: "Year".to_owned(),
            value,
        })
        .into_iter()
        .collect();
    let genres: Vec<String> = match badges {
        Some(el) => select(el, "span[type], a[rel=tag]")?
            .into_iter()
            .map(jsoup_text)
            .collect(),
        None => Vec::new(),
    };
    let original_language = genres
        .iter()
        .find_map(|g| comic_type_language(g))
        .map(str::to_owned);
    let status_text = match badges {
        Some(el) => first(el, "span.capitalize")?.map_or_default(jsoup_text),
        None => String::new(),
    };
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        description: md.build(),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        genres,
        original_language,
        extra_info,
        status: parse_status(site, &status_text),
        ..SManga::default()
    })
}

pub(crate) fn parse_homo_details(
    site: &Site,
    entry: &Entry,
    doc: &Html,
    base: &Url,
) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let mut info: HashMap<String, String> = HashMap::new();
    for dl in select(root, "#extra-info dl")? {
        let dt = jsoup_text(required(first(dl, "dt")?, "dt")?);
        let key = dt.strip_suffix(':').unwrap_or(&dt).to_owned();
        let val = jsoup_text(required(first(dl, "dd")?, "dd")?);
        let lower = val.to_lowercase();
        if !val.is_empty() && lower != "--" && lower != "no definido" {
            info.insert(key, val);
        }
    }
    let labels: Vec<String> = entry.labels().map(str::to_lowercase).collect();
    let mut manga = entry.manga(&site.base_url)?;
    manga.title = manga.title.map(|t| t.trim().to_owned());
    manga.thumbnail_url = first(root, "img")?
        .map(|img| blogger_original_size(&abs_url(base, img, "src")))
        .transpose()?;
    manga.author = info.get("Autor").cloned();
    manga.genre = info.get("Tags").and_then(|tags| {
        let items: Vec<&str> = tags
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        (!items.is_empty()).then(|| items.join(", "))
    });
    let alt = info
        .get("Nombre")
        .filter(|name| manga.title.as_deref() != Some(name.as_str()))
        .cloned()
        .into_iter()
        .collect();
    let mut md = MarkdownBuilder::new();
    md.description_html(first(root, "#synopsis")?, base, false)
        .field("Volume", info.get("Volume").map(String::as_str))
        .field("Chapter", info.get("Chapter").map(String::as_str))
        .alt_titles(alt, "Alternative Names");
    manga.description = md.build();
    manga.status = if labels
        .iter()
        .any(|l| site.status_completed_list.iter().any(|s| s == l))
    {
        STATUS_COMPLETED
    } else if labels
        .iter()
        .any(|l| site.status_on_going_list.iter().any(|s| s == l))
    {
        STATUS_ONGOING
    } else {
        parse_status(site, info.get("Estado").map_or("", String::as_str))
    };
    if labels.iter().any(|l| l == "one-shot") {
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
    }
    Ok(manga)
}

fn apply_turkish_meta(site: &Site, doc: &Html, manga: &mut SManga) -> Result<(), SourceError> {
    for item in select(doc.root_element(), ".meta-item")? {
        let label = first(item, ".meta-label")?
            .map_or_default(jsoup_text)
            .to_lowercase();
        let value = first(item, ".meta-value")?.map_or_default(jsoup_text);
        if label.contains("yazar") {
            manga.author = Some(value.clone());
            manga.artist = Some(value);
        } else if label.contains("durum") {
            manga.status = parse_status(site, &value);
        }
    }
    Ok(())
}

fn apply_ini_otaku_details(
    site: &Site,
    doc: &Html,
    base: &Url,
    manga: &mut SManga,
) -> Result<(), SourceError> {
    let root = doc.root_element();
    if let Some(url) = &manga.thumbnail_url {
        manga.thumbnail_url = Some(ini_otaku_cover_size(url)?);
    }
    manga.author = manga
        .author
        .as_deref()
        .map(|s| s.strip_suffix(" (Story)").unwrap_or(s).to_owned());
    manga.artist = manga
        .artist
        .as_deref()
        .map(|s| s.strip_suffix(" (Art)").unwrap_or(s).to_owned());
    let rating = first(root, "[itemprop=ratingValue]")?
        .map(jsoup_text)
        .and_then(|s| s.strip_prefix("Score ").unwrap_or(&s).parse::<f64>().ok());
    let country = first(root, "#extra-info dl:has(dt:contains(Country)) dd")?.map(jsoup_text);
    let published = first(root, "#extra-info dl:has(dt:contains(Published)) dd")?.map(jsoup_text);
    let mut md = MarkdownBuilder::new();
    md.rating(rating)
        .info(&[country, published])
        .separator()
        .description_html(
            first(root, &site.manga_details_selector_description)?,
            base,
            false,
        );
    manga.description = md.build();
    Ok(())
}

fn apply_lightsaber_details(
    site: &Site,
    doc: &Html,
    base: &Url,
    manga: &mut SManga,
) -> Result<(), SourceError> {
    let root = doc.root_element();
    let mut seen = HashSet::new();
    let mut genres = Vec::new();
    for el in select(root, ".y6x11p:contains(Type) a")? {
        let text = jsoup_text(el);
        if !text.is_empty() && seen.insert(text.clone()) {
            genres.push(text);
        }
    }
    for existing in manga.genre.as_deref().unwrap_or_default().split(", ") {
        if !existing.is_empty() && seen.insert(existing.to_owned()) {
            genres.push(existing.to_owned());
        }
    }
    manga.genre = Some(genres.join(", "));
    let header = first(root, "header > p")?.map_or_default(|p| {
        p.children()
            .filter_map(|child| match child.value() {
                Node::Text(t) => Some(t.text.as_ref()),
                Node::Document
                | Node::Fragment
                | Node::Doctype(_)
                | Node::Comment(_)
                | Node::Element(_)
                | Node::ProcessingInstruction(_) => None,
            })
            .flat_map(str::lines)
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    });
    let author_re = regex(r"(?m)^(?:Pengarang|Authors?(?:\(s\))?)\s*:?\s*(.+)$")?;
    manga.author = author_re
        .captures(&header)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned());
    let alt_titles: Vec<String> = author_re
        .replace_all(&header, "")
        .lines()
        .filter(|line| !line.is_empty())
        .flat_map(|line| {
            let after = line.split_once(':').map_or(line, |(_, rest)| rest);
            after.split(';')
        })
        .map(|s| s.trim().to_owned())
        .collect();
    let rating = first(root, "span[data-icon*=star] ~ span:not([data-icon])")?
        .map(jsoup_text)
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|&v| v > 0.0);
    let synopsis = select(root, &site.manga_details_selector_description)?
        .into_iter()
        .map(|el| to_markdown(el, base, false))
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut md = MarkdownBuilder::new();
    md.rating(rating)
        .markdown(Some(&synopsis))
        .alt_titles(alt_titles, "Judul Alternatif");
    manga.description = md.build();
    Ok(())
}

pub(crate) fn chapter_feed_url(
    site: &Site,
    doc: &Html,
    manga_title: &str,
) -> Result<String, SourceError> {
    let root = doc.root_element();
    if site.has(Quirk::JenFeed) {
        let label = required(first(root, ".chapter_get")?, "chapter_get")?
            .attr("data-labelchapter")
            .unwrap_or_default();
        let mut url = Url::parse(&format!(
            "{}/feeds/posts/summary/-/{}",
            site.base_url, site.chapter_category
        ))
        .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        add_path_segment(&mut url, label)?;
        url.set_query(Some("alt=json"));
        return Ok(url.into());
    }
    if site.has(Quirk::DirectChapterLabel) {
        let label = required(first(root, ".chapter_get")?, "chapter_get")?
            .attr("data-labelchapter")
            .unwrap_or_default();
        let mut url = api_url(&site.base_url, &site.chapter_category)?;
        add_path_segment(&mut url, label)?;
        return Ok(url.into());
    }
    if site.has(Quirk::AesirChapterLabel) {
        let raw = required(first(root, "#chapterlist")?, "chapterlist")?
            .attr("data-label")
            .unwrap_or_default();
        let cleaned = regex(r"[',]")?.replace_all(raw, "");
        let mut url = api_url(&site.base_url, &site.chapter_category)?;
        add_path_segment(&mut url, cleaned.trim())?;
        return Ok(url.into());
    }
    let fallback_title = if site.has(Quirk::ChapterDataLabel) {
        required(first(root, "[data-label]")?, "data-label")?
            .attr("data-label")
            .unwrap_or_default()
            .to_owned()
    } else if site.has(Quirk::FallbackChapterLabel) {
        required(first(root, ".chapter_get")?, "chapter_get")?
            .attr("data-labelchapter")
            .unwrap_or_default()
            .to_owned()
    } else if site.has(Quirk::ScriptProjectLabel) {
        let script = required(
            first(root, "script:containsData(catNameProject)")?,
            "catNameProject script",
        )?;
        let re = regex(r"=\s+?\('([^']+)")?;
        required(
            re.captures(&raw_text(script))
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().to_owned()),
            "project name",
        )?
    } else {
        manga_title.to_owned()
    };
    let mut url = default_chapter_feed_url(site, doc, &fallback_title)?;
    if site.has(Quirk::DecodeChapterFeed) {
        let decoded = percent_decode_str(&url.replace('+', " "))
            .decode_utf8_lossy()
            .into_owned();
        let no_arabic = regex(r"[\u{0600}-\u{06FF}]")?.replace_all(&decoded, "");
        url = regex(r"\s{2,}")?.replace_all(&no_arabic, "").into_owned();
    }
    Ok(url)
}

fn default_chapter_feed_url(
    site: &Site,
    doc: &Html,
    manga_title: &str,
) -> Result<String, SourceError> {
    if site.use_new_chapter_feed {
        return new_chapter_feed_url(site, doc);
    }
    if site.use_old_chapter_feed {
        return old_chapter_feed_url(site, doc);
    }
    let root = doc.root_element();
    let Some(script) = first(root, &site.script_selector)? else {
        return old_chapter_feed_url(site, doc).or_else(|_| new_chapter_feed_url(site, doc));
    };
    let script_text = raw_text(script);
    let feed = regex(&site.chapter_feed_regex)?
        .captures(&script_text)
        .and_then(|caps| caps.get(1))
        .map_or(manga_title, |m| m.as_str());
    let mut url = api_url(&site.base_url, &site.chapter_category)?;
    add_path_segments(&mut url, feed)?;
    Ok(url.into())
}

fn old_chapter_feed_url(site: &Site, doc: &Html) -> Result<String, SourceError> {
    let script = required(first(doc.root_element(), "#myUL > script")?, "old script")?;
    let src = script.attr("src").unwrap_or_default();
    let feed = required(
        regex(r"([^']+)\?")?
            .captures(src)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str()),
        "old chapter feed",
    )?;
    Ok(format!("{}{feed}?alt=json", site.base_url))
}

fn new_chapter_feed_url(site: &Site, doc: &Html) -> Result<String, SourceError> {
    let root = doc.root_element();
    let (script, pattern) = if let Some(el) = first(root, &site.script_selector)? {
        (el, site.chapter_feed_regex.as_str())
    } else {
        (
            required(first(root, "#latest > script")?, "new chapter script")?,
            r"label\s*=\s*'([^']+)'",
        )
    };
    let script_text = raw_text(script);
    let feed = required(
        regex(pattern)?
            .captures(&script_text)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str()),
        "new chapter feed",
    )?;
    let mut url = api_url(&site.base_url, feed)?;
    push_query(&mut url, "start-index", "1");
    push_query(&mut url, "max-results", "999999");
    Ok(url.into())
}

pub(crate) fn extract_yokai_downloads(
    doc: &Html,
    base: &Url,
) -> Result<Vec<SChapter>, SourceError> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for el in select(doc.root_element(), "div#download > div.index-list > a")? {
        let url = strip_domain(&abs_url(base, el, "href"));
        let key = url.split('?').next().unwrap_or(&url).to_owned();
        if !seen.insert(key) {
            continue;
        }
        let text = jsoup_text(el);
        let number = text
            .split(' ')
            .next()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(1.0);
        out.push(SChapter {
            url,
            name: text,
            chapter_number: number,
            ..SChapter::default()
        });
    }
    Ok(out)
}

pub(crate) fn apply_yokai_chapters(
    chapters: Vec<SChapter>,
    downloads: Vec<SChapter>,
) -> Result<Vec<SChapter>, SourceError> {
    let arabic_re = regex(r"الفصل\s*([0-9]+(?:\.[0-9]+)?)")?;
    let mut out: Vec<SChapter> = chapters
        .into_iter()
        .map(|mut chapter| {
            let num_str = if chapter
                .name
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("chapter"))
            {
                let part = chapter.name[7..]
                    .trim()
                    .split(' ')
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                chapter.name = format!("الفصل {part}");
                Some(part)
            } else {
                arabic_re
                    .captures(&chapter.name)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str().to_owned())
            };
            if let Some(num) = num_str.and_then(|s| s.parse::<f32>().ok()) {
                chapter.chapter_number = num;
            }
            chapter
        })
        .collect();
    out.extend(downloads);
    Ok(out)
}

pub(crate) fn parse_pages(site: &Site, doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let root = doc.root_element();
    if site.has(Quirk::ReaderTextarea) {
        let raw = first(root, "textarea#zeist-raw-data")?.map_or_default(jsoup_text);
        let inner = Html::parse_document(&raw);
        return parse_default_pages(site, &inner, base);
    }
    if site.has(Quirk::ReaderEmbeddedHtml) {
        let raw = jsoup_text(required(first(root, "#zeist-raw-data")?, "zeist-raw-data")?);
        if raw.contains("drive.google.com") {
            return Err(SourceError::Other(
                "Capítulo de novel no Google Drive: abra no WebView".into(),
            ));
        }
        let inner = Html::parse_document(&raw);
        let pages = parse_default_pages(site, &inner, base)?;
        if pages.is_empty() {
            return Err(SourceError::Other("Abra o capítulo no WebView".into()));
        }
        return Ok(pages);
    }
    if site.has(Quirk::SkipPreviewPages) {
        return Ok(select(root, "div.reader-content img[src]")?
            .into_iter()
            .map(|img| abs_url(base, img, "src"))
            .filter(|url| !url.contains("on-izleme"))
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect());
    }
    if site.has(Quirk::ScriptPageUrls) {
        let script = required(first(root, ".chapter script")?, "chapter script")?;
        let raw = raw_text(script);
        let json = required(
            regex(r"=(\[[^]]+])")?
                .captures(&raw)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str()),
            "pages json",
        )?;
        let urls: Vec<String> = serde_json::from_str(json)
            .map_err(|error| SourceError::Other(format!("invalid pages json: {error}")))?;
        return Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect());
    }
    let mut pages = parse_default_pages(site, doc, base)?;
    if site.has(Quirk::IniOtakuPages) {
        for page in &mut pages {
            if let Some(url) = &page.image_url {
                page.image_url = Some(ini_otaku_full_size(url)?);
            }
        }
    }
    Ok(pages)
}

fn parse_default_pages(site: &Site, doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    for container in select(doc.root_element(), &site.page_list_selector)? {
        for img in select(container, "img[src]")? {
            if seen.insert(img.id()) {
                urls.push(to_original_size(&abs_url(base, img, "src"))?);
            }
        }
    }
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

pub(crate) fn parse_hibon_pages(content: &str, base: &Url) -> Result<Vec<Page>, SourceError> {
    let doc = Html::parse_fragment(content);
    let root = doc.root_element();
    let images = if let Some(container) = first(root, "#capitulo-one-shot")? {
        select(container, "img")?
    } else {
        select(root, "img")?
    };
    let hidden_re = regex(r"(?i)display\s*:\s*none")?;
    Ok(images
        .into_iter()
        .filter(|img| {
            img.attr("hidden").is_none()
                && !has_class(*img, "hidden")
                && !hidden_re.is_match(img.attr("style").unwrap_or_default())
        })
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn hibon_chapter_label(
    site: &Site,
    entry: &Entry,
) -> Result<Option<String>, SourceError> {
    let labels: Vec<&str> = entry.labels().collect();
    if let Ok(content) = entry.content()
        && let Some(found) = regex(&site.chapter_feed_regex)?
            .captures(content)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
        && labels.contains(&found)
    {
        return Ok(Some(found.to_owned()));
    }
    let word_re = regex(r"\W+")?;
    let title_words: HashSet<String> = word_re
        .split(&entry.title()?.to_lowercase())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect();
    let best = labels
        .into_iter()
        .map(|label| {
            let count = word_re
                .split(&label.to_lowercase())
                .filter(|w| !w.is_empty())
                .collect::<HashSet<_>>()
                .into_iter()
                .filter(|w| title_words.contains(*w))
                .count();
            (label, count)
        })
        .filter(|(_, count)| *count > 0)
        .max_by_key(|(_, count)| *count)
        .map(|(label, _)| label.to_owned());
    Ok(best)
}

fn known_value(value: Option<String>) -> Option<String> {
    value.filter(|s| {
        let trimmed = s.trim();
        !trimmed.is_empty() && trimmed != "?"
    })
}

fn apply_solo_scanlator_details(
    site: &Site,
    doc: &Html,
    base: &Url,
    manga: &mut SManga,
) -> Result<(), SourceError> {
    let root = doc.root_element();
    let id_re = regex("(?i)^(sinop|synop|descri)")?;
    let syn_el = select(root, "[id]")?
        .into_iter()
        .filter(|el| el.attr("id").is_some_and(|id| id_re.is_match(id)))
        .last();
    let mut md = MarkdownBuilder::new();
    md.description_html(syn_el, base, false);
    manga.description = md.build();
    manga.author = known_value(manga.author.take());
    manga.artist = known_value(manga.artist.take());
    manga.alt_titles = first(root, "#extra-info > :contains(Alternativo)")?
        .map(|el| select(el, &site.manga_details_selector_info_description))
        .transpose()?
        .map(elements_text)
        .filter(|text| !text.is_empty())
        .into_iter()
        .collect();
    manga.rating = first(root, "[itemprop=ratingValue]")?
        .and_then(|el| jsoup_text(el).parse::<f64>().ok())
        .and_then(|score| rating_from_scale(score, 10.0, None));
    let pub_re = regex("^(Publi|Lançamento)")?;
    let mut pub_elements = Vec::new();
    for el in select(root, "#extra-info > *")? {
        if pub_re.is_match(&jsoup_text(el)) {
            pub_elements.extend(select(el, &site.manga_details_selector_info_description)?);
        }
    }
    manga.extra_info = known_value(Some(elements_text(pub_elements)))
        .map(|value| ExtraInfo {
            label: "Publicado".to_owned(),
            value,
        })
        .into_iter()
        .collect();
    Ok(())
}

fn apply_snscoeur_details(doc: &Html, manga: &mut SManga) -> Result<(), SourceError> {
    let root = doc.root_element();
    let mut info = HashMap::new();
    for el in select(root, "#extra-info .y6x11p")? {
        let key = own_text(el);
        let value = elements_text(select(el, ".dt")?);
        info.insert(key, value);
    }
    manga.genres = info.get("Tür:").map_or_default(|raw| {
        raw.split(',')
            .map(|part| part.trim().to_owned())
            .filter(|part| !part.is_empty())
            .collect()
    });
    manga.original_language = manga
        .genres
        .iter()
        .find_map(|g| comic_type_language(g))
        .map(str::to_owned);
    manga.content_rating = manga
        .genres
        .iter()
        .any(|g| g == "Yetişkin")
        .then_some(ContentRating::Adults);
    manga.rating = first(root, ".rating .num")?
        .and_then(|el| {
            jsoup_text(el)
                .strip_prefix("Score ")
                .map_or_else(|| jsoup_text(el), str::to_owned)
                .parse::<f64>()
                .ok()
        })
        .and_then(|score| rating_from_scale(score, 10.0, None));
    manga.extra_info = info
        .get("Yükleme Tarihi:")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(|value| ExtraInfo {
            label: "Yükleme Tarihi".to_owned(),
            value: value.to_owned(),
        })
        .into_iter()
        .collect();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::site;

    #[test]
    fn rewrites_cover_and_page_sizes() {
        assert_eq!(
            ini_otaku_cover_size("https://blogger.googleusercontent.com/img/s320/cover.jpg")
                .unwrap(),
            "https://blogger.googleusercontent.com/img/w600/cover.jpg"
        );
        assert_eq!(
            ini_otaku_full_size("https://blogger.googleusercontent.com/img/w600/page.jpg").unwrap(),
            "https://blogger.googleusercontent.com/img/s0/page.jpg"
        );
        assert_eq!(
            blogger_original_size("https://blogger.googleusercontent.com/img/s1600-rw/page.jpg")
                .unwrap(),
            "https://blogger.googleusercontent.com/img/s0/page.jpg"
        );
    }

    #[test]
    fn extracts_chapter_feed_urls_for_default_and_quirk_sites() {
        let manhatok = site("manhatok").unwrap();
        let doc =
            Html::parse_document(r#"<div id="clwd"><script>clwd.run('One Piece')</script></div>"#);
        assert_eq!(
            chapter_feed_url(&manhatok, &doc, "Fallback").unwrap(),
            "https://manhatok.blogspot.com/feeds/posts/default/-/Chapter/One%20Piece?alt=json"
        );

        let aesir = site("aesirscans").unwrap();
        let aesir_doc =
            Html::parse_document(r#"<div id="chapterlist" data-label="King's, Path"></div>"#);
        assert_eq!(
            chapter_feed_url(&aesir, &aesir_doc, "").unwrap(),
            "https://www.aesirscans.site/feeds/posts/default/-/Chapter/Kings%20Path?alt=json"
        );

        let jen = site("jentranslation").unwrap();
        let jen_doc = Html::parse_document(
            r#"<div class="chapter_get" data-labelchapter="My Series"></div>"#,
        );
        assert_eq!(
            chapter_feed_url(&jen, &jen_doc, "").unwrap(),
            "https://jentranslation11.blogspot.com/feeds/posts/summary/-/Chapter/My%20Series?alt=json"
        );
    }

    #[test]
    fn normalizes_yokai_chapters_and_appends_downloads() {
        let base = Url::parse("https://yokai-team.blogspot.com/").unwrap();
        let doc = Html::parse_document(
            r#"<div id="download"><div class="index-list">
                <a href="/2025/01/ch1.html?a=1">12 Special</a>
                <a href="/2025/01/ch1.html?a=2">12 Duplicate</a>
            </div></div>"#,
        );
        let downloads = extract_yokai_downloads(&doc, &base).unwrap();
        let result = apply_yokai_chapters(
            vec![SChapter {
                url: "/c1.html".to_owned(),
                name: "Chapter 5.5 Bonus".to_owned(),
                chapter_number: -1.0,
                ..SChapter::default()
            }],
            downloads,
        )
        .unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result.first().unwrap().name, "الفصل 5.5");
        assert!((result.first().unwrap().chapter_number - 5.5).abs() < f32::EPSILON);
        assert_eq!(result.get(1).unwrap().name, "12 Special");
        assert!((result.get(1).unwrap().chapter_number - 12.0).abs() < f32::EPSILON);
    }

    #[test]
    fn parses_script_and_textarea_page_lists() {
        let base = Url::parse("https://example.org/").unwrap();
        let galax = site("galaxscanlator").unwrap();
        let raw = Html::parse_document(
            r#"<textarea id="zeist-raw-data">&lt;img src="/p1.jpg"&gt;</textarea>"#,
        );
        assert_eq!(
            parse_pages(&galax, &raw, &base)
                .unwrap()
                .first()
                .unwrap()
                .image_url
                .as_deref(),
            Some("https://example.org/p1.jpg")
        );
        let inazumanga = site("inazumanga").unwrap();
        let ta_doc = Html::parse_document(
            r#"<textarea id="zeist-raw-data">&lt;div class="separator"&gt;&lt;img src="/p1.jpg"&gt;&lt;/div&gt;</textarea>"#,
        );
        let ta_pages = parse_pages(&inazumanga, &ta_doc, &base).unwrap();
        assert_eq!(ta_pages.len(), 1);
        assert_eq!(
            ta_pages.first().unwrap().image_url.as_deref(),
            Some("https://example.org/p1.jpg")
        );

        let lipe = site("traducoesdolipe").unwrap();
        let script_doc = Html::parse_document(
            r#"<div class="chapter"><script>var pages=["https://cdn.example/1.jpg","https://cdn.example/2.jpg"];</script></div>"#,
        );
        let script_pages = parse_pages(&lipe, &script_doc, &base).unwrap();
        assert_eq!(script_pages.len(), 2);
        assert_eq!(
            script_pages.get(1).unwrap().image_url.as_deref(),
            Some("https://cdn.example/2.jpg")
        );
    }
}

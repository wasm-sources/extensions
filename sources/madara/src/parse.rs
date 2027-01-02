use std::collections::HashSet;
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::metadata::comic_type_language;
use regex::Regex;
use scraper::ElementRef;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::html::{Document, own_text, text};
use crate::sites::{Quirk, Site};
use crate::{error, markdown, protector};

static WORDPRESS_SIZE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-\d+x\d+(\.\w+)$").ok());

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct GenreRoute {
    pub(crate) name: String,
    pub(crate) slug: String,
    pub(crate) path: String,
}

pub(crate) fn document(input: &str, location: url::Url, site: &Site) -> Document {
    let selectors = [
        site.archive_selector.as_str(),
        &site.search_card_selector,
        &site.archive_url_selector,
        &site.manga_details_selector_title,
        &site.manga_details_selector_author,
        &site.manga_details_selector_artist,
        &site.manga_details_selector_status,
        &site.manga_details_selector_description,
        &site.manga_details_selector_thumbnail,
        &site.manga_details_selector_genre,
        &site.manga_details_selector_tag,
        &site.series_type_selector,
        &site.alt_name_selector,
        &site.chapter_list_selector,
        &site.chapter_url_selector,
        &site.chapter_date_selector,
        &site.page_list_parse_selector,
        &site.filter_genres_selector,
        &site.next_page_selector,
        site.archive_title_selector.as_deref().unwrap_or(""),
        site.chapter_name_selector.as_deref().unwrap_or(""),
        "div.summary__content h2:contains(Highlights) ~ p",
        ".mgcr-modern-card__fact:has(span:containsOwn(Yay\u{131}n Tarihi)) strong",
    ];
    Document::new(input, location, &selectors)
}

fn nonblank(value: &str) -> bool {
    !value.trim().is_empty()
}

fn largest_srcset(value: &str) -> Option<String> {
    let candidates = value
        .split(',')
        .filter_map(|item| {
            let (url, descriptor) = item
                .trim()
                .split_once(char::is_whitespace)
                .unwrap_or_else(|| (item.trim(), ""));
            if !url.starts_with("http://") && !url.starts_with("https://") {
                return None;
            }
            let size = descriptor
                .trim()
                .strip_suffix(['w', 'x'])
                .and_then(|size| size.parse::<f64>().ok())
                .filter(|size| size.is_finite());
            Some((url, size))
        })
        .collect::<Vec<_>>();
    candidates
        .iter()
        .filter_map(|&(url, size)| Some((url, size?)))
        .reduce(|a, b| if b.1 > a.1 { b } else { a })
        .map(|(url, _)| url)
        .or_else(|| candidates.iter().map(|(url, _)| *url).max())
        .map(str::to_owned)
}

fn image_url(doc: &Document, el: ElementRef<'_>, site: &Site) -> Option<String> {
    if site.has(Quirk::ReversedObfuscatedImage)
        && let Some(encoded) = el.attr("data-obf")
    {
        let reversed: String = encoded.chars().rev().collect();
        return STANDARD
            .decode(reversed.trim())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok());
    }
    if site.has(Quirk::IgnorePlaceholderImages)
        && el
            .value()
            .has_class("madarwv-img", scraper::CaseSensitivity::CaseSensitive)
    {
        return None;
    }
    for (quirk, attr) in [
        (Quirk::BackgroundImages, "data-bg"),
        (Quirk::OriginalWpfcImage, "data-wpfc-original-src"),
        (Quirk::OriginalWpfcImage, "data-default-src"),
    ] {
        if site.has(quirk) && el.attr(attr).is_some() {
            return Some(doc.url(el, attr).map_or_else(String::new, Into::into));
        }
    }
    if site.has(Quirk::DataSrcsetImage)
        && let Some(full) = el.attr("data-srcset").and_then(largest_srcset)
    {
        return Some(full);
    }
    if site.has(Quirk::EncryptedSrcImage)
        && let Some(url) = doc.url(el, "data-encrypted-src")
    {
        return Some(url.into());
    }
    if site.quirks.contains(&Quirk::AbsoluteImageCandidates) {
        for attr in [
            "data-src",
            "data-lazy-src",
            "data-cfsrc",
            "data-manga-src",
            "src",
        ] {
            if let Some(value) = el.attr(attr).map(str::trim).filter(|val| !val.is_empty()) {
                if value.starts_with("http") {
                    return Some(value.to_owned());
                }
                break;
            }
        }
    }
    let attr = [
        "data-src",
        "data-lazy-src",
        "data-lzl-src",
        "data-cfsrc",
        "data-manga-src",
        "srcset",
    ]
    .into_iter()
    .find(|attr| el.attr(attr).is_some())
    .unwrap_or("src");
    let src = if attr == "srcset" {
        let raw = el.attr(attr)?.trim();
        let first = raw
            .split_once(char::is_whitespace)
            .map_or(raw, |(first, _)| first);
        let absolute = absolute_image(doc, first);
        largest_srcset(&format!("{absolute}{}", &raw[first.len()..]))?
    } else if site.has(Quirk::HighlightSynopsis) {
        el.attr(attr).unwrap_or_default().to_owned()
    } else {
        absolute_image(doc, el.attr(attr).unwrap_or_default().trim())
    };
    if site.has(Quirk::HttpsImages) {
        return Some(src.replacen("http://", "https://", 1));
    }
    if src.is_empty()
        && let Some(attr) = &site.reader_image_attribute
    {
        return Some(el.attr(attr).unwrap_or_default().to_owned());
    }
    if site.quirks.contains(&Quirk::TrimImages)
        || site.quirks.contains(&Quirk::AbsoluteImageCandidates)
    {
        Some(src.trim().to_owned())
    } else {
        Some(src)
    }
}

fn absolute_image(doc: &Document, src: &str) -> String {
    if src.is_empty() {
        return String::new();
    }
    if (src.starts_with("https://") || src.starts_with("http://")) && crate::url(src).is_ok() {
        return src.to_owned();
    }
    doc.base
        .join(src)
        .map_or_else(|_| String::new(), Into::into)
}

pub(crate) fn thumbnail(
    doc: &Document,
    el: ElementRef<'_>,
    site: &Site,
    from_search: bool,
) -> Option<String> {
    let url = image_url(doc, el, site)?;
    if from_search && url.is_empty() && site.has(Quirk::BackgroundImages) {
        return Some(doc.location.to_string());
    }
    if site.has(Quirk::UnproxyThumbnail)
        && let Ok(parsed) = crate::url(&url)
        && parsed.host_str().is_some_and(|host| {
            matches!(host, "i0.wp.com" | "i1.wp.com" | "i2.wp.com" | "i3.wp.com")
        })
    {
        return Some(format!("https://{}", parsed.path().trim_start_matches('/')));
    }
    if site.quirks.contains(&Quirk::OriginalThumbnailByContext) {
        let suffix = if from_search { "-193x278" } else { "-175x238" };
        return Some(url.replacen(suffix, "", 1));
    }
    if (site.quirks.contains(&Quirk::OriginalThumbnails)
        || (!from_search && site.has(Quirk::CapibaraDetails)))
        && let Some(regex) = WORDPRESS_SIZE.as_ref()
    {
        return Some(regex.replace(&url, "$1").into_owned());
    }
    Some(url)
}

pub(crate) fn memo(path: &str, genres: &[GenreRoute], id: Option<&str>) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert("path".to_owned(), json!(path));
    if !genres.is_empty() {
        memo.insert("genres".to_owned(), json!(genres));
    }
    if let Some(id) = id {
        memo.insert("id".to_owned(), json!(id));
    }
    memo
}

pub(crate) fn manga_id(doc: &Document, site: &Site) -> Option<String> {
    if let Some(css) = &site.manga_id_selector {
        return doc
            .first(css)?
            .attr(site.manga_id_attribute.as_deref().unwrap_or("data-id"))
            .filter(|id| nonblank(id))
            .map(str::to_owned);
    }
    if site.has(Quirk::EmbeddedPostId)
        && let Some(id) = crate::site_parse::embedded_post_id(doc)
    {
        return Some(id);
    }
    for (css, attr) in [
        ("[id^=manga-chapters-holder]", "data-id"),
        ("input.rating-post-id", "value"),
        ("a[data-post]", "data-post"),
    ] {
        if let Some(id) = doc
            .first(css)
            .and_then(|el| el.attr(attr))
            .filter(|id| nonblank(id))
        {
            return Some(id.to_owned());
        }
    }
    let shortlink = doc
        .first("link[rel=shortlink]")
        .and_then(|el| doc.url(el, "href"))
        .and_then(|url| {
            url.query_pairs()
                .find(|(key, val)| key == "p" && nonblank(val))
                .map(|(_, val)| val.into_owned())
        });
    shortlink.or_else(|| {
        doc.first("#manga-reading-nav-head[data-id]")
            .and_then(|el| el.attr("data-id"))
            .filter(|id| nonblank(id))
            .map(str::to_owned)
    })
}

fn archive_entry(
    doc: &Document,
    site: &Site,
    item: ElementRef<'_>,
    id: Option<&str>,
) -> Option<SManga> {
    let link = doc.inside_link(item, &site.archive_url_selector)?;
    let path = doc.url(link, "href")?;
    let title = site
        .archive_title_selector
        .as_deref()
        .and_then(|css| doc.inside(item, css))
        .map_or_else(|| text(link), text);
    let title = if site.has(Quirk::ArchiveNoMemo) {
        link.attr("title")
            .filter(|s| nonblank(s))
            .map_or(title, |s| s.trim().to_owned())
    } else {
        title
    };
    let thumb_el = if site.has(Quirk::RecommendationArchive) {
        doc.inside(item, "div.thumb > img:not(.platform-icon)")
    } else if site.quirks.contains(&Quirk::ArchiveThumbnailWithoutEio) {
        doc.inside(item, "img:not([data-eio])")
            .or_else(|| doc.inside(item, "img"))
    } else {
        doc.inside(item, "img")
    };
    let id = if site.has(Quirk::SlugArchiveId) {
        path.path().trim_end_matches('/').rsplit('/').next()
    } else {
        id.filter(|id| !id.is_empty())
    };
    let mut manga = SManga {
        url: id.unwrap_or_else(|| path.path()).to_owned(),
        title: Some(title),
        thumbnail_url: thumb_el.and_then(|el| {
            if site.has(Quirk::CoverFromNoscriptSrcset)
                && doc.inside(item, "noscript").is_some()
                && let Some(full) = el.attr("data-srcset").and_then(largest_srcset)
            {
                return Some(full);
            }
            thumbnail(doc, el, site, true)
        }),
        memo: if site.has(Quirk::ArchiveNoMemo) {
            Map::new()
        } else {
            memo(path.path(), &[], None)
        },
        ..SManga::default()
    };
    crate::site_parse::archive_metadata(&mut manga, doc, item, site);
    Some(manga)
}

pub(crate) fn archive(doc: &Document, site: &Site) -> Vec<SManga> {
    doc.all(&site.archive_selector)
        .into_iter()
        .filter_map(|item| {
            let id = if site.supports_post_id && !site.has(Quirk::SlugArchiveId) {
                Some(
                    archive_id(doc, site, item)
                        .or_else(|| site.has(Quirk::AllowMissingArchiveId).then_some(""))?,
                )
            } else {
                None
            };
            archive_entry(doc, site, item, id)
        })
        .collect()
}

fn archive_id<'a>(doc: &Document, site: &Site, item: ElementRef<'a>) -> Option<&'a str> {
    let attr = site
        .archive_id_attribute
        .as_deref()
        .unwrap_or("data-post-id");
    item.attr("data-post-id")
        .filter(|id| nonblank(id))
        .or_else(|| item.attr(attr).filter(|id| nonblank(id)))
        .or_else(|| {
            if site.has(Quirk::PostIdFromDataId) {
                item.attr("data-id").filter(|id| nonblank(id))
            } else {
                doc.inside(item, &format!("[{attr}]"))
                    .and_then(|el| el.attr(attr))
                    .filter(|id| nonblank(id))
                    .or_else(|| {
                        if site.has(Quirk::LocalizedArchivePath) {
                            doc.inside(item, "img[post-id]")
                                .and_then(|el| el.attr("post-id"))
                                .filter(|id| nonblank(id))
                        } else {
                            None
                        }
                    })
            }
        })
}

pub(crate) fn search_cards(doc: &Document, site: &Site) -> Vec<SManga> {
    doc.all(&site.search_card_selector)
        .into_iter()
        .filter_map(|item| archive_entry(doc, site, item, None))
        .collect()
}

pub(crate) fn genre_route(doc: &Document, el: ElementRef<'_>) -> Option<GenreRoute> {
    let href = doc.url(el, "href")?;
    let path = href.path();
    let slug = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|slug| !slug.is_empty())?;
    Some(GenreRoute {
        name: text(el),
        slug: slug.to_owned(),
        path: path.to_owned(),
    })
}

pub(crate) fn filter_genres(doc: &Document, site: &Site) -> Vec<GenreRoute> {
    let prefix = format!("/{}/", site.genre_directory);
    let mut seen = HashSet::new();
    let Ok(anchor) = scraper::Selector::parse("a[href]") else {
        return Vec::new();
    };
    doc.all(&site.filter_genres_selector)
        .into_iter()
        .flat_map(|el| el.select(&anchor))
        .filter(|el| el.attr("href").is_some_and(|href| href.contains(&prefix)))
        .filter_map(|el| genre_route(doc, el))
        .filter(|route| nonblank(&route.name) && seen.insert(route.slug.clone()))
        .collect()
}

fn updating(value: &str) -> bool {
    let value = value.to_lowercase();
    value.contains("updating") || value.contains("atualizando")
}

fn names(doc: &Document, css: &str) -> Option<String> {
    let names = doc
        .all(css)
        .into_iter()
        .map(text)
        .filter(|name| !name.is_empty() && !updating(name))
        .collect::<Vec<_>>()
        .join(", ");
    (!names.is_empty()).then_some(names)
}

const STATUSES: [(i32, &[&str]); 5] = [
    (
        2,
        &[
            "completed",
            "completo",
            "completado",
            "concluído",
            "concluido",
            "finalizado",
            "achevé",
            "terminé",
            "hoàn thành",
            "مكتملة",
            "مكتمل",
            "已完结",
            "tamamlandı",
            "đã hoàn thành",
            "завершено",
            "tamamlanan",
            "complété",
        ],
    ),
    (
        1,
        &[
            "ongoing",
            "on going",
            "updating",
            "продолжается",
            "em lançamento",
            "em andamento",
            "en cours",
            "ativo",
            "lançando",
            "đang tiến hành",
            "còn nữa",
            "devam ediyor",
            "in corso",
            "in arrivo",
            "مستمرة",
            "مستمر",
            "en curso",
            "emision",
            "curso",
            "en marcha",
            "publicandose",
            "publicándose",
            "en emision",
            "en emisión",
            "连载中",
            "đang làm",
            "em postagem",
            "devam eden",
            "em progresso",
            "atualizações semanais",
            "виходить",
            "đang ra",
        ],
    ),
    (
        6,
        &[
            "on hold",
            "hiatus",
            "pausado",
            "en espera",
            "durduruldu",
            "beklemede",
            "đang chờ",
            "متوقف",
            "en pause",
            "заморожено",
            "en attente",
            "tạm dừng",
        ],
    ),
    (
        5,
        &[
            "canceled",
            "cancelled",
            "cancelado",
            "iptal edildi",
            "đã hủy",
            "ملغي",
            "annulé",
        ],
    ),
    (7, &["abandonné", "заброшено"]),
];

pub(crate) fn status(value: &str, site: &Site) -> i32 {
    let value = value.to_lowercase();
    if site.has(Quirk::RecommendationArchive) {
        return match value.as_str() {
            "completed" | "\u{c644}\u{acb0}" => 2,
            "ongoing" | "on going" | "updating" | "\u{c5f0}\u{c7ac}\u{c911}" => 1,
            _ => 0,
        };
    }
    if let Some(id) = STATUSES.iter().find_map(|(id, options)| {
        options
            .iter()
            .any(|option| value.contains(option))
            .then_some(*id)
    }) {
        return id;
    }
    if site.has(Quirk::HighlightSynopsis) && value.contains("drop") {
        return 5;
    }
    if site.quirks.contains(&Quirk::VietnameseOngoingStatus) && value.contains("đang dịch") {
        return 1;
    }
    if site.quirks.contains(&Quirk::PortugueseStatusAliases) {
        if value.contains("completa") {
            return 2;
        }
        if value.contains("hiato") || value.contains("em espera") {
            return 6;
        }
        if value.contains("dropado") || value.contains("cancelada") {
            return 5;
        }
    }
    if site.has(Quirk::HebrewStatuses) {
        if value.contains("הושלם") || value.contains("חד פעמי") {
            return 2;
        }
        if value.contains("פעיל") {
            return 1;
        }
        if value.contains("הופסק") {
            return 5;
        }
    }
    0
}

pub(crate) fn details(
    doc: &Document,
    site: &Site,
    id: &str,
    preserve_url: Option<&str>,
) -> Result<SManga, SourceError> {
    let path = doc.location.path();
    if site.has(Quirk::HomeRedirectMissing) && path == "/" {
        return Err(SourceError::Http { code: 404 });
    }
    let legacy = preserve_url.filter(|url| !crate::numeric(url));
    let mut title = doc
        .first(&site.manga_details_selector_title)
        .map(own_text)
        .ok_or_else(|| error("Missing manga title"))?;
    if site.has(Quirk::TitleHasTypeSuffix)
        && let Some((name, kind)) = title.rsplit_once(">>")
        && kind.split_whitespace().count() <= 1
    {
        title = name.trim_end().to_owned();
    }
    let alternative = doc
        .first(&site.alt_name_selector)
        .map(own_text)
        .filter(|alt| {
            let placeholder = updating(alt)
                || (site.has(Quirk::ExcludeSeriesTypeGenre) && alt.contains("G\u{fc}ncelleme"))
                || (site.has(Quirk::EmbeddedPostId) && alt.eq_ignore_ascii_case("TBA"));
            !alt.is_empty() && alt != &title && !placeholder
        });
    let genres = crate::site_parse::detail_genres(doc, site);
    let state = doc
        .all(&site.manga_details_selector_status)
        .last()
        .map_or(0, |el| status(&text(*el), site));
    let series_type = doc
        .first(&site.series_type_selector)
        .map(text)
        .filter(|value| !value.is_empty());
    let mut seen = HashSet::new();
    let genre_list: Vec<String> = genres
        .iter()
        .map(|route| route.name.clone())
        .chain(
            doc.all(&site.manga_details_selector_tag)
                .into_iter()
                .map(text),
        )
        .chain(series_type.clone())
        .filter(|name| !name.is_empty() && seen.insert(name.to_lowercase()))
        .collect();
    let mut manga = SManga {
        url: if site.supports_post_id {
            legacy.unwrap_or(id)
        } else {
            path
        }
        .to_owned(),
        title: Some(title.clone()),
        author: names(doc, &site.manga_details_selector_author),
        artist: names(doc, &site.manga_details_selector_artist),
        description: if site.has(Quirk::SearchQueryPage) {
            crate::site_parse::seo_description(doc, site, &title)
        } else {
            markdown::description(doc, &site.manga_details_selector_description)
        },
        alt_titles: alternative.into_iter().collect(),
        thumbnail_url: doc
            .first(&site.manga_details_selector_thumbnail)
            .and_then(|el| thumbnail(doc, el, site, false)),
        status: state,
        genre: None,
        genres: genre_list,
        original_language: series_type
            .as_deref()
            .and_then(comic_type_language)
            .map(str::to_owned),
        memo: memo(path, &genres, legacy.map(|_| id)),
        initialized: true,
        update_strategy: if site.has(Quirk::OnlyFetchOnce)
            && (!site.has(Quirk::HomeRedirectMissing) || state == 2)
        {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        },
        ..Default::default()
    };
    crate::site_parse::detail_metadata(&mut manga, doc, site);
    Ok(manga)
}

pub(crate) fn chapters(
    doc: &Document,
    site: &Site,
    path: &str,
    now: i64,
    hide_premium: bool,
) -> Vec<SChapter> {
    if site.has(Quirk::StandaloneChapterSlugs) {
        return crate::site_parse::standalone_chapters(doc, site, path, now);
    }
    if site.has(Quirk::ChaptersFromSeriesLinks) {
        return crate::site_parse::comic_link_chapters(doc, path, site);
    }
    let selector = if hide_premium && !site.has(Quirk::VipEarlyAccess) {
        "li.wp-manga-chapter:not(.premium-block)"
    } else {
        &site.chapter_list_selector
    };
    let mut list: Vec<SChapter> = doc
        .all(selector)
        .into_iter()
        .filter_map(|el| {
            if hide_premium
                && site.has(Quirk::VipEarlyAccess)
                && (el
                    .value()
                    .has_class("kvp-row--locked", scraper::CaseSensitivity::CaseSensitive)
                    || doc
                        .inside(el, ".vip-access-icon, .chapter-locked, .vip-lock")
                        .is_some())
            {
                return None;
            }
            let link = doc.inside_link(el, &site.chapter_url_selector)?;
            let href = link.attr("href")?.trim();
            if href.starts_with('#') || href.starts_with("javascript:") {
                return None;
            }
            let url = doc.url(link, "href")?;
            let slug = url
                .path()
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|slug| !slug.is_empty())?;
            let name = site
                .chapter_name_selector
                .as_deref()
                .and_then(|css| doc.inside(el, css))
                .map_or_else(|| text(link), text);
            let mut chapter = SChapter {
                url: slug.to_owned(),
                name,
                date_upload: chapter_date(doc, el, site, now),
                number: Some("nan".to_owned()),
                memo: Map::from_iter([("mangaPath".to_owned(), json!(path))]),
                ..SChapter::default()
            };
            crate::site_parse::chapter_metadata(&mut chapter, doc, el, link, site);
            Some(chapter)
        })
        .collect();
    if site.quirks.contains(&Quirk::RawChaptersByLanguage) {
        list.retain(|chapter| match site.lang.as_str() {
            "en" => !chapter.name.ends_with(" raw"),
            "ko" => chapter.name.ends_with(" raw"),
            _ => false,
        });
    }
    if site.quirks.contains(&Quirk::ReverseChapters) {
        list.reverse();
    }
    if site.has(Quirk::MonthDayDates) {
        crate::site_parse::place_dates_in_years(&mut list);
    }
    if site.quirks.contains(&Quirk::SpanishOneshotAndVideoNotice)
        && list.len() == 1
        && let Some(first) = list.first_mut()
    {
        "Capítulo".clone_into(&mut first.name);
    }
    list
}

fn chapter_date(doc: &Document, el: ElementRef<'_>, site: &Site, now: i64) -> i64 {
    if site.has(Quirk::UnsetChapterDates) {
        return 0;
    }
    if site.has(Quirk::IsoChapterDates) {
        return doc
            .inside(el, "time[datetime]")
            .and_then(|el| el.attr("datetime"))
            .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
            .map_or(0, |date| date.timestamp_millis());
    }
    let label = doc
        .inside(el, "img:not(.thumb)")
        .and_then(|el| el.attr("alt"))
        .filter(|date| nonblank(date))
        .or_else(|| {
            doc.inside(el, "span a")
                .and_then(|el| el.attr("title"))
                .filter(|date| nonblank(date))
        })
        .map(str::to_owned)
        .or_else(|| doc.inside(el, &site.chapter_date_selector).map(text));
    label.map_or(0, |label| {
        crate::site_parse::chapter_date(&label, site, now)
    })
}

pub(crate) fn pages(doc: &Document, site: &Site) -> Result<Vec<Page>, SourceError> {
    if site.has(Quirk::NoticeForLoginRequired)
        && doc
            .first(".tuhaf-lock, div.mp-lock, .reading-content .mgcr-access-card")
            .is_some()
    {
        return Err(error("Log in via WebView to read this chapter"));
    }
    if site.has(Quirk::SovleImageTiles) {
        return Ok(doc
            .all(&site.page_list_parse_selector)
            .into_iter()
            .enumerate()
            .filter_map(|(index, el)| match el.value().name() {
                "img" => Some(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(el.attr("src").unwrap_or_default().to_owned()),
                    music_key: None,
                }),
                "script" => crate::image_tiles::sovle_page(&el.text().collect::<String>(), index),
                _ => None,
            })
            .collect());
    }
    if site.has(Quirk::PackedImageTiles) {
        return doc
            .all(&site.page_list_parse_selector)
            .into_iter()
            .enumerate()
            .map(|(index, el)| {
                if el.value().name() == "script" {
                    let code = el.text().collect::<String>();
                    crate::image_tiles::tile_page(&code, index)
                } else {
                    Ok(Page {
                        index: i32::try_from(index).unwrap_or(i32::MAX),
                        url: String::new(),
                        image_url: image_url(doc, el, site),
                        music_key: None,
                    })
                }
            })
            .collect();
    }
    if let Some(script) = doc.first("#chapter-protector-data") {
        if site.has(Quirk::UnsupportedReaderCipher) {
            return Err(error(
                "Cannot find any provider supporting AES/CBC/PKCS7Padding",
            ));
        }
        return Ok(protector::images(script)?
            .into_iter()
            .enumerate()
            .map(|(index, image)| page(index, doc, image))
            .collect());
    }
    let mut pages: Vec<_> = doc
        .all(&site.page_list_parse_selector)
        .into_iter()
        .enumerate()
        .filter_map(|(index, el)| {
            let img = doc.inside(el, "img")?;
            Some(page(index, doc, image_url(doc, img, site)?))
        })
        .collect();
    if pages.is_empty() && doc.first(".content-blocked.login-required").is_some() {
        return Err(error("Log in to the site in WebView to read this chapter"));
    }
    if pages.is_empty()
        && site.quirks.contains(&Quirk::SpanishOneshotAndVideoNotice)
        && doc.first(".reading-content iframe").is_some()
    {
        return Err(error("No se admiten vídeos"));
    }
    crate::site_parse::page_metadata(&mut pages, doc, site);
    Ok(pages)
}

fn page(index: usize, doc: &Document, image: String) -> Page {
    Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: doc.location.to_string(),
        image_url: Some(image),
        music_key: None,
    }
}

fn flickr_large(mut url: url::Url) -> Result<url::Url, SourceError> {
    url.set_host(Some("live.staticflickr.com"))
        .map_err(|e| error(e.to_string()))?;
    if let Some((stem, extension)) = url.path().rsplit_once("_o.")
        && !extension.is_empty()
        && extension.bytes().all(|b| b.is_ascii_lowercase())
    {
        url.set_path(&format!("{stem}_6k.{extension}"));
    }
    Ok(url)
}

impl crate::Madara {
    async fn flickr_image(&self, parsed: url::Url) -> Result<ext_common::Response, SourceError> {
        let mut large = flickr_large(parsed)?;
        let referer = format!("{}/", self.base_url());
        let response = self
            .send(ext_common::Request::get(large.as_str()).header("Referer", &referer))
            .await?;
        if response.code == 404 && large.path().contains("_6k.") {
            large.set_path(&large.path().replace("_6k.", "_o."));
            return self
                .send(ext_common::Request::get(large.as_str()).header("Referer", referer))
                .await;
        }
        Ok(response)
    }

    async fn retry_html_images(
        &self,
        request: ext_common::Request,
    ) -> Result<ext_common::Response, SourceError> {
        let mut response = self.send(request.clone()).await?;
        for seconds in [2, 5, 12, 25] {
            if !response.header("Content-Type").is_some_and(|s| {
                s.split(';')
                    .next()
                    .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/html"))
            }) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(seconds));
            response = self
                .send(request.clone().header("Cache-Control", "no-cache"))
                .await?;
        }
        Ok(response)
    }
    pub(crate) async fn fetch_reader_image(
        &self,
        request: ext_common::Request,
    ) -> Result<ext_common::Response, SourceError> {
        let parsed = crate::url(&request.url)?;
        if self.site.has(Quirk::FlickrLargeImages)
            && parsed
                .host_str()
                .is_some_and(|h| h == "staticflickr.com" || h.ends_with(".staticflickr.com"))
        {
            return self.flickr_image(parsed).await;
        }
        if self.site.has(Quirk::RetryHtmlImages) && parsed.path().contains("/WP-manga/data/") {
            return self.retry_html_images(request).await;
        }
        if self.site.has(Quirk::DriveReader)
            && let Some(result) = self.fetch_drive_image(request.clone(), &parsed).await
        {
            return result;
        }
        if self.site.has(Quirk::PreferLargeStaticCover)
            && parsed
                .host_str()
                .is_some_and(|host| host.starts_with("static"))
            && let Some(name) = parsed.path_segments().and_then(Iterator::last)
            && let Some(regex) = WORDPRESS_SIZE.as_ref()
            && regex.is_match(name)
        {
            let mut large = parsed.clone();
            if let Ok(mut path) = large.path_segments_mut() {
                path.pop().push(&regex.replace(name, "$1"));
            }
            let attempt = ext_common::Request {
                url: large.into(),
                ..request.clone()
            };
            if let Ok(response) = self
                .send(attempt)
                .await
                .and_then(ext_common::Response::success)
            {
                return Ok(response);
            }
        }
        let response = self.send(request.clone()).await?;
        if response.code == 403
            && self
                .site
                .reader_challenge_host
                .as_deref()
                .is_some_and(|host| parsed.host_str() == Some(host))
        {
            return Err(error("Open chapter in WebView and retry"));
        }
        if response.code == 403
            && self.site.has(Quirk::SmallerProxyImage)
            && parsed
                .host_str()
                .is_some_and(|host| host.ends_with(".wp.com"))
            && let Some((_, size)) = parsed.query_pairs().find(|(key, _)| key == "w")
        {
            let mut small = parsed.clone();
            let (w, h) = if size == "175" {
                ("193", "278")
            } else {
                ("175", "238")
            };
            small.set_query(Some(&format!("w={w}&resize={w},{h}&ssl=1")));
            return self
                .send(ext_common::Request {
                    url: small.into(),
                    ..request
                })
                .await;
        }
        if response.code == 404
            && self.site.has(Quirk::StripWwwrootImagePath)
            && let Some(path) = parsed.path().strip_prefix("/www/wwwroot/")
        {
            let mut corrected = parsed.clone();
            let base = self.base()?;
            let host = base
                .host_str()
                .ok_or_else(|| error("Missing source domain"))?;
            corrected
                .set_host(Some(&format!("cdn2.{host}")))
                .map_err(|err| error(err.to_string()))?;
            corrected.set_path(&format!("/{path}"));
            return self
                .send(ext_common::Request {
                    url: corrected.into(),
                    ..request
                })
                .await;
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flickr_uses_the_large_size_without_changing_the_query() {
        let url = crate::url("https://farm1.staticflickr.com/123_o.jpg?size=_o.jpg").unwrap();
        assert_eq!(
            flickr_large(url).unwrap().as_str(),
            "https://live.staticflickr.com/123_6k.jpg?size=_o.jpg"
        );
    }

    #[test]
    fn month_day_chapters_cross_year_boundaries() {
        let site = crate::sites::site("ero18x").unwrap();
        let mut chapters = ["01/02", "", "12/31", "01/01", "12/30"].map(|label| SChapter {
            date_upload: crate::site_parse::chapter_date(label, &site, 1_798_675_200_000),
            ..SChapter::default()
        });
        crate::site_parse::place_dates_in_years(&mut chapters);
        assert_eq!(chapters[1].date_upload, 0);
        assert_eq!(
            chapters[0].date_upload - chapters[2].date_upload,
            2 * 86_400_000
        );
        assert_eq!(
            chapters[3].date_upload - chapters[4].date_upload,
            2 * 86_400_000
        );
    }

    #[test]
    fn srcset_prioritizes_the_largest_explicit_descriptor() {
        assert_eq!(
            largest_srcset("https://a/large, https://a/small 320w, https://a/middle 640w")
                .as_deref(),
            Some("https://a/middle")
        );
    }

    #[test]
    fn status_uses_kotlin_substring_order() {
        let default = crate::sites::site("arbxcomix").unwrap();
        assert_eq!(status("Manga COMPLETED / ongoing", &default), 2);
        assert_eq!(status("em andamento", &default), 1);
    }
}

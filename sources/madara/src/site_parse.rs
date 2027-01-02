use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use ext_common::api::{
    ChapterStats, ChapterThumbnail, ContentAccess, ContentRating, ExtraInfo, MangaStats, Page,
    ReadingMode, SChapter, SManga,
};
use ext_common::metadata::{chapter_number_string, rating_from_scale, to_manga_language};
use regex::Regex;
use scraper::{CaseSensitivity, ElementRef, Selector};
use serde_json::json;

use crate::html::{Document, own_text, text};
use crate::parse::{GenreRoute, genre_route, status, thumbnail};
use crate::sites::{Quirk, Site};
use crate::{date, markdown, url};

pub(crate) fn embedded_post_id(doc: &Document) -> Option<String> {
    let src = doc.first("script#wp-manga-js-extra")?.attr("src")?;
    let data = STANDARD
        .decode(src.strip_prefix("data:text/javascript;base64,")?)
        .ok()?;
    let string = String::from_utf8(data).ok()?;
    let id = string.split_once("\"manga_id\":\"")?.1.split_once('"')?.0;
    (!id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())).then(|| id.to_owned())
}

pub(crate) fn archive_metadata(
    manga: &mut SManga,
    _doc: &Document,
    item: ElementRef<'_>,
    site: &Site,
) {
    if site.has(Quirk::VipEarlyAccess) {
        manga.genres = joined_list(item, ".manga-genre-list a, .mg_genres a");
        manga.status = Selector::parse(".mg_status .summary-content")
            .ok()
            .and_then(|css| item.select(&css).next())
            .map_or(0, |el| status(&text(el), site));
    }
}

pub(crate) fn joined(item: ElementRef<'_>, css: &str) -> Option<String> {
    let value = joined_list(item, css).join(", ");
    (!value.is_empty()).then_some(value)
}

pub(crate) fn joined_list(item: ElementRef<'_>, css: &str) -> Vec<String> {
    Selector::parse(css).ok().map_or_default(|selector| {
        item.select(&selector)
            .map(text)
            .filter(|value| !value.is_empty())
            .collect()
    })
}

pub(crate) fn detail_genres(doc: &Document, site: &Site) -> Vec<GenreRoute> {
    doc.all(&site.manga_details_selector_genre)
        .into_iter()
        .filter_map(|el| {
            if site.has(Quirk::WorkCatalogueFilters) {
                let slug = doc
                    .url(el, "href")?
                    .query_pairs()
                    .find(|(key, _)| key == "genero")?
                    .1
                    .into_owned();
                let path = format!("/{}/?genero[]={slug}", site.manga_sub_string);
                return Some(GenreRoute {
                    name: text(el),
                    slug,
                    path,
                });
            }
            genre_route(doc, el)
        })
        .collect()
}

fn field(doc: &Document, label: &str) -> Option<String> {
    doc.all(".post-content_item")
        .into_iter()
        .find(|el| doc.inside(*el, "h5").is_some_and(|el| text(el) == label))
        .and_then(|el| doc.inside(el, ".summary-content"))
        .map(text)
        .filter(|s| !s.is_empty())
}

fn append_section(before: Option<String>, after: Option<String>) -> Option<String> {
    let text = before
        .into_iter()
        .chain(after)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    (!text.is_empty()).then_some(text)
}

fn rating(doc: &Document) -> Option<(f64, Option<i32>)> {
    let score = text(doc.first("#averagerate")?).parse::<f64>().ok()?;
    let count = doc
        .first("#countrate")
        .and_then(|el| text(el).parse::<i32>().ok());
    Some((score, count))
}

fn apply_highlighted_details(manga: &mut SManga, doc: &Document) {
    if let Some((score, Some(count))) =
        rating(doc).filter(|(_, count)| count.is_some_and(|v| v > 0))
    {
        manga.rating = rating_from_scale(score, 5.0, Some(count));
    }
    if let Some(year) = doc
        .first("div.summary-content-release a")
        .map(text)
        .filter(|year| !year.is_empty())
    {
        manga.extra_info.push(ExtraInfo {
            label: "Year".to_owned(),
            value: year,
        });
    }
    let synopsis = doc
        .all("div.summary__content h2:contains(Highlights) ~ p")
        .into_iter()
        .map(|p| markdown::markdown(doc, p))
        .filter(|section| !section.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    manga.description = (!synopsis.is_empty()).then_some(synopsis);
}

fn apply_rated_summary(manga: &mut SManga, doc: &Document, site: &Site) {
    if let Some((score, votes)) = rating(doc) {
        manga.rating = rating_from_scale(score, 5.0, votes);
    }
    if let Some(release) = field(doc, "Release") {
        manga.extra_info.push(ExtraInfo {
            label: "Release".to_owned(),
            value: release,
        });
    }
    manga.alt_titles = manga
        .alt_titles
        .iter()
        .flat_map(|alt| alt.split(", "))
        .map(str::trim)
        .filter(|alt| !alt.is_empty())
        .map(str::to_owned)
        .collect();
    let mut sections = Vec::new();
    if let Some(synopsis) = markdown::description(doc, &site.manga_details_selector_description) {
        sections.push(synopsis);
    }
    if let Some(kind) = field(doc, "Type") {
        sections.push(kind);
    }
    manga.description = (!sections.is_empty()).then(|| sections.join("\n\n"));
}

fn nhentaiyaoi_language(doc: &Document, site: &Site) -> Option<String> {
    let container = doc.first(&site.series_type_selector)?;
    let link_selector = Selector::parse("a[href*='/manga-author/']").ok()?;
    let langs: Vec<&str> = container
        .select(&link_selector)
        .filter_map(|el| {
            let url = doc.url(el, "href")?;
            let slug = url.path_segments()?.nth(1)?;
            let decoded = url::form_urlencoded::parse(format!("k={slug}").as_bytes())
                .next()
                .map_or_else(|| slug.to_owned(), |(_, v)| v.into_owned());
            match decoded.as_str() {
                "english" => Some("en"),
                "espanol" => Some("es"),
                "francais" => Some("fr"),
                "italiano" => Some("it"),
                "portugues" => Some("pt"),
                "tieng-viet" => Some("vi"),
                "русский" => Some("ru"),
                "ไทย" => Some("th"),
                "中文" => Some("zh"),
                "日本" => Some("ja"),
                "한국인" => Some("ko"),
                _ => None,
            }
        })
        .collect();
    to_manga_language(langs)
}

fn apply_topcomicporno_details(manga: &mut SManga, doc: &Document, site: &Site) {
    if let Some(status_el) = doc.first(&site.manga_details_selector_status) {
        let st = text(status_el).to_lowercase();
        if st.contains("en publicación") || st.contains("en publicacion") {
            manga.status = 1;
        } else if st.contains("en pausa") {
            manga.status = 6;
        }
    }
    if let Some(eyebrow) = doc.first("header.mq-series-heading p.mq-eyebrow") {
        for part in text(eyebrow)
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !manga.genres.iter().any(|e| e.eq_ignore_ascii_case(part)) {
                manga.genres.push(part.to_owned());
            }
        }
    }
    if let Some(desc) = manga.description.take() {
        let filtered: Vec<&str> = desc
            .split(
                "

",
            )
            .filter(|para| {
                let lower = para.to_lowercase();
                !lower.contains("topcomicporno")
                    && !lower.contains("manhwas.es")
                    && !lower.contains("telegram")
            })
            .collect();
        let joined = filtered.join(
            "

",
        );
        manga.description = (!joined.is_empty()).then_some(joined);
    }
}

pub(crate) fn detail_metadata(manga: &mut SManga, doc: &Document, site: &Site) {
    if site.has(Quirk::PlainRatingPrefix)
        && let Some(score) = doc
            .first("div.post-total-rating span.score")
            .and_then(|el| text(el).parse::<f64>().ok())
    {
        manga.rating = rating_from_scale(score, 5.0, None);
    }
    if site.has(Quirk::HighlightSynopsis) {
        apply_highlighted_details(manga, doc);
    }
    if site.has(Quirk::OpenGraphThumbnail) || site.has(Quirk::VipEarlyAccess) {
        manga.thumbnail_url = doc
            .first("meta[property='og:image']")
            .and_then(|el| el.attr("content"))
            .map(str::to_owned);
    }
    if site.has(Quirk::RatedSummaryRows) {
        apply_rated_summary(manga, doc, site);
    }
    if site.has(Quirk::LanguageArchiveFilters) {
        manga.language = nhentaiyaoi_language(doc, site);
    }
    if site.has(Quirk::ExcludeSeriesTypeGenre) {
        manga.genres = doc
            .all(&site.manga_details_selector_genre)
            .into_iter()
            .map(text)
            .filter(|genre| !genre.is_empty())
            .collect();
    }
    if site.has(Quirk::RatedSummaryRows)
        && !site.has(Quirk::AdvancedSearchOnly)
        && let Some(kind) = field(doc, "Type")
    {
        manga.genres.retain(|genre| genre != &kind);
    }
    if site.has(Quirk::TopComicPornoDetails) {
        apply_topcomicporno_details(manga, doc, site);
    }
    if site.has(Quirk::JsonGenreRoutes) {
        apply_allporncomic_details(manga, doc);
    }
    if site.has(Quirk::RecommendationArchive) {
        manga.status = doc
            .first(&site.manga_details_selector_status)
            .map_or(0, |el| status(&text(el), site));
        manga.genres = doc
            .first("div.manga-summary-genres")
            .map(text)
            .filter(|genre| !genre.is_empty())
            .map_or_default(|genre| {
                genre
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            });
        if let Some(desc) = &mut manga.description {
            *desc = desc.replace('\u{200b}', "");
        }
    }
    if site.has(Quirk::BackgroundImages) {
        manga.author = doc
            .first(&site.manga_details_selector_author)
            .map(own_text)
            .filter(|s| !s.is_empty());
    }
    if site.has(Quirk::DeduplicateChapterPreference)
        && let Some((score, votes)) = rating(doc)
    {
        manga.rating = rating_from_scale(score, 5.0, votes);
    }
    if site.has(Quirk::RatingBeforeSynopsis) {
        if let Some((score, votes)) = rating(doc) {
            manga.rating = rating_from_scale(score, 5.0, votes);
        }
        let year = if site.has(Quirk::OpenGraphThumbnail) {
            field(doc, "Y\u{131}l")
        } else {
            doc.first(".mgcr-modern-card__fact:has(span:containsOwn(Yay\u{131}n Tarihi)) strong")
                .map(text)
        };
        manga.description = append_section(year, manga.description.take());
    }
    if site.has(Quirk::CapibaraDetails) {
        apply_capibara_details(manga, doc);
    }
    if site.has(Quirk::RoMangaDetails) {
        apply_romanga_details(manga, doc);
    }
    if site.has(Quirk::ManhwaToonsDetails) {
        apply_manhwatoons_details(manga, doc);
    }
    if site.has(Quirk::BlazeArchive) {
        apply_blaze_details(manga, doc);
    }
}

static CHAPTER_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)\u{d654}").ok());
pub(crate) fn chapter_metadata(
    chapter: &mut SChapter,
    doc: &Document,
    el: ElementRef<'_>,
    link: ElementRef<'_>,
    site: &Site,
) {
    if site.has(Quirk::JsonGenreRoutes) {
        chapter.thumbnail = doc
            .inside(el, ".mdr-ct-thumb img")
            .and_then(|img| thumbnail(doc, img, site, false))
            .map(|url| ChapterThumbnail {
                url,
                aspect_ratio: 2.0 / 3.0,
            });
        chapter.note = doc
            .inside(el, ".mdr-ct-pages")
            .map(text)
            .filter(|v| !v.is_empty());
        chapter.stats = ChapterStats {
            views: el.attr("data-views").and_then(|v| v.parse().ok()),
            likes: None,
        };
    }
    if site.has(Quirk::RecommendationArchive) {
        let name = own_text(link);
        if !name.is_empty() {
            chapter.name = name;
        }
        if let Some(number) = CHAPTER_NUMBER
            .as_ref()
            .and_then(|regex| regex.captures_iter(&chapter.name).last())
            .and_then(|capture| capture.get(1)?.as_str().parse().ok())
        {
            chapter.chapter_number = number;
        }
    }
    if (site.has(Quirk::VipEarlyAccess)
        && el
            .value()
            .has_class("kvp-row--locked", CaseSensitivity::CaseSensitive))
        || (site.has(Quirk::IsoChapterDates)
            && el
                .value()
                .has_class("mp-locked", CaseSensitivity::CaseSensitive))
    {
        chapter.content_access = ContentAccess::Locked;
    }
    if site.has(Quirk::CapibaraDetails) {
        apply_capibara_chapter(chapter, doc, el);
    }
    if site.has(Quirk::RoMangaDetails) {
        apply_romanga_chapter(chapter);
    }
    if site.has(Quirk::ThaiVolumePath) {
        apply_thai_volume(chapter, doc, link);
    }
}

pub(crate) fn chapter_date(label: &str, site: &Site, now: i64) -> i64 {
    if site.has(Quirk::ThaiRelativeDates) {
        let translated = label
            .replace("วินาที", "second")
            .replace("นาที", "minute")
            .replace("ชั่วโมง", "hour")
            .replace("วัน", "day")
            .replace("สัปดาห์", "week")
            .replace("เดือน", "month")
            .replace("ปี", "year");
        return date::parse(
            &translated,
            &site.chapter_date_format,
            &site.chapter_date_locale,
            now,
        );
    }
    if site.has(Quirk::ParisChapterDates) {
        return crate::toonfr_date::parse(
            label,
            &site.chapter_date_format,
            &site.chapter_date_locale,
            now,
        );
    }
    let parsed = date::parse(
        label,
        &site.chapter_date_format,
        &site.chapter_date_locale,
        now,
    );
    if site.has(Quirk::VietnameseChapterTimezone) {
        return if parsed == 0 { 0 } else { parsed - 25_200_000 };
    }
    if parsed == 0 && site.has(Quirk::IsoDateFallback) {
        return date::parse(label, "yyyy-MM-dd", "en", now);
    }
    if parsed != 0 || !(site.has(Quirk::YearlessChapterDates) || site.has(Quirk::MonthDayDates)) {
        return parsed;
    }
    let Some(today) = DateTime::<Utc>::from_timestamp_millis(now) else {
        return 0;
    };
    let format = if site.has(Quirk::MonthDayDates) {
        "%m/%d %Y"
    } else {
        "%d %B %Y"
    };
    let Ok(mut date) =
        NaiveDate::parse_from_str(&format!("{} {}", label.trim(), today.year()), format)
    else {
        return 0;
    };
    if date > today.date_naive() {
        let Some(previous) = date.checked_sub_months(Months::new(12)) else {
            return 0;
        };
        date = previous;
    }
    date.and_hms_opt(0, 0, 0)
        .map_or(0, |t| t.and_utc().timestamp_millis())
}

pub(crate) fn place_dates_in_years(chapters: &mut [SChapter]) {
    let mut newer = None;
    for chapter in chapters.iter_mut().filter(|c| c.date_upload != 0) {
        let Some(mut date) = DateTime::<Utc>::from_timestamp_millis(chapter.date_upload) else {
            continue;
        };
        while newer.is_some_and(|limit| date > limit) {
            let Some(previous) = date.checked_sub_months(Months::new(12)) else {
                break;
            };
            date = previous;
        }
        chapter.date_upload = date.timestamp_millis();
        newer = Some(date);
    }
}

pub(crate) fn standalone_chapters(
    doc: &Document,
    site: &Site,
    _path: &str,
    now: i64,
) -> Vec<SChapter> {
    let dates: HashMap<_, _> = doc
        .all(".chapter-item")
        .into_iter()
        .filter_map(|item| {
            let url = doc.url(doc.inside(item, "a")?, "href")?;
            let date = doc
                .inside(item, ".post-on")
                .map_or(0, |el| chapter_date(&text(el), site, now));
            Some((url, date))
        })
        .collect();
    doc.all(&site.chapter_list_selector)
        .into_iter()
        .filter_map(|item| {
            let url = doc.url(doc.inside(item, "a")?, "href")?;
            let slug = url
                .path()
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|slug| !slug.is_empty())?;
            let title = text(doc.inside(item, ".chapter-content")?);
            let name = title
                .strip_prefix("Battle in 5 Seconds After Meeting, ")
                .unwrap_or(&title)
                .to_owned();
            Some(SChapter {
                url: slug.to_owned(),
                name,
                date_upload: dates.get(&url).copied().unwrap_or(0),
                number: Some("nan".to_owned()),
                ..SChapter::default()
            })
        })
        .collect()
}

pub(crate) fn comic_link_chapters(doc: &Document, path: &str, site: &Site) -> Vec<SChapter> {
    let comic = path
        .trim_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let mut seen = HashSet::new();
    doc.all("a[href]")
        .into_iter()
        .filter_map(|link| {
            let url = doc.url(link, "href")?;
            let segments: Vec<_> = url.path().trim_matches('/').split('/').collect();
            let [folder, series, slug] = segments.as_slice() else {
                return None;
            };
            if *folder != site.manga_sub_string
                || *series != comic
                || !seen.insert((*slug).to_owned())
            {
                return None;
            }
            let name = slug.replace('-', " ");
            let mut chars = name.chars();
            let name = chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            });
            Some(SChapter {
                url: (*slug).to_owned(),
                name,
                number: Some("nan".to_owned()),
                memo: serde_json::Map::from_iter([("mangaPath".to_owned(), json!(path))]),
                ..SChapter::default()
            })
        })
        .collect()
}

static READER_HOST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"src\.replace\("([^"]+)",\s*"([^"]+)"\)"#).ok());
pub(crate) fn page_metadata(pages: &mut Vec<Page>, doc: &Document, site: &Site) {
    if site.has(Quirk::PlainPageImages) && !site.has(Quirk::RecommendationArchive) {
        for page in pages.iter_mut() {
            page.url.clear();
        }
    }
    if site.has(Quirk::UniqueReaderImages) {
        let mut seen = HashSet::new();
        pages.retain(|page| {
            page.image_url
                .as_ref()
                .is_some_and(|url| url.contains("/WP-manga/data/") && seen.insert(url.clone()))
        });
        for (index, page) in pages.iter_mut().enumerate() {
            page.index = i32::try_from(index).unwrap_or(i32::MAX);
        }
    }
    if site.has(Quirk::MediumImageHost)
        && let Some(regex) = READER_HOST.as_ref()
    {
        let mut replacements = HashMap::new();
        for script in doc.all("script") {
            let data: String = script.text().collect();
            if !data.contains(".wp-manga-chapter-img") {
                continue;
            }
            for (_, [old, new]) in regex.captures_iter(&data).map(|capture| capture.extract()) {
                replacements.insert(old.to_owned(), new.to_owned());
            }
        }
        for page in pages.iter_mut() {
            if let Some(mut src) = page.image_url.as_deref().and_then(|src| url(src).ok())
                && let Some(host) = src.host_str().and_then(|host| replacements.get(host))
                && src.set_host(Some(host)).is_ok()
            {
                page.image_url = Some(src.into());
            }
        }
    }
}

pub(crate) fn seo_description(doc: &Document, site: &Site, title: &str) -> Option<String> {
    let openings = [
        format!("Read manga {title}"),
        format!("Read {title} Manhua"),
    ];
    let sections: Vec<_> = doc
        .first(&site.manga_details_selector_description)
        .and_then(|el| Some((el, Selector::parse("p").ok()?)))
        .into_iter()
        .flat_map(|(el, sel)| el.select(&sel).collect::<Vec<_>>())
        .map(|el| {
            let mut raw = String::new();
            for node in el.descendants() {
                match node.value() {
                    scraper::Node::Text(text) => raw.push_str(&text.text),
                    scraper::Node::Element(element) if element.name() == "br" => raw.push('\n'),
                    scraper::Node::Document
                    | scraper::Node::Fragment
                    | scraper::Node::Doctype(_)
                    | scraper::Node::Comment(_)
                    | scraper::Node::Element(_)
                    | scraper::Node::ProcessingInstruction(_) => {}
                }
            }
            raw.trim()
                .lines()
                .skip_while(|line| openings.iter().any(|opening| opening == line.trim()))
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_owned()
        })
        .filter(|section| !section.is_empty() && section != title)
        .map(|section| markdown::escape(&section))
        .collect();

    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

fn parse_count(raw: &str) -> Option<i64> {
    let text = raw.trim();
    let regex = Regex::new(r"(\d+(?:[.,]\d+)*)\s*([KkMmBb])?").ok()?;
    let caps = regex.captures(text)?;
    let num_raw = caps.get(1)?.as_str();
    let suffix = caps.get(2).map(|m| m.as_str().to_ascii_lowercase());
    let mult: f64 = match suffix.as_deref() {
        Some("k") => 1_000.0,
        Some("m") => 1_000_000.0,
        Some("b") => 1_000_000_000.0,
        _ => 1.0,
    };
    let normalized = if suffix.is_some() {
        num_raw.replace(',', ".")
    } else if num_raw.contains(',') || num_raw.contains('.') {
        num_raw.replace([',', '.'], "")
    } else {
        num_raw.to_owned()
    };
    let value: f64 = normalized.parse().ok()?;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "count fits in i64"
    )]
    Some((value * mult).round() as i64)
}

fn apply_allporncomic_details(manga: &mut SManga, doc: &Document) {
    manga.alt_titles = doc
        .all(".mdr-ci-alt")
        .into_iter()
        .map(text)
        .filter(|v| !v.is_empty())
        .collect();
    let score = doc
        .first(".is-rating b")
        .and_then(|el| own_text(el).parse::<f64>().ok());
    let votes = doc
        .first(".is-rating > span")
        .and_then(|el| parse_count(&text(el)))
        .and_then(|v| i32::try_from(v).ok());
    if let Some(score) = score {
        manga.rating = rating_from_scale(score, 5.0, votes);
    }
    manga.stats = MangaStats {
        followers: doc
            .first(".mdc-lib-stat b")
            .and_then(|el| parse_count(&text(el))),
        ..MangaStats::default()
    };
    let labels = ["Series", "Characters", "Groups", "Uploaded by"];
    let mut extras = Vec::new();
    for label in labels {
        let mut values = Vec::new();
        for dt in doc.all(".mdr-ci-details dt") {
            if !text(dt).contains(label) {
                continue;
            }
            let mut next = dt.next_sibling();
            while let Some(node) = next {
                if let Some(el) = ElementRef::wrap(node) {
                    if el.value().name() == "dd" {
                        values.extend(joined_list(el, "a"));
                    }
                    break;
                }
                next = node.next_sibling();
            }
        }
        if !values.is_empty() {
            extras.push(ExtraInfo {
                label: label.to_owned(),
                value: values.join(", "),
            });
        }
    }
    manga.extra_info = extras;
}

static CAPIBARA_VOLUME: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(?:tomo|vol[u\u{fa}]men) (\d+)").ok());
static CAPIBARA_UPLOAD_SUFFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:-scaled)?(\.\w+)$").ok());
static ROMANGA_CHAPTER_NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:Capitolul|Cap|Episodul|Act|Partea|Cursa) )?(\d+(?:\.\d+)?)\b").ok()
});
static THAI_VOLUME: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\u{e40}\u{e25}\u{e48}\u{e21}(\d+)$").ok());

fn apply_capibara_details(manga: &mut SManga, doc: &Document) {
    if doc.first(".manga-title-badges.adult").is_some() {
        manga.content_rating = Some(ContentRating::Adults);
    }
    if let Some((score, votes)) = rating(doc) {
        manga.rating = rating_from_scale(score, 5.0, votes);
    }
    let views = doc
        .all(".post-content_item")
        .into_iter()
        .find(|item| text(*item).contains("Rango"))
        .and_then(|item| doc.inside(item, ".summary-content"))
        .map(text)
        .and_then(|raw| raw.split_once("tiene").map(|(_, rest)| rest.to_owned()))
        .and_then(|rest| parse_count(&rest));
    if views.is_some() {
        manga.stats = MangaStats {
            views,
            ..MangaStats::default()
        };
    }
    if let Some(released) = doc
        .first(".post-content_item a[href*='/manga-release/']")
        .map(text)
        .filter(|v| !v.is_empty())
    {
        manga.extra_info.push(ExtraInfo {
            label: "Lanzamiento".to_owned(),
            value: released,
        });
    }
    manga.reading_mode = if manga.genres.iter().any(|g| g == "Lectura oriental") {
        Some(ReadingMode::RightToLeft)
    } else if manga.genres.iter().any(|g| g == "Lectura occidental") {
        Some(ReadingMode::LeftToRight)
    } else if manga.genres.iter().any(|g| g == "Webtoon") {
        Some(ReadingMode::LongStrip)
    } else {
        None
    };
}

fn apply_capibara_chapter(chapter: &mut SChapter, doc: &Document, el: ElementRef<'_>) {
    let mut current = el.parent();
    while let Some(node) = current {
        if let Some(parent) = ElementRef::wrap(node)
            && parent.value().name() == "li"
            && parent
                .value()
                .has_class("parent", CaseSensitivity::CaseSensitive)
        {
            if let Some(label) = doc.inside(parent, "a.has-child").map(text)
                && let Some(vol) = CAPIBARA_VOLUME
                    .as_ref()
                    .and_then(|re| re.captures(&label))
                    .and_then(|caps| caps.get(1))
                    .and_then(|m| m.as_str().parse::<i32>().ok())
            {
                chapter.volume = Some(vol.to_string());
            }
            break;
        }
        current = node.parent();
    }
    if let Some(img) = doc.inside(el, "img.thumb")
        && let Some(src) = doc.url(img, "src")
        && let Some(regex) = CAPIBARA_UPLOAD_SUFFIX.as_ref()
    {
        let thumb_url = regex.replace(src.as_str(), "-175x238$1").into_owned();
        chapter.thumbnail = Some(ChapterThumbnail {
            url: thumb_url,
            aspect_ratio: 175.0 / 238.0,
        });
    }
}

fn apply_romanga_details(manga: &mut SManga, doc: &Document) {
    if let Some((score, votes)) = rating(doc)
        && votes != Some(0)
    {
        manga.rating = rating_from_scale(score, 5.0, votes);
    }
    if let Some(released) = doc
        .all(".post-content_item")
        .into_iter()
        .find(|item| {
            doc.inside(*item, "h5")
                .is_some_and(|h| text(h).contains("Release"))
        })
        .and_then(|item| doc.inside(item, ".summary-content"))
        .map(text)
        .filter(|v| !v.is_empty())
    {
        manga.extra_info.push(ExtraInfo {
            label: "Anul apari\u{21b}iei".to_owned(),
            value: released,
        });
    }
}

fn apply_romanga_chapter(chapter: &mut SChapter) {
    if let Some(value) = ROMANGA_CHAPTER_NUMBER
        .as_ref()
        .and_then(|re| re.captures(&chapter.name))
        .and_then(|caps| caps.get(1))
        .and_then(|m| m.as_str().parse::<f64>().ok())
    {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "chapter number fits in f32"
        )]
        let number = value as f32;
        chapter.chapter_number = number;
        chapter.number = Some(chapter_number_string(value));
    } else {
        chapter.chapter_number = -2.0;
        chapter.number = None;
    }
}

fn apply_thai_volume(chapter: &mut SChapter, doc: &Document, link: ElementRef<'_>) {
    let Some(href) = doc.url(link, "href") else {
        return;
    };
    let Some(segments) = href.path_segments() else {
        return;
    };
    for seg in segments {
        let decoded = ::url::form_urlencoded::parse(format!("k={seg}").as_bytes())
            .next()
            .map_or_default(|(_, value)| value.into_owned());
        if let Some(vol) = THAI_VOLUME
            .as_ref()
            .and_then(|re| re.captures(&decoded))
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<i32>().ok())
        {
            chapter.volume = Some(vol.to_string());
            break;
        }
    }
}

fn apply_manhwatoons_details(manga: &mut SManga, doc: &Document) {
    if let Some(alt_text) = doc.first(".mt-alternative p").map(text) {
        manga.alt_titles = alt_text
            .split(" / ")
            .map(str::trim)
            .filter(|part| !part.is_empty() && *part != "N/A")
            .map(str::to_owned)
            .collect();
    }
    if let Some(released) = doc
        .all(".mt-information dt")
        .into_iter()
        .find(|dt| own_text(*dt).contains("Released"))
        .and_then(|dt| {
            let mut node = dt.next_sibling();
            while let Some(sib) = node {
                if let Some(el) = ElementRef::wrap(sib) {
                    return (el.value().name() == "dd" && !own_text(el).contains("Updating"))
                        .then_some(el);
                }
                node = sib.next_sibling();
            }
            None
        })
        .map(text)
        .filter(|v| !v.is_empty())
    {
        manga.extra_info.push(ExtraInfo {
            label: "Released".to_owned(),
            value: released,
        });
    }
    let views = doc
        .all(".mt-detail-pills span")
        .into_iter()
        .find(|el| text(*el).contains("views"))
        .and_then(|el| parse_count(&text(el)));
    if views.is_some() {
        manga.stats = MangaStats {
            views,
            ..MangaStats::default()
        };
    }
    if let Some(score) = doc
        .first(".mt-detail-rating strong")
        .and_then(|el| text(el).parse::<f64>().ok())
        .filter(|&value| value > 0.0)
    {
        let votes = doc
            .first(".mt-detail-rating strong + span")
            .and_then(|el| parse_count(&text(el)))
            .and_then(|v| i32::try_from(v).ok());
        manga.rating = rating_from_scale(score, 5.0, votes);
    }
    if let Some(desc) = &mut manga.description {
        let marker = "Discover and read your favorite doujinshi";
        let trimmed: Vec<&str> = desc
            .split("\n\n")
            .map(|para| para.split(marker).next().unwrap_or(para).trim_end())
            .filter(|para| !para.is_empty())
            .collect();
        *desc = trimmed.join("\n\n");
    }
}

fn apply_blaze_details(manga: &mut SManga, doc: &Document) {
    manga.alt_titles = doc
        .all(".halt-tag")
        .into_iter()
        .map(text)
        .filter(|v| !v.is_empty())
        .collect();
    let views = doc
        .all(".hinfo .hi")
        .into_iter()
        .find(|el| text(*el).contains("view"))
        .and_then(|el| doc.inside(el, "b"))
        .and_then(|el| parse_count(&text(el)));
    if views.is_some() {
        manga.stats = MangaStats {
            views,
            ..MangaStats::default()
        };
    }
    if let Some(released) = doc
        .all(".sir")
        .into_iter()
        .find(|el| text(*el).contains("Released"))
        .and_then(|el| doc.inside(el, ".v"))
        .map(text)
        .filter(|v| !v.is_empty())
    {
        manga.extra_info.push(ExtraInfo {
            label: "Released".to_owned(),
            value: released,
        });
    }
}

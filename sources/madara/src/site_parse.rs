use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use ext_common::api::{Page, SChapter, SManga};
use regex::Regex;
use scraper::{CaseSensitivity, ElementRef, Selector};
use serde_json::json;

use crate::html::{Document, own_text, text};
use crate::parse::{GenreRoute, genre_route, status};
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
        manga.genre = joined(item, ".manga-genre-list a, .mg_genres a");
        manga.status = Selector::parse(".mg_status .summary-content")
            .ok()
            .and_then(|css| item.select(&css).next())
            .map_or(0, |el| status(&text(el), site));
    }
}

pub(crate) fn joined(item: ElementRef<'_>, css: &str) -> Option<String> {
    let selector = Selector::parse(css).ok()?;
    let value = item
        .select(&selector)
        .map(text)
        .collect::<Vec<_>>()
        .join(", ");
    (!value.is_empty()).then_some(value)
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

fn rating_line(score: f64, votes: Option<i32>) -> String {
    let stars = rating_stars(score);
    let score = format!("{score:.1}");
    let score = score.strip_suffix(".0").unwrap_or(&score);
    votes.map_or_else(
        || format!("{stars} {score}"),
        |count| format!("{stars} {score} ({count})"),
    )
}

fn rating_stars(score: f64) -> String {
    (0..5)
        .map(|position| {
            let delta = score - f64::from(position);
            if delta > 0.75 {
                '\u{2605}'
            } else if delta > 0.25 {
                '\u{272c}'
            } else {
                '\u{2606}'
            }
        })
        .collect()
}

fn highlighted_description(doc: &Document, site: &Site) -> Option<String> {
    let mut pieces = Vec::new();
    if let Some((score, Some(count))) =
        rating(doc).filter(|(_, count)| count.is_some_and(|v| v > 0))
    {
        pieces.push(format!(
            "{} {score:.1} ({count} ratings)",
            rating_stars(score)
        ));
    }
    if let Some(year) = doc.first("div.summary-content-release a").map(text) {
        pieces.push(format!("**Year:** {year}"));
    }
    let synopsis = doc
        .all("div.summary__content h2:contains(Highlights) ~ p")
        .into_iter()
        .map(|p| markdown::markdown(doc, p))
        .collect::<Vec<_>>()
        .join("\n\n");
    if !synopsis.is_empty() {
        pieces.push(synopsis);
    }
    if let Some(names) = doc
        .first(&site.alt_name_selector)
        .map(own_text)
        .filter(|names| !names.is_empty() && !names.to_lowercase().contains("updating"))
    {
        pieces.push(format!("**Alternative Names:** {names}"));
    }
    (!pieces.is_empty()).then(|| pieces.join("\n\n"))
}

fn rated_summary(doc: &Document, site: &Site) -> Option<String> {
    let mut sections = Vec::new();
    let synopsis = markdown::description(
        doc,
        &site.manga_details_selector_description,
        None,
        &site.lang,
    );
    if let Some(synopsis) = synopsis {
        sections.push(synopsis);
    }
    let mut info = rating(doc)
        .map(|(score, votes)| rating_line(score, votes))
        .into_iter()
        .collect::<Vec<_>>();
    let release_and_type = [field(doc, "Release"), field(doc, "Type")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} ");
    if !release_and_type.is_empty() {
        info.push(release_and_type);
    }
    if !info.is_empty() {
        sections.push(info.join("\n"));
    }
    if let Some(alt) =
        field(doc, "Alternative").filter(|alt| !alt.to_lowercase().contains("updating"))
    {
        let label = if site.has(Quirk::AdvancedSearchOnly) {
            "Associated Name(s)"
        } else {
            "Alternative Name(s)"
        };
        sections.push(format!(
            "**{label}:**\n- {}",
            alt.split(", ").collect::<Vec<_>>().join("\n- ")
        ));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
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
        let mut existing: Vec<String> = manga
            .genre
            .take()
            .map_or_default(|g| g.split(", ").map(str::to_owned).collect());
        for part in text(eyebrow)
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !existing.iter().any(|e| e.eq_ignore_ascii_case(part)) {
                existing.push(part.to_owned());
            }
        }
        manga.genre = (!existing.is_empty()).then(|| existing.join(", "));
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
    if site.has(Quirk::PlainRatingPrefix) {
        let prefix = doc
            .first("div.post-total-rating span.score")
            .and_then(|el| text(el).parse::<f32>().ok())
            .map(|score| {
                let first = format!("{score:.1}");
                format!("Rating: {}/5", first.strip_suffix(".0").unwrap_or(&first))
            });
        manga.description = append_section(prefix, manga.description.take());
    }
    if site.has(Quirk::HighlightSynopsis) {
        manga.description = highlighted_description(doc, site);
    }
    if site.has(Quirk::OpenGraphThumbnail) || site.has(Quirk::VipEarlyAccess) {
        manga.thumbnail_url = doc
            .first("meta[property='og:image']")
            .and_then(|el| el.attr("content"))
            .map(str::to_owned);
    }
    if site.has(Quirk::RatedSummaryRows) {
        manga.description = rated_summary(doc, site);
    }
    if site.has(Quirk::ExcludeSeriesTypeGenre) {
        let genre = doc
            .all(&site.manga_details_selector_genre)
            .into_iter()
            .map(text)
            .collect::<Vec<_>>()
            .join(", ");
        manga.genre = (!genre.is_empty()).then_some(genre);
    }
    if site.has(Quirk::RatedSummaryRows)
        && !site.has(Quirk::AdvancedSearchOnly)
        && let Some(kind) = field(doc, "Type")
    {
        manga.genre = manga
            .genre
            .take()
            .map(|genres| {
                genres
                    .split(", ")
                    .filter(|genre| *genre != kind)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|genres| !genres.is_empty());
    }
    if site.has(Quirk::TopComicPornoDetails) {
        apply_topcomicporno_details(manga, doc, site);
    }
    if site.has(Quirk::RecommendationArchive) {
        manga.status = doc
            .first(&site.manga_details_selector_status)
            .map_or(0, |el| status(&text(el), site));
        manga.genre = doc
            .first("div.manga-summary-genres")
            .map(text)
            .filter(|genre| !genre.is_empty());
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
    if site.has(Quirk::DeduplicateChapterPreference) {
        let prefix = rating(doc).map(|(score, votes)| rating_line(score, votes));
        manga.description = append_section(prefix, manga.description.take());
    }
    if site.has(Quirk::RatingBeforeSynopsis) {
        let year = if site.has(Quirk::OpenGraphThumbnail) {
            field(doc, "Y\u{131}l")
        } else {
            doc.first(".mgcr-modern-card__fact:has(span:containsOwn(Yay\u{131}n Tarihi)) strong")
                .map(text)
        };
        let prefix = rating(doc)
            .map(|(score, votes)| rating_line(score, votes))
            .into_iter()
            .chain(year)
            .collect::<Vec<_>>()
            .join("\n");
        manga.description = append_section(Some(prefix), manga.description.take());
    }
}

static CHAPTER_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)\u{d654}").ok());
pub(crate) fn chapter_metadata(
    chapter: &mut SChapter,
    el: ElementRef<'_>,
    link: ElementRef<'_>,
    site: &Site,
) {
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
        chapter.name.insert_str(0, "\u{1f512} ");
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

pub(crate) fn seo_description(
    doc: &Document,
    site: &Site,
    title: &str,
    alt: Option<&str>,
) -> Option<String> {
    let openings = [
        format!("Read manga {title}"),
        format!("Read {title} Manhua"),
    ];
    let mut sections: Vec<_> = doc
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
    if let Some(alt) = alt.filter(|alt| !alt.is_empty()) {
        sections.push(markdown::alternative_section(alt, &site.lang));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

use chrono::{Days, Local, Months, TimeDelta, TimeZone};
use ext_common::api::{Page, SChapter, SManga, SourceError};
use ext_common::metadata::comic_type_language;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

use crate::html::{abs_url, img_attr, jsoup_text, own_text, parse_selector, strip_domain};

pub(crate) const PAGINATION_NEXT: &str = "ul.pagination > li:last-child:not(.pagination-disabled)";
const LATEST_HEADINGS: [&str; 2] = ["Recent Chapters", "Chapitres récents"];
const SECONDS: [&str; 4] = ["detik", "segundo", "second", "วินาที"];
const MINUTES: [&str; 7] = ["menit", "dakika", "min", "minute", "minuto", "นาที", "دقائق"];
const HOURS: [&str; 10] = [
    "jam",
    "saat",
    "heure",
    "hora",
    "hour",
    "ชั่วโมง",
    "giờ",
    "ore",
    "ساعة",
    "小时",
];
const DAYS: [&str; 11] = [
    "hari",
    "gün",
    "jour",
    "día",
    "dia",
    "day",
    "วัน",
    "ngày",
    "giorni",
    "أيام",
    "天",
];
const WEEKS: [&str; 2] = ["week", "sema"];
const MONTHS: [&str; 2] = ["month", "mes"];
const YEARS: [&str; 2] = ["year", "año"];

pub(crate) struct ChapterPage {
    pub chapters: Vec<SChapter>,
    pub has_next: bool,
}

pub(crate) struct MangaPage {
    pub details: SManga,
    pub chapters: ChapterPage,
}

pub(crate) fn card_list(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_sel = parse_selector("div#card-real")?;
    doc.select(&card_sel)
        .map(|card| card_manga(card, base))
        .collect()
}

pub(crate) fn latest_home_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_sel = parse_selector("div#card-real")?;
    let h2_sel = parse_selector("h2")?;
    doc.select(&card_sel)
        .filter(|card| in_recent_section(*card, &h2_sel))
        .map(|card| card_manga(card, base))
        .collect()
}

fn in_recent_section(card: ElementRef<'_>, h2_sel: &Selector) -> bool {
    card.ancestors()
        .filter_map(ElementRef::wrap)
        .filter(|el| el.value().name() == "section")
        .any(|section| {
            section.select(h2_sel).any(|heading| {
                let text = own_text(heading).to_lowercase();
                LATEST_HEADINGS
                    .iter()
                    .any(|needle| text.contains(&needle.to_lowercase()))
            })
        })
}

fn card_manga(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = parse_selector("a")?;
    let title_sel = parse_selector("h2.text-sm")?;
    let img_sel = parse_selector("img")?;
    let link = card
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let title = card
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(title)),
        thumbnail_url: card.select(&img_sel).next().map(|img| img_attr(img, base)),
        ..SManga::default()
    })
}

pub(crate) fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let sel = parse_selector(PAGINATION_NEXT)?;
    Ok(doc.select(&sel).next().is_some())
}

pub(crate) fn parse_manga_page(doc: Html, base: &Url, now: i64) -> Result<MangaPage, SourceError> {
    let scope = scope_element(&doc)?;
    let details = parse_details(scope, &doc, base)?;
    let chapters = parse_chapter_page(&doc, base, now)?;
    drop(doc);
    Ok(MangaPage { details, chapters })
}

fn scope_element(doc: &Html) -> Result<ElementRef<'_>, SourceError> {
    let sel = parse_selector("main > section > div")?;
    doc.select(&sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga details".to_owned()))
}

fn parse_details(scope: ElementRef<'_>, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let img_sel = parse_selector("div.relative img")?;
    let title_sel = parse_selector("div.flex > h1, div.flex > h2")?;
    let genre_sel = parse_selector("div.flex > a.inline-block")?;
    let title = scope
        .select(&title_sel)
        .next()
        .map(own_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let mut genres: Vec<String> = scope.select(&genre_sel).map(jsoup_text).collect();
    let alt_titles = alt_titles(scope, &title)?;
    let mut manga = SManga {
        title: Some(title),
        thumbnail_url: scope.select(&img_sel).next().map(|img| img_attr(img, base)),
        description: description(scope)?,
        alt_titles,
        ..SManga::default()
    };
    if let Some(block) = info_block(doc) {
        manga.status = parse_status(info_value(block, &["Status", "Statut"])?.as_deref());
        manga.artist = remove_placeholder(info_value(block, &["Artist", "المؤلف", "Artiste"])?);
        manga.author = remove_placeholder(info_value(block, &["Author", "الرسام", "Auteur"])?);
        if let Some(kind) = info_value(block, &["Type", "النوع"])? {
            manga.original_language = comic_type_language(&kind).map(str::to_owned);
            genres.insert(0, kind);
        }
    }
    manga.genre = (!genres.is_empty()).then(|| genres.join(", "));
    Ok(manga)
}

fn alt_titles(scope: ElementRef<'_>, main_title: &str) -> Result<Vec<String>, SourceError> {
    let alt_sel =
        parse_selector("div.flex > h1 + div > span.text-sm, div.flex > h2 + div > span.text-sm")?;
    let mut out = Vec::new();
    if let Some(alt) = scope.select(&alt_sel).next() {
        let alt_text = jsoup_text(alt);
        let trimmed = alt_text.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case(main_title.trim()) {
            out.push(trimmed.to_owned());
        }
    }
    Ok(out)
}

fn description(scope: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let mut text = String::new();
    if let Some(block) = description_block(scope) {
        text.push_str(&text_without_removed(block)?);
    }
    let trimmed = text.trim();
    Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
}

fn description_block(scope: ElementRef<'_>) -> Option<ElementRef<'_>> {
    scope
        .descendants()
        .filter_map(ElementRef::wrap)
        .find(|el| el.value().name() == "div" && has_description_child(*el))
}

fn has_description_child(el: ElementRef<'_>) -> bool {
    el.children()
        .filter_map(ElementRef::wrap)
        .any(|child| child.value().name() == "p" && child.value().id() == Some("description"))
}

fn text_without_removed(block: ElementRef<'_>) -> Result<String, SourceError> {
    let font_sel = parse_selector("span.font-semibold")?;
    let first_font = block.select(&font_sel).next().map(|el| el.id());
    let skip = move |el: ElementRef<'_>| {
        Some(el.id()) == first_font || el.value().id() == Some("show-more")
    };
    let mut out = String::new();
    collect_text(block, &skip, &mut out);
    Ok(out.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn collect_text<F: Fn(ElementRef<'_>) -> bool>(el: ElementRef<'_>, skip: &F, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child)
                    && !skip(child_el)
                {
                    collect_text(child_el, skip, out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn info_block(doc: &Html) -> Option<ElementRef<'_>> {
    doc.root_element()
        .descendants()
        .filter_map(ElementRef::wrap)
        .find(|el| is_info_block(*el))
}

fn is_info_block(el: ElementRef<'_>) -> bool {
    if el.value().name() != "div" {
        return false;
    }
    let Some(previous) = el.prev_siblings().find_map(ElementRef::wrap) else {
        return false;
    };
    let hidden = el.value().classes().any(|class| class == "hidden");
    let flex = el.value().classes().any(|class| class == "flex");
    (hidden && is_buttons(previous))
        || (flex
            && previous.value().name() == "div"
            && previous
                .children()
                .filter_map(ElementRef::wrap)
                .any(is_buttons))
}

fn is_buttons(el: ElementRef<'_>) -> bool {
    el.value().name() == "div" && el.value().id() == Some("buttons")
}

fn info_value(block: ElementRef<'_>, labels: &[&str]) -> Result<Option<String>, SourceError> {
    for label in labels {
        if let Some(value) = get_info(block, label)? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn get_info(block: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let p_sel = parse_selector("p")?;
    let span_sel = parse_selector("span")?;
    let cap_sel = parse_selector("span.capitalize")?;
    let wanted = label.to_lowercase();
    for paragraph in block.select(&p_sel) {
        let labelled = paragraph
            .select(&span_sel)
            .any(|span| own_text(span).to_lowercase().contains(&wanted));
        if !labelled {
            continue;
        }
        if let Some(value) = paragraph.select(&cap_sel).next() {
            return Ok(Some(own_text(value)));
        }
    }
    Ok(None)
}

fn remove_placeholder(value: Option<String>) -> Option<String> {
    value.filter(|text| text != "-")
}

fn parse_status(text: Option<&str>) -> i32 {
    let Some(text) = text else {
        return 0;
    };
    let lower = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if has(&["ongoing", "مستمر", "en cours"]) {
        1
    } else if has(&["dropped"]) {
        7
    } else if has(&["cancelled", "متوقف"]) {
        5
    } else if has(&["completed", "مكتمل", "terminé"]) {
        2
    } else if has(&["hiatus"]) {
        6
    } else {
        0
    }
}

pub(crate) fn parse_chapter_page(
    doc: &Html,
    base: &Url,
    now: i64,
) -> Result<ChapterPage, SourceError> {
    let item_sel = parse_selector("div#chapters-list > a[href]")?;
    let name_sel = parse_selector("#item-title, span")?;
    let date_sel = parse_selector("span.text-gray-500")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let name = item
            .select(&name_sel)
            .next()
            .map(own_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let date = item.select(&date_sel).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, item, "href")),
            name,
            date_upload: relative_date(date.as_deref(), now),
            ..SChapter::default()
        });
    }
    Ok(ChapterPage {
        chapters,
        has_next: has_next_page(doc)?,
    })
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("div#chapter-container > img")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(img_attr(img, base)),
            music_key: None,
        })
        .collect())
}

pub(crate) fn relative_date(text: Option<&str>, now: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    relative_date_from(text, now).unwrap_or(0)
}

fn relative_date_from(text: &str, now: i64) -> Option<i64> {
    let number = Regex::new(r"(\d+)")
        .ok()?
        .find(text)?
        .as_str()
        .parse::<i64>()
        .ok()?;
    let lower = text.to_lowercase();
    let contains_ci = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let contains_exact = |words: &[&str]| words.iter().any(|word| text.contains(word));
    let now = Local.timestamp_millis_opt(now).single()?;
    let shifted = if contains_ci(&SECONDS) {
        now.checked_sub_signed(TimeDelta::try_seconds(number)?)?
    } else if contains_ci(&MINUTES) {
        now.checked_sub_signed(TimeDelta::try_minutes(number)?)?
    } else if contains_ci(&HOURS) {
        now.checked_sub_signed(TimeDelta::try_hours(number)?)?
    } else if contains_ci(&DAYS) {
        now.checked_sub_days(Days::new(u64::try_from(number).ok()?))?
    } else if contains_ci(&WEEKS) {
        now.checked_sub_days(Days::new(u64::try_from(number.checked_mul(7)?).ok()?))?
    } else if contains_exact(&MONTHS) {
        now.checked_sub_months(Months::new(u32::try_from(number).ok()?))?
    } else if contains_exact(&YEARS) {
        let months = u32::try_from(number.checked_mul(12)?).ok()?;
        now.checked_sub_months(Months::new(months))?
    } else {
        return Some(0);
    };
    Some(shifted.timestamp_millis())
}

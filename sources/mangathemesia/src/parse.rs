use std::sync::LazyLock;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ext_common::api::{ContentAccess, MangaStats, MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::markdown::html_to_markdown;
use ext_common::metadata::comic_type_language;
use ext_common::metadata::rating_from_scale;
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::date::parse_date;
use crate::html::{abs, attr, error, first, own_text, select, strip_domain, text};
use crate::lector;
use crate::sites::{Quirk, Site};

static POST_ID: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"(?:post_id["']?\s*:\s*|ts_dynamic_ajax_view\D*|tsUpdateView\D*)([0-9]+)"#).ok()
});
static CHAPTER_ID: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"chapter_id\s*=\s*([0-9]+);").ok());
static IMAGE_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"["']?(?:images|imageUrls)["']?\s*[:=]\s*(\[.*?])"#).ok());

pub(crate) fn captured<'a>(regex: Option<&Regex>, value: &'a str) -> Option<&'a str> {
    regex?.captures(value)?.get(1).map(|m| m.as_str())
}

pub(crate) fn post_id(doc: &Html) -> Result<Option<String>, SourceError> {
    for script in select(doc.root_element(), "script")? {
        let code = script.text().collect::<String>();
        if let Some(id) =
            captured(POST_ID.as_ref(), &code).or_else(|| captured(CHAPTER_ID.as_ref(), &code))
        {
            return Ok(Some(id.to_owned()));
        }
    }
    Ok(None)
}

pub(crate) fn image_attr(el: ElementRef<'_>, base: &Url, site: &Site) -> String {
    if site.has(Quirk::OriginalSrc) {
        if let Some((_, value)) = el
            .value()
            .attrs()
            .find(|(key, _)| key.ends_with("original-src"))
        {
            return abs(base, value);
        }
        return abs(
            base,
            ["data-lazy-src", "data-src", "src"]
                .into_iter()
                .find_map(|key| el.attr(key))
                .unwrap_or_default(),
        );
    }
    if site.has(Quirk::MiauScan) {
        return abs(
            base,
            ["data-src", "data-lazy-src", "src"]
                .into_iter()
                .find_map(|key| el.attr(key))
                .unwrap_or_default(),
        );
    }
    abs(
        base,
        ["data-lazy-src", "data-src", "data-cfsrc", "src"]
            .into_iter()
            .find_map(|key| el.attr(key))
            .unwrap_or_default(),
    )
}

fn img_first(
    root: ElementRef<'_>,
    css: &str,
    base: &Url,
    site: &Site,
) -> Result<String, SourceError> {
    Ok(first(root, css)?.map_or_default(|el| image_attr(el, base, site)))
}

pub(crate) fn parse_list(doc: &Html, base: &Url, site: &Site) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let mangas = select(root, &site.search_manga_selector)?
        .into_iter()
        .map(|el| list_entry(el, base, site))
        .collect::<Result<_, _>>()?;
    let has_next_page = match &site.search_manga_next_page_selector {
        Some(css) => first(root, css)?.is_some(),
        None => false,
    };
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn list_entry(
    el: ElementRef<'_>,
    base: &Url,
    site: &Site,
) -> Result<SManga, SourceError> {
    let links = select(el, "a")?;
    let mut title = attr(&links, "title").to_owned();
    let mut url = strip_domain(attr(&links, "href"));
    let mut thumbnail = img_first(el, "img", base, site)?;
    if site.has(Quirk::CoverImageTitle)
        && let Some(alt) = first(el, "img")?.and_then(|img| img.value().attr("alt"))
    {
        alt.clone_into(&mut title);
    }
    if site.has(Quirk::TitleFromCard)
        && let Some(value) = first(el, ".bigor .tt, h3 a")?
            .map(text)
            .filter(|s| !s.is_empty())
    {
        title = value;
    }
    if site.has(Quirk::LectorHentaiListing) {
        title = first(el, ".tt")?
            .map(text)
            .ok_or_else(|| error("missing title"))?;
    }
    if site.has(Quirk::PreferPostImage)
        && let Some(post) = first(el, "img.ts-post-image")?
    {
        thumbnail = image_attr(post, base, site);
    }
    if site.has(Quirk::ComicAsuraCards) {
        title = first(el, "span")?.map_or_default(text);
        url = strip_domain(el.attr("href").unwrap_or_default());
    }
    Ok(SManga {
        url,
        title: Some(title),
        thumbnail_url: Some(thumbnail),
        ..SManga::default()
    })
}

const CREATOR: &str = ".infotable tr:contains(%s) td:last-child, .tsinfo .imptdt:contains(%s) i, .fmed b:contains(%s)+span, span:contains(%s)";
const ARTIST: &[&str] = &[
    "artist",
    "Artiste",
    "Artista",
    "الرسام",
    "الناشر",
    "İllüstratör",
    "Çizer",
    "Sanatçı",
    "นักวาด",
];
const AUTHOR: &[&str] = &[
    "Author",
    "Auteur",
    "autor",
    "المؤلف",
    "Mangaka",
    "seniman",
    "Pengarang",
    "Yazar",
    "ผู้แต่ง",
    "นักเขียน",
];
const TYPE: &str = ".infotable tr:contains(%s) td:last-child, .tsinfo .imptdt:contains(%s) i, .tsinfo .imptdt:contains(%s) a, .fmed b:contains(%s)+span, span:contains(%s) a";
const STATUS: &str = ".infotable tr:contains(%s) td:last-child, .tsinfo .imptdt:contains(%s) i, .fmed b:contains(%s)+span span:contains(%s)";
const STATUS_LABELS: &[&str] = &[
    "status",
    "Statut",
    "Durum",
    "連載状況",
    "Estado",
    "الحالة",
    "حالة العمل",
    "สถานะ",
    "stato",
    "Statüsü",
];

fn expand(pattern: &str, labels: &[&str]) -> String {
    labels
        .iter()
        .map(|label| pattern.replace("%s", label))
        .collect::<Vec<_>>()
        .join(", ")
}

static ARTIST_SELECTOR: LazyLock<String> = LazyLock::new(|| expand(CREATOR, ARTIST));
static AUTHOR_SELECTOR: LazyLock<String> = LazyLock::new(|| expand(CREATOR, AUTHOR));
static TYPE_SELECTOR: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{}, a[href*='type\\\\=']",
        expand(TYPE, &["type", "ประเภท", "النوع", "tipe", "Türü"])
    )
});
static STATUS_SELECTOR: LazyLock<String> = LazyLock::new(|| expand(STATUS, STATUS_LABELS));
static ALT_SELECTOR: LazyLock<String> = LazyLock::new(|| {
    format!(
        ".alternative, .wd-full:contains(alt) span, .alter, .seriestualt, {}",
        expand(
            ".infotable tr:contains(%s) td:last-child",
            &["Alternative", "Alternatif", "الأسماء الثانوية"]
        )
    )
});
const GENRE_SELECTOR: &str =
    "div.gnr a, .mgen a, .seriestugenre a, span:contains(genre), span:contains(التصنيف)";

fn first_metadata<'a>(
    root: ElementRef<'a>,
    custom: Option<&str>,
    default: &str,
    site: &Site,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let elements = select(root, custom.unwrap_or(default))?;
    Ok(elements.into_iter().find(|el| {
        !site.has(Quirk::RemoveComments)
            || !el
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|parent| parent.attr("id") == Some("comments"))
    }))
}

fn creator(
    root: ElementRef<'_>,
    custom: Option<&str>,
    default: &str,
    site: &Site,
) -> Result<Option<String>, SourceError> {
    Ok(first_metadata(root, custom, default, site)?
        .map(own_text)
        .filter(|value| !matches!(value.as_str(), "" | "-" | "N/A" | "n/a" | "Unknown")))
}

pub(crate) fn details_root<'a>(
    doc: &'a Html,
    site: &Site,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    first(doc.root_element(), &site.series_details_selector)
}

pub(crate) fn parse_details(
    doc: &Html,
    location: &Url,
    base: &Url,
    site: &Site,
) -> Result<SManga, SourceError> {
    let mut manga = SManga {
        url: strip_domain(location.as_str()),
        ..SManga::default()
    };
    let Some(root) = details_root(doc, site)? else {
        return Ok(manga);
    };
    manga.title = Some(
        first(root, &site.series_title_selector)?
            .map(text)
            .ok_or_else(|| error("missing series title"))?,
    );
    manga.artist = creator(
        root,
        site.series_artist_selector.as_deref(),
        &ARTIST_SELECTOR,
        site,
    )?;
    manga.author = creator(
        root,
        site.series_author_selector.as_deref(),
        &AUTHOR_SELECTOR,
        site,
    )?;
    manga.description = description(root, site)?;
    manga.alt_titles = alt_titles(root, site, manga.title.as_deref().unwrap_or_default())?;
    let mut genres = if site.has(Quirk::LectorHentaiDetails) {
        lector::genre_names(doc)?
    } else {
        select(
            root,
            site.series_genre_selector
                .as_deref()
                .unwrap_or(GENRE_SELECTOR),
        )?
        .into_iter()
        .map(text)
        .collect()
    };
    genres
        .retain(|genre| !site.has(Quirk::MiauScan) || !genre.to_lowercase().contains("português"));
    if let Some(kind) = first_metadata(
        root,
        site.series_type_selector.as_deref(),
        &TYPE_SELECTOR,
        site,
    )?
    .map(own_text)
    .filter(|value| !value.is_empty())
    {
        manga.original_language = comic_type_language(&kind).map(str::to_owned);
        genres.push(kind);
    }
    manga.genre = None;
    manga.genres = genres
        .iter()
        .map(|genre| title_genre(genre, &site.lang))
        .filter(|genre| !genre.is_empty())
        .collect();
    let status = first_metadata(
        root,
        site.series_status_selector.as_deref(),
        &STATUS_SELECTOR,
        site,
    )?
    .map(text);
    manga.status = if site.has(Quirk::ExactSpanishStatus) {
        match status.as_deref() {
            Some("En emisi\u{f3}n") => 1,
            Some("Completed") => 2,
            Some("Hiatus") => 3,
            _ => 0,
        }
    } else {
        parse_status(status.as_deref(), site)
    };
    if site.has(Quirk::AthreaPublishingStatus)
        && manga.status == 2
        && first(doc.root_element(), "#chapterlist [data-athlc-amount]")?.is_some()
    {
        manga.status = 4;
    }
    manga.thumbnail_url = Some(img_first(
        root,
        &site.series_thumbnail_selector,
        base,
        site,
    )?);
    if site.has(Quirk::KomikindoThumbnail) {
        manga.thumbnail_url = manga.thumbnail_url.as_deref().and_then(resize_cover);
    }
    apply_site_details(&mut manga, doc, base, site)?;
    Ok(manga)
}

fn apply_site_details(
    manga: &mut SManga,
    doc: &Html,
    base: &Url,
    site: &Site,
) -> Result<(), SourceError> {
    if site.has(Quirk::LectorHentaiDetails) {
        lector::apply_details(manga, doc)?;
    }
    if site.has(Quirk::CatalogQuerySearch) {
        crate::mangatv::apply_details(manga, doc)?;
    }
    if site.has(Quirk::RootQuerySearch) {
        manga.stats = MangaStats {
            followers: first(doc.root_element(), ".bmc")?.and_then(|el| parse_count(&text(el))),
            ..MangaStats::default()
        };
    }
    if site.has(Quirk::NyraxManga) {
        if first(doc.root_element(), ".thumb .colored")?.is_some() {
            manga.genres.push("Color".to_owned());
        }
        if let Some(score) = first(doc.root_element(), "[itemprop=ratingValue]")?
            .map(own_text)
            .and_then(|value| value.parse::<f64>().ok())
        {
            manga.rating = rating_from_scale(score, 10.0, None);
        }
    }
    if site.has(Quirk::Manraku) {
        if let Some(el) = first(doc.root_element(), &site.series_description_selector)? {
            let mut html = String::new();
            for child in el.children() {
                if let Some(child_el) = ElementRef::wrap(child) {
                    if child_el.value().name() == "p" && first(child_el, "a")?.is_some() {
                        continue;
                    }
                    html.push_str(&child_el.html());
                } else if let scraper::Node::Text(text_node) = child.value() {
                    html.push_str(text_node);
                }
            }
            let md = html_to_markdown(&html, base.as_str(), false);
            manga.description = (!md.trim().is_empty()).then_some(md);
        }
        if let Some(score) = first(doc.root_element(), "[itemprop=ratingValue]")?
            .map(text)
            .and_then(|value| value.parse::<f64>().ok())
        {
            manga.rating = rating_from_scale(score, 10.0, None);
        }
    }
    Ok(())
}

fn resize_cover(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    if parsed.query_pairs().any(|(name, _)| name == "resize") {
        return None;
    }
    let mut url = parsed.clone();
    let existing = parsed.query().unwrap_or_default();
    let prefix = if existing.is_empty() { "" } else { "&" };
    url.set_query(Some(&format!("{existing}{prefix}resize=165,225")));
    Some(url.into())
}

fn alt_titles(root: ElementRef<'_>, site: &Site, title: &str) -> Result<Vec<String>, SourceError> {
    let title_trimmed = title.trim();
    if site.has(Quirk::DataFullTextAltNames) {
        return Ok(first(root, ".webtoon-alternate-names")?
            .and_then(|el| el.value().attr("data-full-text"))
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case(title_trimmed))
            .map(str::to_owned)
            .into_iter()
            .collect());
    }
    let Some(alt) = first_metadata(
        root,
        site.series_alt_name_selector.as_deref(),
        &ALT_SELECTOR,
        site,
    )?
    .map(own_text)
    .filter(|value| !value.is_empty()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for part in alt.split(['|', '/', '•', ',', ';']) {
        let trimmed = part.trim();
        if !trimmed.is_empty()
            && !trimmed.eq_ignore_ascii_case(title_trimmed)
            && !out.iter().any(|existing: &String| existing == trimmed)
        {
            out.push(trimmed.to_owned());
        }
    }
    Ok(out)
}

fn description(root: ElementRef<'_>, site: &Site) -> Result<Option<String>, SourceError> {
    let mut desc = first_metadata(root, Some(&site.series_description_selector), "", site)?
        .map(text)
        .filter(|value| !value.is_empty());
    if site.has(Quirk::RemoveBatchDescription) {
        desc = desc
            .map(|value| {
                value
                    .split("Download Batch")
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            })
            .filter(|value| !value.is_empty());
    }

    Ok(desc)
}

fn title_genre(genre: &str, lang: &str) -> String {
    let lower = if lang == "tr" {
        genre.replace('I', "ı").replace('İ', "i").to_lowercase()
    } else {
        genre.to_lowercase()
    };
    let mut chars = lower.chars();
    let Some(initial) = chars.next() else {
        return lower;
    };
    let first = if lang == "tr" && initial == 'i' {
        "İ".to_owned()
    } else {
        initial.to_uppercase().to_string()
    };
    (first + chars.as_str()).trim().to_owned()
}

pub(crate) fn parse_status(value: Option<&str>, site: &Site) -> i32 {
    let lower = value.unwrap_or_default().to_lowercase();
    if site.has(Quirk::SummerToon) {
        return match lower.as_str() {
            "devam ediyor" | "güncel" => 1,
            "tamamlandı" => 2,
            "sezon finali" => 6,
            "bırakıldı" => 5,
            _ => 0,
        };
    }
    let ongoing = [
        "مستمرة",
        "en curso",
        "ongoing",
        "on going",
        "new season",
        "mass released",
        "ativo",
        "en cours",
        "en cours de publication",
        "đang tiến hành",
        "em lançamento",
        "онгоінг",
        "publishing",
        "devam ediyor",
        "em andamento",
        "in corso",
        "güncel",
        "berjalan",
        "продолжается",
        "updating",
        "lançando",
        "in arrivo",
        "emision",
        "en emision",
        "مستمر",
        "curso",
        "en marcha",
        "publicandose",
        "publicando",
        "连载中",
        "devam etmekte",
        "連載中",
    ];
    let completed = [
        "completed",
        "completo",
        "complété",
        "fini",
        "achevé",
        "terminé",
        "tamamlandı",
        "đã hoàn thành",
        "hoàn thành",
        "مكتملة",
        "завершено",
        "finished",
        "finalizad",
        "completata",
        "one-shot",
        "bitti",
        "tamat",
        "completado",
        "concluído",
        "完結",
        "concluido",
        "已完结",
        "bitmiş",
    ];
    let cancelled = [
        "canceled",
        "cancelled",
        "cancelado",
        "cancellato",
        "cancelados",
        "discontinued",
    ];
    let dropped = ["dropped", "abandonné"];
    let hiatus = [
        "hiatus",
        "on hold",
        "season end",
        "pausado",
        "en espera",
        "en pause",
        "en attente",
        "hiato",
    ];
    [
        (1, ongoing.as_slice()),
        (2, completed.as_slice()),
        (5, cancelled.as_slice()),
        (7, dropped.as_slice()),
        (6, hiatus.as_slice()),
    ]
    .into_iter()
    .find(|(_, words)| words.iter().any(|word| lower.contains(word)))
    .map_or(0, |(code, _)| code)
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    site: &Site,
    hide_paid: bool,
) -> Result<Vec<SChapter>, SourceError> {
    let root = doc.root_element();
    let mut chapters = Vec::new();
    for el in select(root, &site.chapter_list_selector)? {
        let locked = chapter_locked(el, site)?;
        if !locked || !hide_paid {
            chapters.push(chapter(el, site, locked)?);
        }
    }
    if let Some(chapter) = chapters
        .first_mut()
        .filter(|chapter| chapter.date_upload == 0)
    {
        let updated = select(
            root,
            ".listinfo time[itemprop=dateModified], .fmed:contains(update) time, span:contains(update) time",
        )?;
        chapter.date_upload = parse_date(attr(&updated, "datetime"), "yyyy-MM-dd", &site.lang);
    }
    if site.has(Quirk::FlashReverseChapters) {
        chapters.reverse();
    }
    if site.has(Quirk::RaindropChapterOrder) {
        let last = first(root, "a:has(.epcurlast)")?
            .map(|a| strip_domain(&abs(base, a.attr("href").unwrap_or_default())));
        if last.as_ref() != chapters.first().map(|chapter| &chapter.url) {
            chapters.reverse();
        }
    }
    Ok(chapters)
}

fn chapter_locked(el: ElementRef<'_>, site: &Site) -> Result<bool, SourceError> {
    for (quirk, css) in [
        (
            Quirk::EvaPaidChapters,
            "a[data-bs-target], a[data-coin], .locked-badge",
        ),
        (Quirk::LavaPaidChapters, ".locked"),
        (Quirk::KoreliPaidChapters, "span[data-mrh-locked]"),
        (
            Quirk::PaidChapters,
            "a[data-bs-target='#lockedChapterModal']",
        ),
        (Quirk::RootQuerySearch, ".text-gold"),
    ] {
        if site.has(quirk) {
            return Ok(first(el, css)?.is_some());
        }
    }
    Ok(false)
}

pub(crate) fn chapter(
    el: ElementRef<'_>,
    site: &Site,
    locked: bool,
) -> Result<SChapter, SourceError> {
    if site.has(Quirk::CatalogQuerySearch) {
        return crate::mangatv::chapter(el, site);
    }
    if site.has(Quirk::LagoonCatalogue) {
        return crate::lagoonscans::chapter(el, site);
    }
    let links = select(el, "a")?;
    let mut url = strip_domain(attr(&links, "href"));
    let mut name = select(el, ".lch a, .chapternum")?
        .into_iter()
        .map(text)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if name.is_empty() {
        name = links
            .first()
            .copied()
            .map(text)
            .ok_or_else(|| error("missing chapter link"))?;
    }
    let mut date = first(el, ".chapterdate")?;
    for (quirk, name_css, date_css) in [
        (Quirk::AreaChapterFields, ".chap-num", ".chap-date"),
        (Quirk::LavaChapterFields, ".ch-num", ".ch-date"),
        (
            Quirk::ChapterNumberFields,
            ".chapter-number",
            ".chapter-date",
        ),
    ] {
        if site.has(quirk) {
            if let Some(label) = first(el, name_css)?.map(text).filter(|s| !s.is_empty()) {
                name = label;
            }
            date = first(el, date_css)?.or(date);
        }
    }
    if site.has(Quirk::KoreliPaidChapters)
        && !name.chars().any(char::is_numeric)
        && let Some((_, number)) = url.trim_end_matches('/').rsplit_once("-bolum-")
    {
        name = format!("{name} {}", number.replace('-', "."));
    }
    let id = links
        .first()
        .and_then(|link| link.attr("data-id"))
        .unwrap_or_default();
    if site.has(Quirk::ThunderChapterLock) && url.is_empty() {
        name = format!("🔒 {name}");
        url = format!("#locked-{id}");
    }
    if locked && (site.has(Quirk::KoreliPaidChapters) || site.has(Quirk::EvaPaidChapters)) {
        name = format!("🔒 {name}");
        if site.has(Quirk::EvaPaidChapters) && url.is_empty() && !id.is_empty() {
            url = format!("/?p={id}");
        }
    }
    let mut date_upload = date.map_or(0, |el| {
        parse_date(&text(el), &site.date_pattern, &site.lang)
    });
    if site.has(Quirk::SummerToon) {
        date_upload = first(el, "time.chapterdate")?
            .and_then(|el| chrono::DateTime::parse_from_rfc3339(el.attr("datetime")?).ok())
            .map_or(0, |value| value.timestamp_millis());
    }
    Ok(SChapter {
        url,
        name,
        date_upload,
        number: Some("nan".to_owned()),
        content_access: if (locked && site.has(Quirk::RootQuerySearch))
            || (site.has(Quirk::NyraxManga)
                && el
                    .value()
                    .classes()
                    .any(|class| class == "chapter-is-locked"))
        {
            ContentAccess::Locked
        } else {
            ContentAccess::default()
        },
        ..SChapter::default()
    })
}

pub(crate) fn decode64(data: &str) -> Result<String, SourceError> {
    let decoded = decode64_bytes(data)?;
    Ok(String::from_utf8_lossy(&decoded).into_owned())
}

pub(crate) fn decode64_bytes(data: &str) -> Result<Vec<u8>, SourceError> {
    let compact: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let engine = if compact.ends_with('=') {
        &STANDARD
    } else {
        &base64::engine::general_purpose::STANDARD_NO_PAD
    };
    engine.decode(compact).map_err(|err| error(err.to_string()))
}

pub(crate) fn pages<I: IntoIterator<Item = String>>(images: I) -> Vec<Page> {
    images
        .into_iter()
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url),
            music_key: None,
        })
        .collect()
}

pub(crate) fn parse_script_pages(script: &str) -> Result<Vec<Page>, SourceError> {
    let raw = captured(IMAGE_LIST.as_ref(), script)
        .ok_or_else(|| error("missing image list in script"))?;
    let images: Vec<String> = serde_json::from_str(raw).map_err(|err| error(err.to_string()))?;
    Ok(pages(images))
}

pub(crate) fn parse_pages(
    doc: &Html,
    base: &Url,
    site: &Site,
    base_url: &str,
) -> Result<Vec<Page>, SourceError> {
    let root = doc.root_element();
    if site.has(Quirk::SummerToon) && first(root, "#readerarea .wmcp-paywall-wrapper")?.is_some() {
        return Ok(Vec::new());
    }
    let images = select(root, &site.page_selector)?
        .into_iter()
        .map(|el| image_attr(el, base, site))
        .filter(|url| !url.is_empty())
        .collect::<Vec<_>>();
    let result = if images.is_empty() {
        let script = first(
            root,
            "script[src^='data:text/javascript;base64,dHNfcmVhZGVyLnJ1bih7']",
        )?;
        let data = if let Some(data) = script
            .and_then(|el| el.attr("src"))
            .and_then(|src| src.split_once("base64,").map(|(_, data)| data))
        {
            decode64(data)?
        } else {
            root.html()
        };
        let images = captured(IMAGE_LIST.as_ref(), &data)
            .and_then(|json| serde_json::from_str::<Vec<String>>(json).ok())
            .unwrap_or_default();
        pages(images.into_iter().map(|url| {
            if url.starts_with('/') {
                format!("{base_url}{url}")
            } else {
                url
            }
        }))
    } else {
        pages(images)
    };
    if site.has(Quirk::StrayLoginImage)
        && let [page] = result.as_slice()
        && page.image_url.as_deref()
            == Some(&format!(
                "{base_url}/wp-content/uploads/2026/04/WhatsApp-Image-2026-04-16-at-2.10.41-AM-2-266x150.jpeg"
            ))
    {
        return Err(error("Okumak için WebView üzerinden giriş yapın"));
    }
    Ok(result)
}

pub(crate) fn genres(root: ElementRef<'_>) -> Result<Vec<(String, String)>, SourceError> {
    let Some(list) = first(root, "ul.genrez")? else {
        return Ok(Vec::new());
    };
    select(list, "li")?
        .into_iter()
        .map(|li| {
            let name = first(li, "label")?
                .map(text)
                .ok_or_else(|| error("genre is missing a label"))?;
            let input = first(li, "input[type=checkbox]")?
                .ok_or_else(|| error("genre is missing its checkbox"))?;
            Ok((name, input.attr("value").unwrap_or_default().to_owned()))
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_image_arrays_preserve_relative_url_behavior() {
        let site = crate::sites::site("arabtaku").unwrap();
        let doc = Html::parse_document(
            r#"<script>ts_reader.run({"images":["/a.jpg","https://cdn.test/b.jpg"]});</script>"#,
        );
        let base = Url::parse("https://example.test/chapter/").unwrap();
        let pages = parse_pages(&doc, &base, &site, "https://example.test").unwrap();
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://example.test/a.jpg")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://cdn.test/b.jpg")
        );
    }
}

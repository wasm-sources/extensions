use ext_common::api::{SChapter, SManga, SourceError};
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::date::parse_date;

const CHAPTER_NAME_SELECTORS: [&str; 3] = [
    r"span.text-\[13px\]",
    "span.font-medium",
    "div > div > span",
];

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    out
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn strip_domain(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let mut path = parsed.path().to_owned();
    if let Some(query) = parsed.query() {
        path.push('?');
        path.push_str(query);
    }
    path
}

pub(crate) fn parse_cover_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_sel = selector("a.rk-cover-card[href^='/komik/']")?;
    let img_sel = selector("img")?;
    let p_sel = selector("p")?;
    let mut seen: Vec<String> = Vec::new();
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let href = abs_url(base, card, "href");
        if href.is_empty() || seen.contains(&href) {
            continue;
        }
        seen.push(href.clone());
        let img = card.select(&img_sel).next();
        let title = img
            .and_then(|img| img.attr("alt"))
            .map(str::trim)
            .filter(|alt| !alt.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                card.select(&p_sel)
                    .next()
                    .map(jsoup_text)
                    .map(|text| text.trim().to_owned())
                    .filter(|text| !text.is_empty())
            });
        let Some(title) = title else {
            continue;
        };
        mangas.push(SManga {
            url: strip_domain(&href),
            title: Some(title),
            thumbnail_url: img.map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let h1_sel = selector("h1")?;
    let title = doc
        .select(&h1_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = thumbnail(doc, base)?;
    let author = author(doc)?;
    let genre = genre(doc)?;
    let description = description(doc)?;
    let status = status(doc)?;
    Ok(SManga {
        url: strip_domain(base.as_str()),
        title: Some(title.trim().to_owned()),
        thumbnail_url,
        author,
        description,
        genre: Some(genre),
        status,
        initialized: true,
        ..SManga::default()
    })
}

fn thumbnail(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let sel = selector("div.rk-shell img[alt=Poster], div.rk-shell div.flex-shrink-0 img")?;
    Ok(doc.select(&sel).next().map(|img| abs_url(base, img, "src")))
}

fn author(doc: &Html) -> Result<Option<String>, SourceError> {
    let sel = selector(r"div.rk-shell span.text-white\/60.truncate")?;
    Ok(doc
        .select(&sel)
        .next()
        .map(jsoup_text)
        .map(|text| text.trim().to_owned())
        .filter(|text| text != "-"))
}

fn genre(doc: &Html) -> Result<String, SourceError> {
    let chip_sel = selector("span.rk-chip")?;
    let link_sel = selector("a[href*='/genre/']")?;
    let mut items: Vec<String> = Vec::new();
    if let Some(chip) = doc.select(&chip_sel).next() {
        let text = jsoup_text(chip).trim().to_owned();
        if !text.is_empty() {
            items.push(text);
        }
    }
    for link in doc.select(&link_sel) {
        let text = jsoup_text(link).trim().to_owned();
        if !text.is_empty() && !items.contains(&text) {
            items.push(text);
        }
    }
    Ok(items.join(", "))
}

fn description(doc: &Html) -> Result<Option<String>, SourceError> {
    let sel = selector(r"p.text-sm.leading-relaxed.text-white\/70")?;
    Ok(doc
        .select(&sel)
        .next()
        .map(jsoup_text)
        .map(|text| text.trim().to_owned()))
}

fn status(doc: &Html) -> Result<i32, SourceError> {
    let sel = selector("div.rk-shell div.flex.gap-3 span:last-child")?;
    Ok(doc
        .select(&sel)
        .next()
        .map(jsoup_text)
        .map_or(0, |text| parse_status(&text)))
}

#[must_use]
pub(crate) fn parse_status(raw: &str) -> i32 {
    match raw.trim().to_lowercase().as_str() {
        "ongoing" | "berjalan" => 1,
        "completed" | "tamat" | "complete" => 2,
        "hiatus" => 3,
        "dropped" => 4,
        _ => 0,
    }
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector("a[href*='/chapter/']")?;
    let mut chapters = Vec::new();
    for element in doc.select(&link_sel) {
        let name = chapter_name(element)?;
        let date = first_text(element, r"span.text-\[11px\] > span:first-child")?;
        let date_upload = date
            .filter(|text| !text.trim().is_empty())
            .map_or(0, |text| parse_date(&text, now_ms));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, element, "href")),
            name,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn chapter_name(element: ElementRef<'_>) -> Result<String, SourceError> {
    for css in CHAPTER_NAME_SELECTORS {
        let sel = selector(css)?;
        if let Some(found) = element.select(&sel).next() {
            return Ok(jsoup_text(found).trim().to_owned());
        }
    }
    Ok(jsoup_text(element).trim().to_owned())
}

fn first_text(element: ElementRef<'_>, css: &str) -> Result<Option<String>, SourceError> {
    let sel = selector(css)?;
    Ok(element.select(&sel).next().map(jsoup_text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://ryukomik.com").unwrap()
    }

    #[test]
    fn cover_cards_require_a_komik_path() {
        let html = r#"
            <a class="rk-cover-card" href="/komik/komiku/a">
                <img alt="Alpha" src="/covers/a.webp">
            </a>
            <a class="rk-cover-card" href="/genre/drama"><img alt="Skipped" src="/x.webp"></a>
            <a class="rk-cover-card" href="/komik/komiku/a"><img alt="Duplicate" src="/c.webp"></a>
            <a class="rk-cover-card" href="/komik/komiku/b"><p>Beta</p></a>
        "#;
        let doc = Html::parse_document(html);
        let mangas = parse_cover_cards(&doc, &base()).unwrap();
        assert_eq!(mangas.len(), 2);
        assert_eq!(mangas.first().unwrap().url, "/komik/komiku/a");
        assert_eq!(mangas.first().unwrap().title.as_deref(), Some("Alpha"));
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://ryukomik.com/covers/a.webp")
        );
        assert_eq!(mangas.get(1).unwrap().title.as_deref(), Some("Beta"));
        assert_eq!(mangas.get(1).unwrap().thumbnail_url, None);
    }

    #[test]
    fn status_words_match_only_the_known_labels() {
        assert_eq!(parse_status("Ongoing"), 1);
        assert_eq!(parse_status(" Berjalan "), 1);
        assert_eq!(parse_status("Tamat"), 2);
        assert_eq!(parse_status("Hiatus"), 3);
        assert_eq!(parse_status("Dropped"), 4);
        assert_eq!(parse_status("Manhwa"), 0);
    }

    #[test]
    fn chapter_rows_take_the_name_and_the_absolute_date() {
        let html = r#"
            <a href="/chapter/komiku/a-chapter-6">
                <div class="min-w-0">
                    <div><span class=" text-[13px] font-medium ">Chapter 6</span></div>
                    <span class="text-[11px]"><span>14/08/2025</span></span>
                </div>
            </a>
        "#;
        let doc = Html::parse_document(html);
        let chapters = parse_chapters(&doc, &base(), 0).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/chapter/komiku/a-chapter-6");
        assert_eq!(chapters.first().unwrap().name, "Chapter 6");
        assert_eq!(chapters.first().unwrap().date_upload, 1_755_104_400_000);
    }
}

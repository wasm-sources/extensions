use std::sync::LazyLock;

use ext_common::api::{ExtraInfo, MangaStats, MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::metadata::{chapter_number_string, comic_type_language};
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::date::parse_chapter_date;
use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};

static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)capitolo(?-u:\s)([0-9]+(?:\.[0-9]+)?)").ok());
static COUNT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(\d[\d.,]*)\s*(?:([KMB])\b)?").ok());

pub(crate) fn parse_mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector(".archive-grid .archive-card, article.card")?;
    let cover_sel = parse_selector(".card-cover img")?;
    let link_sel = parse_selector(".card-title a")?;
    let next_sel = parse_selector(".pager a[rel=next]")?;

    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let thumbnail_url = card
            .select(&cover_sel)
            .next()
            .map(|img| abs_url(base, img, "src"));
        let link = card
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let href = abs_url(base, link, "href");
        let url = strip_domain(href.strip_suffix('/').unwrap_or(&href));
        let title = link
            .attr("title")
            .filter(|value| !value.trim().is_empty())
            .map_or_else(|| jsoup_text(link), str::to_owned);
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&next_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info_sel = parse_selector(".manga-info")?;
    let info = doc
        .select(&info_sel)
        .next()
        .ok_or_else(|| SourceError::Other("Page not found".to_owned()))?;

    let title_sel = parse_selector("h1.manga-title")?;
    let author_sel = parse_selector(".manga-facts a[href*='author=']")?;
    let artist_sel = parse_selector(".manga-facts a[href*='artist=']")?;
    let cover_sel = parse_selector(".manga-cover img")?;
    let status_sel = parse_selector(".manga-facts a[href*='status=']")?;

    let title = info.select(&title_sel).next().map_or_default(jsoup_text);
    let author = info.select(&author_sel).next().map(jsoup_text);
    let artist = Some(info.select(&artist_sel).next().map_or_default(jsoup_text));
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let description = Some(build_description(doc, info)?);
    let alt_titles = parse_alt_titles(info, &title)?;
    let extra_info = parse_extra_info(info)?;
    let manga_stats = MangaStats {
        views: parse_views(info)?,
        ..MangaStats::default()
    };
    let genre = Some(build_genres(info)?);
    let original_language = parse_original_language(info, base)?;
    let status_text = info.select(&status_sel).next().map(jsoup_text);
    let status = parse_status(status_text.as_deref());

    Ok(SManga {
        title: Some(title),
        author,
        artist,
        thumbnail_url,
        description,
        alt_titles,
        extra_info,
        stats: manga_stats,
        genre,
        original_language,
        status,
        ..SManga::default()
    })
}

fn build_description(doc: &Html, info: ElementRef<'_>) -> Result<String, SourceError> {
    let year_sel = parse_selector("a[href*='year=']")?;
    let plot_sel = parse_selector(".manga-plot")?;
    let alt_sel = parse_selector(".manga-alt")?;

    let mut description = String::new();
    if let Some(year_el) = info.select(&year_sel).next() {
        description.push_str("Anno di uscita: ");
        description.push_str(&jsoup_text(year_el));
        description.push_str("\n\n");
    }

    let plot = doc
        .select(&plot_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    description.push_str(&plot);

    if let Some(other_title) = info.select(&alt_sel).next().map(jsoup_text)
        && !other_title.is_empty()
        && other_title.contains("Titoli alternativi")
    {
        description.push_str("\n\n");
        description.push_str(&other_title);
    }

    Ok(description)
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| child.value().as_text().map(|text| text.text.as_ref()))
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_alt_titles(info: ElementRef<'_>, title: &str) -> Result<Vec<String>, SourceError> {
    let alt_sel = parse_selector(".manga-alt")?;
    let strong_sel = parse_selector("strong")?;
    let title_trimmed = title.trim();
    let mut out = Vec::new();
    for el in info.select(&alt_sel) {
        let has_label = el
            .select(&strong_sel)
            .any(|strong| own_text(strong).contains("Titoli alternativi"));
        if has_label {
            for part in own_text(el).split(", ") {
                let trimmed = part.trim();
                if !trimmed.is_empty()
                    && !trimmed.eq_ignore_ascii_case(title_trimmed)
                    && !out.iter().any(|existing: &String| existing == trimmed)
                {
                    out.push(trimmed.to_owned());
                }
            }
            break;
        }
    }
    Ok(out)
}

fn parse_extra_info(info: ElementRef<'_>) -> Result<Vec<ExtraInfo>, SourceError> {
    let year_sel = parse_selector("a[href*='year=']")?;
    let mut out = Vec::new();
    if let Some(year_el) = info.select(&year_sel).next() {
        let year = jsoup_text(year_el);
        let trimmed = year.trim();
        if !trimmed.is_empty() {
            out.push(ExtraInfo {
                label: "Anno di uscita".to_owned(),
                value: trimmed.to_owned(),
            });
        }
    }
    Ok(out)
}

fn parse_views(info: ElementRef<'_>) -> Result<Option<i64>, SourceError> {
    let div_sel = parse_selector(".manga-facts div")?;
    let label_sel = parse_selector("dt")?;
    let value_sel = parse_selector("dd")?;
    for div in info.select(&div_sel) {
        let has_views = div
            .select(&label_sel)
            .any(|dt| own_text(dt).contains("Visualizzazioni"));
        if has_views && let Some(dd) = div.select(&value_sel).next() {
            return Ok(parse_count(&jsoup_text(dd)));
        }
    }
    Ok(None)
}

fn parse_count(text: &str) -> Option<i64> {
    let caps = COUNT_RE.as_ref()?.captures(text)?;
    let number = caps.get(1)?.as_str();
    let suffix = caps.get(2).map(|m| m.as_str().to_ascii_uppercase());
    let multiplier = match suffix.as_deref() {
        Some("K") => 1_000.0,
        Some("M") => 1_000_000.0,
        Some("B") => 1_000_000_000.0,
        _ => {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            return digits.parse::<i64>().ok();
        }
    };
    let parsed = number.replace(',', ".").parse::<f64>().ok()?;
    let scaled = (parsed * multiplier).round();
    if !scaled.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "view count is a finite rounded f64"
    )]
    Some(scaled as i64)
}

fn parse_original_language(
    info: ElementRef<'_>,
    base: &Url,
) -> Result<Option<String>, SourceError> {
    let type_sel = parse_selector("a[href*='type=']")?;
    let Some(el) = info.select(&type_sel).next() else {
        return Ok(None);
    };
    let href = abs_url(base, el, "href");
    let Ok(url) = Url::parse(&href) else {
        return Ok(None);
    };
    let kind = url
        .query_pairs()
        .find_map(|(k, v)| (k == "type").then(|| v.into_owned()));
    let lang = match kind.as_deref() {
        Some("thai") => Some("th"),
        Some("vietnamese") => Some("vi"),
        Some(other) => comic_type_language(other),
        None => None,
    };
    Ok(lang.map(str::to_owned))
}

fn build_genres(info: ElementRef<'_>) -> Result<String, SourceError> {
    let type_sel = parse_selector("a[href*='type=']")?;
    let chip_sel = parse_selector(".hero-chips a")?;

    let genres: Vec<String> = info
        .select(&type_sel)
        .chain(info.select(&chip_sel))
        .map(jsoup_text)
        .collect();
    Ok(genres.join(", "))
}

#[must_use]
pub(crate) fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("in corso") => 1,
        Some("finito") => 2,
        Some("in pausa") => 6,
        Some("cancellato") => 5,
        _ => 0,
    }
}

pub(crate) fn parse_chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = parse_selector(".volume-list .ch-row")?;
    let link_sel = parse_selector("a.ch")?;
    let name_sel = parse_selector(".ch-name")?;
    let date_sel = parse_selector(".ch-date")?;

    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        let link = row
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("Url not found".to_owned()))?;
        let fixed = fix_chapter_url(&abs_url(base, link, "href"));
        let url = strip_domain(&fixed);
        let name = row.select(&name_sel).next().map_or_default(jsoup_text);
        let date_text = row.select(&date_sel).last().map(jsoup_text);
        let date_upload = parse_chapter_date(date_text.as_deref());
        let parsed_number = parse_chapter_number(&name);
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 for pre-1.7 compatibility"
        )]
        let chapter_number = parsed_number.map_or(-1.0, |value| value as f32);
        let number = Some(chapter_number_string(parsed_number.unwrap_or(f64::NAN)));
        chapters.push(SChapter {
            url,
            name,
            chapter_number,
            number,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[must_use]
pub(crate) fn fix_chapter_url(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    let params = url.split_once('?').map_or("", |(_, rest)| rest);
    if params.contains("style=list") {
        url.to_owned()
    } else if params.contains("style=pages") {
        url.replace("style=pages", "style=list")
    } else if params.is_empty() {
        format!("{url}?style=list")
    } else {
        format!("{url}&style=list")
    }
}

#[must_use]
pub(crate) fn parse_chapter_number(name: &str) -> Option<f64> {
    let re = CHAPTER_NUMBER_RE.as_ref()?;
    let caps = re.captures(name)?;
    caps.get(1)?.as_str().parse::<f64>().ok()
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("img.reader-page")?;
    let mut pages = Vec::new();
    for (index, img) in doc.select(&img_sel).enumerate() {
        pages.push(Page {
            index: i32::try_from(index).unwrap_or(0),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        });
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fix_chapter_url_handles_all_query_forms() {
        assert_eq!(fix_chapter_url(""), "");
        assert_eq!(
            fix_chapter_url("https://www.mangaworld.me/manga/1/a/read/2"),
            "https://www.mangaworld.me/manga/1/a/read/2?style=list"
        );
        assert_eq!(
            fix_chapter_url("https://www.mangaworld.me/manga/1/a/read/2?style=pages"),
            "https://www.mangaworld.me/manga/1/a/read/2?style=list"
        );
        assert_eq!(
            fix_chapter_url("https://www.mangaworld.me/manga/1/a/read/2?style=list"),
            "https://www.mangaworld.me/manga/1/a/read/2?style=list"
        );
        assert_eq!(
            fix_chapter_url("https://www.mangaworld.me/manga/1/a/read/2?foo=bar"),
            "https://www.mangaworld.me/manga/1/a/read/2?foo=bar&style=list"
        );
    }

    #[test]
    fn parses_chapter_numbers_case_insensitively() {
        assert_eq!(parse_chapter_number("Capitolo 1201"), Some(1201.0));
        assert_eq!(parse_chapter_number("capitolo 12.5 - Extra"), Some(12.5));
        assert_eq!(parse_chapter_number("Special"), None);
    }

    #[test]
    fn parses_italian_statuses() {
        assert_eq!(parse_status(Some("In corso")), 1);
        assert_eq!(parse_status(Some("Finito")), 2);
        assert_eq!(parse_status(Some("In pausa")), 6);
        assert_eq!(parse_status(Some("Cancellato")), 5);
        assert_eq!(parse_status(Some("Droppato")), 0);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn parses_manga_cards_and_pagination() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document(
            r#"
            <div class="archive-grid">
              <div class="archive-card">
                <div class="card-cover"><img src="https://cdn.mangaworld.me/a.jpg"></div>
                <div class="card-title"><a href="/manga/1/test/" title="Test Title">Ignored</a></div>
              </div>
            </div>
            <div class="pager"><a rel="next" href="?page=2">Next</a></div>
            "#,
        );
        let base = Url::parse("https://www.mangaworld.me/archive")?;
        let page = parse_mangas_page(&html, &base)?;
        assert!(page.has_next_page);
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "/manga/1/test"
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("Test Title")
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .thumbnail_url
                .as_deref(),
            Some("https://cdn.mangaworld.me/a.jpg")
        );
        Ok(())
    }
}

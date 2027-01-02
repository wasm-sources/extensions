use std::sync::LazyLock;

use ext_common::api::{ChapterThumbnail, MangasPage, Page, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use url::Url;

use crate::date::parse_date;
use crate::html::{
    abs_url, attr_or_null, is_novel, jsoup_text, next_element_sibling, own_text, parse_selector,
    parse_status, strip_domain, text_or_null,
};
use crate::markdown::build_description;

static STATUS_OWN_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)^(ongoing|completed|dropped|paused|hiatus)(\s+series)?$").ok()
});

#[derive(Deserialize)]
pub(crate) struct AjaxSearchResponse {
    pub html: String,
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct ChaptersResponse {
    pub rows_html: String,
}

#[derive(Clone, Debug)]
pub(crate) struct V2FilterGroup {
    pub name: String,
    pub param: String,
    pub options: Vec<(String, String)>,
}

pub(crate) fn parse_latest_v2(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector("article.ru-card")?;
    let link_sel = parse_selector("h2.ru-title > a")?;
    let img_sel = parse_selector("img.ru-cover-img")?;
    let next_sel =
        parse_selector(r#"button[aria-label="Next recently updated page"]:not([disabled])"#)?;

    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        if is_novel(card) {
            continue;
        }
        let link = card
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing latest manga link".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url: card
                .select(&img_sel)
                .next()
                .and_then(|img| attr_or_null(img, "data-src")),
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&next_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_ajax_search_v2(
    resp: &AjaxSearchResponse,
    base: &Url,
) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(&resp.html);
    let card_sel = parse_selector("a.group[href]")?;
    let h2_sel = parse_selector("h2")?;
    let img_sel = parse_selector("img")?;

    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        if is_novel(card) {
            continue;
        }
        let title = card
            .select(&h2_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing search manga title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, card, "href")),
            title: Some(title),
            thumbnail_url: card
                .select(&img_sel)
                .next()
                .and_then(|img| attr_or_null(img, "data-src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: resp.has_more,
    })
}

pub(crate) fn parse_details_v2(
    doc: &Html,
    base: &Url,
    series_path: &str,
) -> Result<SManga, SourceError> {
    let h1_sel = parse_selector("h1")?;
    let desc_sel = parse_selector("#series-desc")?;
    let og_sel = parse_selector(r#"meta[property="og:image"]"#)?;
    let tag_sel = parse_selector(r#"a[href*="?browse&tag"]"#)?;
    let byline_sel = parse_selector("p.l2-by")?;

    let title = doc
        .select(&h1_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing v2 series title".to_owned()))?;
    let description = build_description(doc.select(&desc_sel).next(), base, true, &[]);
    let thumbnail_url = doc
        .select(&og_sel)
        .next()
        .and_then(|meta| attr_or_null(meta, "content"));
    let genres: Vec<String> = doc
        .select(&tag_sel)
        .map(jsoup_text)
        .filter(|t| !t.is_empty())
        .collect();
    let byline = doc
        .select(&byline_sel)
        .next()
        .and_then(text_or_null)
        .map(|b| b.strip_prefix("By ").unwrap_or(&b).to_owned());
    let author = meta_value(doc, "Author")?.or_else(|| {
        byline
            .as_deref()
            .map(|b| b.split(',').next().unwrap_or(b).trim().to_owned())
    });
    let artist = meta_value(doc, "Artist")?.or_else(|| {
        byline
            .as_deref()
            .and_then(|b| b.split_once(','))
            .map(|(_, rest)| rest.trim().to_owned())
            .filter(|s| !s.is_empty())
    });
    let status_el = find_status_element(doc);

    Ok(SManga {
        url: series_path.to_owned(),
        title: Some(title),
        description,
        thumbnail_url,
        genre: None,
        genres,
        author,
        artist,
        status: parse_status(status_el),
        ..SManga::default()
    })
}

fn meta_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let span_sel = parse_selector("span.text-xs")?;
    let needle = label.to_lowercase();
    for span in doc.select(&span_sel) {
        if own_text(span).to_lowercase().contains(&needle)
            && let Some(parent) = span.parent().and_then(ElementRef::wrap)
            && let Some(sibling) = next_element_sibling(parent)
        {
            return Ok(text_or_null(sibling));
        }
    }
    let person_sel = parse_selector(".l3-person")?;
    let role_sel = parse_selector(".l3-role")?;
    let trunc_sel = parse_selector(".truncate")?;
    for person in doc.select(&person_sel) {
        let has_role = person
            .select(&role_sel)
            .any(|role| own_text(role).to_lowercase().contains(&needle));
        if has_role && let Some(val) = person.select(&trunc_sel).next() {
            return Ok(text_or_null(val));
        }
    }
    Ok(None)
}

fn find_status_element(doc: &Html) -> Option<ElementRef<'_>> {
    let re = STATUS_OWN_RE.as_ref()?;
    doc.root_element()
        .descendants()
        .filter_map(ElementRef::wrap)
        .find(|el| re.is_match(&own_text(*el)))
}

pub(crate) fn parse_chapters_v2(
    resp: &ChaptersResponse,
    base: &Url,
    show_paid: bool,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let doc = Html::parse_document(&resp.rows_html);
    let row_sel = parse_selector("a.chapter-row[href]")?;
    let date_sel = parse_selector(".ch-date-row span:last-child")?;

    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        let locked = row.attr("data-ch-locked") == Some("1");
        if !show_paid && locked {
            continue;
        }
        let label = row.attr("data-ch-label").unwrap_or("");
        let name = if locked {
            format!("🔒 {label}")
        } else {
            label.to_owned()
        };
        let date_upload = row
            .attr("data-ch-date")
            .and_then(|s| s.parse::<i64>().ok())
            .map_or_else(
                || {
                    row.select(&date_sel)
                        .next()
                        .map_or(0, |el| parse_date(&jsoup_text(el), now_ms))
                },
                |s| s.saturating_mul(1000),
            );
        let thumb_url = abs_url(base, row, "data-ch-cover");
        let thumbnail = (!thumb_url.is_empty())
            .then(|| ChapterThumbnail::clamped(thumb_url, 1.0))
            .flatten();
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, row, "href")),
            name,
            date_upload,
            number: Some("nan".to_owned()),
            thumbnail,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages_v2(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let sel = parse_selector("#strip-reader img.reader-page")?;
    Ok(doc
        .select(&sel)
        .enumerate()
        .map(|(index, el)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, el, "src")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_filter_groups_v2(
    doc: &Html,
    base: &Url,
) -> Result<Vec<V2FilterGroup>, SourceError> {
    let group_sel = parse_selector("[id^=fsel-]")?;
    let opt_sel = parse_selector("a[role=option][href]")?;
    let mut groups = Vec::new();
    for group in doc.select(&group_sel) {
        let raw_options: Vec<(String, Url)> = group
            .select(&opt_sel)
            .filter_map(|a| {
                let href = abs_url(base, a, "href");
                let url = Url::parse(&href).ok()?;
                let text = capitalize_first(&jsoup_text(a));
                Some((text, url))
            })
            .collect();
        if raw_options.is_empty() {
            continue;
        }
        let Some(param) = raw_options.iter().find_map(|(_, url)| {
            url.query_pairs()
                .map(|(k, _)| k.into_owned())
                .find(|k| k != "browse")
        }) else {
            continue;
        };
        let Some(group_id) = group.attr("id") else {
            continue;
        };
        let label_sel = parse_selector(&format!("#{group_id}-label"))?;
        let name = doc
            .select(&label_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other(format!("missing label for {group_id}")))?;
        let options = raw_options
            .into_iter()
            .map(|(opt_name, url)| {
                let value = url
                    .query_pairs()
                    .find(|(k, _)| k == &param)
                    .map_or_else(String::new, |(_, v)| v.into_owned());
                (opt_name, value)
            })
            .filter(|(_, val)| val != "novel")
            .collect();
        groups.push(V2FilterGroup {
            name,
            param,
            options,
        });
    }
    if groups.is_empty() {
        return Err(SourceError::Other("Filters not found".to_owned()));
    }
    Ok(groups)
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v2_details_and_byline() -> Result<(), SourceError> {
        let html = Html::parse_document(
            r#"
            <html>
              <head><meta property="og:image" content="https://cdn.example.com/cover.jpg"></head>
              <body>
                <h1>My Series</h1>
                <div id="series-desc">Line 1
Line 2</div>
                <p class="l2-by">By Alice, Bob, Carol</p>
                <span>Ongoing Series</span>
                <a href="/?browse&tag=action">Action</a>
                <a href="/?browse&tag=drama">Drama</a>
              </body>
            </html>
            "#,
        );
        let base = Url::parse("https://example.com/my-series")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let manga = parse_details_v2(&html, &base, "/my-series")?;
        assert_eq!(manga.title.as_deref(), Some("My Series"));
        assert_eq!(manga.author.as_deref(), Some("Alice"));
        assert_eq!(manga.artist.as_deref(), Some("Bob, Carol"));
        assert_eq!(manga.status, 1);
        assert_eq!(manga.genre, None);
        assert_eq!(manga.genres, vec!["Action", "Drama"]);
        assert_eq!(manga.description.as_deref(), Some("Line 1\nLine 2"));
        Ok(())
    }

    #[test]
    fn parses_v2_chapters_with_paid_filter() -> Result<(), SourceError> {
        let resp = ChaptersResponse {
            rows_html: r#"
                <a class="chapter-row" href="/ch-2" data-ch-locked="1" data-ch-label="Ch 2">
                    <div class="ch-date-row"><span></span><span>Dec 5, 2026</span></div>
                </a>
                <a class="chapter-row" href="/ch-1" data-ch-locked="0" data-ch-label="Ch 1">
                    <div class="ch-date-row"><span></span><span>1 day ago</span></div>
                </a>
            "#
            .to_owned(),
        };
        let base = Url::parse("https://example.com/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let free_only = parse_chapters_v2(&resp, &base, false, 1_796_495_881_296)?;
        assert_eq!(free_only.len(), 1);
        assert_eq!(
            free_only.first().expect("expected test fixture entry").name,
            "Ch 1"
        );
        assert_eq!(
            free_only
                .first()
                .expect("expected test fixture entry")
                .date_upload,
            1_796_409_480_000
        );

        let with_paid = parse_chapters_v2(&resp, &base, true, 1_796_495_881_296)?;
        assert_eq!(with_paid.len(), 2);
        assert_eq!(
            with_paid.first().expect("expected test fixture entry").name,
            "🔒 Ch 2"
        );
        Ok(())
    }

    #[test]
    fn parses_v2_filter_groups_skipping_novel() -> Result<(), SourceError> {
        let html = Html::parse_document(
            r#"
            <span id="fsel-type-label">Type</span>
            <div id="fsel-type">
                <a role="option" href="/?browse=1&type=all">all</a>
                <a role="option" href="/?browse=1&type=manhwa">manhwa</a>
                <a role="option" href="/?browse=1&type=novel">novel</a>
            </div>
            "#,
        );
        let base = Url::parse("https://example.com/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let groups = parse_filter_groups_v2(&html, &base)?;
        assert_eq!(groups.len(), 1);
        assert_eq!(
            groups.first().expect("expected test fixture entry").name,
            "Type"
        );
        assert_eq!(
            groups.first().expect("expected test fixture entry").param,
            "type"
        );
        assert_eq!(
            groups.first().expect("expected test fixture entry").options,
            vec![
                ("All".to_owned(), "all".to_owned()),
                ("Manhwa".to_owned(), "manhwa".to_owned()),
            ]
        );
        Ok(())
    }
}

use crate::other;
use chrono::NaiveDate;
use ext_common::{
    Response,
    api::{
        MangasPage, SChapter, SManga, STATUS_COMPLETED, STATUS_ONGOING, STATUS_UNKNOWN, SourceError,
    },
    markdown::{MarkdownDescription, escape_markdown},
};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::{Position, Url};

pub(crate) fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(other)
}
fn text(e: ElementRef<'_>) -> String {
    e.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn first<'a>(e: ElementRef<'a>, s: &str) -> Option<ElementRef<'a>> {
    e.select(&css(s).ok()?).next()
}
fn required<'a>(e: ElementRef<'a>, s: &str) -> Result<ElementRef<'a>, SourceError> {
    first(e, s).ok_or_else(|| other(format!("Missing {s}")))
}
fn absolute(base: &Url, e: ElementRef<'_>, key: &str) -> Option<String> {
    Some(base.join(e.attr(key)?).ok()?.into())
}
fn path(base: &Url, e: ElementRef<'_>) -> Result<String, SourceError> {
    let url = base
        .join(e.attr("href").ok_or(SourceError::NotFound)?)
        .map_err(other)?;
    Ok(url[Position::BeforePath..].into())
}

pub(crate) fn list(response: &Response) -> Result<MangasPage, SourceError> {
    let base = Url::parse(&response.url).map_err(other)?;
    let doc = Html::parse_document(&response.text());
    let root = doc.root_element();
    let mut mangas = Vec::new();
    for item in doc.select(&css(".book-layout")?) {
        let img = required(item, "img")?;
        mangas.push(SManga {
            url: path(&base, item)?,
            title: Some(img.attr("alt").ok_or(SourceError::NotFound)?.into()),
            thumbnail_url: absolute(&base, img, "data-src"),
            ..SManga::default()
        });
    }
    let number = |s: &str| first(root, s).and_then(|e| text(e).parse::<u32>().ok());
    let has_next_page = match base.path_segments().and_then(|mut p| p.next()) {
        Some("filter") => number("#pagelink > strong")
            .zip(number("#pagelink > .last"))
            .is_some_and(|(a, b)| a < b),
        Some("search") => {
            let page = first(root, "#pagelink > span").map_or_else(String::new, text);
            Regex::new(r"第(\d+)/(\d+)页")
                .map_err(other)?
                .captures(&page)
                .and_then(|c| Some((c[1].parse::<u32>().ok()?, c[2].parse::<u32>().ok()?)))
                .is_some_and(|(a, b)| a < b)
        }
        _ => mangas.len() == 50,
    };
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn formatted(e: ElementRef<'_>, separator: &str) -> String {
    let mut raw = String::new();
    for node in e.descendants() {
        if let Some(t) = node.value().as_text() {
            raw.push_str(t);
        } else if node.value().is_element()
            && node
                .value()
                .as_element()
                .is_some_and(|el| el.name() == "br")
        {
            raw.push('\n');
        }
    }
    raw.trim().replace("\n\n", separator)
}

fn description(
    links: &mut Vec<ext_common::api::ExternalLink>,
    root: ElementRef<'_>,
    base: &Url,
    sections: &[String],
) -> Result<Option<String>, SourceError> {
    let show = |s: &str| sections.iter().any(|v| v == s);
    let mut md = MarkdownDescription::default();
    let mut parts = Vec::new();
    if show("A")
        && let Some(e) = first(root, ".notice")
    {
        parts.push(format!("> {}", escape_markdown(&formatted(e, "\n"))));
    }
    if let Some(e) = first(root, "#bookSummary > content") {
        md.description_text(&formatted(e, "\n\n"));
    }
    if show("B")
        && let Some(e) = first(root, ".backupname")
    {
        md.alt_titles(&[text(e)], "Alternative Names");
    }
    if show("C")
        && let Some(e) = root
            .select(&css(".book-detail-btn .btn-group-cell > a")?)
            .find(|e| text(*e) == "輕小說")
        && let Some(url) = e.attr("href").and_then(|s| base.join(s).ok())
        && let Some(query) = url.query()
    {
        let mut link = Url::parse("https://www.bilinovel.com/novel").map_err(other)?;
        link.path_segments_mut()
            .map_err(|()| SourceError::NotFound)?
            .push(&format!("{query}.html"));
        links.push(ext_common::api::ExternalLink {
            label: "跳轉至「哔哩轻小说」上的同名小說".into(),
            url: link.to_string(),
            language: None,
        });
        md.links(
            &[("跳轉至「哔哩轻小说」上的同名小說".into(), link.into())],
            "輕小說",
        );
    }
    parts.extend(md.build());
    Ok((!parts.is_empty()).then(|| parts.join("\n\n")))
}

pub(crate) fn details(
    response: &Response,
    sections: &[String],
) -> Result<(SManga, Vec<SManga>), SourceError> {
    let base = Url::parse(&response.url).map_err(other)?;
    let doc = Html::parse_document(&response.text());
    let root = doc.root_element();
    if let Some(e) = first(root, ".aui-ver-form") {
        return Err(other(text(e)));
    }
    let mut external_links = Vec::new();
    let mut genres: Vec<_> = doc.select(&css(".tag-small")?).map(text).collect();
    let mut status = STATUS_UNKNOWN;
    for meta in doc.select(&css(".book-meta em")?).map(text) {
        if ["收藏", "推薦", "連載中", "已完結"]
            .iter()
            .any(|key| meta.contains(key))
        {
            status = match meta.as_str() {
                "連載中" => STATUS_ONGOING,
                "已完結" => STATUS_COMPLETED,
                _ => STATUS_UNKNOWN,
            };
        } else {
            genres.push(meta);
        }
    }
    let artist = first(root, ".authorname").map(text);
    let manga = SManga {
        url: base[Position::BeforePath..].into(),
        title: Some(text(required(root, ".book-title")?)),
        thumbnail_url: first(root, ".book-cover").and_then(|e| absolute(&base, e, "src")),
        description: description(&mut external_links, root, &base, sections)?,
        external_links,
        alt_titles: first(root, ".backupname")
            .filter(|_| sections.iter().any(|v| v == "B"))
            .map(text)
            .into_iter()
            .collect(),
        author: first(root, ".illname").map(text).or_else(|| artist.clone()),
        artist,
        status,
        genre: Some(genres.join(", ")),
        genres,
        initialized: true,
        ..SManga::default()
    };
    Ok((manga, related(&doc, &base)?))
}

pub(crate) fn related(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let mut list = Vec::new();
    if let Some(container) = doc.select(&css("#book-friend-list-container")?).next_back() {
        for e in container.select(&css(".module-slide-a")?) {
            list.push(SManga {
                url: path(base, e)?,
                title: Some(text(required(e, ".module-slide-caption")?)),
                thumbnail_url: first(e, ".module-slide-img")
                    .and_then(|img| absolute(base, img, "data-src")),
                ..SManga::default()
            });
        }
    }
    Ok(list)
}

fn half(s: &str) -> String {
    s.chars()
        .map(|c| {
            if ('０'..='９').contains(&c) {
                char::from_u32(u32::from(c) - 65248).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

fn volume(
    base: &Url,
    root: ElementRef<'_>,
    label: Option<&str>,
    chapters: &mut Vec<SChapter>,
) -> Result<(), SourceError> {
    let links: Vec<_> = root.select(&css(".chapter-li-a")?).collect();
    for (i, &link) in links.iter().enumerate() {
        let url = if link.attr("href") == Some("javascript:cid(1)") {
            let (index, fragment) = if i == 0 { (1, "prev") } else { (i - 1, "next") };
            format!(
                "{}#{fragment}",
                path(
                    base,
                    *links.get(index).ok_or_else(|| other("章節鏈接錯誤"))?
                )?
            )
        } else {
            path(base, link)?
        };
        chapters.push(SChapter {
            url,
            name: half(&text(link)),
            scanlator: label.map(str::to_owned),
            scanlators: label.into_iter().map(str::to_owned).collect(),
            ..SChapter::default()
        });
    }
    Ok(())
}

pub(crate) fn chapters(response: &Response) -> Result<Vec<SChapter>, SourceError> {
    let base = Url::parse(&response.url).map_err(other)?;
    let doc = Html::parse_document(&response.text());
    let root = doc.root_element();
    let title = text(required(root, ".book-title")?);
    let mut chapters = Vec::new();
    let volumes: Vec<_> = doc.select(&css(".catalog-volume")?).collect();
    if volumes.is_empty() {
        volume(&base, root, None, &mut chapters)?;
    }
    for item in volumes {
        let bar = text(required(item, ".chapter-bar")?);
        let bar = bar.strip_prefix(&title).unwrap_or(&bar).trim_start();
        let label = if bar.starts_with(char::is_numeric) {
            format!("Vol.{bar}")
        } else {
            half(bar)
        };
        volume(&base, item, Some(&label), &mut chapters)?;
    }
    chapters.reverse();
    let updated = text(required(root, ".chapter-sub-title")?);
    if let Some(first) = chapters.first_mut()
        && let Some(date) = Regex::new(r"\d{4}-\d{1,2}-\d{1,2}")
            .map_err(other)?
            .find(&updated)
        && let Ok(day) = NaiveDate::parse_from_str(date.as_str(), "%Y-%m-%d")
        && let Some(midnight) = day.and_hms_opt(0, 0, 0)
    {
        first.date_upload = midnight.and_utc().timestamp_millis() - 28_800_000;
    }
    Ok(chapters)
}

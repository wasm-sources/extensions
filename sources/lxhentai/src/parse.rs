use chrono::{DateTime, TimeDelta};
use ext_common::{
    Response,
    api::{
        MangaUpdate, MangasPage, SChapter, SManga, STATUS_COMPLETED, STATUS_ONGOING,
        STATUS_UNKNOWN, SourceError,
    },
    markdown::MarkdownDescription,
};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::Url;

fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}

fn text(e: ElementRef<'_>) -> String {
    e.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn document(r: &Response) -> Result<(Html, Url), SourceError> {
    Ok((
        Html::parse_document(&r.text()),
        Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?,
    ))
}

pub(crate) fn genres(html: &str) -> Result<Vec<(String, String)>, SourceError> {
    let doc = Html::parse_document(html);
    let mut seen = std::collections::HashSet::new();
    Ok(doc
        .select(&css("label")?)
        .filter_map(|e| {
            let slug = e
                .attr("@click")?
                .strip_prefix("toggleGenre('")?
                .strip_suffix("')")?;
            let name = text(e);
            (!slug.is_empty() && !name.is_empty() && seen.insert(slug)).then(|| (name, slug.into()))
        })
        .collect())
}

fn cover(e: ElementRef<'_>, base: &Url) -> Option<String> {
    if let Some(bg) = e.attr("data-bg").filter(|s| !s.is_empty()) {
        return base.join(bg).ok().map(Into::into);
    }
    let style = e.attr("style")?;
    let re = Regex::new(r#"(?i)background-image:\s*url\(['"]?([^'")]+)"#).ok()?;
    let path = re.captures(style)?.get(1)?.as_str();
    Url::parse(path)
        .or_else(|_| base.join(&format!("/{}", path.trim_start_matches('/'))))
        .ok()
        .map(Into::into)
}

pub(crate) fn list(r: &Response) -> Result<MangasPage, SourceError> {
    let (doc, base) = document(r)?;
    let page = base
        .query_pairs()
        .find(|p| p.0 == "page")
        .and_then(|p| p.1.parse::<i32>().ok())
        .unwrap_or(1);
    let link = css("a.text-ellipsis[href^='/truyen/']")?;
    let img = css("div.cover")?;
    let mut mangas = vec![];
    for item in doc.select(&css("div.manga-vertical")?) {
        let a = item
            .select(&link)
            .next()
            .ok_or_else(|| SourceError::Other("Missing title".into()))?;
        mangas.push(SManga {
            url: a.attr("href").unwrap_or_default().into(),
            title: Some(text(a)),
            thumbnail_url: item.select(&img).next().and_then(|e| cover(e, &base)),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc
            .select(&css("a#pagination[data-page]")?)
            .filter_map(|e| e.attr("data-page")?.parse::<i32>().ok())
            .any(|n| n > page),
    })
}

fn row<'a>(doc: &'a Html, label: &str) -> Option<ElementRef<'a>> {
    doc.select(&css("div > span.font-semibold").ok()?)
        .find(|e| text(*e) == label)
        .and_then(|e| ElementRef::wrap(e.parent()?))
}

fn values(doc: &Html, label: &str, sel: &str) -> Result<Vec<String>, SourceError> {
    let sel = css(sel)?;
    Ok(row(doc, label).map_or_default(|e| e.select(&sel).map(text).collect()))
}

fn views(s: &str) -> Option<String> {
    let raw = s.trim_end_matches('+');
    let (num, zeros): (&str, usize) = if let Some(n) = raw.strip_suffix('M') {
        (n, 6)
    } else if let Some(n) = raw.strip_suffix('K') {
        (n, 3)
    } else {
        (raw, 0)
    };
    let (whole, frac) = num.split_once('.').unwrap_or((num, ""));
    let digits = format!(
        "{whole}{frac}{}",
        "0".repeat(zeros.saturating_sub(frac.len()))
    )
    .replace(',', "");
    digits.parse::<u64>().ok()?;
    Some(
        digits
            .chars()
            .enumerate()
            .fold(String::new(), |mut out, (i, c)| {
                if i != 0 && (digits.len() - i).is_multiple_of(3) {
                    out.push(',');
                }
                out.push(c);
                out
            }),
    )
}

fn description(doc: &Html, title: &str) -> Result<Option<String>, SourceError> {
    let mut desc = MarkdownDescription::default();
    let field =
        |label: &str| row(doc, label).map(|e| text(e).trim_start_matches(label).trim().to_owned());
    if let Some(n) = field("Lượt xem:").and_then(|s| views(&s)) {
        desc.info(&format!("👁 {n}"));
    }
    desc.field("Định dạng", field("Định dạng:").as_deref());
    desc.field("Nhóm dịch", field("Nhóm dịch:").as_deref());
    for label in ["Thực hiện", "Hoàn thiện"] {
        desc.field(label, field(&format!("{label}:")).as_deref());
    }
    if let Some(time) = row(doc, "Lần cuối:")
        .and_then(|r| r.select(&css("[datetime]").ok()?).next()?.attr("datetime"))
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
    {
        desc.field(
            "Lần cuối",
            Some(
                &(time.to_utc() + TimeDelta::hours(7))
                    .format("%Y-%m-%d %H:%M")
                    .to_string(),
            ),
        );
    }
    let aliases = values(doc, "Tên khác:", "a,span:not(.font-semibold)")?
        .into_iter()
        .filter(|s| s != title)
        .collect::<Vec<_>>();
    desc.alt_titles(&aliases, "Tên khác");
    if let Some(p) = doc
        .select(&css("p")?)
        .find(|e| text(*e).contains("Tóm tắt"))
    {
        let styled = p
            .next_siblings()
            .filter_map(ElementRef::wrap)
            .any(|e| e.value().classes().any(|c| c == "whitespace-pre-wrap"));
        let summary = p
            .next_siblings()
            .filter_map(ElementRef::wrap)
            .filter(|e| {
                e.value().name() == "p"
                    && (!styled || e.value().classes().any(|c| c == "whitespace-pre-wrap"))
                    && !e.inner_html().trim().is_empty()
            })
            .map(|e| e.text().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        desc.description_text(&summary);
    }
    Ok(desc.build())
}

pub(crate) fn update(mut manga: SManga, r: &Response) -> Result<MangaUpdate, SourceError> {
    let (doc, base) = document(r)?;
    let title = doc
        .select(&css(
            "div.flex.flex-row.truncate.mb-4 span.grow.text-lg.ml-1.text-ellipsis.font-semibold",
        )?)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("Missing manga title".into()))?;
    manga.description = description(&doc, &title)?;
    manga.title = Some(title);
    manga.thumbnail_url = doc
        .select(&css(r"div.md\:col-span-2 div.cover-frame > div.cover")?)
        .next()
        .and_then(|e| cover(e, &base));
    let authors = values(&doc, "Tác giả:", "a[href*='/tac-gia/']")?;
    manga.author = (!authors.is_empty()).then(|| authors.join(", "));
    manga.artist.clone_from(&manga.author);
    manga.genres = values(&doc, "Thể loại:", "a[href*='/the-loai/']")?;
    manga.genre = (!manga.genres.is_empty()).then(|| manga.genres.join(", "));
    manga.status = match row(&doc, "Tình trạng:").map_or_default(text).to_lowercase() {
        s if s.contains("đang tiến hành") => STATUS_ONGOING,
        s if s.contains("hoàn thành") || s.contains("completed") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    };
    manga.initialized = true;
    let mut links = css("ul.overflow-y-auto a[href^='/truyen/']:has(span.timeago)")?;
    if doc.select(&links).next().is_none() {
        links = css("a[href^='/truyen/']:has(span.timeago)")?;
    }
    let name = css("span.text-ellipsis")?;
    let time = css("span.timeago")?;
    let chapters = doc
        .select(&links)
        .filter_map(|a| {
            let name = text(a.select(&name).next()?);
            if name.is_empty() {
                return None;
            }
            Some(SChapter {
                name,
                url: a.attr("href")?.into(),
                date_upload: a
                    .select(&time)
                    .next()
                    .and_then(|t| DateTime::parse_from_rfc3339(t.attr("datetime")?).ok())
                    .map_or(0, |d| d.timestamp_millis()),
                ..SChapter::default()
            })
        })
        .collect();
    Ok(MangaUpdate {
        manga,
        chapters,
        related: None,
    })
}

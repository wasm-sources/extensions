use super::{decoded, kind};
use chrono::{Datelike, NaiveDate};
use ext_common::{
    Response,
    api::{
        MangaUpdate, MangasPage, SChapter, SManga, STATUS_COMPLETED, STATUS_ONGOING,
        STATUS_UNKNOWN, SourceError,
    },
};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::{Position, Url};

fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text(e: ElementRef<'_>) -> String {
    norm(&e.text().collect::<String>())
}

fn own(e: ElementRef<'_>) -> String {
    norm(
        &e.children()
            .filter_map(|n| n.value().as_text())
            .map(|t| &**t)
            .collect::<String>(),
    )
}

fn document(r: &Response) -> Result<(Html, Url), SourceError> {
    Ok((
        Html::parse_document(&r.text()),
        Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?,
    ))
}

pub(crate) fn list(r: &Response) -> Result<MangasPage, SourceError> {
    let (doc, base) = document(r)?;
    let a = css("a")?;
    let img = css("img")?;
    let mut mangas = vec![];
    for block in doc.select(&css(".mangas-list .manga-block:not(:has(a[href='']))")?) {
        let Some(link) = block.select(&a).next() else {
            continue;
        };
        let Ok(url) = base.join(link.attr("href").unwrap_or_default()) else {
            continue;
        };
        mangas.push(SManga {
            url: decoded(&url[Position::BeforePath..]).into_owned(),
            title: Some(text(link)),
            thumbnail_url: link
                .select(&img)
                .next()
                .and_then(|i| base.join(i.attr("data-src")?).ok())
                .map(Into::into),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc
            .select(&css(".pagination > li:last-child:not(.disabled)")?)
            .next()
            .is_some(),
    })
}

pub(crate) fn update(manga: SManga, r: &Response, show: bool) -> Result<MangaUpdate, SourceError> {
    let (doc, base) = document(r)?;
    let card = doc
        .select(&css("#main .card-body")?)
        .next()
        .ok_or_else(|| SourceError::Other("Missing manga details".into()))?;
    let mut manga = SManga {
        url: manga.url,
        title: manga
            .title
            .or_else(|| card.select(&css("h1").ok()?).next().map(text)),
        initialized: true,
        thumbnail_url: card
            .select(&css("img")?)
            .next()
            .and_then(|i| base.join(i.attr("src")?).ok())
            .map(Into::into),
        ..SManga::default()
    };
    let span = css("span")?;
    for p in card.select(&css(".row p,.d-flex p")?) {
        let label = p.select(&span).map(text).collect::<Vec<_>>().join(" ");
        let full = text(p);
        let v = full.trim_start_matches(&label).trim();
        match label.as_str() {
            "Auteur(s):" => manga.author = Some(v.into()),
            "Artiste(s):" => manga.artist = Some(v.into()),
            "Genre(s):" => {
                manga.genres = v
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                manga.genre = Some(manga.genres.join(", "));
            }
            "Statut:" => {
                manga.status = match v.to_lowercase() {
                    s if s.contains("en cours") => STATUS_ONGOING,
                    s if s.contains("terminé") => STATUS_COMPLETED,
                    _ => STATUS_UNKNOWN,
                }
            }
            _ => (),
        }
    }
    manga.description = card
        .select(&css("div + p")?)
        .find(|p| {
            p.prev_siblings()
                .find_map(ElementRef::wrap)
                .is_some_and(|d| text(d).to_lowercase().contains("synopsis"))
        })
        .map(own);
    let mut segments = base.path().split('/').filter(|s| !s.is_empty());
    let slug = segments.find(|s| kind(s)).and_then(|_| segments.next());
    Ok(MangaUpdate {
        manga,
        chapters: chapters(&doc, slug, show)?,
        related: None,
    })
}

fn hidden(el: ElementRef<'_>, re: &Regex) -> bool {
    if el.value().classes().any(|c| c == "d-none")
        || el.attr("hidden").is_some()
        || el
            .attr("aria-hidden")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    {
        return true;
    }
    let style = el
        .attr("style")
        .unwrap_or_default()
        .replace(' ', "")
        .to_lowercase();
    [
        "display:none",
        "visibility:hidden",
        "visibility:collapse",
        "pointer-events:none",
        "clip-path:inset(100%",
        "clip-path:circle(0",
        "clip-path:ellipse(0",
        "clip-path:polygon(0,0,0,0",
        "clip:rect(0,0,0,0",
        "font-size:0",
        "line-height:0",
        "text-indent:-",
    ]
    .iter()
    .any(|t| style.contains(t))
        || re.is_match(&style)
}

fn date(s: &str) -> Option<i64> {
    let d = NaiveDate::parse_from_str(s, "%d %b %Y").ok()?;
    let sunday = |month| {
        let last = NaiveDate::from_ymd_opt(d.year(), month, 31)?;
        Some(31 - last.weekday().num_days_from_sunday())
    };
    let summer =
        (d.month(), d.day()) > (3, sunday(3)?) && (d.month(), d.day()) <= (10, sunday(10)?);
    Some(
        d.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis()
            - if summer { 7_200_000 } else { 3_600_000 },
    )
}

fn chapter(
    row: ElementRef<'_>,
    slug: Option<&str>,
    hidden_style: &Regex,
    num: &Regex,
) -> Option<SChapter> {
    let mut pairs = vec![];
    for el in row.descendants().filter_map(ElementRef::wrap) {
        let Some((_, url)) = el.value().attrs().find(|(_, v)| {
            v.strip_prefix('/')
                .and_then(|p| p.split_once('/'))
                .is_some_and(|(k, _)| kind(k))
        }) else {
            continue;
        };
        if std::iter::once(el)
            .chain(el.ancestors().filter_map(ElementRef::wrap))
            .take_while(|e| *e != row)
            .any(|e| hidden(e, hidden_style))
        {
            continue;
        }
        let full = text(el);
        let lower = full.to_lowercase();
        if !lower.contains("chapitre") && !lower.contains("volume") {
            continue;
        }
        let name = own(el);
        pairs.push((
            if name.is_empty() { full } else { name },
            url,
            lower.contains("chapitre"),
        ));
    }
    pairs.sort_by_key(|p| !p.2);
    let mut seen = std::collections::HashSet::new();
    pairs.retain(|p| seen.insert(p.1));
    let valid = |(name, url, _): &&(String, &str, bool)| {
        let parts = url.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>();
        let [k, s, id] = parts.as_slice() else {
            return false;
        };
        if !kind(k) || slug.is_some_and(|v| v != *s) || (id.len() > 1 && id.starts_with('0')) {
            return false;
        }
        num.captures(name)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .or_else(|| {
                name.rsplit(|c: char| !c.is_ascii_digit() && c != '.')
                    .find(|v| !v.is_empty())
            })
            .is_some_and(|n| n.replace('.', "") == *id)
    };
    let (name, url, _) = pairs
        .iter()
        .find(valid)
        .or_else(|| pairs.iter().rev().max_by_key(|p| p.1.len()))?;
    Some(SChapter {
        url: (*url).into(),
        name: name.clone(),
        chapter_number: num
            .captures(name)
            .and_then(|c| c[1].parse().ok())
            .unwrap_or(-1.),
        ..SChapter::default()
    })
}

fn chapters(doc: &Html, slug: Option<&str>, show: bool) -> Result<Vec<SChapter>, SourceError> {
    let re = |s: &str| Regex::new(s).map_err(|e| SourceError::Other(e.to_string()));
    let num = re(r"(?i)chapitre\s+([\d.]+)")?;
    let hidden_style = re(
        r"(?:(?:^|;)(?:opacity|width|height):|filter:opacity\(|max-(?:width|height):)0(?:[^.\d]|$)|(?:top|bottom|left|right|inset):-?\d{3,}|transform:translate(?:3d|x|y)?\([^)]*\d{3,}|transform:scale(?:3d|x|y)?\(0[,)]|transform:matrix\(0,0,0,0",
    )?;
    let badge = css(".badge")?;
    let time = css("span.float-right")?;
    let mut chapters = vec![];
    for row in doc.select(&css("#list_chapters > div.collapse > div.list_chapters")?) {
        if !show
            && row.select(&badge).any(|b| {
                ["SPOILER", "RAW", "VUS"]
                    .iter()
                    .any(|v| text(b).to_uppercase().contains(v))
            })
        {
            continue;
        }
        if let Some(mut c) = chapter(row, slug, &hidden_style, &num) {
            c.date_upload = row
                .select(&time)
                .next()
                .and_then(|t| date(&text(t)))
                .unwrap_or_default();
            chapters.push(c);
        }
    }
    let mut nums = chapters
        .iter()
        .map(|c| c.chapter_number)
        .filter(|n| *n >= 0.)
        .collect::<Vec<_>>();
    if nums.len() >= 3 {
        nums.sort_by(f32::total_cmp);
        let ceiling = *nums
            .get(nums.len() / 2)
            .ok_or_else(|| SourceError::Other("invalid nums index".to_owned()))?
            * 10.
            + 100.;
        chapters.retain(|c| c.chapter_number <= ceiling);
    }
    Ok(chapters)
}

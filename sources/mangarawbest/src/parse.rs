use std::sync::LazyLock;

use chrono::{DateTime, FixedOffset, Months};
use ego_tree::iter::Edge;
use ext_common::Response;
use ext_common::api::{
    MangaUpdate, MangasPage, SChapter, SManga, STATUS_COMPLETED, STATUS_ONGOING, STATUS_UNKNOWN,
    SourceError,
};
use ext_common::markdown::MarkdownDescription;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::{Position, Url};

fn css(selector: &str) -> Result<Selector, SourceError> {
    Selector::parse(selector).map_err(|error| SourceError::Other(error.to_string()))
}

fn text(element: ElementRef<'_>) -> String {
    const BREAKS: &[&str] = &[
        "br",
        "address",
        "article",
        "aside",
        "blockquote",
        "dd",
        "details",
        "div",
        "dl",
        "dt",
        "fieldset",
        "figcaption",
        "figure",
        "footer",
        "form",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "header",
        "hr",
        "li",
        "main",
        "nav",
        "ol",
        "p",
        "pre",
        "section",
        "summary",
        "table",
        "tbody",
        "td",
        "tfoot",
        "th",
        "thead",
        "tr",
        "ul",
    ];
    let mut raw = String::new();
    for edge in element.traverse() {
        let node = match edge {
            Edge::Open(node) => {
                if let Some(value) = node.value().as_text() {
                    raw.push_str(value);
                }
                node
            }
            Edge::Close(node) => node,
        };
        if node
            .value()
            .as_element()
            .is_some_and(|tag| BREAKS.contains(&tag.name()))
        {
            raw.push(' ');
        }
    }
    raw.replace('\u{a0}', " ")
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn required<'a>(element: ElementRef<'a>, selector: &str) -> Result<ElementRef<'a>, SourceError> {
    element
        .select(&css(selector)?)
        .next()
        .ok_or_else(|| SourceError::Other(format!("Missing {selector}")))
}

fn path(base: &Url, link: ElementRef<'_>) -> Result<String, SourceError> {
    link.attr("href")
        .and_then(|href| base.join(href).ok())
        .map(|url| super::decoded(&url[Position::BeforePath..]).into_owned())
        .ok_or_else(|| SourceError::Other("Missing or invalid link".into()))
}

fn image(
    base: &Url,
    parent: ElementRef<'_>,
    selector: &str,
    key: &str,
) -> Result<Option<String>, SourceError> {
    Ok(parent
        .select(&css(selector)?)
        .next()
        .and_then(|img| img.attr(key))
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map(Into::into))
}

fn document(response: &Response) -> Result<(Html, Url), SourceError> {
    let base = Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok((Html::parse_document(&response.text()), base))
}

pub(crate) fn list(response: &Response) -> Result<MangasPage, SourceError> {
    let (doc, base) = document(response)?;
    let mut mangas = Vec::new();
    for item in doc.select(&css(".manga-vertical")?) {
        let link = required(item, "h3 a")?;
        mangas.push(SManga {
            url: path(&base, link)?,
            title: Some(text(link)),
            thumbnail_url: image(&base, item, "img", "data-src")?,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc
            .select(&css("a.paging_prevnext.next > li:not(.disabled)")?)
            .next()
            .is_some(),
    })
}

fn relative_date(text: &str, now: i64) -> Option<i64> {
    static DATE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(\d+)\s*(秒|分|時間|日|週間|ヶ月|年)前").ok());
    let captures = DATE.as_ref()?.captures(text)?;
    let amount = captures[1].parse::<u32>().ok()?;
    let unit = match &captures[2] {
        "秒" => 1000,
        "分" => 60_000,
        "時間" => 3_600_000,
        "日" => 86_400_000,
        "週間" => 604_800_000,
        unit => {
            let months = if unit == "年" {
                amount.checked_mul(12)?
            } else {
                amount
            };
            let jakarta = FixedOffset::east_opt(7 * 3600)?;
            return Some(
                DateTime::from_timestamp_millis(now)?
                    .with_timezone(&jakarta)
                    .checked_sub_months(Months::new(months))?
                    .timestamp_millis(),
            );
        }
    };
    now.checked_sub(i64::from(amount) * unit)
}

fn description(doc: &Html, title: &str, aliases: &str) -> Result<Option<String>, SourceError> {
    let mut builder = MarkdownDescription::default();
    let heading = css(":scope > h3")?;
    let paragraphs = css("p")?;
    let mut lines = Vec::new();
    for section in doc.select(&css("div:has(> h3)")?) {
        if section
            .select(&heading)
            .any(|heading| text(heading).contains("説明"))
        {
            lines.extend(
                section
                    .select(&paragraphs)
                    .map(text)
                    .filter(|s| !s.is_empty() && !s.ends_with("Raw free")),
            );
        }
    }
    builder.description_text(&lines.join("\n\n"));
    let aliases = aliases
        .split(',')
        .map(str::trim)
        .filter(|alias| *alias != title)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    builder.alt_titles(&aliases, "Alternative Names");
    Ok(builder.build())
}

pub(crate) fn update(
    mut manga: SManga,
    response: &Response,
    now: i64,
) -> Result<MangaUpdate, SourceError> {
    let (doc, base) = document(response)?;
    let info = required(doc.root_element(), "div:has(> div > h1)")?;
    let title = text(required(info, "h1")?);
    let fields = css("div.items-center")?;
    let spans = css("span")?;
    let field = |label: &str| {
        info.select(&fields)
            .find(|row| {
                row.select(&spans)
                    .next()
                    .is_some_and(|span| text(span).starts_with(label))
            })
            .and_then(|row| row.select(&spans).last())
            .map_or_default(text)
    };
    manga.status = match field("状態").as_str() {
        "進行中" => STATUS_ONGOING,
        "完了" => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    };
    let mut seen = std::collections::HashSet::new();
    manga.alt_titles = field("別名")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != title && seen.insert(*s))
        .map(str::to_owned)
        .collect();
    manga.description = description(&doc, &title, &field("別名"))?;
    manga.title = Some(title);
    manga.thumbnail_url = image(&base, info, "img.cover", "src")?;
    manga.initialized = true;
    let mut chapters = Vec::new();
    for link in doc.select(&css("#chapterList a[href]")?) {
        chapters.push(SChapter {
            url: path(&base, link)?,
            name: text(required(link, "span")?),
            date_upload: link
                .select(&spans)
                .last()
                .and_then(|span| relative_date(&text(span), now))
                .unwrap_or_default(),
            ..SChapter::default()
        });
    }
    Ok(MangaUpdate {
        manga,
        chapters,
        related: None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Html, relative_date, text};

    #[test]
    fn preserves_ideographic_spaces() {
        let doc = Html::parse_fragment("龍狼伝　王霸立国編&nbsp;  第二部");
        assert_eq!(text(doc.root_element()), "龍狼伝　王霸立国編 第二部");
    }

    #[test]
    fn structural_breaks_preserve_inline_words() {
        let doc = Html::parse_fragment("<p>First<br>Second</p><div>Thi<b>rd</b></div>Fourth");
        assert_eq!(text(doc.root_element()), "First Second Third Fourth");
    }

    #[test]
    fn month_boundary_uses_jakarta_calendar() {
        let march_first_at_one = 1_772_301_600_000;
        let february_first_at_one = 1_769_882_400_000;
        assert_eq!(
            relative_date("1ヶ月前", march_first_at_one),
            Some(february_first_at_one)
        );
    }

    #[test]
    fn relative_dates_use_calendar_months_and_years() {
        let march = 1_711_843_200_000;
        let february = 1_709_164_800_000;
        assert_eq!(relative_date("1ヶ月前", march), Some(february));
        assert_eq!(relative_date("1年前", february), Some(1_677_542_400_000));
        for (unit, millis) in [
            ("秒", 1_000),
            ("分", 60_000),
            ("時間", 3_600_000),
            ("日", 86_400_000),
            ("週間", 604_800_000),
        ] {
            assert_eq!(
                relative_date(&format!("更新 2 {unit}前"), march),
                Some(march - 2 * millis)
            );
        }
        assert_eq!(relative_date("2026/12/26", march), None);
    }
}

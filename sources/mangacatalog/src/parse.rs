use std::collections::HashSet;

use chrono::{DateTime, Local, NaiveDate, TimeZone};
use ext_common::api::{Page, SChapter, SManga, SourceError};
use ext_common::markdown::MarkdownDescription;
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::html::{abs_url, elements_text, selector, text};
use crate::sites::Quirk;

pub(crate) fn parse_details(
    doc: &Html,
    base: &Url,
    quirks: &[Quirk],
) -> Result<SManga, SourceError> {
    if quirks.contains(&Quirk::TowerOfGodLayout) {
        return Ok(SManga {
            title: Some("Tower of God".to_owned()),
            description: meta_content(doc, "meta[property='og:description']")?,
            thumbnail_url: meta_content(doc, "meta[property='og:image']")?,
            ..SManga::default()
        });
    }
    let one_punch_man = quirks.contains(&Quirk::OnePunchManLayout);
    if one_punch_man || quirks.contains(&Quirk::BerserkLayout) {
        let title = elements_text(doc.select(&selector("h2 > span")?));
        let title = if one_punch_man {
            substring_after(&title, "Manga: ").trim().to_owned()
        } else {
            title
        };
        let covers = selector(".card-img-right")?;
        return Ok(SManga {
            title: Some(title),
            description: Some(elements_text(doc.select(&selector("div.card-body > p")?))),
            thumbnail_url: Some(first_abs_url(base, doc.select(&covers), "src")),
            ..SManga::default()
        });
    }

    if let Some(series) = doc.select(&selector("section.series-overview")?).next() {
        let title = series
            .select(&selector("h1")?)
            .next()
            .map(text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let mut md = MarkdownDescription::default();
        if let Some(desc_el) = series.select(&selector(".series-description")?).next() {
            md.description_html(&desc_el.inner_html(), base.as_str(), false);
        }
        let thumbnail_url = series
            .select(&selector(".series-cover img")?)
            .next()
            .map(|cover| abs_url(base, cover, "src"))
            .filter(|url| !url.is_empty());
        let genres: Vec<String> = series
            .select(&selector(".genre-list a")?)
            .map(text)
            .filter(|g| !g.is_empty())
            .collect();
        let genre = (!genres.is_empty()).then(|| genres.join(", "));
        let status = parse_series_status(series)?;
        return Ok(SManga {
            title: Some(title),
            description: md.build(),
            thumbnail_url,
            genre,
            status,
            ..SManga::default()
        });
    }

    let title = doc
        .select(&selector("div.container > h1")?)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let mut md = MarkdownDescription::default();
    if let Some(info) = doc
        .select(&selector("div.bg-bg-secondary > div.px-6 > div.flex-col")?)
        .next()
        .map(text)
        .filter(|info| !info.is_empty())
    {
        md.description_text(substring_after(&info, "Description"));
    }
    let thumbnail_url = doc
        .select(&selector("div.flex > img")?)
        .next()
        .map(|cover| abs_url(base, cover, "src"))
        .filter(|url| !url.is_empty());
    Ok(SManga {
        title: Some(title),
        description: md.build(),
        thumbnail_url,
        ..SManga::default()
    })
}

fn parse_series_status(series: ElementRef<'_>) -> Result<i32, SourceError> {
    let facts_sel = selector(".series-facts dt")?;
    for dt in series.select(&facts_sel) {
        if text(dt) == "Status" {
            let mut next = dt.next_sibling();
            while let Some(node) = next {
                if let Some(el) = ElementRef::wrap(node) {
                    if el.value().name() == "dd" {
                        return Ok(match text(el).as_str() {
                            "publishing" => 1,
                            "finished" => 2,
                            _ => 0,
                        });
                    }
                    break;
                }
                next = node.next_sibling();
            }
        }
    }
    Ok(0)
}

fn url_without_domain(raw: &str) -> String {
    let Ok(parsed) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let mut out = parsed.path().to_owned();
    if let Some(query) = parsed.query() {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = parsed.fragment() {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

fn meta_content(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    Ok(doc
        .select(&selector(css)?)
        .next()
        .map(|meta| meta.attr("content").unwrap_or_default().to_owned()))
}

fn substring_after<'a>(text: &'a str, delimiter: &str) -> &'a str {
    text.split_once(delimiter).map_or(text, |(_, after)| after)
}

fn first_abs_url<'a>(
    base: &Url,
    elements: impl Iterator<Item = ElementRef<'a>>,
    attr: &str,
) -> String {
    elements
        .map(|element| abs_url(base, element, attr))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    quirks: &[Quirk],
) -> Result<Vec<SChapter>, SourceError> {
    if quirks.contains(&Quirk::TowerOfGodLayout) {
        return Ok(doc
            .select(&selector("a[href*='/manga/tower-of-god-chapter-']")?)
            .map(|element| tower_chapter(base, element))
            .collect());
    }

    let berserk = quirks.contains(&Quirk::BerserkLayout);
    if berserk || quirks.contains(&Quirk::OnePunchManLayout) {
        let links = selector(if berserk { "a.btn-primary" } else { "a" })?;
        let names = selector("td:first-child")?;
        let dates = selector("td:nth-child(2)")?;
        return Ok(doc
            .select(&selector("tbody > tr")?)
            .map(|row| SChapter {
                name: elements_text(row.select(&names)),
                url: url_without_domain(&first_abs_url(base, row.select(&links), "href")),
                date_upload: chapter_date(&elements_text(row.select(&dates))),
                ..SChapter::default()
            })
            .collect());
    }

    let (rows, links, subtitles) = if quirks.contains(&Quirk::AttackOnTitanChapters) {
        ("div.w-full div.grid div.col-span-4", "a", "div.text-xs")
    } else {
        (
            "div.w-full > div.bg-bg-secondary > div.grid, #chapter-entries li[data-chapter-entry] > a",
            ".col-span-4 > a",
            ".text-xs:not(a)",
        )
    };
    let links = selector(links)?;
    let subtitles = selector(subtitles)?;
    let row_copy = selector(".chapter-row-copy")?;
    let time_sel = selector("time")?;
    doc.select(&selector(rows)?)
        .map(|row| grid_chapter(row, base, &links, &subtitles, &row_copy, &time_sel))
        .collect()
}

fn grid_chapter(
    row: ElementRef<'_>,
    base: &Url,
    links: &Selector,
    subtitles: &Selector,
    row_copy: &Selector,
    time_sel: &Selector,
) -> Result<SChapter, SourceError> {
    if row.value().attr("href").is_some() {
        let name = row
            .select(row_copy)
            .next()
            .map(text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let date_upload = row
            .select(time_sel)
            .next()
            .and_then(|el| el.value().attr("datetime"))
            .and_then(|dt| DateTime::parse_from_rfc3339(dt).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        return Ok(SChapter {
            name,
            url: url_without_domain(&abs_url(base, row, "href")),
            date_upload,
            ..SChapter::default()
        });
    }
    let link = row
        .select(links)
        .next()
        .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
    let mut name = text(link);
    if let Some(subtitle) = row
        .select(subtitles)
        .next()
        .map(text)
        .filter(|text| !text.is_empty())
    {
        name.push_str(" - ");
        name.push_str(&subtitle);
    }
    Ok(SChapter {
        name,
        url: url_without_domain(&abs_url(base, link, "href")),
        ..SChapter::default()
    })
}

fn tower_chapter(base: &Url, element: ElementRef<'_>) -> SChapter {
    let url = abs_url(base, element, "href");
    let number = url
        .split("chapter-")
        .skip(1)
        .find_map(|suffix| {
            let end = suffix
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(suffix.len());
            (end > 0).then_some(&suffix[..end])
        })
        .unwrap_or("0");
    SChapter {
        name: format!("Chapter {number}"),
        chapter_number: number.parse().unwrap_or(0.0),
        url,
        ..SChapter::default()
    }
}

fn chapter_date(text: &str) -> i64 {
    parse_date(text)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|time| Local.from_local_datetime(&time).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_date(text: &str) -> Option<NaiveDate> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (month, rest) = text.split_once(' ')?;
    let month = MONTHS.iter().position(|name| *name == month)? + 1;
    let (day, year) = rest.split_once(", ")?;
    let year: i32 = year.parse().ok()?;
    let day: u32 = day.parse().ok()?;
    if !(1..=31).contains(&day) || year < 1 {
        return None;
    }
    let month = u32::try_from(month).ok()?;
    (28.min(day)..=day)
        .rev()
        .find_map(|day| NaiveDate::from_ymd_opt(year, month, day))
}

pub(crate) fn parse_pages(
    doc: &Html,
    base: &Url,
    quirks: &[Quirk],
) -> Result<Vec<Page>, SourceError> {
    let tower = quirks.contains(&Quirk::TowerOfGodLayout);
    let berserk = quirks.contains(&Quirk::BerserkLayout);
    let css = if tower {
        "img[src*='blogger.googleusercontent.com'], img[src*='bp.blogspot.com']"
    } else if berserk {
        "div.pages img.pages__img"
    } else {
        "img.js-page:not(noscript img), img.pages__img, figure.page-slot > img"
    };

    let mut seen = HashSet::new();
    Ok(doc
        .select(&selector(css)?)
        .map(|img| {
            if tower || berserk {
                return abs_url(base, img, "src");
            }
            let lazy = abs_url(base, img, "data-src");
            if lazy.is_empty() {
                abs_url(base, img, "src")
            } else {
                lazy
            }
        })
        .filter(|url| !tower || (!url.is_empty() && seen.insert(url.clone())))
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_dates_match_the_jvm_formatter() {
        assert_eq!(
            parse_date("Jan 2, 2026"),
            NaiveDate::from_ymd_opt(2026, 1, 2)
        );
        assert_eq!(
            parse_date("Feb 31, 2026"),
            NaiveDate::from_ymd_opt(2026, 2, 28)
        );
        assert_eq!(parse_date("jan 2, 2026"), None);
        assert_eq!(parse_date("Jan 32, 2026"), None);
        assert_eq!(chapter_date(""), 0);
    }

    #[test]
    fn attack_on_titan_only_uses_div_subtitles() {
        let base = Url::parse("https://example.com/").unwrap();
        let doc = Html::parse_fragment(
            "<div class='w-full'><div class='grid'><div class='col-span-4'>
                <a href='/chapter/1/'>Chapter 1</a><span class='text-xs'>Other text</span>
                <div class='text-xs'>Subtitle</div>
             </div></div></div>",
        );
        let chapters = parse_chapters(&doc, &base, &[Quirk::AttackOnTitanChapters]).unwrap();
        assert_eq!(chapters.first().unwrap().name, "Chapter 1 - Subtitle");
        assert_eq!(chapters.first().unwrap().url, "/chapter/1/");
    }

    #[test]
    fn one_punch_man_uses_the_first_table_link_and_strips_the_title_prefix() {
        let base = Url::parse("https://example.com/").unwrap();
        let doc = Html::parse_document(
            "<h2><span>Manga: Title</span></h2>
             <table><tr><td>Chapter 1</td><td>Jan 2, 2026</td>
             <td><a href='/first/'>Read</a><a class='btn-primary' href='/second/'>Read</a></td>
             </tr></table>",
        );
        let quirks = &[Quirk::OnePunchManLayout];
        let details = parse_details(&doc, &base, quirks).unwrap();
        assert_eq!(details.title.as_deref(), Some("Title"));
        let chapters = parse_chapters(&doc, &base, quirks).unwrap();
        assert_eq!(chapters.first().unwrap().url, "/first/");
        assert_eq!(chapters.first().unwrap().name, "Chapter 1");
        assert_ne!(chapters.first().unwrap().date_upload, 0);
    }

    #[test]
    fn tower_images_are_unique_and_chapter_numbers_come_from_links() {
        let base = Url::parse("https://example.com/").unwrap();
        let doc = Html::parse_fragment(
            "<a href='/manga/tower-of-god-chapter-096/'>Other title</a>
             <img src='https://1.bp.blogspot.com/a.png'>
             <img src='https://1.bp.blogspot.com/a.png'>
             <img src='https://blogger.googleusercontent.com/b.png'>",
        );
        let quirks = &[Quirk::TowerOfGodLayout];
        let chapters = parse_chapters(&doc, &base, quirks).unwrap();
        assert_eq!(chapters.first().unwrap().name, "Chapter 096");
        assert!((chapters.first().unwrap().chapter_number - 96.0).abs() < f32::EPSILON);
        let pages = parse_pages(&doc, &base, quirks).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages.get(1).unwrap().index, 1);
    }
}

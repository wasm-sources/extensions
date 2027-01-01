use chrono::Months;
use ext_common::api::{MangasPage, SChapter, SManga, SourceError};
use scraper::{Element, ElementRef, Html, Node, Selector};
use serde_json::Map;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn resolve_href(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.is_empty() {
        return String::new();
    }
    if let Some(rest) = href.strip_prefix("//") {
        let scheme = base.split("://").next().unwrap_or("https");
        return format!("{scheme}://{rest}");
    }
    if href.contains("://") {
        return href.to_owned();
    }
    if href.starts_with('/') {
        if let Some(scheme_end) = base.find("://") {
            let rest = &base[scheme_end + 3..];
            let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            return format!("{}{href}", &base[..scheme_end + 3 + host_end]);
        }
        return href.to_owned();
    }
    let without_fragment = base.split('#').next().unwrap_or(base);
    if href.starts_with('?') {
        let path = without_fragment
            .split('?')
            .next()
            .unwrap_or(without_fragment);
        return format!("{path}{href}");
    }
    let guard = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let head = match guard.rfind('/') {
        Some(index) => &guard[..=index],
        None => guard,
    };
    format!("{head}{href}")
}

pub(crate) fn abs_url(base: &str, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_href(base, value),
        _ => String::new(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    let Some((_, rest)) = raw_url.split_once("://") else {
        return raw_url.to_owned();
    };
    match rest.find('/') {
        Some(index) => rest[index..].to_owned(),
        None => "/".to_owned(),
    }
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> String {
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&selector).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
    {
        return resolve_href(response_url, href);
    }
    response_url.to_owned()
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    Ok(doc.select(&parse_selector("a[rel=next]")?).next().is_some())
}

pub(crate) fn parse_mangas(doc: &Html, base: &str) -> Result<MangasPage, SourceError> {
    let link_selector = parse_selector("[data-more-list=wl] > a")?;
    let title_selector = parse_selector("span.line-clamp-2")?;
    let image_selector = parse_selector("img")?;

    let mut mangas = Vec::new();
    for link in doc.select(&link_selector) {
        let title = link
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .or_else(|| link.attr("title").map(str::to_owned));
        let thumbnail_url = link
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title,
            thumbnail_url,
            ..SManga::default()
        });
    }

    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

pub(crate) fn parse_latest(doc: &Html, base: &str) -> Result<MangasPage, SourceError> {
    let article_selector = parse_selector("article")?;
    let link_selector = parse_selector("h3 a")?;
    let image_selector = parse_selector("img")?;

    let mut mangas = Vec::new();
    for article in doc.select(&article_selector) {
        let Some(link) = article.select(&link_selector).next() else {
            continue;
        };
        let thumbnail_url = article
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url,
            ..SManga::default()
        });
    }

    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

fn following_dd<'a>(doc: &'a Html, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let term_selector = parse_selector("dt")?;
    let Some(term) = doc
        .select(&term_selector)
        .find(|term| own_text(*term).contains(label))
    else {
        return Ok(None);
    };
    Ok(term
        .next_sibling_element()
        .filter(|next| next.value().name() == "dd"))
}

pub(crate) fn parse_details(doc: &Html, base: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector("h1#wt-title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;

    let author = following_dd(doc, "Yazar")?.map(jsoup_text);
    let status_text = following_dd(doc, "Durum")?.map(jsoup_text);
    let status = status_text.map_or(0, |text| {
        let lower = text.to_lowercase();
        if ["ongoing", "devam ediyor", "güncel"].contains(&lower.as_str()) {
            1
        } else if ["complete", "tamamlandı", "bitti"].contains(&lower.as_str()) {
            2
        } else {
            0
        }
    });

    let genre_selector = parse_selector(r#"a.badge[href^="/tur/"]"#)?;
    let genres = doc
        .select(&genre_selector)
        .map(jsoup_text)
        .collect::<Vec<_>>();
    let genre = if genres.is_empty() {
        None
    } else {
        Some(genres.join(", "))
    };

    let description = doc
        .select(&parse_selector("#wtiDesc")?)
        .next()
        .map(jsoup_text);
    let thumbnail_url = doc
        .select(&parse_selector("meta[property=\"og:image\"]")?)
        .next()
        .map(|meta| abs_url(base, meta, "content"));

    Ok(SManga {
        title: Some(jsoup_text(title)),
        author: author.clone(),
        artist: author,
        genre,
        status,
        description,
        thumbnail_url,
        ..SManga::default()
    })
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &str,
    now: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = parse_selector("#chapters > li.wt-ch")?;
    let link_selector = parse_selector("a")?;
    let title_selector = parse_selector(".wt-ch-n")?;
    let meta_selector = parse_selector(".wt-ch-m")?;
    let chip_selector = parse_selector("a.fs-chip")?;

    let mut chapters = Vec::new();
    for row in doc.select(&row_selector) {
        let number = row.attr("data-chapter").unwrap_or_default().to_owned();
        let link = row
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let mut name = format!("Bölüm {number}");
        if let Some(title) = row.select(&title_selector).next().map(jsoup_text)
            && !title.is_empty()
        {
            name.push_str(" - ");
            name.push_str(&title);
        }
        let chapter_number = number.parse::<f32>().unwrap_or(-1.0);
        let meta = row.select(&meta_selector).next();
        let scanlator = meta
            .map(|meta| {
                meta.select(&chip_selector)
                    .map(jsoup_text)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|value| !value.is_empty());
        let date_upload = meta.map_or(0, |meta| {
            let text = own_text(meta);
            let head = text.split_once('·').map_or(text.as_str(), |(head, _)| head);
            parse_relative_date(head, now)
        });
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            chapter_number,
            scanlator,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn months_before(now_ms: i64, months: u32) -> i64 {
    let Some(moment) = chrono::DateTime::from_timestamp_millis(now_ms) else {
        return now_ms;
    };
    moment
        .naive_utc()
        .checked_sub_months(Months::new(months))
        .map_or(now_ms, |shifted| shifted.and_utc().timestamp_millis())
}

pub(crate) fn parse_relative_date(text: &str, now: i64) -> i64 {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let Ok(number) = digits.parse::<i64>() else {
        return 0;
    };
    if text.contains("yıl") {
        months_before(now, u32::try_from(number.saturating_mul(12)).unwrap_or(0))
    } else if text.contains("ay") {
        months_before(now, u32::try_from(number).unwrap_or(0))
    } else if text.contains("hafta") {
        now - number * 7 * 86_400_000
    } else if text.contains("gün") {
        now - number * 86_400_000
    } else if text.contains("saat") {
        now - number * 3_600_000
    } else if text.contains("dakika") {
        now - number * 60_000
    } else if text.contains("saniye") {
        now - number * 1_000
    } else {
        0
    }
}

pub(crate) fn parse_pages(doc: &Html, base: &str) -> Result<Vec<String>, SourceError> {
    if doc
        .select(&parse_selector("*")?)
        .any(|element| own_text(element).contains("Üyelere Özel"))
    {
        return Err(SourceError::Other(
            "Bu bölüm üyelere özeldir. Okumak için WebView üzerinden giriş yapın".to_owned(),
        ));
    }
    let image_selector = parse_selector("#images img.reader-img")?;
    Ok(doc
        .select(&image_selector)
        .map(|image| {
            let url = abs_url(base, image, "data-src");
            if url.is_empty() {
                abs_url(base, image, "src")
            } else {
                url
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        chrono::NaiveDate::parse_from_str(text, "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_hms_opt(23, 11, 37)
            .unwrap()
            .and_utc()
            .timestamp_millis()
    }

    #[test]
    fn relative_dates_follow_the_turkish_units() {
        let now = at("2026-12-07T00:00:00");
        assert_eq!(
            parse_relative_date("4 yıl önce", now),
            at("2022-12-07T00:00:00")
        );
        assert_eq!(
            parse_relative_date("3 ay önce", now),
            at("2026-09-07T00:00:00")
        );
        assert_eq!(
            parse_relative_date("2 hafta önce", now),
            now - 14 * 86_400_000
        );
        assert_eq!(parse_relative_date("5 gün önce", now), now - 5 * 86_400_000);
        assert_eq!(parse_relative_date("6 saat önce", now), now - 6 * 3_600_000);
        assert_eq!(parse_relative_date("7 dakika önce", now), now - 7 * 60_000);
        assert_eq!(parse_relative_date("8 saniye önce", now), now - 8_000);
        assert_eq!(parse_relative_date("dün", now), 0);
    }

    #[test]
    fn details_read_the_fact_pairs() {
        let doc = Html::parse_fragment(
            "<dt>Yazar</dt><dd>Neck Pillow</dd><dt>Durum</dt><dd>Tamamlandı</dd>",
        );
        assert_eq!(
            following_dd(&doc, "Yazar").unwrap().map(jsoup_text),
            Some("Neck Pillow".to_owned())
        );
    }
}

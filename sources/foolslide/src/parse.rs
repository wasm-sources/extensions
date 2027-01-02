use std::sync::LazyLock;

use ext_common::api::{ChapterStats, MangaStats, MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::metadata::chapter_number_string;
use regex::Regex;
use scraper::{Html, Node};
use serde_json::Value;
use url::Url;

use crate::date::chapter_date;
use crate::html::{own_text, required, resolve, resolve_encoded, selector, strip_domain, text};
use crate::sites::{Quirk, Site};

static CHAPTER_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/([0-9]+(?:\.[0-9]+)?)/(?:[0-9]+/)?$").ok());
static CHAPTER_PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/read/[^/]+/[^/]+/(\d+)/(\d+)/(?:(\d+)/)?").ok());
static VIEWS_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:Readings|Lecturas): (\d+)").ok());

fn view_count(text: &str) -> Option<i64> {
    VIEWS_REGEX
        .as_ref()?
        .captures(text)?
        .get(1)?
        .as_str()
        .parse::<i64>()
        .ok()
}

pub(crate) fn listing(
    doc: &Html,
    base: &Url,
    groups: &str,
    next: Option<&str>,
    covers: bool,
) -> Result<MangasPage, SourceError> {
    let groups = selector(groups)?;
    let title = selector("a[title]")?;
    let image = selector("img")?;
    let mangas = doc
        .select(&groups)
        .map(|group| {
            let link = required(group, &title)?;
            let thumbnail_url = if covers {
                group.select(&image).next().map(|img| {
                    resolve(base, img.attr("src").unwrap_or_default()).replace("/thumb_", "/")
                })
            } else {
                None
            };
            Ok(SManga {
                url: strip_domain(link.attr("href").unwrap_or_default()),
                title: Some(text(link)),
                thumbnail_url,
                ..SManga::default()
            })
        })
        .collect::<Result<Vec<_>, SourceError>>()?;
    let has_next_page = next
        .map(selector)
        .transpose()?
        .is_some_and(|next| doc.select(&next).next().is_some());
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn directory_dates(doc: &Html, site: &Site, now: i64) -> Result<Vec<i64>, SourceError> {
    let groups = selector(&site.popular_selector)?;
    let release = selector("div.element div.meta_r")?;
    Ok(doc
        .select(&groups)
        .map(|group| {
            group
                .select(&release)
                .next()
                .map_or(0, |date| chapter_date(&text(date), now))
        })
        .collect())
}

pub(crate) fn details(doc: &Html, site: &Site) -> Result<SManga, SourceError> {
    let title_sel = selector("title")?;
    let title = doc.select(&title_sel).next().map(|el| {
        let raw = text(el);
        raw.rsplit_once(" :: ")
            .map_or_else(|| raw.clone(), |(before, _)| before.to_owned())
    });
    let mut details = SManga {
        title,
        initialized: true,
        ..SManga::default()
    };
    let info = selector(&site.manga_details_info_selector)?;
    if let Some(info) = doc.select(&info).next() {
        let labels = selector("b")?;
        for label in info.select(&labels) {
            let key = text(label).to_lowercase();
            let value = label
                .next_sibling()
                .and_then(|node| match node.value() {
                    Node::Text(value) => Some(value.trim()),
                    Node::Document
                    | Node::Fragment
                    | Node::Doctype(_)
                    | Node::Comment(_)
                    | Node::Element(_)
                    | Node::ProcessingInstruction(_) => None,
                })
                .unwrap_or_default();
            let value = value.strip_prefix(':').unwrap_or(value).trim();
            if value.is_empty() {
                continue;
            }
            if key.contains("author") || key.contains("autore") {
                details.author = Some(value.to_owned());
            } else if key.contains("artist") {
                details.artist = Some(value.to_owned());
            } else if ["synopsis", "description", "trama"]
                .iter()
                .any(|label| key.contains(label))
                || (!site.quirks.contains(&Quirk::SpanishDescription)
                    && key.contains("descripción"))
            {
                details.description = Some(value.to_owned());
            }
        }
        details.stats = MangaStats {
            views: view_count(&text(info)),
            ..MangaStats::default()
        };
    }
    if details.description.is_none() && site.quirks.contains(&Quirk::SpanishDescription) {
        let labels = selector("div.info li > b")?;
        details.description = doc
            .select(&labels)
            .find(|&label| own_text(label) == "Descripción")
            .and_then(|label| label.parent().and_then(scraper::ElementRef::wrap))
            .map(|item| {
                let value = own_text(item);
                value.strip_prefix(':').unwrap_or(&value).trim().to_owned()
            })
            .filter(|value| !value.is_empty());
    }
    Ok(details)
}

pub(crate) enum Cover {
    Image(String),
    Chapter(String),
    Missing,
}

pub(crate) fn cover(doc: &Html, base: &Url, site: &Site) -> Result<Cover, SourceError> {
    let image = selector("div.thumbnail img, table.thumb img")?;
    if let Some(image) = doc.select(&image).next() {
        return Ok(Cover::Image(resolve(
            base,
            image.attr("src").unwrap_or_default(),
        )));
    }
    let chapter = selector(&site.chapter_list_selector)?;
    let link = selector(&site.chapter_url_selector)?;
    Ok(doc
        .select(&chapter)
        .next_back()
        .map_or(Cover::Missing, |chapter| {
            let href = chapter
                .select(&link)
                .find_map(|link| link.attr("href"))
                .unwrap_or_default();
            Cover::Chapter(resolve(base, href))
        }))
}

pub(crate) fn chapters(doc: &Html, site: &Site, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let rows = selector(&site.chapter_list_selector)?;
    let links = selector(&site.chapter_url_selector)?;
    let dates = selector(&site.chapter_date_selector)?;
    let anchors = selector("a")?;
    doc.select(&rows)
        .map(|row| {
            let link = required(row, &links)?;
            let date = required(row, &dates)?;
            let url = strip_domain(link.attr("href").unwrap_or_default());
            let (volume, parsed_number) = CHAPTER_PATH
                .as_ref()
                .and_then(|regex| regex.captures(&url))
                .map_or((None, None), |captures| {
                    let volume = captures
                        .get(1)
                        .and_then(|m| m.as_str().parse::<i32>().ok())
                        .filter(|&v| v > 0)
                        .map(|v| v.to_string());
                    let parsed = captures.get(2).and_then(|major| {
                        let minor = captures.get(3).map_or("0", |m| m.as_str());
                        format!("{}.{minor}", major.as_str())
                            .parse::<f64>()
                            .ok()
                            .filter(|&n| n > 0.0)
                    });
                    (volume, parsed)
                });
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "SChapter.chapter_number is f32"
            )]
            let chapter_number = parsed_number.map_or(-1.0, |n| n as f32);
            let number = parsed_number.map(chapter_number_string);
            let scanlators = date
                .select(&anchors)
                .map(text)
                .filter(|name| !name.is_empty())
                .collect();
            let mut chapter = SChapter {
                name: text(link),
                date_upload: chapter_date(&text(date), now),
                url,
                chapter_number,
                volume,
                number,
                scanlators,
                stats: ChapterStats {
                    views: view_count(&text(row)),
                    likes: None,
                },
                ..SChapter::default()
            };
            if site.quirks.contains(&Quirk::ChapterNumberFromUrl)
                && let Some(number) = CHAPTER_NUMBER
                    .as_ref()
                    .and_then(|regex| regex.captures(&chapter.url))
                    .and_then(|captures| captures.get(1))
                    .and_then(|number| number.as_str().parse().ok())
            {
                chapter.chapter_number = number;
            }
            Ok(chapter)
        })
        .collect()
}

pub(crate) fn pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let document = doc.html();
    let data = document
        .split_once("var pages = ")
        .map_or(document.as_str(), |(_, data)| data);
    let json = data.split_once(';').map_or(data, |(json, _)| json);
    let entries: Vec<Value> = serde_json::from_str(json)
        .map_err(|error| SourceError::Other(format!("invalid pages JSON: {error}")))?;
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let url = match entry.get("url") {
                Some(Value::String(url)) => url.clone(),
                Some(value) if !value.is_array() && !value.is_object() => value.to_string(),
                _ => return Err(SourceError::Other("missing page URL".to_owned())),
            };
            let index =
                i32::try_from(index).map_err(|error| SourceError::Other(error.to_string()))?;
            Ok(Page {
                index,
                url: String::new(),
                image_url: Some(resolve_encoded(base, &url)),
                music_key: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::site;

    #[test]
    fn page_urls_preserve_raw_and_encoded_spaces() {
        let doc = Html::parse_document(
            r#"<base href="/reader/"><script>
            var pages = [{"url":"../a b%20c.png"},{"url":"https://images.invalid/a b.png"}];
            </script>"#,
        );
        let base = crate::html::doc_base(&doc, "https://example.invalid/chapter/").unwrap();
        let pages = pages(&doc, &base).unwrap();
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://example.invalid/a%20b%20c.png")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://images.invalid/a%20b.png")
        );
    }

    #[test]
    fn spanish_description_uses_the_label_and_own_text() {
        let doc = Html::parse_document(
            "<div class=info><ul><li><b>Descripción</b>: First <i>ignored</i> second</li></ul></div>",
        );
        let details = details(&doc, &site("seinagi").unwrap()).unwrap();
        assert_eq!(details.description.as_deref(), Some("First second"));
    }

    #[test]
    fn juin_chapter_number_matches_the_first_possible_tail() {
        let doc = Html::parse_document(
            r#"<div class="group_comic"><div class="element"><a title="chapter"
            href="/read/story/it/1/2/">Part Two</a><div class="meta_r">today</div></div></div>"#,
        );
        let chapters = chapters(&doc, &site("juinjutsuteamreader").unwrap(), 0).unwrap();
        assert!((chapters.first().unwrap().chapter_number - 1.0).abs() < f32::EPSILON);
    }
}

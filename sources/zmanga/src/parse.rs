use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::metadata::comic_type_language;
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::date::parse_date;
use crate::html::{
    abs_url, elements_abs_url, elements_attr, elements_text, jsoup_text, own_text, parse_selector,
    resolve_url, strip_domain,
};
use crate::sites::{Quirk, Site};

pub(crate) fn parse_manga_list(
    doc: &Html,
    base: &Url,
    shiro: bool,
) -> Result<MangasPage, SourceError> {
    let (item, link, title, image) = if shiro {
        (
            "div.flexbox4-item",
            ".flexbox4-side .title a",
            ".flexbox4-side .title a",
            ".flexbox4-thumb img",
        )
    } else {
        (
            "div.flexbox2-item",
            "div.flexbox2-content a",
            "div.flexbox2-title > span",
            "img",
        )
    };
    let item_sel = parse_selector(item)?;
    let link_sel = parse_selector(link)?;
    let title_sel = parse_selector(title)?;
    let img_sel = parse_selector(image)?;
    let next_sel = parse_selector("div.pagination .next")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let heading = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&elements_abs_url(base, item.select(&link_sel), "href")),
            title: Some(jsoup_text(heading)),
            thumbnail_url: Some(elements_abs_url(base, item.select(&img_sel), "src"))
                .filter(|s| !shiro || !s.is_empty()),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_ranker_popular(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let link_sel = parse_selector("div.popular div.flexbox-item > a")?;
    let title_sel = parse_selector(".flexbox-title")?;
    let img_sel = parse_selector("img")?;
    let mut mangas = Vec::new();
    for link in doc.select(&link_sel) {
        let heading = link
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing popular manga title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(heading)),
            thumbnail_url: link
                .select(&img_sel)
                .next()
                .and_then(|img| ranker_cover(base, img)),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_ranker_latest(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("div.flexbox4-item")?;
    let link_sel = parse_selector(".flexbox4-side .title a")?;
    let img_sel = parse_selector(".flexbox4-thumb img")?;
    let next_sel = parse_selector("div.pagination .next")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing latest manga link".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url: item
                .select(&img_sel)
                .next()
                .and_then(|img| ranker_cover(base, img)),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_ranker_search(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("div.flexbox2-item")?;
    let link_sel = parse_selector("div.flexbox2-content a")?;
    let title_sel = parse_selector("div.flexbox2-title > span")?;
    let img_sel = parse_selector("img")?;
    let next_sel = parse_selector("div.pagination .next")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing search manga link".to_owned()))?;
        let heading = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing search manga title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(heading)),
            thumbnail_url: item
                .select(&img_sel)
                .next()
                .and_then(|img| ranker_cover(base, img)),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let thumb_sel = parse_selector("div.series-thumb img")?;
    let thumb_url = elements_attr(doc.select(&thumb_sel), "data-lazy-src")
        .filter(|value| !value.trim().is_empty())
        .map_or_else(
            || elements_abs_url(base, doc.select(&thumb_sel), "src"),
            str::to_owned,
        );
    let author = info_list_spans(doc, "author")?;
    let artist = info_list_spans(doc, "artist")?;
    let status_sel = parse_selector(".series-infoz .status")?;
    let status = parse_status(doc.select(&status_sel).next().map(own_text).as_deref());
    let synops_sel = parse_selector("div.series-synops")?;
    let description = elements_text(doc.select(&synops_sel));
    let genre_sel = parse_selector("div.series-genres a")?;
    let mut genres: Vec<String> = doc
        .select(&genre_sel)
        .map(jsoup_text)
        .filter(|g| !g.is_empty())
        .collect();
    let type_sel = parse_selector("div.block span.type")?;
    let mut original_language = None;
    if let Some(series_type) = doc.select(&type_sel).next().map(own_text) {
        original_language = comic_type_language(&series_type).map(str::to_owned);
        if !series_type.is_empty()
            && series_type != "-"
            && !genres.iter().any(|g| g.eq_ignore_ascii_case(&series_type))
        {
            genres.push(series_type);
        }
    }
    let alt_sel = parse_selector(".series-title span")?;
    let alt_name = doc
        .select(&alt_sel)
        .next()
        .map(own_text)
        .filter(|name| !name.is_empty());
    let alt_titles: Vec<String> = alt_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .into_iter()
        .collect();
    Ok(SManga {
        url: String::new(),
        title: Some(String::new()),
        artist: Some(artist),
        author: Some(author),
        description: Some(description),
        alt_titles,
        genre: None,
        genres,
        original_language,
        status,
        thumbnail_url: Some(thumb_url),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn info_list_spans(doc: &Html, needle_lower: &str) -> Result<String, SourceError> {
    let li_sel = parse_selector(".series-infolist li")?;
    let span_sel = parse_selector("span")?;
    let mut parts = Vec::new();
    for li in doc.select(&li_sel) {
        if jsoup_text(li).to_lowercase().contains(needle_lower) {
            for span in li.select(&span_sel) {
                let text = jsoup_text(span);
                if !text.is_empty() {
                    parts.push(text);
                }
            }
        }
    }
    Ok(parts.join(" "))
}

pub(crate) fn shiro_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let first = |selector: &str| -> Result<Option<String>, SourceError> {
        Ok(doc
            .select(&parse_selector(selector)?)
            .next()
            .map(jsoup_text))
    };
    let meta = |label: &str| -> Result<Option<String>, SourceError> {
        let bold = parse_selector("b")?;
        let span = parse_selector("span")?;
        Ok(doc
            .select(&parse_selector(".series-meta-item")?)
            .find(|item| item.select(&bold).any(|b| jsoup_text(b).contains(label)))
            .and_then(|el| el.select(&span).next())
            .map(jsoup_text))
    };
    let mut seen = std::collections::HashSet::new();
    let genres: Vec<String> = doc
        .select(&parse_selector(".series-genres a")?)
        .map(jsoup_text)
        .chain(first(".series-badges .type")?)
        .filter(|s| !s.is_empty() && seen.insert(s.to_lowercase()))
        .collect();
    let description = first(".series-synopsis p")?.unwrap_or_default();
    let alt_titles: Vec<String> = first(".series-native-title")?
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    Ok(SManga {
        title: Some(
            first(".series-main-title")?
                .ok_or_else(|| SourceError::Other("missing manga title".into()))?,
        ),
        thumbnail_url: doc
            .select(&parse_selector(".series-cover-card img")?)
            .next()
            .map(|e| abs_url(base, e, "src")),
        author: meta("Author")?,
        artist: meta("Artist")?,
        status: parse_status(first(".series-badges .status")?.as_deref()),
        description: Some(description),
        alt_titles,
        genre: None,
        genres,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_status(status: Option<&str>) -> i32 {
    let Some(lower) = status.map(str::to_lowercase) else {
        return 0;
    };
    if lower.contains("ongoing") {
        1
    } else if lower.contains("completed") {
        2
    } else {
        0
    }
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    config: &Site,
    now: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let shiro = config.has_quirk(Quirk::ShiroDoujin);
    let chapter_sel = parse_selector(if shiro {
        "ul[data-chapter-list] li a:not(.series-download)"
    } else {
        "ul.series-chapterlist div.flexch-infoz a"
    })?;
    let span_sel = parse_selector(if shiro { "strong" } else { "span" })?;
    let date_sel = parse_selector(if shiro { "span" } else { "span.date" })?;
    let thai = config.has_quirk(Quirk::ThaiMonths);
    let harem = config.has_quirk(Quirk::HaremManga);
    let mut chapters = Vec::new();
    for el in doc.select(&chapter_sel) {
        let name_el = el
            .select(&span_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter name span".to_owned()))?;
        let date_text = elements_text(el.select(&date_sel));
        let name = if shiro {
            jsoup_text(name_el)
        } else {
            own_text(name_el)
        };
        let (chapter_number, number) = if harem {
            parse_trailing_number(&name)
        } else {
            (-1.0, Some("nan".to_owned()))
        };
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, el, "href")),
            name,
            chapter_number,
            date_upload: if shiro {
                crate::date::relative(&date_text, now).unwrap_or_default()
            } else {
                parse_date(&date_text, &config.date_format, &config.date_locale, thai)
            },
            number,
            ..SChapter::default()
        });
    }
    if harem
        && let (Some(first), Some(last)) = (chapters.first(), chapters.last())
        && let (Some(f), Some(l)) = (
            first
                .number
                .as_deref()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite()),
            last.number
                .as_deref()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite()),
        )
        && f < l
    {
        chapters.reverse();
    }
    Ok(chapters)
}

pub(crate) fn parse_pages(doc: &Html, base: &Url, config: &Site) -> Result<Vec<Page>, SourceError> {
    if config.has_quirk(Quirk::DataSrcPages) {
        let sel = parse_selector("div.reader-area img[data-src]")?;
        return Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(base, img, "data-src")),
                music_key: None,
            })
            .collect());
    }
    if config.has_quirk(Quirk::CanvasPages) {
        let sel = parse_selector(".reader-area-main img, .reader-area-main canvas")?;
        return Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, el)| {
                let attr = if el.value().name() == "canvas" {
                    "data-url"
                } else {
                    "src"
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(abs_url(base, el, attr)),
                    music_key: None,
                }
            })
            .collect());
    }
    let sel = parse_selector("div.reader-area img")?;
    let mut pages = Vec::new();
    for img in doc.select(&sel) {
        if has_noscript_ancestor(img) {
            continue;
        }
        let raw = img
            .attr("data-lazy-src")
            .filter(|value| !value.trim().is_empty())
            .or_else(|| img.attr("src"))
            .unwrap_or("");
        let cleaned = raw.replace('\\', "");
        let resolved = resolve_url(base, &cleaned);
        pages.push(Page {
            index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(resolved),
            music_key: None,
        });
    }
    Ok(pages)
}

fn has_noscript_ancestor(el: ElementRef<'_>) -> bool {
    el.ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| ancestor.value().name() == "noscript")
}

pub(crate) fn parse_genres(doc: &Html, shiro: bool) -> Result<Vec<(String, String)>, SourceError> {
    let sel = parse_selector(if shiro {
        ".advanced-genre-options input[name='genre[]']"
    } else {
        "div.custom-checkbox input[name='genre[]']"
    })?;
    let mut genres = Vec::new();
    for input in doc.select(&sel) {
        let id = input.attr("value").unwrap_or("").to_owned();
        if shiro && id.is_empty() {
            continue;
        }
        let name = input
            .next_siblings()
            .find_map(ElementRef::wrap)
            .map_or_else(
                || {
                    if shiro {
                        id.clone()
                    } else {
                        input.attr("id").unwrap_or("").to_owned()
                    }
                },
                jsoup_text,
            );
        genres.push((id, name));
    }
    Ok(genres)
}

pub(crate) fn ranker_cover(base: &Url, img: ElementRef<'_>) -> Option<String> {
    let src = abs_url(base, img, "src");
    if src.ends_with("/no-image.jpg") {
        return None;
    }
    let unwrapped = strip_photon_prefix(&src);
    let before_query = unwrapped.split('?').next().unwrap_or(&unwrapped);
    Some(before_query.to_owned())
}

fn strip_photon_prefix(url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    if let Some(after_scheme) = rest
        && let Some(after_i) = after_scheme.strip_prefix('i')
        && let Some(first) = after_i.as_bytes().first()
        && first.is_ascii_digit()
        && let Some(tail) = after_i.get(1..).and_then(|s| s.strip_prefix(".wp.com/"))
    {
        return format!("https://{tail}");
    }
    url.to_owned()
}

fn parse_trailing_number(name: &str) -> (f32, Option<String>) {
    let tail = name.rsplit_once(' ').map_or(name, |(_, rest)| rest);
    match tail.parse::<f64>() {
        Ok(value) if value.is_finite() => {
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "chapter_number is f32 in protocol"
            )]
            let legacy = value as f32;
            (legacy, Some(format!("{value}")))
        }
        _ => (-1.0, Some("nan".to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites;

    #[test]
    fn skips_noscript_images_and_strips_backslashes_in_pages() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="reader-area">
              <noscript><img src="https://cdn.example/skip.jpg"></noscript>
              <img data-lazy-src="https:\/\/cdn.example\/1.jpg" src="https://cdn.example/placeholder.gif">
              <img src="/img/2.jpg">
            </div>
            "#,
        );
        let base = Url::parse("https://www.maid.my.id/ch-1/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let site = sites::site("maidmanga").map_err(SourceError::Other)?;
        let pages = parse_pages(&doc, &base, &site)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://cdn.example/1.jpg")
        );
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://www.maid.my.id/img/2.jpg")
        );
        Ok(())
    }

    #[test]
    fn parses_canvas_and_data_src_page_quirks() -> Result<(), SourceError> {
        let base = Url::parse("https://www.oremanga.net/ch-1/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let ore_doc = Html::parse_document(
            r#"<div class="reader-area-main"><img src="/a.jpg"><canvas data-url="/b.jpg"></canvas></div>"#,
        );
        let ore_pages = parse_pages(
            &ore_doc,
            &base,
            &sites::site("oremanga").map_err(SourceError::Other)?,
        )?;
        assert_eq!(ore_pages.len(), 2);
        assert_eq!(
            ore_pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://www.oremanga.net/a.jpg")
        );
        assert_eq!(
            ore_pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://www.oremanga.net/b.jpg")
        );

        let poi_doc = Html::parse_document(
            r#"<div class="reader-area"><img src="/ignore.jpg"><img data-src="/c.jpg"></div>"#,
        );
        let poi_base = Url::parse("https://mangapoi.io/ch-1/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let poi_pages = parse_pages(
            &poi_doc,
            &poi_base,
            &sites::site("mangapoi").map_err(SourceError::Other)?,
        )?;
        assert_eq!(poi_pages.len(), 1);
        assert_eq!(
            poi_pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://mangapoi.io/c.jpg")
        );
        Ok(())
    }

    #[test]
    fn cleans_ranker_photon_covers_and_placeholders() -> Result<(), SourceError> {
        let base = Url::parse("https://www.ranker-manga.com/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(
            r#"
            <img id="a" src="https://i0.wp.com/www.ranker-manga.com/wp-content/uploads/a.jpg?resize=225,310">
            <img id="b" src="/wp-content/themes/x/no-image.jpg">
            "#,
        );
        let sel_a = parse_selector("#a")?;
        let sel_b = parse_selector("#b")?;
        let img_a = doc
            .select(&sel_a)
            .next()
            .ok_or_else(|| SourceError::Other("missing a".to_owned()))?;
        let img_b = doc
            .select(&sel_b)
            .next()
            .ok_or_else(|| SourceError::Other("missing b".to_owned()))?;
        assert_eq!(
            ranker_cover(&base, img_a).as_deref(),
            Some("https://www.ranker-manga.com/wp-content/uploads/a.jpg")
        );
        assert_eq!(ranker_cover(&base, img_b), None);
        Ok(())
    }
}

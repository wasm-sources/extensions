use ext_common::api::{MangasPage, Page, SManga, SourceError, UpdateStrategy};
use scraper::{Html, Selector};
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};

pub(crate) struct ListingResult {
    pub page: MangasPage,
    pub dates: Vec<(String, String)>,
}

pub(crate) fn parse_listing(doc: &Html, base: &Url) -> Result<ListingResult, SourceError> {
    let desktop_item = parse_selector("div.image-list-item")?;
    if doc.select(&desktop_item).next().is_none() {
        parse_mobile_listing(doc, base)
    } else {
        parse_desktop_listing(doc, base, &desktop_item)
    }
}

fn parse_mobile_listing(doc: &Html, base: &Url) -> Result<ListingResult, SourceError> {
    let item_sel = parse_selector("#entry_list > li > a[href*=\"/image/\"]")?;
    let img_sel = parse_selector("img")?;
    let title_sel = parse_selector("span:not(.posted)")?;
    let posted_sel = parse_selector("span.posted")?;
    let next_sel = parse_selector("a.paginator_page[rel=\"next\"]")?;

    let mut mangas = Vec::new();
    let mut dates = Vec::new();
    for el in doc.select(&item_sel) {
        let url = strip_domain(&abs_url(base, el, "href"));
        let thumbnail_url = el
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "src").replace("http://", "https://"));
        let title_span = el
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing title span in mobile listing".to_owned()))?;
        let title = jsoup_text(title_span);
        if let Some(date_el) = el.select(&posted_sel).next() {
            dates.push((url.clone(), jsoup_text(date_el)));
        }
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&next_sel).next().is_some();
    Ok(ListingResult {
        page: MangasPage {
            mangas,
            has_next_page,
        },
        dates,
    })
}

fn parse_desktop_listing(
    doc: &Html,
    base: &Url,
    item_sel: &Selector,
) -> Result<ListingResult, SourceError> {
    let image_link_sel = parse_selector("a[href*=\"/image/\"]")?;
    let link_sel = parse_selector("a")?;
    let img_sel = parse_selector("img")?;
    let title_sel = parse_selector(".image-list-item-title")?;
    let date_sel = parse_selector(".image-list-item-regist-date")?;
    let next_sel = parse_selector("div.wp-pagenavi > a[rel=\"next\"]")?;

    let mut mangas = Vec::new();
    let mut dates = Vec::new();
    for el in doc
        .select(item_sel)
        .filter(|el| el.select(&image_link_sel).next().is_some())
    {
        let link = el
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing anchor in desktop listing".to_owned()))?;
        let url = strip_domain(&abs_url(base, link, "href"));
        let thumbnail_url = el
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "src").replace("http://", "https://"));
        let title = el
            .select(&title_sel)
            .map(jsoup_text)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(date_el) = el.select(&date_sel).next() {
            dates.push((url.clone(), jsoup_text(date_el)));
        }
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&next_sel).next().is_some();
    Ok(ListingResult {
        page: MangasPage {
            mangas,
            has_next_page,
        },
        dates,
    })
}

pub(crate) fn parse_tags(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let sel = parse_selector("#tags a")?;
    let mut tags = vec![(String::new(), String::new())];
    for el in doc.select(&sel) {
        let name = strip_tag_count(&jsoup_text(el));
        let href = el.attr("href").unwrap_or("").to_owned();
        tags.push((name, href));
    }
    Ok(tags)
}

pub(crate) fn strip_tag_count(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'(') {
            let mut j = i + 1;
            while bytes.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
            }
            if j > i + 1 && j < bytes.len() && bytes.get(j) == Some(&b')') {
                i = j + 1;
                continue;
            }
        }
        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out.trim().to_owned()
}

pub(crate) fn parse_manga_by_url(doc: &Html, slug: &str) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("meta[property=\"og:title\"]")?;
    let image_sel = parse_selector("meta[property=\"og:image\"]")?;
    let title_meta = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing og:title meta".to_owned()))?;
    let raw_title = title_meta.attr("content").unwrap_or("");
    let title = raw_title
        .rsplit_once(" - ")
        .map_or(raw_title, |(prefix, _)| prefix)
        .to_owned();
    let thumbnail_url = doc
        .select(&image_sel)
        .next()
        .map(|el| el.attr("content").unwrap_or("").to_owned());
    Ok(SManga {
        url: format!("/image/{slug}/"),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

pub(crate) fn apply_manga_details(doc: &Html, manga: &mut SManga) -> Result<(), SourceError> {
    let sel = parse_selector("#detail_tag a[href*=\"/tag/\"]")?;
    let genres: Vec<String> = doc
        .select(&sel)
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect();
    manga.genre = Some(genres.join(", "));
    manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
    manga.status = 2;
    Ok(())
}

pub(crate) fn parse_pages(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let sel = parse_selector("amp-img[src*=\"upload\"]:not(.related-thumbnail)")?;
    let mut pages = Vec::new();
    for (index, el) in doc.select(&sel).enumerate() {
        let index = i32::try_from(index)
            .map_err(|error| SourceError::Other(format!("page index overflow: {error}")))?;
        pages.push(Page {
            index,
            url: String::new(),
            image_url: Some(el.attr("src").unwrap_or("").to_owned()),
            music_key: None,
        });
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_tag_count_removes_parenthesized_numbers() {
        assert_eq!(strip_tag_count("Cosplay (1234)"), "Cosplay");
        assert_eq!(strip_tag_count("AI (2) (45)"), "AI");
        assert_eq!(strip_tag_count("Role (alpha) (99)"), "Role (alpha)");
        assert_eq!(strip_tag_count("Empty () (7)"), "Empty ()");
        assert_eq!(strip_tag_count("No count"), "No count");
    }

    #[test]
    fn parse_tags_prepends_empty_option_and_strips_counts() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"<div id="tags"><a href="/tag/cosplay/">Cosplay (12)</a><a href="/tag/ai/">AI (3)</a></div>"#,
        );
        assert_eq!(
            parse_tags(&doc)?,
            vec![
                (String::new(), String::new()),
                ("Cosplay".to_owned(), "/tag/cosplay/".to_owned()),
                ("AI".to_owned(), "/tag/ai/".to_owned()),
            ]
        );
        Ok(())
    }

    #[test]
    fn parse_manga_by_url_strips_site_name_suffix() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"<meta property="og:title" content="A - B - Hentai Cosplay"><meta property="og:image" content="https://img.example/1.jpg">"#,
        );
        let manga = parse_manga_by_url(&doc, "a-b")?;
        assert_eq!(manga.url, "/image/a-b/");
        assert_eq!(manga.title.as_deref(), Some("A - B"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://img.example/1.jpg")
        );
        Ok(())
    }
}

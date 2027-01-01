use ext_common::api::{MangasPage, Page, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FilterData {
    pub categories: Vec<(String, String)>,
    pub tags: Vec<(String, String)>,
}

fn parse_entry(element: ElementRef<'_>, link_css: &str, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = parse_selector(link_css)?;
    let thumb_sel = parse_selector("div.thumbnail img")?;
    let link = element
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title link".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(link)),
        thumbnail_url: element
            .select(&thumb_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        ..SManga::default()
    })
}

pub(crate) fn parse_popular(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let entry_sel = parse_selector("article.blog-entry")?;
    let next_sel = parse_selector("ul.page-numbers li a.next")?;
    let mangas = doc
        .select(&entry_sel)
        .map(|el| parse_entry(el, "h2.blog-entry-title a", base))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_search(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let entry_sel = parse_selector("article")?;
    let next_sel = parse_selector("ul.page-numbers li a.next")?;
    let mangas = doc
        .select(&entry_sel)
        .map(|el| parse_entry(el, "h2.search-entry-title a, h2.blog-entry-title a", base))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let content_sel = parse_selector("div#content")?;
    let content = doc
        .select(&content_sel)
        .next()
        .unwrap_or_else(|| doc.root_element());
    let title_sel = parse_selector(".entry-title")?;
    let desc_sel = parse_selector("div.entry-content")?;
    let genre_sel = parse_selector("li.meta-cat a, li.meta-category a")?;
    let thumb_sel = parse_selector("div.thumbnail img")?;

    let title = content
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let description = content.select(&desc_sel).next().map(jsoup_text);
    let genres: Vec<String> = content.select(&genre_sel).map(jsoup_text).collect();
    let thumbnail_url = content
        .select(&thumb_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));

    Ok(SManga {
        url: String::new(),
        title: Some(jsoup_text(title)),
        artist: None,
        author: None,
        description,
        genre: Some(genres.join(", ")),
        status: 2,
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_pages(
    doc: &Html,
    base: &Url,
    location: &str,
) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("div.entry-content img")?;
    doc.select(&img_sel)
        .enumerate()
        .map(|(i, img)| {
            let index = i32::try_from(i)
                .map_err(|_error| SourceError::Other("page index overflow".to_owned()))?;
            Ok(Page {
                index,
                url: location.to_owned(),
                image_url: Some(abs_url(base, img, "src")),
                music_key: None,
            })
        })
        .collect()
}

pub(crate) fn parse_filter_data(
    doc: &Html,
    base: &Url,
    has_tag_filter: bool,
) -> Result<FilterData, SourceError> {
    let cat_sel = parse_selector("ul.sub-menu li[class*=menu-item-type-taxonomy] a")?;
    let categories = doc
        .select(&cat_sel)
        .map(|a| (jsoup_text(a), abs_url(base, a, "href")))
        .collect();
    let tags = if has_tag_filter {
        let tag_sel = parse_selector("div.tagcloud a")?;
        doc.select(&tag_sel)
            .map(|a| (jsoup_text(a), abs_url(base, a, "href")))
            .collect()
    } else {
        Vec::new()
    };
    Ok(FilterData { categories, tags })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_popular_and_next_page() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document(
            r#"
            <article class="blog-entry">
                <div class="thumbnail"><img src="/cover.jpg"></div>
                <h2 class="blog-entry-title"><a href="https://hentaicrot.com/sample-title/">Sample Title</a></h2>
            </article>
            <ul class="page-numbers"><li><a class="next" href="/page/2/">Next</a></li></ul>
            "#,
        );
        let base = Url::parse("https://hentaicrot.com/")?;
        let page = parse_popular(&html, &base)?;
        assert!(page.has_next_page);
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "/sample-title/"
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("Sample Title")
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .thumbnail_url
                .as_deref(),
            Some("https://hentaicrot.com/cover.jpg")
        );
        Ok(())
    }

    #[test]
    fn parses_details_and_pages() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document(
            r#"
            <div id="content">
                <h1 class="entry-title">My Title</h1>
                <div class="thumbnail"><img src="https://hentaicrot.com/thumb.jpg"></div>
                <li class="meta-cat"><a href="/cat/a/">Cat A</a><a href="/cat/b/">Cat B</a></li>
                <div class="entry-content">
                    <p>First line.</p><p>Second line.</p>
                    <img src="https://img.example.com/p (1).webp">
                    <img src="https://img.example.com/p (2).webp">
                </div>
            </div>
            "#,
        );
        let base = Url::parse("https://hentaicrot.com/my-title/")?;
        let details = parse_details(&html, &base)?;
        assert_eq!(details.title.as_deref(), Some("My Title"));
        assert_eq!(
            details.description.as_deref(),
            Some("First line. Second line.")
        );
        assert_eq!(details.genre.as_deref(), Some("Cat A, Cat B"));
        assert_eq!(details.status, 2);
        assert_eq!(details.update_strategy, UpdateStrategy::OnlyFetchOnce);

        let pages = parse_pages(&html, &base, "https://hentaicrot.com/my-title/")?;
        assert_eq!(pages.len(), 2);
        assert_eq!(pages.first().expect("expected test fixture entry").index, 0);
        assert_eq!(
            pages.first().expect("expected test fixture entry").url,
            "https://hentaicrot.com/my-title/"
        );
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://img.example.com/p (1).webp")
        );
        Ok(())
    }

    #[test]
    fn parses_filter_data_respecting_has_tag_filter() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document(
            r#"
            <ul class="sub-menu">
                <li class="menu-item menu-item-type-taxonomy"><a href="https://hentaicrot.com/category/action/">Action</a></li>
            </ul>
            <div class="tagcloud">
                <a href="https://hentaicrot.com/tag/big/">Big</a>
            </div>
            "#,
        );
        let base = Url::parse("https://hentaicrot.com/")?;
        let with_tags = parse_filter_data(&html, &base, true)?;
        assert_eq!(
            with_tags.categories,
            vec![(
                "Action".to_owned(),
                "https://hentaicrot.com/category/action/".to_owned()
            )]
        );
        assert_eq!(
            with_tags.tags,
            vec![(
                "Big".to_owned(),
                "https://hentaicrot.com/tag/big/".to_owned()
            )]
        );

        let without_tags = parse_filter_data(&html, &base, false)?;
        assert_eq!(without_tags.categories.len(), 1);
        assert_eq!(without_tags.tags, Vec::new());
        Ok(())
    }
}

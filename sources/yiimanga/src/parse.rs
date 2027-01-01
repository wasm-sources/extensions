use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

use crate::date::parse_list_date;
use crate::html::{abs_url, jsoup_text, own_text, parse_selector, strip_domain};

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector(".latest-list .latest-item, .list .list-item")?;
    let title_sel = parse_selector(".latest-right a, .item-title a")?;
    let heading_sel = parse_selector("h3, h4")?;
    let thumb_sel = parse_selector(".latest-left img, .item-img img")?;
    let next_sel = parse_selector("#pagination li.next a")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let link = title_link(item, &title_sel, &heading_sel)?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url: item
                .select(&thumb_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_homepage_popular(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector(".item-move")?;
    let title_sel = parse_selector(".name a")?;
    let thumb_sel = parse_selector("img")?;
    let mangas = doc
        .select(&item_sel)
        .map(|item| {
            let link = item
                .select(&title_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing manga title link".to_owned()))?;
            Ok(SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url: item.select(&thumb_sel).next().map(|img| {
                    let src = img.attr("src").unwrap_or_default().trim();
                    if Url::parse(src).is_ok() {
                        src.to_owned()
                    } else {
                        abs_url(base, img, "src")
                    }
                }),
                ..SManga::default()
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn title_link<'a>(
    item: ElementRef<'a>,
    title_sel: &Selector,
    heading_sel: &Selector,
) -> Result<ElementRef<'a>, SourceError> {
    let fallback_sel = parse_selector(".item-title a")?;
    item.select(title_sel)
        .find(|link| fallback_sel.matches(link) || link.select(heading_sel).next().is_some())
        .ok_or_else(|| SourceError::Other("missing manga title link".to_owned()))
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1.main-info-title, .post-title h1, .manga-detail .info h1")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let cover_sel = parse_selector("img.img-cover, .summary_image img, .manga-detail .poster img")?;
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let author = info_names(doc, &["Author(s)", "Author", "Autores"])?;
    let artist = info_names(doc, &["Artist(s)", "Artist", "Artistas"])?;
    let genre = info_names(doc, &["Genres", "Genre(s)", "Géneros"])?;
    let status_sel = parse_selector(".manga-detail .info p.type")?;
    let status_text = match info(doc, &["Status", "Estado"])? {
        Some(element) => Some(element),
        None => doc.select(&status_sel).next(),
    };
    let status = status_text.map_or(0, |element| {
        match jsoup_text(element).to_lowercase().as_str() {
            "ongoing" => 1,
            "completed" => 2,
            _ => 0,
        }
    });
    let title_text = jsoup_text(title);
    let title_trimmed = title_text.trim();
    let alt_titles: Vec<String> = alternative_names(doc)?
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(title_trimmed))
        .map(str::to_owned)
        .into_iter()
        .collect();
    Ok(SManga {
        url: String::new(),
        title: Some(title_text),
        artist,
        author,
        description: build_description(doc)?,
        alt_titles,
        genre,
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel =
        parse_selector("ul.chapter-list li, ul.row-content-chapter li, .list-items li.item")?;
    let link_sel = parse_selector("a[href]")?;
    let name_sel = parse_selector(".chapter-name, .item a > span:first-child")?;
    let date_sel = parse_selector(".ct-update, .chapter-time, .item a > span:nth-child(2)")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let name = item
            .select(&name_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let date_text = item.select(&date_sel).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            date_upload: parse_list_date(date_text.as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector(".reading-content img, .read-content img")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_genres(doc: &Html, base: &Url) -> Result<Vec<(String, String)>, SourceError> {
    let sel = parse_selector(
        ".genre-list a, a.item-nav[href*=\"/genre/\"], a.item-nav-mb[href*=\"/genre/\"]",
    )?;
    let mut seen = Vec::new();
    let mut genres: Vec<(String, String)> = Vec::new();
    for link in doc.select(&sel) {
        let href = abs_url(base, link, "href");
        let slug = Url::parse(&href)
            .ok()
            .and_then(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.nth(1).map(str::to_owned))
            })
            .ok_or_else(|| SourceError::Other(format!("invalid genre link {href}")))?;
        if seen.contains(&slug) {
            continue;
        }
        seen.push(slug.clone());
        genres.push((jsoup_text(link), slug));
    }
    genres.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(genres)
}

fn build_description(doc: &Html) -> Result<Option<String>, SourceError> {
    let mut parts = Vec::new();
    if let Some(synopsis) = synopsis(doc)? {
        parts.push(synopsis);
    }
    if let Some(names) = alternative_names(doc)? {
        parts.push(format!("Alternative names: {names}"));
    }
    Ok(non_empty(parts.join("\n\n")))
}

fn synopsis(doc: &Html) -> Result<Option<String>, SourceError> {
    let block_sel = parse_selector(".short-desc-content, .dsct, .description-summary")?;
    let Some(block) = doc.select(&block_sel).next() else {
        return Ok(None);
    };
    let part_sel = parse_selector("p, li")?;
    let parts: Vec<ElementRef<'_>> = block.select(&part_sel).collect();
    let texts: Vec<String> = if parts.is_empty() { vec![block] } else { parts }
        .into_iter()
        .filter_map(text_or_null)
        .collect();
    Ok(non_empty(texts.join("\n\n")))
}

fn alternative_names(doc: &Html) -> Result<Option<String>, SourceError> {
    if let Some(text) = info(doc, &["Alternative"])?.and_then(text_or_null) {
        return Ok(Some(text));
    }
    let sel = parse_selector(".main-info-list li > h4, .manga-detail .info h6")?;
    Ok(doc.select(&sel).next().and_then(text_or_null))
}

fn info_names(doc: &Html, labels: &[&str]) -> Result<Option<String>, SourceError> {
    match info(doc, labels)? {
        Some(element) => names(element),
        None => Ok(None),
    }
}

fn info<'a>(doc: &'a Html, labels: &[&str]) -> Result<Option<ElementRef<'a>>, SourceError> {
    let heading_sel = parse_selector(
        ".main-info-list li > h5, .post-content_item .summary-heading > h5, .info-item > span.sh",
    )?;
    let Some(heading) = doc
        .select(&heading_sel)
        .find(|element| label_matches(&jsoup_text(*element), labels))
    else {
        return Ok(None);
    };
    let container_sel = parse_selector("li, .post-content_item, .info-item")?;
    let container = std::iter::once(heading)
        .chain(heading.ancestors().filter_map(ElementRef::wrap))
        .find(|element| container_sel.matches(element))
        .ok_or_else(|| SourceError::Other("info heading outside a container".to_owned()))?;
    let value_sel = parse_selector(":not(h5):not(.summary-heading):not(.sh)")?;
    Ok(container
        .children()
        .filter_map(ElementRef::wrap)
        .find(|element| value_sel.matches(element)))
}

fn label_matches(text: &str, labels: &[&str]) -> bool {
    let text = text.strip_suffix(':').unwrap_or(text);
    let text = text.strip_suffix(" -").unwrap_or(text);
    labels.contains(&text)
}

fn names(element: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let link_sel = parse_selector("a")?;
    let links: Vec<ElementRef<'_>> = element.select(&link_sel).collect();
    let names: Vec<String> = if links.is_empty() {
        text_or_null(element).into_iter().collect()
    } else {
        links
            .into_iter()
            .filter_map(|link| non_empty(own_text(link)))
            .collect()
    };
    if names.is_empty() {
        return Ok(None);
    }
    Ok(Some(names.join(", ")))
}

fn text_or_null(element: ElementRef<'_>) -> Option<String> {
    non_empty(jsoup_text(element))
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url() -> Result<Url, SourceError> {
        Url::parse("https://manhwaddict.com/manga/taming-my-stepsister/")
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    #[test]
    fn manga_list_uses_the_heading_link() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="latest-list">
              <div class="latest-item">
                <div class="latest-left"><a href="https://manhwaddict.com/manga/a/"><img src="/uploads/a.jpg"></a></div>
                <div class="latest-right">
                  <a href="https://manhwaddict.com/manga/a/"><h3>A</h3></a>
                  <ul><li><a href="/manga/a/chapter-1/">Chapter 1</a></li></ul>
                </div>
              </div>
            </div>
            <div class="list">
              <div class="list-item">
                <div class="item-img"><img src="/uploads/b.jpg"></div>
                <div class="item-title"><a href="https://manhwaddict.com/manga/b/">B</a></div>
              </div>
            </div>
            <div id="pagination"><ul><li class="next"><a href="/page/2/">&raquo;</a></li></ul></div>
            "#,
        );
        let page = parse_manga_list(&doc, &url()?)?;
        assert_eq!(page.mangas.len(), 2);
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "/manga/a/"
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("A")
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .thumbnail_url
                .as_deref(),
            Some("https://manhwaddict.com/uploads/a.jpg")
        );
        assert_eq!(
            page.mangas.get(1).expect("expected test fixture entry").url,
            "/manga/b/"
        );
        assert!(page.has_next_page);
        Ok(())
    }

    #[test]
    fn details_follow_the_info_rows() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="post-title"><h1>Taming My Stepsister</h1></div>
            <div class="summary_image"><img src="/uploads/x.jpg"></div>
            <div class="post-content_item">
              <div class="summary-heading"><h5>Alternative:</h5></div>
              <div class="summary-content">A / B</div>
            </div>
            <div class="post-content_item">
              <div class="summary-heading"><h5>Author(s)</h5></div>
              <div class="summary-content"><div class="author-content"><a href="/author/c/">Cocodore</a></div></div>
            </div>
            <div class="post-content_item">
              <div class="summary-heading"><h5>Artist(s)</h5></div>
              <div class="summary-content"><div class="artist-content"><a href="/artist/c/">Cocodore</a></div></div>
            </div>
            <div class="post-content_item">
              <div class="summary-heading"><h5>Genre(s)</h5></div>
              <div class="summary-content"><div class="genres-content"><a href="/genre/drama/">Drama</a><a href="/genre/mature/"> Mature</a></div></div>
            </div>
            <div class="post-status">
              <div class="post-content_item">
                <div class="summary-heading"><h5>Status</h5></div>
                <div class="summary-content">Ongoing</div>
              </div>
            </div>
            <div class="dsct"><p>One</p><p>Two</p></div>
            "#,
        );
        let manga = parse_details(&doc, &url()?)?;
        assert_eq!(manga.title.as_deref(), Some("Taming My Stepsister"));
        assert_eq!(manga.author.as_deref(), Some("Cocodore"));
        assert_eq!(manga.artist.as_deref(), Some("Cocodore"));
        assert_eq!(manga.genre.as_deref(), Some("Drama, Mature"));
        assert_eq!(manga.status, 1);
        assert_eq!(
            manga.description.as_deref(),
            Some("One\n\nTwo\n\nAlternative names: A / B")
        );
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://manhwaddict.com/uploads/x.jpg")
        );
        Ok(())
    }

    #[test]
    fn chapters_take_the_name_link_and_date() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <ul class="row-content-chapter">
              <li><a class="chapter-name" href="https://manhwaddict.com/manga/a/chapter-2/">Chapter 2</a>
                  <span class="chapter-time" title="">Nov 26</span></li>
              <li><a class="chapter-name" href="https://manhwaddict.com/manga/a/chapter-1/">Chapter 1</a>
                  <img src="/images/new.gif" alt="new"></li>
            </ul>
            "#,
        );
        let chapters = parse_chapters(&doc, &url()?)?;
        assert_eq!(chapters.len(), 2);
        assert_eq!(
            chapters.first().expect("expected test fixture entry").url,
            "/manga/a/chapter-2/"
        );
        assert_eq!(
            chapters.first().expect("expected test fixture entry").name,
            "Chapter 2"
        );
        assert_eq!(
            chapters
                .first()
                .expect("expected test fixture entry")
                .date_upload,
            parse_list_date(Some("Nov 26"))
        );
        assert_eq!(
            chapters
                .get(1)
                .expect("expected test fixture entry")
                .date_upload,
            0
        );
        assert_eq!(
            chapters
                .get(1)
                .expect("expected test fixture entry")
                .chapter_number,
            -1.0
        );
        Ok(())
    }

    #[test]
    fn pages_keep_the_document_order() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="read-content">
              <img data-src="https://img11.manhwaddict.com/1.jpg" src="https://img11.manhwaddict.com/1.jpg">
              <img src="/uploads/2.jpg">
            </div>
            "#,
        );
        let pages = parse_pages(&doc, &url()?)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(pages.first().expect("expected test fixture entry").index, 0);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://img11.manhwaddict.com/1.jpg")
        );
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://manhwaddict.com/uploads/2.jpg")
        );
        Ok(())
    }

    #[test]
    fn genres_are_deduplicated_by_slug_and_sorted_by_name() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="genre-list">
              <a href="https://hentai20.lol/genre/action/">Action</a>
              <a href="https://hentai20.lol/genre/drama/">Drama</a>
              <a href="https://hentai20.lol/genre/drama/">Drama again</a>
              <a href="https://hentai20.lol/genre/action/">Action again</a>
            </div>
            "#,
        );
        let base = Url::parse("https://hentai20.lol/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let genres = parse_genres(&doc, &base)?;
        assert_eq!(
            genres,
            vec![
                ("Action".to_owned(), "action".to_owned()),
                ("Drama".to_owned(), "drama".to_owned())
            ]
        );
        Ok(())
    }
}

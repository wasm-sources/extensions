use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html};
use serde_json::{Map, Value};
use url::Url;

use crate::html::{html_unescape, jsoup_text, own_text, parse_selector};

const REMOVED_MANGA_MESSAGE: &str = "該漫畫章節已下架，建议前往源站或官网訪問";

pub(crate) fn get_key(link: &str) -> String {
    let after = link.split_once("/manga/").map_or(link, |(_, rest)| rest);
    after.strip_suffix('/').unwrap_or(after).to_owned()
}

pub(crate) fn parse_manga_list(doc: &Html, lang: &str) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector(".container > .cardlist .pb-2 a")?;
    let img_sel = parse_selector("img")?;
    let heading_sel = parse_selector("h3")?;
    let next_label = if lang == "zh" { "下一頁" } else { "NEXT" };
    let next_sel = parse_selector(&format!("a[aria-label=\"{next_label}\"] button"))?;

    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        let img = element
            .select(&img_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga cover img".to_owned()))?;
        let heading = element
            .select(&heading_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga h3 title".to_owned()))?;
        let img_src = img.attr("src").unwrap_or_default();
        let thumbnail_url = extract_thumbnail_url(img_src)?;
        mangas.push(SManga {
            url: get_key(element.attr("href").unwrap_or_default()),
            title: Some(own_text(heading)),
            thumbnail_url: Some(thumbnail_url),
            ..SManga::default()
        });
    }

    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn extract_thumbnail_url(img_src: &str) -> Result<String, SourceError> {
    if !img_src.contains("url=") {
        return Ok(img_src.to_owned());
    }
    let parsed = Url::parse(img_src)
        .map_err(|error| SourceError::Other(format!("invalid thumbnail url {img_src}: {error}")))?;
    parsed
        .query_pairs()
        .find_map(|(key, value)| (key == "url").then(|| value.into_owned()))
        .ok_or_else(|| SourceError::Other(format!("missing url param in {img_src}")))
}

pub(crate) fn parse_details(doc: &Html, removed_manga_error: bool) -> Result<SManga, SourceError> {
    let manga_id = get_manga_id(doc, removed_manga_error)?;
    let main_sel = parse_selector("main")?;
    let h1_sel = parse_selector("h1")?;
    let cover_sel = parse_selector("img.object-cover")?;

    let main = doc
        .select(&main_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing main element".to_owned()))?;
    let title_el = main
        .select(&h1_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing h1 title".to_owned()))?;
    let elements = grandparent_children(title_el)?;
    let desc_el = elements
        .get(4)
        .copied()
        .filter(|el| el.value().name() == "p")
        .ok_or_else(|| SourceError::Other("expected p element at index 4".to_owned()))?;

    let status_text = element_children(title_el)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing status child in h1".to_owned()))?;
    let status = match status_text.as_str() {
        "連載中" | "Ongoing" => 1,
        "完結" => 2,
        "停止更新" => 5,
        "休刊" => 6,
        _ => 0,
    };

    let author_raw = element_children(
        *elements
            .get(1)
            .ok_or_else(|| SourceError::Other("invalid elements index".to_owned()))?,
    )
    .skip(1)
    .map(|el| strip_trailing_comma(&jsoup_text(el)))
    .collect::<Vec<_>>()
    .join(", ");
    let author = html_unescape(&author_raw);

    let mut genres: Vec<String> = element_children(
        *elements
            .get(2)
            .ok_or_else(|| SourceError::Other("invalid elements index".to_owned()))?,
    )
    .skip(1)
    .map(|el| strip_trailing_comma(&jsoup_text(el)))
    .collect();
    genres.extend(
        element_children(
            *elements
                .get(3)
                .ok_or_else(|| SourceError::Other("invalid elements index".to_owned()))?,
        )
        .map(|el| {
            let text = jsoup_text(el);
            text.strip_prefix('#').unwrap_or(&text).to_owned()
        }),
    );

    let description = format!("{}\n\nID: {manga_id}", jsoup_text(desc_el))
        .trim()
        .to_owned();
    let thumbnail_url = main
        .select(&cover_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing cover img".to_owned()))?
        .attr("src")
        .unwrap_or_default()
        .to_owned();

    let mut memo = Map::new();
    memo.insert("id".to_owned(), Value::String(manga_id));

    Ok(SManga {
        url: String::new(),
        title: Some(own_text(title_el)),
        artist: None,
        author: Some(author),
        description: Some(description),
        genre: Some(genres.join(", ")),
        status,
        thumbnail_url: Some(thumbnail_url),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo,
        ..Default::default()
    })
}

fn get_manga_id(doc: &Html, removed_manga_error: bool) -> Result<String, SourceError> {
    let sel = parse_selector("#mangachapters")?;
    let Some(el) = doc.select(&sel).next() else {
        let message = if removed_manga_error {
            REMOVED_MANGA_MESSAGE
        } else {
            "missing #mangachapters element"
        };
        return Err(SourceError::Other(message.to_owned()));
    };
    Ok(el.attr("data-mid").unwrap_or_default().to_owned())
}

fn grandparent_children(el: ElementRef<'_>) -> Result<Vec<ElementRef<'_>>, SourceError> {
    let parent = el
        .parent()
        .and_then(ElementRef::wrap)
        .ok_or_else(|| SourceError::Other("missing title parent".to_owned()))?;
    let grandparent = parent
        .parent()
        .and_then(ElementRef::wrap)
        .ok_or_else(|| SourceError::Other("missing title grandparent".to_owned()))?;
    Ok(element_children(grandparent).collect())
}

fn element_children(el: ElementRef<'_>) -> impl Iterator<Item = ElementRef<'_>> {
    el.children().filter_map(ElementRef::wrap)
}

fn strip_trailing_comma(text: &str) -> String {
    text.strip_suffix(" ,").unwrap_or(text).to_owned()
}

pub(crate) fn parse_chapters_html(
    doc: &Html,
    manga_id: &str,
) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = parse_selector(".chapteritem")?;
    let anchor_sel = parse_selector("a")?;
    let items: Vec<ElementRef<'_>> = doc.select(&item_sel).collect();
    let mut chapters = Vec::with_capacity(items.len());
    for element in items.into_iter().rev() {
        let anchor = element
            .select(&anchor_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter anchor".to_owned()))?;
        let key = get_key(anchor.attr("href").unwrap_or_default());
        let chapter_id = anchor.attr("data-cs").unwrap_or_default();
        let name = anchor.attr("data-ct").unwrap_or_default().to_owned();
        chapters.push(SChapter {
            url: format!("{key}#{manga_id}/{chapter_id}"),
            name,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages_html(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("#chapcontent > div > img")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, el)| {
            let data_src = el.attr("data-src").unwrap_or_default();
            let image_url = if data_src.is_empty() {
                el.attr("src").unwrap_or_default().to_owned()
            } else {
                data_src.to_owned()
            };
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            }
        })
        .collect())
}

pub(crate) fn parse_genres(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let h2_sel = parse_selector("h2")?;
    let a_sel = parse_selector("a")?;
    let Some(container) = doc
        .select(&h2_sel)
        .next()
        .and_then(|h2| h2.parent())
        .and_then(|parent| parent.parent())
        .and_then(ElementRef::wrap)
    else {
        return Ok(Vec::new());
    };
    let mut genres: Vec<(String, String)> = Vec::new();
    for item in container.select(&a_sel) {
        let raw = jsoup_text(item);
        let name = raw.strip_prefix('#').unwrap_or(&raw).to_owned();
        let href = item.attr("href").unwrap_or_default().to_owned();
        if let Some(existing) = genres
            .iter_mut()
            .find(|(existing_name, _)| *existing_name == name)
        {
            existing.1 = href;
        } else {
            genres.push((name, href));
        }
    }
    Ok(genres)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_key_extracts_path_after_manga_segment() {
        assert_eq!(get_key("/manga/my-series/"), "my-series");
        assert_eq!(get_key("https://manhuascans.org/manga/a/ch-1"), "a/ch-1");
        assert_eq!(get_key("already-a-key/"), "already-a-key");
    }

    #[test]
    fn manga_list_unwraps_next_image_proxy_and_detects_next_page() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="container">
              <div class="cardlist">
                <div class="pb-2">
                  <a href="/manga/first-one/">
                    <img src="https://example.com/_next/image?url=https%3A%2F%2Fcdn.test%2F1.webp&w=384">
                    <h3>First <span>Tag</span></h3>
                  </a>
                </div>
                <div class="pb-2">
                  <a href="/manga/second-one">
                    <img src="https://cdn.test/2.webp">
                    <h3>Second</h3>
                  </a>
                </div>
              </div>
            </div>
            <a aria-label="NEXT"><button>Next</button></a>
            "#,
        );
        let page = parse_manga_list(&doc, "en")?;
        assert_eq!(page.mangas.len(), 2);
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "first-one"
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("First")
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .thumbnail_url
                .as_deref(),
            Some("https://cdn.test/1.webp")
        );
        assert_eq!(
            page.mangas
                .get(1)
                .expect("expected test fixture entry")
                .thumbnail_url
                .as_deref(),
            Some("https://cdn.test/2.webp")
        );
        assert!(page.has_next_page);
        assert!(!parse_manga_list(&doc, "zh")?.has_next_page);
        Ok(())
    }

    #[test]
    fn details_parse_status_author_genres_and_memo() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <main>
              <img class="object-cover" src="https://cdn.test/cover.webp">
              <div>
                <div><h1>My Series <span>完結</span></h1></div>
                <div><span>Author:</span><a>Alice &amp;amp; Bob ,</a><a>Carol</a></div>
                <div><span>Type:</span><a>Manhwa ,</a></div>
                <div><a>#Action</a><a>#Fantasy</a></div>
                <p>Great story.</p>
              </div>
              <div id="mangachapters" data-mid="42"></div>
            </main>
            "#,
        );
        let manga = parse_details(&doc, false)?;
        assert_eq!(manga.title.as_deref(), Some("My Series"));
        assert_eq!(manga.status, 2);
        assert_eq!(manga.author.as_deref(), Some("Alice & Bob, Carol"));
        assert_eq!(manga.genre.as_deref(), Some("Manhwa, Action, Fantasy"));
        assert_eq!(manga.description.as_deref(), Some("Great story.\n\nID: 42"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://cdn.test/cover.webp")
        );
        assert_eq!(manga.memo.get("id").and_then(Value::as_str), Some("42"));
        assert!(manga.initialized);
        Ok(())
    }

    #[test]
    fn removed_manga_error_quirk_reports_chinese_message() {
        let doc = Html::parse_document("<main></main>");
        let err = parse_details(&doc, true).unwrap_err();
        assert_eq!(err.to_string(), REMOVED_MANGA_MESSAGE);
    }

    #[test]
    fn chapters_are_reversed_with_hash_fragment() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="chapteritem"><a href="/manga/s/1" data-cs="101" data-ct="Ch 1"></a></div>
            <div class="chapteritem"><a href="/manga/s/2" data-cs="102" data-ct="Ch 2"></a></div>
            "#,
        );
        let chapters = parse_chapters_html(&doc, "9")?;
        assert_eq!(chapters.len(), 2);
        assert_eq!(
            chapters.first().expect("expected test fixture entry").url,
            "s/2#9/102"
        );
        assert_eq!(
            chapters.first().expect("expected test fixture entry").name,
            "Ch 2"
        );
        assert_eq!(
            chapters.get(1).expect("expected test fixture entry").url,
            "s/1#9/101"
        );
        Ok(())
    }

    #[test]
    fn pages_prefer_data_src_over_src() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div id="chapcontent">
              <div><img data-src="https://cdn.test/a.webp" src="/placeholder.png"></div>
              <div><img src="https://cdn.test/b.webp"></div>
            </div>
            "#,
        );
        let pages = parse_pages_html(&doc)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://cdn.test/a.webp")
        );
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://cdn.test/b.webp")
        );
        Ok(())
    }

    #[test]
    fn genres_preserve_order_and_strip_hash_prefix() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <section>
              <div><h2>Genres</h2></div>
              <div><a href="/g/act">#Action</a><a href="/g/rom">Romance</a><a href="/g/act2">#Action</a></div>
            </section>
            "#,
        );
        let genres = parse_genres(&doc)?;
        assert_eq!(
            genres,
            vec![
                ("Action".to_owned(), "/g/act2".to_owned()),
                ("Romance".to_owned(), "/g/rom".to_owned()),
            ]
        );
        Ok(())
    }
}

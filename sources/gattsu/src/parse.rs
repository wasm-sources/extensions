use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::date::parse_published_date;
use crate::html::{img_attr, jsoup_text, parse_selector, strip_domain, without_size};
use crate::sites::{Quirk, Site};

const CHAPTER_NAME: &str = "Capítulo único";
const NEXT_PAGE_SELECTOR: &str = "ul.paginacao li.next > a";
const DEFAULT_PAGE_LIST_SELECTOR: &str = "div.meio div.post-box ul.post-fotos li a > img, div.meio div.post-box.listaImagens div.galeriaHtml img";
const UNIVERSO_PAGE_LIST_SELECTOR: &str = "div.meio div.galeria div.galeria-foto a img";
const GALLERY_LINK_SELECTOR: &str = r#"a[title="Abrir galeria"]"#;

pub(crate) fn parse_manga_list(doc: &Html, site: &Site) -> Result<MangasPage, SourceError> {
    let universo = site.has_quirk(Quirk::UniversoHentaiLayout);
    let item_css = if universo {
        format!(
            r#"div.meio div.videos div.video a[href^="{}"]"#,
            site.base_url
        )
    } else {
        format!(r#"div.meio div.lista ul li a[href^="{}"]"#, site.base_url)
    };
    let item_sel = parse_selector(&item_css)?;
    let hd_badge_sel = parse_selector("span.selo-hd")?;
    let title_sel = parse_selector(if universo {
        "span.video-titulo"
    } else {
        "span.thumb-titulo"
    })?;
    let thumb_sel = parse_selector(if universo {
        "img.wp-post-image"
    } else {
        "span.thumb-imagem img.wp-post-image"
    })?;
    let next_sel = parse_selector(NEXT_PAGE_SELECTOR)?;

    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        if universo && item.select(&hd_badge_sel).next().is_some() {
            continue;
        }
        let title = item
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumbnail_url = item
            .select(&thumb_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga thumbnail".to_owned()))?
            .attr("src")
            .unwrap_or_default()
            .to_owned();
        let url = strip_domain(item.attr("href").unwrap_or_default());
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url: Some(thumbnail_url),
            ..SManga::default()
        });
    }

    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_details(doc: &Html, site: &Site) -> Result<SManga, SourceError> {
    if site.has_quirk(Quirk::UniversoHentaiLayout) {
        return parse_universo_details(doc);
    }

    let box_sel = parse_selector("div.meio div.post-box")?;
    let post_box = doc
        .select(&box_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing post-box".to_owned()))?;
    let title_sel = parse_selector("h1.post-titulo")?;
    let title = post_box
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let author = list_item_links(post_box, "ul.post-itens li", "artista")?
        .into_iter()
        .next();
    let genre = list_item_links(post_box, "ul.post-itens li", "tags")?.join(", ");
    let p_sel = parse_selector("div.post-texto p")?;
    let description = post_box
        .select(&p_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join("\n\n")
        .replace("Sinopse :", "")
        .trim()
        .to_owned();
    let thumbnail_url = without_size(first_attr(
        post_box,
        "div.post-capa > img.wp-post-image",
        "src",
    )?);

    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: None,
        author,
        description: Some(description),
        genre: Some(genre),
        status: 2,
        thumbnail_url: Some(thumbnail_url),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_universo_details(doc: &Html) -> Result<SManga, SourceError> {
    let post_box = universo_post_boxes(doc)?
        .into_iter()
        .next()
        .ok_or_else(|| SourceError::Other("missing post container".to_owned()))?;
    let title_sel = parse_selector("h1.post-titulo")?;
    let title = post_box
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let author = list_item_links(post_box, "ul.paginaPostItens li", "artista")?
        .into_iter()
        .next();
    let genre = list_item_links(post_box, "ul.paginaPostItens li", "categorias")?.join(", ");
    let thumbnail_url = without_size(first_attr(
        post_box,
        "div.paginaPostThumb > img.wp-post-image",
        "src",
    )?);

    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: None,
        author,
        description: None,
        genre: Some(genre),
        status: 2,
        thumbnail_url: Some(thumbnail_url),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(
    doc: &Html,
    response_url: &str,
    site: &Site,
) -> Result<Vec<SChapter>, SourceError> {
    let meta_sel = parse_selector(r#"meta[property="article:published_time"]"#)?;
    let date_upload = doc
        .select(&meta_sel)
        .next()
        .and_then(|el| el.attr("content"))
        .map_or(0, parse_published_date);

    if site.has_quirk(Quirk::UniversoHentaiLayout) {
        let gallery_sel = parse_selector(GALLERY_LINK_SELECTOR)?;
        let mut chapters = Vec::new();
        for element in universo_post_boxes(doc)? {
            let scanlator = list_item_links(element, "ul.paginaPostItens li", "tradutor")?
                .into_iter()
                .next();
            let href = element
                .select(&gallery_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing gallery link".to_owned()))?
                .attr("href")
                .unwrap_or_default();
            chapters.push(SChapter {
                url: strip_domain(href),
                name: CHAPTER_NAME.to_owned(),
                date_upload,
                scanlator,
                ..SChapter::default()
            });
        }
        return Ok(chapters);
    }

    let page_sel = parse_selector(DEFAULT_PAGE_LIST_SELECTOR)?;
    if doc.select(&page_sel).next().is_none() {
        return Ok(Vec::new());
    }

    let box_sel = parse_selector("div.meio div.post-box")?;
    let h1_sel = parse_selector("h1.post-titulo")?;
    let mut chapters = Vec::new();
    for element in doc
        .select(&box_sel)
        .filter(|el| el.select(&h1_sel).next().is_some())
    {
        let scanlator = list_item_links(element, "ul.post-itens li", "tradutor")?
            .into_iter()
            .next();
        chapters.push(SChapter {
            url: strip_domain(response_url),
            name: CHAPTER_NAME.to_owned(),
            date_upload,
            scanlator,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages(
    doc: &Html,
    base: &Url,
    response_url: &str,
    site: &Site,
) -> Result<Vec<Page>, SourceError> {
    let selector = if site.has_quirk(Quirk::UniversoHentaiLayout) {
        UNIVERSO_PAGE_LIST_SELECTOR
    } else {
        DEFAULT_PAGE_LIST_SELECTOR
    };
    let img_sel = parse_selector(selector)?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: response_url.to_owned(),
            image_url: Some(without_size(&img_attr(base, img))),
            music_key: None,
        })
        .collect())
}

fn universo_post_boxes(doc: &Html) -> Result<Vec<ElementRef<'_>>, SourceError> {
    let post_sel = parse_selector("div.meio div.post[itemscope]")?;
    let gallery_sel = parse_selector(GALLERY_LINK_SELECTOR)?;
    Ok(doc
        .select(&post_sel)
        .filter(|el| el.select(&gallery_sel).next().is_some())
        .collect())
}

fn list_item_links(
    root: ElementRef<'_>,
    item_css: &str,
    needle_lower: &str,
) -> Result<Vec<String>, SourceError> {
    let item_sel = parse_selector(item_css)?;
    let link_sel = parse_selector("a")?;
    let mut out = Vec::new();
    for li in root.select(&item_sel) {
        if jsoup_text(li).to_lowercase().contains(needle_lower) {
            for link in li.select(&link_sel) {
                out.push(jsoup_text(link));
            }
        }
    }
    Ok(out)
}

fn first_attr<'a>(root: ElementRef<'a>, css: &str, attr: &str) -> Result<&'a str, SourceError> {
    let sel = parse_selector(css)?;
    Ok(root
        .select(&sel)
        .find_map(|el| el.attr(attr))
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::site;

    #[test]
    fn parses_universo_hentai_list_skipping_hd_videos() -> Result<(), SourceError> {
        let config = site("universohentai").map_err(SourceError::Other)?;
        let doc = Html::parse_document(
            r#"
            <div class="meio">
              <div class="videos">
                <div class="video">
                  <a href="https://universohentai.com/video-hd/">
                    <span class="selo-hd">HD</span>
                    <span class="video-titulo">Video Only</span>
                    <img class="wp-post-image" src="https://universohentai.com/v.jpg">
                  </a>
                </div>
                <div class="video">
                  <a href="https://universohentai.com/galeria-1/">
                    <span class="video-titulo">Doujin One</span>
                    <img class="wp-post-image" src="https://universohentai.com/d-360x500.jpg">
                  </a>
                </div>
              </div>
              <ul class="paginacao"><li class="next"><a href="/page/2/">Next</a></li></ul>
            </div>
            "#,
        );
        let page = parse_manga_list(&doc, &config)?;
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "/galeria-1/"
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("Doujin One")
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .thumbnail_url
                .as_deref(),
            Some("https://universohentai.com/d-360x500.jpg")
        );
        assert!(page.has_next_page);
        Ok(())
    }

    #[test]
    fn parses_universo_hentai_details_chapters_and_pages() -> Result<(), SourceError> {
        let config = site("universohentai").map_err(SourceError::Other)?;
        let doc = Html::parse_document(
            r#"
            <head>
              <meta property="article:published_time" content="2026-11-10T12:00:00+00:00">
            </head>
            <body>
              <div class="meio">
                <div class="post" itemscope>
                  <h1 class="post-titulo">Test Doujin</h1>
                  <div class="paginaPostThumb">
                    <img class="wp-post-image" src="https://universohentai.com/cover-300x400.jpg">
                  </div>
                  <ul class="paginaPostItens">
                    <li>Artista: <a href="/a">Artist Name</a></li>
                    <li>Categorias: <a href="/c1">Cat 1</a>, <a href="/c2">Cat 2</a></li>
                    <li>Tradutor: <a href="/t">Scan Name</a></li>
                  </ul>
                  <a title="Abrir galeria" href="https://universohentai.com/galeria/test/">Ler</a>
                </div>
              </div>
            </body>
            "#,
        );
        let details = parse_details(&doc, &config)?;
        assert_eq!(details.title.as_deref(), Some("Test Doujin"));
        assert_eq!(details.author.as_deref(), Some("Artist Name"));
        assert_eq!(details.genre.as_deref(), Some("Cat 1, Cat 2"));
        assert_eq!(details.description, None);
        assert_eq!(details.status, 2);
        assert_eq!(
            details.thumbnail_url.as_deref(),
            Some("https://universohentai.com/cover.jpg")
        );

        let chapters = parse_chapters(&doc, "https://universohentai.com/post/", &config)?;
        assert_eq!(chapters.len(), 1);
        assert_eq!(
            chapters.first().expect("expected test fixture entry").url,
            "/galeria/test/"
        );
        assert_eq!(
            chapters.first().expect("expected test fixture entry").name,
            "Capítulo único"
        );
        assert_eq!(
            chapters
                .first()
                .expect("expected test fixture entry")
                .scanlator
                .as_deref(),
            Some("Scan Name")
        );
        assert_eq!(
            chapters
                .first()
                .expect("expected test fixture entry")
                .date_upload,
            parse_published_date("2026-11-10T12:00:00+00:00")
        );

        let gallery_doc = Html::parse_document(
            r##"
            <div class="meio">
              <div class="galeria">
                <div class="galeria-foto">
                  <a href="#"><img data-src="https://universohentai.com/img/01-150x150.jpg" src="/ph.jpg"></a>
                  <a href="#"><img src="/img/02-360x500.png"></a>
                </div>
              </div>
            </div>
            "##,
        );
        let base = Url::parse("https://universohentai.com/galeria/test/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let pages = parse_pages(&gallery_doc, &base, base.as_str(), &config)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://universohentai.com/img/01.jpg")
        );
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://universohentai.com/img/02.png")
        );
        Ok(())
    }

    #[test]
    fn default_chapters_empty_when_no_pages_present() -> Result<(), SourceError> {
        let config = site("hentaitokyo").map_err(SourceError::Other)?;
        let doc = Html::parse_document(
            r#"<div class="meio"><div class="post-box"><h1 class="post-titulo">No Images</h1></div></div>"#,
        );
        let chapters = parse_chapters(&doc, "https://hentaitokyo.net/no-images/", &config)?;
        assert_eq!(chapters, Vec::new());
        Ok(())
    }
}

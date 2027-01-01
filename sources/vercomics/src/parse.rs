use ext_common::api::{MangasPage, Page, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::html::{abs_url, img_attr, inside_noscript, jsoup_text, parse_selector, strip_domain};

pub(crate) fn parse_manga_list(
    doc: &Html,
    base: &Url,
    pp_layout: bool,
) -> Result<MangasPage, SourceError> {
    if pp_layout {
        parse_pp_manga_list(doc, base)
    } else {
        parse_default_manga_list(doc, base)
    }
}

fn parse_pp_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let section_sel = parse_selector("section.pp-section")?;
    let random_more_sel = parse_selector(".pp-random-more")?;
    let card_sel = parse_selector("article.pp-card:not(.pp-card-pinned)")?;
    let link_sel = parse_selector("a.pp-card-link")?;
    let title_sel = parse_selector("h3.pp-card-title")?;
    let img_sel = parse_selector("img")?;
    let next_sel = parse_selector("a.next.page-numbers")?;

    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let in_valid_section = card
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|ancestor| {
                section_sel.matches(&ancestor) && ancestor.select(&random_more_sel).next().is_none()
            });
        if !in_valid_section {
            continue;
        }
        let link = card
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing a.pp-card-link".to_owned()))?;
        let heading = link
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing h3.pp-card-title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(heading)),
            thumbnail_url: link
                .select(&img_sel)
                .next()
                .and_then(|img| img_attr(base, img)),
            ..SManga::default()
        });
    }

    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn parse_default_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let entry_sel = parse_selector(".entry")?;
    let h1_sel = parse_selector("h1")?;
    let popimg_sel = parse_selector("a.popimg")?;
    let img_sel = parse_selector("img")?;
    let next_sel = parse_selector("div.wp-pagenavi > span.current + a")?;

    let mut mangas = Vec::new();
    for entry in doc.select(&entry_sel) {
        if !has_header_h1_sibling_ancestor(entry, &h1_sel) {
            continue;
        }
        let manga = if let Some(link) = entry.select(&popimg_sel).next() {
            SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(
                    link.select(&img_sel)
                        .next()
                        .and_then(|img| img.attr("alt"))
                        .unwrap_or_default()
                        .to_owned(),
                ),
                thumbnail_url: link
                    .select(&img_sel)
                    .find(|img| !inside_noscript(*img))
                    .and_then(|img| img_attr(base, img)),
                ..SManga::default()
            }
        } else {
            SManga::default()
        };
        mangas.push(manga);
    }

    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn has_header_h1_sibling_ancestor(el: ElementRef<'_>, h1_sel: &Selector) -> bool {
    el.ancestors().filter_map(ElementRef::wrap).any(|ancestor| {
        ancestor
            .prev_siblings()
            .filter_map(ElementRef::wrap)
            .any(|sibling| {
                sibling.value().name() == "header" && sibling.select(h1_sel).next().is_some()
            })
    })
}

pub(crate) fn parse_details(
    doc: &Html,
    manga_url: &str,
    base_url: &str,
    genre_suffix: &str,
    pp_layout: bool,
) -> Result<(SManga, Vec<(String, String)>), SourceError> {
    let details_sel = parse_selector(if pp_layout {
        "article.pp-single"
    } else {
        "div.tax_post"
    })?;
    let mut manga = SManga {
        url: manga_url.to_owned(),
        title: Some(String::new()),
        ..SManga::default()
    };
    let mut discovered = Vec::new();

    if doc.select(&details_sel).next().is_some() {
        manga.status = 2;
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        let genre_links = select_genre_links(doc, pp_layout)?;
        let prefix = format!("{base_url}/{genre_suffix}/");
        let mut names = Vec::with_capacity(genre_links.len());
        for link in genre_links {
            let raw_text = jsoup_text(link);
            let stripped = raw_text.strip_prefix('#').unwrap_or(&raw_text);
            let text = capitalize_first(stripped);
            let href = link.attr("href").unwrap_or_default();
            let after = href.split_once(&prefix).map_or(href, |(_, tail)| tail);
            let slug = after.strip_suffix('/').unwrap_or(after).to_owned();
            discovered.push((text.clone(), slug));
            names.push(text);
        }
        manga.genre = Some(names.join(", "));
    }

    Ok((manga, discovered))
}

fn select_genre_links(doc: &Html, pp_layout: bool) -> Result<Vec<ElementRef<'_>>, SourceError> {
    if pp_layout {
        let sel = parse_selector("div.pp-taglist a.pp-tag")?;
        return Ok(doc.select(&sel).collect());
    }
    let box_sel = parse_selector("div.tax_box")?;
    let title_sel = parse_selector("div.title")?;
    let tag_sel = parse_selector("a[rel=tag]")?;
    let mut links = Vec::new();
    for tax_box in doc.select(&box_sel) {
        let has_etiquetas = tax_box
            .select(&title_sel)
            .any(|title| jsoup_text(title).to_lowercase().contains("etiquetas"));
        if has_etiquetas {
            links.extend(tax_box.select(&tag_sel));
        }
    }
    Ok(links)
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::with_capacity(text.len());
            for upper in first.to_uppercase() {
                out.push(upper);
            }
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}

pub(crate) fn parse_pages(
    doc: &Html,
    base: &Url,
    pp_layout: bool,
) -> Result<Vec<Page>, SourceError> {
    let imgs: Vec<ElementRef<'_>> = if pp_layout {
        let sel = parse_selector("div.pp-comic-content img")?;
        doc.select(&sel).collect()
    } else {
        let all_img_sel = parse_selector("img")?;
        let filtered_sel = parse_selector(
            "div.wp-content p > img, div.wp-content div#lector > img, div.wp-content > figure img",
        )?;
        let plain_sel =
            parse_selector("div.wp-content > img, div.wp-content > p img, div.post-imgs > img")?;
        doc.select(&all_img_sel)
            .filter(|img| {
                (filtered_sel.matches(img) && !inside_noscript(*img)) || plain_sel.matches(img)
            })
            .collect()
    };

    Ok(imgs
        .into_iter()
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(img_attr(base, img).unwrap_or_else(|| abs_url(base, img, "src"))),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(raw: &str) -> Url {
        Url::parse(raw).unwrap()
    }

    #[test]
    fn default_list_matches_header_h1_sibling_entries() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <main>
              <header><h1>Porno</h1></header>
              <div class="list">
                <div class="entry">
                  <a class="popimg" href="https://chochox.com/comic-1/">
                    <noscript><img src="https://chochox.com/fallback.jpg" alt="Comic 1"></noscript>
                    <img data-src="https://chochox.com/real.jpg" alt="Comic 1">
                  </a>
                </div>
              </div>
              <div class="wp-pagenavi"><span class="current">1</span><a href="/porno/page/2">2</a></div>
            </main>
            <aside><div class="entry"><a class="popimg" href="/ignored/"><img alt="Ignored" src="/x.jpg"></a></div></aside>
            "#,
        );
        let page = parse_manga_list(&doc, &base("https://chochox.com/porno/page/1"), false)?;
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "/comic-1/"
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("Comic 1")
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .thumbnail_url
                .as_deref(),
            Some("https://chochox.com/real.jpg")
        );
        assert!(page.has_next_page);
        Ok(())
    }

    #[test]
    fn pp_list_skips_random_more_and_pinned_cards() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <section class="pp-section">
              <div class="pp-random-more">More</div>
              <article class="pp-card"><a class="pp-card-link" href="/skip/"><h3 class="pp-card-title">Skip</h3></a></article>
            </section>
            <section class="pp-section">
              <article class="pp-card pp-card-pinned"><a class="pp-card-link" href="/pin/"><h3 class="pp-card-title">Pinned</h3></a></article>
              <article class="pp-card">
                <a class="pp-card-link" href="https://vercomicsporno.com/a-comic">
                  <img data-src="https://vercomicsporno.com/a.jpg">
                  <h3 class="pp-card-title">A Comic</h3>
                </a>
              </article>
            </section>
            <a class="next page-numbers" href="/tags/anal/page/2">Next</a>
            "#,
        );
        let page = parse_manga_list(&doc, &base("https://vercomicsporno.com/tags/anal"), true)?;
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "/a-comic"
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("A Comic")
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .thumbnail_url
                .as_deref(),
            Some("https://vercomicsporno.com/a.jpg")
        );
        assert!(page.has_next_page);
        Ok(())
    }

    #[test]
    fn details_extract_and_normalize_tags() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="tax_post">
              <div class="tax_box">
                <div class="title">Etiquetas:</div>
                <a rel="tag" href="https://chochox.com/tag/full-color/">#full color</a>
                <a rel="tag" href="https://chochox.com/tag/milfs/">milfs</a>
              </div>
              <div class="tax_box">
                <div class="title">Otros:</div>
                <a rel="tag" href="https://chochox.com/tag/ignored/">ignored</a>
              </div>
            </div>
            "#,
        );
        let (manga, discovered) =
            parse_details(&doc, "/comic-1/", "https://chochox.com", "tag", false)?;
        assert_eq!(manga.status, 2);
        assert_eq!(manga.update_strategy, UpdateStrategy::OnlyFetchOnce);
        assert_eq!(manga.genre.as_deref(), Some("Full color, Milfs"));
        assert_eq!(
            discovered,
            vec![
                ("Full color".to_owned(), "full-color".to_owned()),
                ("Milfs".to_owned(), "milfs".to_owned()),
            ]
        );
        Ok(())
    }

    #[test]
    fn pages_filter_noscript_on_default_layout() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="wp-content">
              <figure>
                <noscript><img src="https://chochox.com/ns.jpg"></noscript>
                <img data-lazy-src="https://chochox.com/1.jpg">
              </figure>
              <img src="https://chochox.com/2.jpg">
            </div>
            "#,
        );
        let pages = parse_pages(&doc, &base("https://chochox.com/comic-1/"), false)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://chochox.com/1.jpg")
        );
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://chochox.com/2.jpg")
        );
        Ok(())
    }
}

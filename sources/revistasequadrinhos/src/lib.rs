mod filters;
mod html;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{CATEGORIES, TAGS};
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://revistasequadrinhos.com";

const CATEGORY_POSITION: i32 = 2;
const TAG_POSITION: i32 = 5;

pub struct RevistasEQuadrinhos {
    info: SourceInfo,
    net: Net,
}

impl RevistasEQuadrinhos {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 1_455_091_782_657_313_638,
                name: "Revistas e Quadrinhos".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Revistas e Quadrinhos ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let item_sel = parse_selector("ul.videos > li")?;
        let link_sel = parse_selector("a.titulo")?;
        let img_sel = parse_selector("div.thumb-conteudo img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_sel) {
            let link = item
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("Manga URL is mandatory".to_owned()))?;
            let thumbnail_url = item
                .select(&img_sel)
                .next()
                .map(|img| abs_url(&base, img, "src"));
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url,
                ..SManga::default()
            });
        }
        let next_sel = parse_selector(".paginacao li.next")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }
}

fn build_url(segments: &[&str], page: i32, query: Option<&str>) -> String {
    let mut parts: Vec<String> = segments
        .iter()
        .map(|segment| (*segment).to_owned())
        .collect();
    if page > 1 {
        parts.push("page".to_owned());
        parts.push(page.to_string());
    }
    let mut url = String::from(BASE_URL);
    url.push('/');
    url.push_str(&parts.join("/"));
    if let Some(query) = query {
        url.push_str("?s=");
        let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
        url.push_str(&encoded.replace('+', "%20"));
    }
    url
}

fn uri_part<'a>(
    table: &'a [(&'a str, &'a str)],
    changes: &[FilterChange],
    position: i32,
) -> &'a str {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| table.get(state))
        .map_or("", |(_, value)| *value)
}

fn filter_select(name: &str, table: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: table.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: 0,
    }
}

fn parse_manga_update(
    manga: &SManga,
    doc: &Html,
    chapter_path: &str,
) -> Result<MangaUpdate, SourceError> {
    let title_sel = parse_selector(".post-conteudo h1")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("Manga title is mandatory".to_owned()))?;
    let paragraph_sel = parse_selector(".post-texto p")?;
    let description = doc
        .select(&paragraph_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join("\n");
    let tag_sel = parse_selector(".post-tags a")?;
    let genre = doc
        .select(&tag_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let image_sel = parse_selector(r#"meta[property="og:image"]"#)?;
    let thumbnail_url = doc
        .select(&image_sel)
        .next()
        .map(|meta| meta.attr("content").unwrap_or_default().to_owned());
    let details = SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url,
        description: Some(description),
        genre: Some(genre),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    };
    let time_sel = parse_selector(r#"meta[property="article:published_time"]"#)?;
    let date_upload = doc
        .select(&time_sel)
        .next()
        .and_then(|meta| meta.attr("content"))
        .map_or(0, parse_instant);
    let chapter = SChapter {
        url: chapter_path.to_owned(),
        name: "Capítulo Único".to_owned(),
        date_upload,
        chapter_number: -1.0,
        ..SChapter::default()
    };
    Ok(MangaUpdate {
        manga: details,
        chapters: vec![chapter],
        related: None,
    })
}

fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let gallery_sel = parse_selector("div.dgwt-jg-gallery figure.dgwt-jg-item a")?;
    let mut pages: Vec<Page> = Vec::new();
    for (index, anchor) in doc.select(&gallery_sel).enumerate() {
        pages.push(Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, anchor, "href")),
            music_key: None,
        });
    }
    if !pages.is_empty() {
        return Ok(pages);
    }
    let img_sel = parse_selector(".post-texto img")?;
    for (index, img) in doc.select(&img_sel).enumerate() {
        let src = abs_url(base, img, "src");
        let image_url = if src.is_empty() {
            abs_url(base, img, "data-lazy-src")
        } else {
            src
        };
        pages.push(Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        });
    }
    Ok(pages)
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[async_trait]
impl Source for RevistasEQuadrinhos {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Nota: Ignorado se usar pesquisa de texto.".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            filter_select("Categorias", CATEGORIES),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Nota: Ignorado se escolher uma categoria.".to_owned(),
            },
            filter_select("Tags", TAGS),
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_list(build_url(&["category", "popular-comics"], page, None))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_list(build_url(&[], page, None)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query
            .parse::<Url>()
            .is_ok_and(|url| url.scheme() == "http" || url.scheme() == "https")
        {
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        if !query.is_empty() {
            return self
                .fetch_manga_list(build_url(&[], page, Some(query)))
                .await;
        }
        let category = uri_part(CATEGORIES, filters, CATEGORY_POSITION);
        let tag = uri_part(TAGS, filters, TAG_POSITION);
        let segments: Vec<&str> = if !category.is_empty() {
            vec!["category", category]
        } else if !tag.is_empty() {
            vec!["tag", tag]
        } else {
            Vec::new()
        };
        self.fetch_manga_list(build_url(&segments, page, None))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let chapter_path = Url::parse(&response.url)
            .map_or_else(|_| strip_domain(&response.url), |url| url.path().to_owned());
        let doc = Html::parse_document(&response.text());
        parse_manga_update(&manga, &doc, &chapter_path)
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        parse_pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_same_urls_as_the_original() {
        assert_eq!(build_url(&[], 1, None), "https://revistasequadrinhos.com/");
        assert_eq!(
            build_url(&[], 2, None),
            "https://revistasequadrinhos.com/page/2"
        );
        assert_eq!(
            build_url(&["category", "popular-comics"], 2, None),
            "https://revistasequadrinhos.com/category/popular-comics/page/2"
        );
        assert_eq!(
            build_url(&[], 1, Some("love")),
            "https://revistasequadrinhos.com/?s=love"
        );
        assert_eq!(
            build_url(&[], 2, Some("love")),
            "https://revistasequadrinhos.com/page/2?s=love"
        );
        assert_eq!(
            build_url(&["tag", "hq-comics"], 1, None),
            "https://revistasequadrinhos.com/tag/hq-comics"
        );
        assert_eq!(
            build_url(&[], 1, Some("a b&c")),
            "https://revistasequadrinhos.com/?s=a%20b%26c"
        );
    }

    #[test]
    fn filter_tables_match_the_original_entries() {
        assert_eq!(CATEGORIES.len(), 59);
        assert_eq!(TAGS.len(), 534);
        assert_eq!(
            *CATEGORIES.first().unwrap(),
            ("Selecione uma categoria", "")
        );
        assert_eq!(*CATEGORIES.get(1).unwrap(), ("Ben 10", "ben-10"));
        assert_eq!(*TAGS.first().unwrap(), ("Selecione uma tag", ""));
        assert!(CATEGORIES.contains(&("Revistas", "revistas")));
        assert!(CATEGORIES.contains(&("Tradução Exclusiva", "traducao-exclussiva")));
        assert!(TAGS.contains(&("Peitões", "peitoes")));
    }

    #[test]
    fn uri_part_reads_the_selected_state() {
        let change = FilterChange {
            position: CATEGORY_POSITION,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(uri_part(CATEGORIES, &[change], CATEGORY_POSITION), "ben-10");
        assert_eq!(uri_part(TAGS, &[], TAG_POSITION), "");
    }

    #[test]
    fn parses_iso_instants() {
        assert_eq!(
            parse_instant("2026-12-02T19:29:24+00:00"),
            1_796_239_764_000
        );
        assert_eq!(parse_instant("2026-12-02T19:29:24Z"), 1_796_239_764_000);
        assert_eq!(parse_instant("not a date"), 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;

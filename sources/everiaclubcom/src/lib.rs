#[cfg(target_arch = "wasm32")]
mod wasm;

mod query;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::query::query_encode;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.everiaclub.com";
const SOURCE_ID: i64 = 8_698_756_602_692_547_891;
const STATUS_COMPLETED: i32 = 2;

const CATEGORIES: [(&str, &str); 7] = [
    ("Any", ""),
    ("Gravure", "Gravure.html"),
    ("Japan", "Japan.html"),
    ("Korea", "Korea.html"),
    ("Thailand", "Thailand.html"),
    ("Chinese", "Chinese.html"),
    ("Cosplay", "Cosplay.html"),
];

pub struct EveriaClubCom {
    info: SourceInfo,
    net: Net,
}

impl EveriaClubCom {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "EveriaClub (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("EveriaClub (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_doc(&self, url: &str) -> Result<Html, SourceError> {
        let response = self
            .net
            .send(Request::get(canonical(url)?))
            .await?
            .success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn parse_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let doc = self.fetch_doc(url).await?;
        let cards = selector(".mainleft .leftp > a")?;
        let mut mangas = Vec::new();
        for card in doc.select(&cards) {
            mangas.push(manga_from_element(card)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(&doc)?,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn canonical(url: &str) -> Result<String, SourceError> {
    Url::parse(url)
        .map(Into::into)
        .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))
}

fn href_to_path(href: &str) -> String {
    href.strip_prefix(BASE_URL).unwrap_or(href).to_owned()
}

fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    Html::parse_fragment(text).root_element().text().collect()
}

fn manga_from_element(card: ElementRef<'_>) -> Result<SManga, SourceError> {
    let href = card.attr("href").unwrap_or_default();
    let image = card
        .select(&selector("img")?)
        .next()
        .ok_or_else(|| SourceError::Other("card without an image".to_owned()))?;
    Ok(SManga {
        url: href_to_path(href),
        title: Some(unescape_entities(image.attr("title").unwrap_or_default())),
        thumbnail_url: img_src(image),
        ..SManga::default()
    })
}

fn img_src(image: ElementRef<'_>) -> Option<String> {
    ["data-original", "data-lazy-src", "data-src", "src"]
        .iter()
        .find_map(|attribute| image.attr(attribute))
        .map(str::to_owned)
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let current = selector("span.current")?;
    let Some(current) = doc.select(&current).next() else {
        return Ok(false);
    };
    let Some(item) = current.parent().and_then(ElementRef::wrap) else {
        return Ok(false);
    };
    let next = item.next_siblings().find_map(ElementRef::wrap);
    Ok(next.is_some_and(|next| {
        next.value().name() == "li"
            && next
                .children()
                .filter_map(ElementRef::wrap)
                .any(|child| child.value().name() == "a")
    }))
}

fn parse_genre(doc: &Html) -> Result<String, SourceError> {
    let spans = selector("div.end span")?;
    let Some(marker) = doc
        .select(&spans)
        .find(|span| jsoup_text(*span).to_lowercase().contains("tags:"))
    else {
        return Ok(String::new());
    };
    let mut genre = Vec::new();
    for sibling in marker.next_siblings().filter_map(ElementRef::wrap) {
        if sibling.value().name() != "a" {
            continue;
        }
        for child in sibling.children().filter_map(ElementRef::wrap) {
            if child.value().name() == "p" && has_class(child, "tags") {
                genre.push(own_text(child));
            }
        }
    }
    Ok(genre.join(", "))
}

fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element
        .attr("class")
        .is_some_and(|names| names.split_whitespace().any(|name| name == class))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

#[async_trait]
impl Source for EveriaClubCom {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "NOTE: Only one filter will be applied!".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Text {
                name: "Tag".to_owned(),
                default: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let doc = self.fetch_doc(BASE_URL).await?;
        let cards = selector(".mainright li a")?;
        let mut mangas = Vec::new();
        for card in doc.select(&cards) {
            mangas.push(manga_from_element(card)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_manga_list(&format!("{BASE_URL}/?page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let tag = filters
            .iter()
            .find(|change| change.position == 2)
            .and_then(|change| change.text_state.clone())
            .unwrap_or_default();
        let category = filters
            .iter()
            .find(|change| change.position == 3)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        let url = if !tag.trim().is_empty() {
            let mut url =
                Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("cannot build a tag url".to_owned()))?
                .extend(["tags", tag.as_str(), &page.to_string()]);
            url.into()
        } else if category != 0 {
            let uri = CATEGORIES.get(category).map_or("", |(_, uri)| *uri);
            format!("{BASE_URL}/{uri}?page={page}")
        } else if !query.trim().is_empty() {
            format!(
                "{BASE_URL}/search/?keyword={}&page={page}",
                query_encode(query)
            )
        } else {
            format!("{BASE_URL}/?page={page}")
        };
        self.parse_manga_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut manga = manga;
        if fetch_details {
            let doc = self.fetch_doc(&format!("{BASE_URL}{}", manga.url)).await?;
            manga.genre = Some(parse_genre(&doc)?);
            manga.status = STATUS_COMPLETED;
        }
        manga.initialized = true;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Gallery".to_owned(),
            chapter_number: 1.0,
            date_upload: 0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let doc = self
            .fetch_doc(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        let images = selector(".mainleft img")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: img_src(image),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.clone().ok_or(SourceError::Unsupported)?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn raw_paths_are_percent_encoded_for_the_request() {
        assert_eq!(
            canonical("https://www.everiaclub.com/a b(c)").unwrap(),
            "https://www.everiaclub.com/a%20b(c)"
        );
        assert_eq!(
            canonical("https://www.everiaclub.com/中").unwrap(),
            "https://www.everiaclub.com/%E4%B8%AD"
        );
    }

    #[test]
    fn titles_are_unescaped_a_second_time() {
        assert_eq!(unescape_entities("A &#8211; B"), "A – B");
        assert_eq!(unescape_entities("C &#038; D"), "C & D");
        assert_eq!(unescape_entities("plain"), "plain");
    }

    #[test]
    fn domains_are_stripped_from_hrefs() {
        assert_eq!(href_to_path("/kk1bTitle"), "/kk1bTitle");
        assert_eq!(
            href_to_path("https://www.everiaclub.com/kk1bTitle"),
            "/kk1bTitle"
        );
    }

    #[test]
    fn image_sources_prefer_the_lazy_attributes() {
        let doc = Html::parse_fragment(
            r#"<img src="/static/loading.jpg" data-original="https://cdn/x.jpg">"#,
        );
        let image = doc.select(&selector("img").unwrap()).next().unwrap();
        assert_eq!(img_src(image).as_deref(), Some("https://cdn/x.jpg"));
        let doc = Html::parse_fragment(r#"<img src="/static/loading.jpg">"#);
        let image = doc.select(&selector("img").unwrap()).next().unwrap();
        assert_eq!(img_src(image).as_deref(), Some("/static/loading.jpg"));
    }

    #[test]
    fn a_current_page_number_followed_by_a_link_has_a_next_page() {
        let doc = Html::parse_fragment(
            r#"<ul class="pagination">
                <li><span class="current">1</span></li><li><a href="?page=2">2</a></li>
            </ul>"#,
        );
        assert!(has_next_page(&doc).unwrap());
        let doc = Html::parse_fragment(
            r#"<ul class="pagination">
                <li><span class="current">2</span></li><li class="disabled"><span>2</span></li>
            </ul>"#,
        );
        assert!(!has_next_page(&doc).unwrap());
    }

    #[test]
    fn tag_links_after_the_marker_become_the_genre() {
        let doc = Html::parse_fragment(
            r#"<div class="end">
                <span>Tags:</span><a href="/tags/a"><p class="tags">Jun Amaki 天木じゅん</p></a>
                <a href="/tags/b"><p class="tags">Shukan Post 週刊ポスト</p></a>
            </div>"#,
        );
        assert_eq!(
            parse_genre(&doc).unwrap(),
            "Jun Amaki 天木じゅん, Shukan Post 週刊ポスト"
        );
    }

    #[test]
    fn category_uris_map_to_their_files() {
        assert_eq!(CATEGORIES[0].1, "");
        assert_eq!(CATEGORIES[1].1, "Gravure.html");
        assert_eq!(CATEGORIES[6].1, "Cosplay.html");
    }
}

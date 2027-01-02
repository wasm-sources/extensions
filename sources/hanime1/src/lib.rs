#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, SChapter, SManga,
    Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hanimeone.me";
const SOURCE_ID: i64 = 2_853_734_405_579_058_222;
const SOURCE_NAME: &str = "Hanime1.me";

pub struct Hanime1 {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(jsoup_text).collect::<Vec<_>>().join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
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

fn resolve(base: &Url, raw: &str) -> String {
    base.join(raw.trim())
        .map_or_else(|_| raw.to_owned(), Into::into)
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn following_siblings<'a>(start: ElementRef<'a>, sel: &Selector) -> Vec<ElementRef<'a>> {
    start
        .next_siblings()
        .filter_map(ElementRef::wrap)
        .filter(|element| sel.matches(element))
        .collect()
}

fn heading_cards<'a>(
    doc: &'a Html,
    heading: &str,
    card: &Selector,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let headings = selector("h3")?;
    let Some(found) = doc
        .select(&headings)
        .find(|element| own_text(*element).contains(heading))
    else {
        return Ok(Vec::new());
    };
    Ok(following_siblings(found, card))
}

fn card_to_manga(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let anchors = selector("a")?;
    let titles = selector("div.comic-rows-videos-title")?;
    let images = selector("img")?;
    let url = card
        .select(&anchors)
        .find_map(|anchor| anchor.attr("href"))
        .map_or_else(String::new, |href| resolve(base, href));
    Ok(SManga {
        url: strip_domain(&url),
        title: Some(elements_text(card.select(&titles))),
        thumbnail_url: card
            .select(&images)
            .find_map(|image| image.attr("data-srcset"))
            .map(extra_src),
        ..SManga::default()
    })
}

fn extra_src(value: &str) -> String {
    value.split(',').next().unwrap_or(value).to_owned()
}

fn select_info(brief: Option<ElementRef<'_>>, key: &str) -> Result<Option<String>, SourceError> {
    let Some(brief) = brief else {
        return Ok(None);
    };
    let all = selector("*")?;
    let needle = key.to_lowercase();
    let Some(holder) = brief
        .select(&all)
        .find(|element| own_text(*element).to_lowercase().contains(&needle))
    else {
        return Ok(None);
    };
    let tags = selector("div.no-select")?;
    Ok(Some(elements_text(holder.select(&tags))))
}

fn parse_details(
    doc: &Html,
    fallback_title: Option<&str>,
    url: &str,
) -> Result<SManga, SourceError> {
    let headings = selector("h3.title.comics-metadata-top-row")?;
    let brief = doc
        .select(&headings)
        .next()
        .and_then(|heading| heading.parent())
        .and_then(ElementRef::wrap);
    let titles = selector(".title.comics-metadata-top-row")?;
    let title = brief
        .and_then(|element| element.select(&titles).next())
        .map(jsoup_text)
        .or_else(|| fallback_title.map(str::to_owned));
    let covers = selector("div.col-md-4 img")?;
    let thumbnail_url = brief
        .and_then(|element| element.parent())
        .and_then(ElementRef::wrap)
        .map(|row| {
            row.select(&covers)
                .find_map(|image| image.attr("data-srcset"))
                .map_or_else(String::new, extra_src)
        });
    let author = select_info(brief, "作者：")?.or(select_info(brief, "社團：")?);
    let genres = select_info(brief, "分類：")?.map_or_default(|s| {
        s.split(", ")
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect()
    });
    Ok(SManga {
        url: url.to_owned(),
        title,
        author,
        genres,
        thumbnail_url,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url, request_url: &str) -> Result<Vec<SChapter>, SourceError> {
    let cards = selector("div.comic-rows-videos-div")?;
    let anchors = selector("a")?;
    let titles = selector("div.comic-rows-videos-title")?;
    let mut chapters = Vec::new();
    for card in heading_cards(doc, "相關集數列表", &cards)? {
        let comic_url = card
            .select(&anchors)
            .find_map(|anchor| anchor.attr("href"))
            .map_or_else(String::new, |href| resolve(base, href));
        let title = elements_text(card.select(&titles));
        let name = if request_url == comic_url {
            format!("當前：{title}")
        } else {
            format!("關聯：{title}")
        };
        let url = strip_domain(&format!("{comic_url}/1"));
        chapters.push(SChapter {
            url,
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        });
    }
    if chapters.is_empty() {
        chapters.push(SChapter {
            url: strip_domain(&format!("{request_url}/1")),
            name: "單章節".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

impl Hanime1 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let final_url = response.url;
        let base = Url::parse(&final_url)
            .map_err(|error| SourceError::Other(format!("invalid url {final_url}: {error}")))?;
        Ok((doc, base, final_url))
    }

    async fn thumb_extensions(
        &self,
        comic_url: &str,
    ) -> Result<HashMap<String, String>, SourceError> {
        let (doc, _, _) = self.get_doc(comic_url).await?;
        let anchors = selector("a[href]")?;
        let images = selector("img[data-srcset]")?;
        let prefix = format!("{comic_url}/");
        let mut extensions = HashMap::new();
        for anchor in doc.select(&anchors) {
            let Some(href) = anchor.attr("href") else {
                continue;
            };
            if !href.starts_with(&prefix) {
                continue;
            }
            let Some(image) = anchor.select(&images).next() else {
                continue;
            };
            let number = href.rsplit('/').next().unwrap_or("");
            let ext = image
                .attr("data-srcset")
                .map(extra_src)
                .and_then(|src| src.rsplit('.').next().map(str::to_owned))
                .unwrap_or_default();
            extensions.insert(number.to_owned(), ext);
        }
        Ok(extensions)
    }
}

#[async_trait]
impl Source for Hanime1 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Sort".to_owned(),
            values: ["最新", "熱門：本日", "熱門：本週", "熱門：所有"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            default: 0,
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<ext_common::api::Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_doc(&format!("{BASE_URL}/comics")).await?;
        let cards = selector("div.comic-rows-videos-div")?;
        let mangas = heading_cards(&doc, "發燒漫畫", &cards)?
            .into_iter()
            .map(|card| card_to_manga(card, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self
            .get_doc(&format!("{BASE_URL}/comics?page={page}"))
            .await?;
        let cards = selector("div.comic-rows-videos-div")?;
        let pagination = selector("ul.pagination a[rel=next]")?;
        let mangas = heading_cards(&doc, "最新上傳", &cards)?
            .into_iter()
            .map(|card| card_to_manga(card, &base))
            .collect::<Result<Vec<_>, _>>()?;
        let has_next_page = doc.select(&pagination).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!(
            "{BASE_URL}/comics/search?query={}&page={page}",
            encode_query(query)
        );
        let sort = filters.iter().find(|change| change.position == 0);
        let selected = sort.and_then(|change| change.select_state);
        if let Some(selected) = selected
            && let Some(value) = ["", "popular-today", "popular-week", "popular"]
                .get(usize::try_from(selected).unwrap_or(usize::MAX))
            && !value.is_empty()
        {
            url.push_str("&sort=");
            url.push_str(value);
        }
        let (doc, base, _) = self.get_doc(&url).await?;
        let cards = selector("div#comics-search-tag-top-row + div div.comic-rows-videos-div")?;
        let pagination = selector("ul.pagination a[rel=next]")?;
        let mangas = doc
            .select(&cards)
            .map(|card| card_to_manga(card, &base))
            .collect::<Result<Vec<_>, _>>()?;
        let has_next_page = doc.select(&pagination).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, request_url) = self.get_doc(&Self::manga_url(&manga)).await?;
        let mut updated = parse_details(&doc, manga.title.as_deref(), &manga.url)?;
        updated.initialized = true;
        let chapters = parse_chapters(&doc, &base, &request_url)?;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let (data_extension, data_prefix, page_size, comic_url) = {
            let (doc, _, _) = self.get_doc(&chapter_url).await?;
            let current = selector("img#current-page-image")?;
            let image = doc.select(&current).next();
            let data_extension = image
                .and_then(|element| element.attr("data-extension"))
                .unwrap_or("")
                .to_owned();
            let data_prefix = image
                .and_then(|element| element.attr("data-prefix"))
                .unwrap_or("")
                .to_owned();
            let nav = selector(".comic-show-content-nav")?;
            let page_size = doc
                .select(&nav)
                .find_map(|element| element.attr("data-pages"))
                .unwrap_or("")
                .trim()
                .parse::<i32>()
                .map_err(|error| {
                    SourceError::Other(format!("invalid page count on {chapter_url}: {error}"))
                })?;
            let comic_url = chapter_url.rfind('/').map_or_else(
                || chapter_url.clone(),
                |index| chapter_url[..index].to_owned(),
            );
            (data_extension, data_prefix, page_size, comic_url)
        };
        let extensions = self.thumb_extensions(&comic_url).await?;
        Ok((0..page_size)
            .map(|index| {
                let number = (index + 1).to_string();
                let ext = extensions.get(&number).unwrap_or(&data_extension);
                Page {
                    index,
                    url: String::new(),
                    image_url: Some(format!("{data_prefix}{number}.{ext}")),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_encoding_matches_okhttp() {
        assert_eq!(encode_query("love"), "love");
        assert_eq!(encode_query("a b"), "a%20b");
        assert_eq!(encode_query("a&b=c"), "a%26b%3Dc");
        assert_eq!(encode_query("裸"), "%E8%A3%B8");
    }

    #[test]
    fn extra_src_takes_the_first_candidate() {
        assert_eq!(extra_src("https://a/1.webp"), "https://a/1.webp");
        assert_eq!(
            extra_src("https://a/1.webp,https://a/2.webp"),
            "https://a/1.webp"
        );
    }

    #[test]
    fn strip_domain_keeps_path_and_query() {
        assert_eq!(
            strip_domain("https://hanimeone.me/comic/130358/1"),
            "/comic/130358/1"
        );
        assert_eq!(strip_domain("/comic/130358/1"), "/comic/130358/1");
    }

    #[test]
    fn own_text_skips_child_elements() {
        let html = Html::parse_fragment(
            r##"<h5>作者：<a href="#"><div class="no-select">x</div></a></h5>"##,
        );
        let el = html
            .root_element()
            .first_child()
            .and_then(ElementRef::wrap)
            .unwrap();
        assert_eq!(own_text(el), "作者：");
        assert_eq!(jsoup_text(el), "作者：x");
    }
}

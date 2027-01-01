mod flight;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::{
    fmt::Write,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::{Mutex, mpsc::Sender};
use url::Url;

const BASE_URL: &str = "https://hentai-one.com";
const REFERER: &str = "https://hentai-one.com/";
const DOCUMENT_ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
const IMAGE_ACCEPT: &str = "image/avif,image/webp,image/png,image/svg+xml,image/*,*/*;q=0.8";
const RATE_WINDOW: Duration = Duration::from_secs(1);
const QUERY_COMPONENT: &AsciiSet = &{
    let bytes = b"!\"#$%&'()+,/:;<=>?@[\\]^`{|}~";
    let mut set = CONTROLS.add(b' ');
    let mut remaining = bytes.as_slice();
    while let Some((&byte, rest)) = remaining.split_first() {
        set = set.add(byte);
        remaining = rest;
    }
    set
};

const LISTS: &[(&str, &str)] = &[
    ("日間ランキング", "/articles/rank?t=daily"),
    ("週間ランキング", "/articles/rank?t=weekly"),
    ("月間ランキング", "/articles/rank?t=monthly"),
    ("全期間ランキング", "/articles/rank?t=all_time"),
    ("アーティストCG", "/categories/1"),
    ("エロ同人誌", "/categories/2"),
    ("エロ漫画", "/categories/4"),
    ("画像集", "/categories/6"),
];

static DIGITS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\p{Nd}+$").ok());
static MARKDOWN_START: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:>|#{1,6}(?: |$)|[-+](?: |$)|~{3}|[-=:|~][-=:|~ ]*$)").ok());
static MARKDOWN_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]{1,9})([.)])(?: |$)").ok());

pub struct HentaiOne {
    info: SourceInfo,
    net: Net,
    last_request: Mutex<Option<Instant>>,
}

impl HentaiOne {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 4_943_901_964_119_803_158,
                name: "Hentai-One".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hentai-One ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            last_request: Mutex::new(None),
        }
    }

    async fn get(&self, url: &Url, accept: &str) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) && url.host_str() == parse_url(BASE_URL)?.host_str() {
            let mut last = self.last_request.lock().await;
            if let Some(previous) = *last {
                let delay = RATE_WINDOW.saturating_sub(previous.elapsed());
                if !delay.is_zero() {
                    #[cfg(target_arch = "wasm32")]
                    std::thread::sleep(delay);
                    #[cfg(not(target_arch = "wasm32"))]
                    tokio::time::sleep(delay).await;
                }
            }
            *last = Some(Instant::now());
        }
        self.net
            .send(
                Request::get(url.as_str())
                    .header("Referer", REFERER)
                    .header("Accept", accept),
            )
            .await?
            .success()
    }

    async fn get_doc(&self, url: &Url) -> Result<(Html, Url), SourceError> {
        let response = self.get(url, DOCUMENT_ACCEPT).await?;
        let doc = Html::parse_document(&response.text());
        let base = parse_url(&response.url)?;
        let base = doc
            .select(&selector("base[href]")?)
            .find_map(|el| join_attribute(&base, el, "href"))
            .unwrap_or(base);
        Ok((doc, base))
    }

    async fn galleries(&self, url: Url, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&listing_page(url, page)).await?;
        let cards = selector("div.container:has(> h1) a.group")?;
        let mangas = doc
            .select(&cards)
            .map(|card| parse_card(card, &base))
            .collect::<Result<Vec<_>, _>>()?;
        let has_next_page = !mangas.is_empty()
            && doc
                .select(&selector("a[aria-label='next page']")?)
                .next()
                .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search_by_url(&self, mut url: Url, page: i32) -> Result<MangasPage, SourceError> {
        let mut mangas = Vec::new();
        if url.host_str() == parse_url(BASE_URL)?.host_str() {
            let segments = url
                .path_segments()
                .into_iter()
                .flatten()
                .filter(|segment| !segment.is_empty())
                .map(|segment| percent_decode_str(segment).decode_utf8_lossy())
                .collect::<Vec<_>>();
            let segments = segments.iter().map(AsRef::as_ref).collect::<Vec<_>>();
            if is_list(&segments) {
                let first = url
                    .query_pairs()
                    .find(|(key, _)| key == "page")
                    .and_then(|(_, value)| value.parse::<i32>().ok())
                    .unwrap_or(1);
                remove_page(&mut url);
                return self
                    .galleries(url, first.wrapping_add(page).wrapping_sub(1))
                    .await;
            }
            let id = match segments.as_slice() {
                ["articles", id] => Some((*id).to_owned()),
                ["viewer"] => url
                    .query_pairs()
                    .find(|(key, _)| key == "articleId")
                    .map(|(_, value)| value.into_owned()),
                _ => None,
            };
            if let Some(id) = id.filter(|id| is_id(id)) {
                let path = format!("/articles/{id}");
                mangas.push(self.get_update(&path).await?.manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn get_update(&self, path: &str) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&source_url(path)?).await?;
        parse_update(&doc, &base, path)
    }

    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.get_doc(&source_url(&manga.url)?).await?;
        let containers = selector("h2 + div")?;
        let links = selector(":scope > a[href^='/articles/']")?;
        doc.select(&containers)
            .filter(|container| {
                container
                    .prev_siblings()
                    .find_map(ElementRef::wrap)
                    .is_some_and(|heading| text(heading).contains("関連"))
            })
            .flat_map(|container| container.select(&links))
            .map(|card| parse_card(card, &base))
            .collect()
    }
}

#[async_trait]
impl Source for HentaiOne {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "A text search leaves the list out".to_owned(),
            },
            Filter::Select {
                name: "List".to_owned(),
                values: LISTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: 0,
            },
            Filter::Header {
                name: "The sort is for a text search or a category".to_owned(),
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: vec!["新着順".to_owned(), "人気順".to_owned()],
                default: 0,
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.galleries(search_url("", &[])?, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.galleries(parse_url(BASE_URL)?, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.search_by_url(url, page).await;
        }
        self.galleries(search_url(query, filters)?, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other(
                "getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)"
                    .to_owned(),
            ));
        }
        self.get_update(&manga.url).await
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
        let response = self
            .get(&source_url(&chapter.url)?, DOCUMENT_ACCEPT)
            .await?;
        let content_type = response.header("content-type").unwrap_or_default();
        let body = response.text();
        if content_type.contains("text/x-component") {
            flight::stream_pages(&body)
        } else if content_type.contains("text/html") {
            flight::document_pages(&Html::parse_document(&body))
        } else {
            Err(SourceError::Other(format!(
                "Unsupported Content-Type for Next.js extraction: {content_type}"
            )))
        }
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::Unsupported)?;
        let fetched = self.fetch_thumbnail(url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .get(&parse_url(url)?, IMAGE_ACCEPT)
            .await?
            .into_fetched())
    }
}

fn source_url(path: &str) -> Result<Url, SourceError> {
    parse_url(&format!("{BASE_URL}{path}"))
}

fn search_url(query: &str, filters: &[FilterChange]) -> Result<Url, SourceError> {
    let state = |position| {
        filters
            .iter()
            .find(|filter| filter.position == position)
            .and_then(|filter| filter.select_state)
            .unwrap_or_default()
    };
    let list = usize::try_from(state(1))
        .ok()
        .and_then(|index| LISTS.get(index))
        .ok_or_else(|| SourceError::Other("invalid list selection".to_owned()))?
        .1;
    let query = query.trim();
    let mut url = if query.is_empty() {
        source_url(list)?
    } else {
        let keyword = utf8_percent_encode(query, QUERY_COMPONENT);
        source_url(&format!("/articles/search?keyword={keyword}"))?
    };
    if state(3) == 1 && (!query.is_empty() || !list.starts_with("/articles/rank")) {
        url.query_pairs_mut().append_pair("type", "popular");
    }
    Ok(url)
}

fn remove_page(url: &mut Url) {
    if !url.query_pairs().any(|(key, _)| key == "page") {
        return;
    }
    let query = url
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|pair| {
            url::form_urlencoded::parse(pair.as_bytes())
                .next()
                .is_none_or(|(key, _)| key != "page")
        })
        .collect::<Vec<_>>()
        .join("&");
    url.set_query((!query.is_empty()).then_some(&query));
}

fn listing_page(mut url: Url, page: i32) -> Url {
    if page > 1 {
        remove_page(&mut url);
        url.query_pairs_mut().append_pair("page", &page.to_string());
    }
    url
}

fn is_id(value: &str) -> bool {
    DIGITS.as_ref().is_some_and(|digits| digits.is_match(value))
}

fn is_list(segments: &[&str]) -> bool {
    match segments {
        [] | ["articles", "rank" | "search"] => true,
        [
            "categories" | "tags" | "parodies" | "characters" | "artists" | "groups" | "languages",
            id,
        ] => is_id(id),
        _ => false,
    }
}

fn parse_url(raw: &str) -> Result<Url, SourceError> {
    Url::parse(raw).map_err(|error| SourceError::Other(error.to_string()))
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn missing(field: &str) -> SourceError {
    SourceError::Other(format!("missing {field}"))
}

fn join_attribute(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<Url> {
    let value = el.attr(attr)?.trim();
    if value.is_empty() {
        return None;
    }
    base.join(value).ok()
}

fn relative_url(url: Option<Url>) -> String {
    url.map_or_default(|url| url[url::Position::BeforePath..].to_owned())
}

fn text(el: ElementRef<'_>) -> String {
    el.descendants()
        .filter_map(|node| match node.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(el) if el.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
        .split([' ', '\t', '\n', '\r', '\u{c}', '\u{a0}'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn manga(url: String, title: String, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url,
        title: Some(title),
        thumbnail_url,
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: serde_json::Map::new(),
        ..Default::default()
    }
}

fn thumbnail(el: ElementRef<'_>, base: &Url) -> Result<Option<String>, SourceError> {
    Ok(el
        .select(&selector("img")?)
        .next()
        .map(|img| join_attribute(base, img, "src").map_or_default(Into::into)))
}

fn parse_card(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title = card
        .select(&selector("div[title]")?)
        .next()
        .ok_or_else(|| missing("gallery title"))?;
    Ok(manga(
        relative_url(join_attribute(base, card, "href")),
        title.attr("title").unwrap_or_default().to_owned(),
        thumbnail(card, base)?,
    ))
}

fn parse_update(doc: &Html, base: &Url, path: &str) -> Result<MangaUpdate, SourceError> {
    let info = doc
        .select(&selector("#article-details")?)
        .next()
        .ok_or_else(|| missing("article details"))?;
    let title = info
        .select(&selector("h1")?)
        .next()
        .ok_or_else(|| missing("article title"))?;
    let viewer = info
        .select(&selector("a[href^='/viewer']")?)
        .next()
        .ok_or_else(|| missing("viewer link"))?;
    let names = |kind| -> Result<Vec<String>, SourceError> {
        let selector = selector(&format!("#article-tag-information a[href^='/{kind}/']"))?;
        Ok(info.select(&selector).map(text).collect())
    };
    let joined = |names: Vec<String>| {
        let joined = names.join(", ");
        (!joined.is_empty()).then_some(joined)
    };
    let mut details = manga(path.to_owned(), text(title), thumbnail(info, base)?);
    details.artist = joined(names("artists")?);
    details.author = joined(names("groups")?).or_else(|| details.artist.clone());
    let mut genres = names("categories")?;
    genres.extend(names("tags")?);
    details.genre = joined(genres);
    let pages = doc
        .select(&selector("a[href^='/viewer'] > div[role=button]")?)
        .count();
    for (label, key) in [("原作", "parodies"), ("キャラクター", "characters")] {
        let value = names(key)?.join(", ");
        if !value.is_empty() {
            details.extra_info.push(ext_common::api::ExtraInfo {
                label: label.to_owned(),
                value,
            });
        }
    }
    details.description = Some(description(
        pages,
        &names("parodies")?,
        &names("characters")?,
    ));
    details.initialized = true;
    details.status = 2;
    details.update_strategy = UpdateStrategy::OnlyFetchOnce;
    Ok(MangaUpdate {
        manga: details,
        chapters: vec![SChapter {
            url: relative_url(join_attribute(base, viewer, "href")),
            name: "Chapter".to_owned(),
            chapter_number: -1.0,
            date_upload: 0,
            scanlator: None,
            memo: serde_json::Map::new(),
            ..Default::default()
        }],
        related: None,
    })
}

fn description(pages: usize, parodies: &[String], characters: &[String]) -> String {
    let mut description = format!("{pages}ページ");
    for (label, names) in [("原作", parodies), ("キャラクター", characters)] {
        let value = names
            .iter()
            .map(|name| name.trim())
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        if !value.is_empty() {
            let _formatted = write!(description, " · **{label}:** {}", escape_markdown(&value));
        }
    }
    description
}

fn escape_markdown(value: &str) -> String {
    let list_marker = MARKDOWN_LIST
        .as_ref()
        .and_then(|regex| regex.captures(value))
        .and_then(|captures| captures.get(2))
        .map(|marker| marker.start());
    let block = MARKDOWN_START
        .as_ref()
        .is_some_and(|regex| regex.is_match(value));
    let last_tick = value.rfind('`');
    let mut escaped = String::new();
    for (index, ch) in value.char_indices() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<')
            || (ch == '`' && last_tick != Some(index))
            || (index == 0 && block)
            || list_marker == Some(index)
        {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_replacement_preserves_encoded_query_values_and_order() {
        let url = source_url("/tags/9?keyword=a%20b&page=2&sort=recent&p%61ge=3").unwrap();
        assert_eq!(
            listing_page(url, 5).as_str(),
            format!("{BASE_URL}/tags/9?keyword=a%20b&sort=recent&page=5"),
        );
    }

    #[test]
    fn descriptions_escape_site_text_and_skip_empty_fields() {
        assert_eq!(
            description(12, &["[Original]".to_owned()], &[" ".to_owned()]),
            r"12ページ · **原作:** \[Original\]",
        );
    }
}

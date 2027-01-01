#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use markdown::MarkdownBuilder;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rule34.xxx";
const SOURCE_ID: i64 = 6_421_345_590_175_893_162;
const PREF_FILTER_AI: &str = "filter_ai";
const POST_PAGE_SIZE: i32 = 42;
const POOL_PAGE_SIZE: i32 = 25;
const FILTER_HEADER: &str =
    "Search posts using tags; use underscores within a tag and - to exclude a tag.";

pub struct Rule34 {
    info: SourceInfo,
    net: Net,
    filter_ai: Mutex<bool>,
}

impl Rule34 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Rule34".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Rule34 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            filter_ai: Mutex::new(false),
        }
    }

    fn is_filter_ai(&self) -> bool {
        self.filter_ai.lock().is_ok_and(|guard| *guard)
    }

    fn filtered_request(&self, url: String) -> Request {
        let cookie = format!("filter_ai={}", u8::from(self.is_filter_ai()));
        Request::get(url).header("Cookie", cookie)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(self.filtered_request(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((doc, base))
    }

    async fn posts(&self, page: i32, tags: &str) -> Result<MangasPage, SourceError> {
        let offset = (page - 1).saturating_mul(POST_PAGE_SIZE);
        let url = format!(
            "{BASE_URL}/index.php?page=post&s=list&tags={}&pid={offset}",
            encode_component(format!("{tags} -video").trim())
        );
        let (doc, base) = self.get_doc(url).await?;
        let mut mangas = Vec::new();
        for element in doc.select(&parse_selector(".thumb")?) {
            let id = post_id(&base, element)?;
            let image = element.select(&parse_selector("img")?).next();
            let genre = image
                .and_then(|image| image.attr("alt"))
                .map(genre_from_alt)
                .filter(|genre| !genre.is_empty());
            mangas.push(SManga {
                url: format!("post/{id}"),
                title: Some(format!("Post {id}")),
                thumbnail_url: image.map(|image| abs_url(&base, image, "src")),
                genre,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(&doc)?,
        })
    }

    async fn pools(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = (page - 1).saturating_mul(POOL_PAGE_SIZE);
        let url = format!("{BASE_URL}/index.php?page=pool&s=list&pid={offset}");
        let (doc, base) = self.get_doc(url).await?;
        let mut mangas = Vec::new();
        for row in doc.select(&parse_selector("#pool-index tbody tr")?) {
            let link = row
                .select(&parse_selector("td a")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing pool link".to_owned()))?;
            let href = abs_url(&base, link, "href");
            let parsed = Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid pool url {href}: {error}")))?;
            let id = query_parameter(&parsed, "id")
                .ok_or_else(|| SourceError::Other("missing pool id".to_owned()))?;
            mangas.push(SManga {
                url: format!("pool/{id}"),
                title: Some(jsoup_text(link)),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(&doc)?,
        })
    }

    fn entry_url(key: &str) -> Result<String, SourceError> {
        let (kind, id) = key
            .split_once('/')
            .ok_or_else(|| SourceError::Other(format!("invalid entry url {key}")))?;
        let action = if kind == "pool" { "show" } else { "view" };
        Ok(format!(
            "{BASE_URL}/index.php?page={}&s={action}&id={}",
            encode_component(kind),
            encode_component(id)
        ))
    }

    fn preferences_with(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_FILTER_AI.to_owned()),
            title: Some("Filter AI posts".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.is_filter_ai()),
            default: false,
        }]
    }

    fn post_details(manga: &SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let id = manga.url.split('/').nth(1).unwrap_or_default();
        let artist = join_texts(doc, "#tag-sidebar .tag-type-artist a[href*=\"page=post\"]")?;
        let genre = join_texts(doc, "#tag-sidebar .tag a[href*=\"page=post\"]")?;
        let thumbnail_url = doc
            .select(&parse_selector("a")?)
            .find(|anchor| own_text(*anchor).to_lowercase().contains("original image"))
            .map(|anchor| abs_url(base, anchor, "href"));
        let rating = stat_text(doc, "Rating:")?;
        let score = element_text(doc, "#stats span[id^=\"psc\"]")?;
        let size = stat_text(doc, "Size:")?;
        let size = size
            .as_deref()
            .map(|size| size.strip_prefix("Size: ").unwrap_or(size));
        let uploader = stat_link(doc, "Posted:")?.map(|link| jsoup_text(link));
        let title = attr_value(doc, "input#title", "value")?;
        let links = stat_links(doc, "Source:", base)?;
        let description = MarkdownBuilder::new()
            .info(rating.as_deref())
            .field("Score", score.as_deref())
            .field("Size", size)
            .field("Uploader", uploader.as_deref())
            .field("Title", title.as_deref())
            .links(&links, "Links")
            .build();
        let mut manga = manga.clone();
        manga.title = Some(format!("Post {id}"));
        manga.artist = artist;
        manga.content_rating = match rating.as_deref().and_then(|s| s.strip_prefix("Rating: ")) {
            Some("General" | "Safe") => Some(ext_common::api::ContentRating::Everyone),
            Some("Sensitive") => Some(ext_common::api::ContentRating::Teen),
            Some("Questionable") => Some(ext_common::api::ContentRating::Mature),
            Some("Explicit") => Some(ext_common::api::ContentRating::Adults),
            _ => None,
        };
        manga.stats.likes = score.as_deref().and_then(|s| s.parse().ok());
        manga.external_links = links
            .into_iter()
            .filter_map(|(label, url)| {
                url.map(|url| ext_common::api::ExternalLink {
                    label,
                    url,
                    language: None,
                })
            })
            .collect();
        manga.extra_info = [
            ("Size", size.map(str::to_owned)),
            ("Uploader", uploader),
            ("Title", title),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|s| !s.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.to_owned(),
                    value,
                })
        })
        .collect();
        manga.genres = genre
            .as_deref()
            .unwrap_or_default()
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        manga.genre = genre;
        manga.thumbnail_url = thumbnail_url;
        manga.description = description;
        manga.status = 2;
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        Ok(manga)
    }

    fn pool_details(manga: &SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let header = element_text(doc, "#pool-show h4")?
            .ok_or_else(|| SourceError::Other("missing pool title".to_owned()))?;
        let description =
            markdown::to_markdown(doc, "#pool-show > div", base).map_err(SourceError::Other)?;
        let thumbnail_url = doc
            .select(&parse_selector(".thumb img")?)
            .next()
            .map(|image| abs_url(base, image, "src"));
        let mut manga = manga.clone();
        manga.title = Some(header.strip_prefix("Pool: ").unwrap_or(&header).to_owned());
        manga.description = description;
        manga.thumbnail_url = thumbnail_url;
        Ok(manga)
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

#[async_trait]
impl Source for Rule34 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Catalogue".to_owned(),
                values: vec!["Posts".to_owned(), "Pools".to_owned()],
                default: 0,
            },
            Filter::Header {
                name: FILTER_HEADER.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_with())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.filter_ai.lock()
        {
            *guard = enabled;
        }
        Ok(self.preferences_with())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.posts(page, "sort:score:desc").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.posts(page, "sort:updated:desc").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let catalogue = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state);
        if catalogue == Some(1) {
            if !query.trim().is_empty() {
                return Err(SourceError::Other(
                    "The pool catalogue has no text search. Clear the search text.".to_owned(),
                ));
            }
            return self.pools(page).await;
        }
        self.posts(page, query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::entry_url(&manga.url)?).await?;
        let pool = manga.url.starts_with("pool/");
        let mut updated = if pool {
            Self::pool_details(&manga, &doc, &base)?
        } else {
            Self::post_details(&manga, &doc, &base)?
        };
        updated.initialized = true;
        let date_upload = if pool { 0 } else { posted_date(&doc)? };
        Ok(MangaUpdate {
            manga: updated,
            chapters: vec![SChapter {
                url: manga.url,
                name: if pool { "Pool" } else { "Post" }.to_owned(),
                date_upload,
                chapter_number: -1.0,
                ..SChapter::default()
            }],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| Self::entry_url(&manga.url)).transpose()?;
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(Self::entry_url(&chapter.url)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(Self::entry_url(&chapter.url)?).await?;
        if chapter.url.starts_with("pool/") {
            let mut pages = Vec::new();
            for element in doc.select(&parse_selector("#pool-show .thumb")?) {
                let alt = element
                    .select(&parse_selector("img")?)
                    .next()
                    .map_or_default(|image| image.attr("alt").unwrap_or_default().to_owned());
                if alt.split(' ').any(|tag| tag == "video") {
                    continue;
                }
                let link = element
                    .select(&parse_selector("a")?)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing pool post link".to_owned()))?;
                pages.push(Page {
                    index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                    url: abs_url(&base, link, "href"),
                    image_url: None,
                    music_key: None,
                });
            }
            return Ok(pages);
        }
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(original_image(&doc, &base)?),
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (doc, base) = self.get_doc(page.url.clone()).await?;
        original_image(&doc, &base)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(name) if name.name() == "br" => Some(" "),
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

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn query_parameter(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn post_id(base: &Url, element: ElementRef<'_>) -> Result<String, SourceError> {
    let anchor = element
        .select(&parse_selector("a")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing post link".to_owned()))?;
    let href = abs_url(base, anchor, "href");
    let url = Url::parse(&href)
        .map_err(|error| SourceError::Other(format!("invalid post url {href}: {error}")))?;
    query_parameter(&url, "id").ok_or_else(|| SourceError::Other("missing post id".to_owned()))
}

fn genre_from_alt(alt: &str) -> String {
    alt.split(' ')
        .filter(|tag| {
            !tag.starts_with("rating:") && !tag.starts_with("score:") && !tag.starts_with("user:")
        })
        .map(|tag| tag.replace('_', " "))
        .collect::<Vec<_>>()
        .join(", ")
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    Ok(doc
        .select(&parse_selector("#paginator a[alt=\"next\"]")?)
        .next()
        .is_some())
}

fn element_text(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    Ok(doc
        .select(&parse_selector(css)?)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty()))
}

fn stat_text(doc: &Html, needle: &str) -> Result<Option<String>, SourceError> {
    Ok(stat_element(doc, needle)?
        .map(jsoup_text)
        .filter(|text| !text.is_empty()))
}

fn stat_element<'a>(doc: &'a Html, needle: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector("#stats li")?;
    let needle = needle.to_lowercase();
    Ok(doc
        .select(&selector)
        .find(|element| jsoup_text(*element).to_lowercase().contains(&needle)))
}

fn stat_link<'a>(doc: &'a Html, needle: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let Some(element) = stat_element(doc, needle)? else {
        return Ok(None);
    };
    Ok(element.select(&parse_selector("a")?).next())
}

fn stat_links(
    doc: &Html,
    needle: &str,
    base: &Url,
) -> Result<Vec<(String, Option<String>)>, SourceError> {
    let Some(element) = stat_element(doc, needle)? else {
        return Ok(Vec::new());
    };
    Ok(element
        .select(&parse_selector("a")?)
        .map(|link| ("Source".to_owned(), Some(abs_url(base, link, "href"))))
        .collect())
}

fn join_texts(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    let joined = doc
        .select(&parse_selector(css)?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok(if joined.is_empty() {
        None
    } else {
        Some(joined)
    })
}

fn attr_value(doc: &Html, css: &str, attr: &str) -> Result<Option<String>, SourceError> {
    Ok(doc
        .select(&parse_selector(css)?)
        .next()
        .and_then(|element| element.attr(attr))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned))
}

fn original_image(doc: &Html, base: &Url) -> Result<String, SourceError> {
    let anchor = doc
        .select(&parse_selector("a")?)
        .find(|anchor| own_text(*anchor).to_lowercase().contains("original image"))
        .ok_or_else(|| SourceError::Other("This post has no readable image.".to_owned()))?;
    Ok(abs_url(base, anchor, "href"))
}

fn posted_date(doc: &Html) -> Result<i64, SourceError> {
    let text = stat_element(doc, "Posted:")?.map_or_default(own_text);
    let stripped = text.strip_prefix("Posted: ").unwrap_or(&text).trim();
    let taken: String = stripped.chars().take(19).collect();
    Ok(parse_date(&taken))
}

fn parse_date(text: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_urls_follow_the_route_builder() {
        assert_eq!(
            Rule34::entry_url("post/12071379").unwrap(),
            "https://rule34.xxx/index.php?page=post&s=view&id=12071379"
        );
        assert_eq!(
            Rule34::entry_url("pool/59658").unwrap(),
            "https://rule34.xxx/index.php?page=pool&s=show&id=59658"
        );
        assert!(Rule34::entry_url("post").is_err());
    }

    #[test]
    fn query_components_are_percent_encoded_like_okhttp() {
        assert_eq!(
            encode_component("sort:score:desc -video"),
            "sort%3Ascore%3Adesc%20-video"
        );
        assert_eq!(encode_component("love -video"), "love%20-video");
    }

    #[test]
    fn alt_texts_become_space_separated_genres() {
        assert_eq!(
            genre_from_alt("1girls ass_focus ball_(object) score:8 rating:explicit"),
            "1girls, ass focus, ball (object)"
        );
        assert_eq!(genre_from_alt("  1boy solo"), ", , 1boy, solo");
    }

    #[test]
    fn posted_dates_are_utc() {
        assert_eq!(parse_date("2024-12-22 18:53:58"), 1_734_893_638_000);
        assert_eq!(parse_date(""), 0);
    }
}

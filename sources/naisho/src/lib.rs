mod dto;
mod filters;
mod html;
mod markdown;
mod query;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{Element, ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    CallKind, Page as ReaderPage, UpdateResult, first_island, posts_of, snapshot_has_more,
    toast_of, update_body,
};
use crate::filters::{build_filters, selected_categories, selected_language, typed_tags};
use crate::html::{
    abs_url, doc_base_url, first_named, is_tag, jsoup_text, own_text, parse_selector, strip_domain,
};
use crate::markdown::MarkdownDescription;
use crate::query::append_query;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://naisho.moe";
const SOURCE_ID: i64 = 246_007_156_644_245_992;

static TAG: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"-?(?:artist|character|cosplayer|female|group|language|location|male|mixed|other|parody|reclass|temp):.+").ok()
});
static LAZY_LOAD: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"__lazyLoad\('([^']+)'\)").ok());
static PAGES: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"pages: JSON\.parse\('([^']*)'\)").ok());

pub struct Naisho {
    info: SourceInfo,
    net: Net,
    grid_state: std::sync::Mutex<Option<GridState>>,
}

#[derive(Clone)]
struct GridState {
    url: String,
    page: i32,
    update: String,
    token: String,
    snapshot: String,
}

struct GridPage {
    state: GridState,
    posts: Vec<crate::dto::Post>,
    has_more: bool,
}

impl Naisho {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Naisho".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Naisho ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            grid_state: std::sync::Mutex::new(None),
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url, Response), SourceError> {
        let response = self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base, response))
    }

    async fn livewire(
        &self,
        update: &str,
        token: &str,
        page: &str,
        snapshot: &str,
        call: CallKind<'_>,
    ) -> Result<crate::dto::ComponentResult, SourceError> {
        let body = update_body(token, snapshot, call)
            .map_err(|error| SourceError::Other(format!("invalid request body: {error}")))?;
        let request = Request::post(update.to_owned(), body)
            .header("Content-Type", "application/json")
            .header("X-Livewire", "1")
            .header("Referer", page.to_owned());
        let response = self.net.send(request).await?.success()?;
        let result: UpdateResult = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid livewire json: {error}")))?;
        let mut components = result.components.into_iter();
        let component = components
            .next()
            .ok_or_else(|| SourceError::Other("no livewire component".to_owned()))?;
        if components.next().is_some() {
            return Err(SourceError::Other("several livewire components".to_owned()));
        }
        Ok(component)
    }

    async fn grid_call(
        &self,
        state: GridState,
        call: CallKind<'_>,
    ) -> Result<GridPage, SourceError> {
        let result = self
            .livewire(
                &state.update,
                &state.token,
                &state.url,
                &state.snapshot,
                call,
            )
            .await?;
        let loaded = result
            .effects
            .dispatches
            .iter()
            .find(|dispatch| dispatch.name == "posts-loaded");
        let posts = if let Some(dispatch) = loaded {
            posts_of(dispatch)
                .map_err(|error| SourceError::Other(format!("invalid posts: {error}")))?
        } else {
            let message = result
                .effects
                .dispatches
                .iter()
                .find(|dispatch| dispatch.name == "toast")
                .map_or_else(
                    || Err("no livewire toast".to_owned()),
                    |dispatch| {
                        toast_of(dispatch).map_err(|error| format!("invalid toast: {error}"))
                    },
                )
                .map_err(SourceError::Other)?;
            return Err(SourceError::Other(message));
        };
        let has_more = snapshot_has_more(&result.snapshot)
            .map_err(|error| SourceError::Other(format!("invalid snapshot: {error}")))?;
        Ok(GridPage {
            state: GridState {
                page: state.page + 1,
                snapshot: result.snapshot,
                ..state
            },
            posts,
            has_more,
        })
    }

    async fn open_grid(&self, url: &str) -> Result<GridPage, SourceError> {
        let (state, lazy_load) = {
            let (document, _, _) = self.get_doc(url).await?;
            let script = document
                .select(&parse_selector("script[data-update-uri]")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing livewire script".to_owned()))?;
            let grid = first_named(&document, "post-grid")
                .ok_or_else(|| SourceError::Other("missing post grid".to_owned()))?;
            let snapshot = grid.attr("wire:snapshot").unwrap_or_default().to_owned();
            let lazy_load = grid
                .attr("x-init")
                .and_then(|x_init| LAZY_LOAD.as_ref()?.captures(x_init))
                .and_then(|captures| captures.get(1))
                .map(|captured| captured.as_str().to_owned())
                .ok_or_else(|| SourceError::Other("missing lazy load call".to_owned()))?;
            (
                GridState {
                    url: url.to_owned(),
                    page: 0,
                    update: script
                        .attr("data-update-uri")
                        .unwrap_or_default()
                        .to_owned(),
                    token: script.attr("data-csrf").unwrap_or_default().to_owned(),
                    snapshot,
                },
                lazy_load,
            )
        };
        self.grid_call(
            state,
            CallKind::Grid {
                method: "__lazyLoad",
                params: vec![&lazy_load],
            },
        )
        .await
    }

    async fn load_more(&self, state: GridState) -> Result<GridPage, SourceError> {
        self.grid_call(
            state,
            CallKind::Grid {
                method: "loadMore",
                params: Vec::new(),
            },
        )
        .await
    }

    async fn get_grid(&self, url: &str, page: i32) -> Result<MangasPage, SourceError> {
        let previous = self.grid_state.lock().ok().and_then(|state| {
            state
                .clone()
                .filter(|state| state.url == url && state.page == page - 1)
        });
        let mut result = match previous {
            Some(state) => self.load_more(state).await?,
            None => self.open_grid(url).await?,
        };
        while result.state.page < page {
            result = self.load_more(result.state.clone()).await?;
        }
        if let Ok(mut state) = self.grid_state.lock() {
            *state = Some(result.state);
        }
        Ok(MangasPage {
            mangas: result
                .posts
                .into_iter()
                .map(crate::dto::Post::into_manga)
                .collect(),
            has_next_page: result.has_more,
        })
    }
}

fn tag_matches(text: &str) -> bool {
    TAG.as_ref().is_some_and(|re| {
        re.find(text)
            .is_some_and(|found| found.start() == 0 && found.end() == text.len())
    })
}

fn tags_of(article: ElementRef<'_>) -> Result<Vec<(String, Vec<String>)>, SourceError> {
    let row_selector = parse_selector("section div.flex-wrap")?;
    let mut tags: Vec<(String, Vec<String>)> = Vec::new();
    for row in article.select(&row_selector) {
        let buttons: Vec<String> = row
            .child_elements()
            .filter(|child| is_tag(*child, "button"))
            .map(jsoup_text)
            .collect();
        if buttons.is_empty() {
            continue;
        }
        let Some(namespace) = row.child_elements().find(|child| is_tag(*child, "span")) else {
            continue;
        };
        let namespace = jsoup_text(namespace);
        if let Some(existing) = tags.iter_mut().find(|(name, _)| *name == namespace) {
            existing.1 = buttons;
        } else {
            tags.push((namespace, buttons));
        }
    }
    Ok(tags)
}

fn tag_names(tags: &[(String, Vec<String>)], namespace: &str) -> Vec<String> {
    tags.iter()
        .find(|(name, _)| name == namespace)
        .map_or_else(Vec::new, |(_, names)| names.clone())
}

fn language_tag(name: &str) -> Option<&'static str> {
    match name.trim().to_lowercase().as_str() {
        "japanese" => Some("ja"),
        "english" => Some("en"),
        "chinese" => Some("zh"),
        "korean" => Some("ko"),
        "spanish" => Some("es"),
        "portuguese" => Some("pt"),
        "russian" => Some("ru"),
        "french" => Some("fr"),
        "german" => Some("de"),
        "italian" => Some("it"),
        "vietnamese" => Some("vi"),
        "thai" => Some("th"),
        "indonesian" => Some("id"),
        "arabic" => Some("ar"),
        "polish" => Some("pl"),
        "turkish" => Some("tr"),
        "dutch" => Some("nl"),
        "ukrainian" => Some("uk"),
        "hungarian" => Some("hu"),
        "swedish" => Some("sv"),
        "finnish" => Some("fi"),
        "czech" => Some("cs"),
        "danish" => Some("da"),
        "norwegian" => Some("no"),
        "greek" => Some("el"),
        "hindi" => Some("hi"),
        "malay" => Some("ms"),
        "romanian" => Some("ro"),
        "tagalog" => Some("tl"),
        "hebrew" => Some("he"),
        "persian" => Some("fa"),
        "bulgarian" => Some("bg"),
        "catalan" => Some("ca"),
        _ => None,
    }
}
fn pages_text(article: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let selector = parse_selector("section span")?;
    for span in article.select(&selector) {
        if own_text(span).to_lowercase().contains("pages")
            && let Some(sibling) = span.next_sibling_element()
            && is_tag(sibling, "span")
        {
            return Ok(Some(jsoup_text(sibling)));
        }
    }
    Ok(None)
}

#[async_trait]
impl Source for Naisho {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/trending");
        let (snapshot, update, token, base) = {
            let (document, base, _) = self.get_doc(&url).await?;
            let trending = first_named(&document, "pages::trending")
                .ok_or_else(|| SourceError::Other("missing trending island".to_owned()))?;
            let snapshot = trending
                .attr("wire:snapshot")
                .unwrap_or_default()
                .to_owned();
            let script = document
                .select(&parse_selector("script[data-update-uri]")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing livewire script".to_owned()))?;
            (
                snapshot,
                script
                    .attr("data-update-uri")
                    .unwrap_or_default()
                    .to_owned(),
                script.attr("data-csrf").unwrap_or_default().to_owned(),
                base,
            )
        };
        let island = first_island(&snapshot)
            .map_err(|error| SourceError::Other(format!("invalid snapshot: {error}")))?;
        let result = self
            .livewire(&update, &token, &url, &snapshot, CallKind::Island(&island))
            .await?;
        let mut mangas = Vec::new();
        for fragment in result.effects.island_fragments {
            let fragment = Html::parse_fragment(&fragment);
            for post in fragment.select(&parse_selector("div")?) {
                if !post
                    .attr("wire:key")
                    .is_some_and(|key| key.starts_with("post-"))
                {
                    continue;
                }
                mangas.push(post_to_manga(post, &base)?);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_grid(&format!("{BASE_URL}/g"), page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let text = query.trim();
        let mut tags = typed_tags(filters);
        let mut pairs: Vec<(String, String)> = Vec::new();
        if tag_matches(text) {
            tags.push(text.to_owned());
        } else if !text.is_empty() {
            pairs.push(("search".to_owned(), text.to_owned()));
        }
        if let Some(language) = selected_language(filters) {
            pairs.push(("lang".to_owned(), language));
        }
        for (index, id) in selected_categories(filters).into_iter().enumerate() {
            pairs.push((format!("cats[{index}]"), id.to_string()));
        }
        for (index, tag) in tags.iter().enumerate() {
            pairs.push((
                format!("tags[{index}][name]"),
                tag.trim_start_matches('-').to_owned(),
            ));
            pairs.push((
                format!("tags[{index}][excluded]"),
                if tag.starts_with('-') { "1" } else { "0" }.to_owned(),
            ));
        }
        let url = append_query(&format!("{BASE_URL}/g"), &pairs);
        self.get_grid(&url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base, _) = self.get_doc(&Self::manga_url(&manga)).await?;
        let article = document
            .select(&parse_selector("article")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing gallery article".to_owned()))?;
        let gallery_title = article
            .select(&parse_selector("header h1")?)
            .next()
            .map_or_else(String::new, jsoup_text);
        let tags = tags_of(article)?;
        let artists = tag_names(&tags, "Artist");
        let group = tag_names(&tags, "Group");
        let author = if group.is_empty() { &artists } else { &group };
        let mut genres: Vec<String> = Vec::new();
        for (namespace, names) in &tags {
            if namespace == "Category" || namespace == "Language" {
                continue;
            }
            for name in names {
                genres.push(format!("{}:{name}", namespace.to_lowercase()));
            }
        }
        let mut description = MarkdownDescription::default();
        description.field_values("Category", &tag_names(&tags, "Category"));
        description.field_values("Language", &tag_names(&tags, "Language"));
        description.field("Pages", pages_text(article)?.as_deref());
        let alternative = article
            .select(&parse_selector("header span")?)
            .next()
            .map(jsoup_text)
            .filter(|span| *span != gallery_title)
            .into_iter()
            .collect::<Vec<_>>();
        description.alt_titles(&alternative);
        let thumbnail_url = article
            .select(&parse_selector("section img")?)
            .next()
            .map(|image| abs_url(&base, image, "src"));
        let details = SManga {
            url: manga.url.clone(),
            title: Some(gallery_title),
            thumbnail_url,
            artist: joined(&artists),
            author: joined(author),
            alt_titles: alternative,
            language: ext_common::metadata::to_manga_language(
                tag_names(&tags, "Language")
                    .iter()
                    .filter_map(|v| language_tag(v)),
            ),
            extra_info: [
                ("Pages", pages_text(article)?),
                ("Category", joined(&tag_names(&tags, "Category"))),
                ("Language", joined(&tag_names(&tags, "Language"))),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                Some(ext_common::api::ExtraInfo {
                    label: label.into(),
                    value: value.filter(|v| !v.trim().is_empty())?,
                })
            })
            .collect(),
            description: description.build(),
            genre: joined(&genres),
            genres,
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            memo: serde_json::Map::new(),
            ..Default::default()
        };
        let date_upload = article
            .select(&parse_selector("time")?)
            .next()
            .and_then(|time| time.attr("datetime"))
            .map_or(0, parse_datetime);
        let chapter = SChapter {
            url: format!("{}/1", manga.url),
            name: "Gallery".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload,
            memo: serde_json::Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, _, _) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let reader = first_named(&document, "pages::post-reader")
            .ok_or_else(|| SourceError::Other("missing reader".to_owned()))?;
        let x_data = reader.attr("x-data").unwrap_or_default();
        let encoded = PAGES
            .as_ref()
            .and_then(|re| re.captures(x_data))
            .and_then(|captures| captures.get(1))
            .map(|captured| captured.as_str())
            .ok_or_else(|| SourceError::Other("missing pages json".to_owned()))?;
        let json: String = serde_json::from_str(&format!("\"{encoded}\""))
            .map_err(|error| SourceError::Other(format!("invalid pages escape: {error}")))?;
        let pages: Vec<ReaderPage> = serde_json::from_str(&json)
            .map_err(|error| SourceError::Other(format!("invalid pages json: {error}")))?;
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.src),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

impl Naisho {
    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

fn post_to_manga(post: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = post
        .select(&parse_selector("a[title]")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing post link".to_owned()))?;
    let thumbnail_url = post
        .select(&parse_selector("img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(link.attr("title").unwrap_or_default().to_owned()),
        thumbnail_url,
        ..SManga::default()
    })
}

fn joined(names: &[String]) -> Option<String> {
    let joined = names.join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn parse_datetime(value: &str) -> i64 {
    use chrono::{NaiveDateTime, TimeZone, Utc};
    NaiveDateTime::parse_from_str(value.trim(), "%Y-%m-%d %H:%M")
        .ok()
        .and_then(|naive| Utc.from_local_datetime(&naive).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_with_its_namespace_is_recognised() {
        assert!(tag_matches("female:glasses"));
        assert!(tag_matches("-male:yaoi"));
        assert!(!tag_matches("glasses"));
        assert!(!tag_matches(" female:glasses"));
    }

    #[test]
    fn a_datetime_is_parsed_as_utc() {
        assert_eq!(parse_datetime("2026-12-02 06:58"), 1_796_194_680_000);
        assert_eq!(parse_datetime("nope"), 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;

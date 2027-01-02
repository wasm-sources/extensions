mod dto;
mod filters;
mod flight;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterDto, GenresDto, MangaPageDto, PagesDto, ProjectDto, RankDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://akaitomangas.com";
const SOURCE_ID: i64 = 2_836_576_732_412_182_275;
const SEARCH_ACTION_ID: &str = "40189cc42487e2654ac4d0cdb335ffc43d47dd6b70";

static UUID_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}").ok()
});
static ACTION_ID_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"createServerReference\)?\s*\(\s*"([0-9a-fA-F]+)"[^)]*"([^"]+)"\s*\)"#).ok()
});

pub struct AkaitoMangas {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<String>>>,
    action_id: Mutex<String>,
}

impl AkaitoMangas {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Akaito Mangás".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Akaito Mangás ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
            action_id: Mutex::new(SEARCH_ACTION_ID.to_owned()),
        }
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn current_action_id(&self) -> String {
        self.action_id
            .lock()
            .map_or_else(|_| SEARCH_ACTION_ID.to_owned(), |guard| guard.clone())
    }

    async fn get_response(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.get_response(url).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn load_genres(&self) -> Result<Vec<String>, SourceError> {
        let (doc, _) = self.get_doc(&format!("{BASE_URL}/projetos")).await?;
        let payloads = flight::from_html(&doc);
        let found = payloads
            .find(&|value| value.get("availableGenders").is_some())
            .ok_or_else(|| SourceError::Other("no genres payload".to_owned()))?;
        let dto: GenresDto = serde_json::from_value(found)
            .map_err(|error| SourceError::Other(format!("invalid genres payload: {error}")))?;
        let mut names: Vec<String> = dto
            .available_genders
            .into_iter()
            .map(|name| name.name)
            .collect();
        names.sort();
        names.dedup();
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(names.clone());
        }
        Ok(names)
    }

    async fn manga_page(&self, manga_url: &str) -> Result<MangaPageDto, SourceError> {
        let (doc, _) = self.get_doc(&format!("{BASE_URL}{manga_url}")).await?;
        let payloads = flight::from_html(&doc);
        let found = payloads
            .find(&|value| value.get("project").is_some() && value.get("groups").is_some())
            .ok_or_else(|| SourceError::Other("missing manga payload".to_owned()))?;
        serde_json::from_value(found)
            .map_err(|error| SourceError::Other(format!("invalid manga payload: {error}")))
    }

    fn action_request(&self, body: &[u8]) -> Request {
        Request::post(format!("{BASE_URL}/"), body.to_vec())
            .header("Content-Type", "application/json")
            .header("next-action", self.current_action_id())
    }

    async fn post_action(&self, body: Vec<u8>) -> Result<Response, SourceError> {
        let stale = self.current_action_id();
        let response = self.net.send(self.action_request(&body)).await?;
        if response.is_success() {
            return Ok(response);
        }
        if response.code != 404 {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        self.refresh_action_id(&stale).await;
        self.net.send(self.action_request(&body)).await?.success()
    }

    async fn refresh_action_id(&self, stale: &str) {
        if self.current_action_id() != stale {
            return;
        }
        let Some(found) = self.scrape_action_id().await else {
            return;
        };
        if let Ok(mut guard) = self.action_id.lock() {
            *guard = found;
        }
    }

    async fn scrape_action_id(&self) -> Option<String> {
        let urls = self.script_urls().await?;
        for url in urls {
            let Ok(response) = self.get_response(&url).await else {
                continue;
            };
            if !response.is_success() {
                continue;
            }
            let body = response.text();
            let regex = ACTION_ID_RE.as_ref()?;
            for captures in regex.captures_iter(&body) {
                let name = captures.get(2).map(|matched| matched.as_str());
                if name == Some("searchProjects")
                    && let Some(id) = captures.get(1)
                {
                    return Some(id.as_str().to_owned());
                }
            }
        }
        None
    }

    async fn script_urls(&self) -> Option<Vec<String>> {
        let response = self.get_response(&format!("{BASE_URL}/")).await.ok()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).ok()?;
        let script_sel = Selector::parse("script[src]").ok()?;
        let mut urls: Vec<String> = Vec::new();
        for script in doc.select(&script_sel) {
            let url = abs_url(&base, script, "src");
            if url.contains("/_next/static/") && url.contains(".js") && !urls.contains(&url) {
                urls.push(url);
            }
        }
        Some(urls)
    }

    async fn search_non_blank(&self, query: &str) -> Result<MangasPage, SourceError> {
        let body = serde_json::to_vec(&[query.trim()])
            .map_err(|error| SourceError::Other(format!("invalid query: {error}")))?;
        let response = self.post_action(body).await?;
        let found = extract(&response, &|value| {
            value
                .as_array()
                .is_some_and(|items| items.first().is_some_and(is_project))
        })
        .ok_or_else(|| SourceError::Other("missing search results".to_owned()))?;
        let projects: Vec<ProjectDto> = serde_json::from_value(found)
            .map_err(|error| SourceError::Other(format!("invalid search results: {error}")))?;
        Ok(MangasPage {
            mangas: projects.into_iter().map(project_card).collect(),
            has_next_page: false,
        })
    }

    async fn search_blank(
        &self,
        page: i32,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.cached_genres();
        let state = filters::state(filters, genres.as_deref());
        let mut url = Url::parse(&format!(
            "{BASE_URL}/{}",
            filters::section_path(state.section)
        ))
        .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut query = url.query_pairs_mut();
            for (key, value) in [
                ("status", state.status.as_deref()),
                ("genders", state.genre.as_deref()),
                ("author", state.author.as_deref()),
                ("artist", state.artist.as_deref()),
            ] {
                if let Some(value) = value {
                    query.append_pair(key, value);
                }
            }
            query.append_pair("page", &page.to_string());
        }
        let (doc, base) = self.get_doc(url.as_str()).await?;
        let mangas = search_cards(&doc, &base)?;
        let next_sel = selector(&format!("a[href$='page={}']", page.saturating_add(1)))?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(id) = segments
            .first()
            .filter(|id| UUID_RE.as_ref().is_some_and(|regex| regex.is_match(id)))
        else {
            return Ok(None);
        };
        let Some(link) = segments.get(1).filter(|link| !link.is_empty()) else {
            return Ok(None);
        };
        let manga_url = format!("/{id}/{link}");
        let dto = self.manga_page(&manga_url).await?;
        let mut manga = details_from(dto);
        manga.url = manga_url;
        Ok(Some(manga))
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

fn is_project(value: &Value) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    ["id", "title", "link"]
        .iter()
        .all(|key| map.contains_key(*key))
}

fn extract(response: &Response, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    let content_type = response.header("content-type").unwrap_or_default();
    if content_type.contains("text/x-component") {
        return flight::from_rsc(&response.text()).find(predicate);
    }
    let doc = Html::parse_document(&response.text());
    flight::from_html(&doc).find(predicate)
}

fn project_card(project: ProjectDto) -> SManga {
    let (url, title, cover) = project.into_card();
    SManga {
        url,
        title: Some(title),
        thumbnail_url: cover,
        ..SManga::default()
    }
}

fn details_from(dto: MangaPageDto) -> SManga {
    let details = dto.project.details();
    SManga {
        title: Some(details.title),
        thumbnail_url: details.thumbnail_url,
        author: details.author,
        artist: details.artist,
        description: details.description,
        genres: details
            .genre
            .map_or_default(|g| g.split(", ").map(str::to_owned).collect()),
        status: details.status,
        initialized: true,
        ..SManga::default()
    }
}

fn chapters_from(dto: &MangaPageDto, manga_url: &str) -> Vec<SChapter> {
    let mut chapters: Vec<&ChapterDto> = dto
        .groups
        .iter()
        .flat_map(|group| group.chapters.iter())
        .collect();
    chapters.sort_by(|left, right| right.number().total_cmp(&left.number()));
    chapters
        .into_iter()
        .map(|chapter| SChapter {
            content_access: if chapter.locked() {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            url: format!("{manga_url}/capitulo/{}", chapter.content()),
            name: chapter.chapter_name(),
            date_upload: chapter.date_upload(),
            ..SChapter::default()
        })
        .collect()
}

fn search_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let item_sel = selector("li > a")?;
    let h3_sel = selector("h3")?;
    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        if element.select(&h3_sel).next().is_none() {
            continue;
        }
        mangas.push(card(element, base)?);
    }
    Ok(mangas)
}

fn latest_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let Some(section) = latest_section(doc)? else {
        return Ok(Vec::new());
    };
    let anchor_sel = selector("a")?;
    let h3_sel = selector("h3")?;
    let mut mangas = Vec::new();
    for element in section.select(&anchor_sel) {
        if element.select(&h3_sel).next().is_none() {
            continue;
        }
        mangas.push(card(element, base)?);
    }
    Ok(mangas)
}

fn latest_section(doc: &Html) -> Result<Option<ElementRef<'_>>, SourceError> {
    let h2_sel = selector("h2")?;
    for heading in doc.select(&h2_sel) {
        if own_text(heading) != "Últimas Atualizações" {
            continue;
        }
        let mut current = heading.parent();
        while let Some(node) = current {
            if let Some(element) = ElementRef::wrap(node)
                && element.value().name() == "section"
            {
                return Ok(Some(element));
            }
            current = node.parent();
        }
    }
    Ok(None)
}

fn card(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title = element
        .select(&selector("h3")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, element, "href")),
        title: Some(title),
        thumbnail_url: element
            .select(&selector("img")?)
            .next()
            .map(|img| abs_url(base, img, "src")),
        ..SManga::default()
    })
}

#[async_trait]
impl Source for AkaitoMangas {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(filters::build(Some(&genres)));
        }
        let _preload = self.load_genres().await;
        let mut out = filters::build(None);
        out.push(Filter::Separator {
            name: String::new(),
        });
        out.push(Filter::Header {
            name: filters::FILTER_HINT.to_owned(),
        });
        Ok(out)
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, _) = self.get_doc(&format!("{BASE_URL}/rank")).await?;
        let payloads = flight::from_html(&doc);
        let found = payloads
            .find(&|value| value.get("initialProjects").is_some())
            .ok_or_else(|| SourceError::Other("missing rank payload".to_owned()))?;
        let dto: RankDto = serde_json::from_value(found)
            .map_err(|error| SourceError::Other(format!("invalid rank payload: {error}")))?;
        Ok(MangasPage {
            mangas: dto.initial_projects.into_iter().map(project_card).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        Ok(MangasPage {
            mangas: latest_cards(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        if query.trim().is_empty() {
            return self.search_blank(page, filters).await;
        }
        self.search_non_blank(query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = manga.url.clone();
        let dto = self.manga_page(&manga_url).await?;
        let chapters = if fetch_chapters {
            chapters_from(&dto, &manga_url)
        } else {
            chapters
        };
        let manga = if fetch_details {
            details_from(dto)
        } else {
            manga
        };
        Ok(MangaUpdate {
            manga,
            chapters,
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
        let (doc, _) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let payloads = flight::from_html(&doc);
        let pages = payloads
            .find(&|value| value.get("pages").is_some())
            .and_then(|found| serde_json::from_value::<PagesDto>(found).ok())
            .map_or_default(|dto| dto.pages);
        let mut pages = pages;
        pages.sort_by_key(|page| page.page_number);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.photo),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    use scraper::Node;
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    if let Some((scheme, rest)) = value.split_once("://")
        && matches!(scheme, "http" | "https")
        && !rest.is_empty()
    {
        return value.to_owned();
    }
    if value.starts_with('/') {
        return format!("{}{value}", base.origin().ascii_serialization());
    }
    base.join(value).map_or_default(Into::into)
}

fn strip_domain(raw_url: &str) -> String {
    if let Some((scheme, rest)) = raw_url.split_once("://")
        && matches!(scheme, "http" | "https")
    {
        return rest
            .find('/')
            .map_or_else(String::new, |index| rest[index..].to_owned());
    }
    raw_url.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_domain_from_absolute_links() {
        assert_eq!(
            strip_domain("https://akaitomangas.com/abc/marcial-inverso"),
            "/abc/marcial-inverso"
        );
        assert_eq!(strip_domain("/abc/marcial-inverso"), "/abc/marcial-inverso");
    }

    #[test]
    fn maps_sections_to_paths() {
        assert_eq!(filters::section_path(0), "projetos");
        assert_eq!(filters::section_path(1), "hentai");
        assert_eq!(filters::section_path(9), "projetos");
        assert_eq!(filters::SECTIONS.len(), 2);
    }

    #[test]
    fn reads_checked_statuses_in_option_order() {
        let change = FilterChange {
            position: 2,
            group_change: Some(Box::new(FilterChange {
                position: 3,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let state = filters::state(&[change], None);
        assert_eq!(state.status.as_deref(), Some("HIATUS"));
    }

    #[test]
    fn chapter_access_is_separate_from_the_name() {
        let chapter: dto::ChapterDto =
            serde_json::from_value(serde_json::json!({"title": 12, "accessType": "COINS"}))
                .expect("chapter");
        assert!(chapter.locked());
        assert_eq!(chapter.chapter_name(), "Capítulo 12");
        assert_eq!(chapter.content(), "12");
        assert!((chapter.number() - 12.0).abs() < f32::EPSILON);
    }

    #[test]
    fn projects_become_cards_with_the_id_prefixed_url() {
        let project: dto::ProjectDto = serde_json::from_value(serde_json::json!({
            "id": "abc",
            "title": "Título",
            "link": "/slug",
        }))
        .expect("project");
        let (url, title, cover) = project.into_card();
        assert_eq!(url, "/abc/slug");
        assert_eq!(title, "Título");
        assert_eq!(cover, None);
    }
}

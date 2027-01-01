#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod html;
mod markdown;
mod parse;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{AREAS, GENRES, STATUSES, area_part, genre_part, status_part};
use crate::html::{abs_url, doc_base_url, first, parse_selector, strip_domain};
use crate::parse::{
    parse_chapters, parse_details, parse_manga_from_element, parse_pages, update_date,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const MIRRORS: [&str; 3] = [
    "https://www.jjmhw2.top",
    "https://www.jjmh.top",
    "https://mxs13.cc",
];
const LINK_HOSTS: [&str; 3] = ["www.jjmhw2.top", "www.jjmh.top", "mxs13.cc"];
const SOURCE_ID: i64 = 1_939_536_259_784_675_646;
const SOURCE_NAME: &str = "Manga Xiao Si";
const PREF_MIRROR: &str = "preferred_mirror";

pub struct MangaXiaoSi {
    info: SourceInfo,
    net: Net,
    mirror: Mutex<usize>,
}

impl MangaXiaoSi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(MIRRORS[0].to_owned()),
                home_url: Some(MIRRORS[0].to_owned()),
            },
            net,
            mirror: Mutex::new(0),
        }
    }

    fn base_url(&self) -> String {
        let index = self
            .mirror
            .lock()
            .map_or(0, |mirror| *mirror)
            .min(MIRRORS.len() - 1);
        MIRRORS.get(index).copied().unwrap_or(MIRRORS[0]).to_owned()
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        let selector = parse_selector(".mh-item")?;
        let mut mangas = Vec::new();
        for element in document.select(&selector) {
            if let Some(manga) = parse_manga_from_element(element, &base, ".title a")? {
                mangas.push(manga);
            }
        }
        let next = first(&document, "a#nextPage")?.is_some();
        Ok(MangasPage {
            mangas,
            has_next_page: next,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if !url
            .host_str()
            .is_some_and(|host| LINK_HOSTS.contains(&host))
        {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        let Some(id) = segments.get(1).filter(|segment| !segment.is_empty()) else {
            return Ok(None);
        };
        let book_url = match segments.first() {
            Some(&"book") => format!("{}/book/{id}", self.base_url()),
            Some(&"chapter") => {
                let (document, base) = self
                    .get_document(format!("{}/chapter/{id}", self.base_url()))
                    .await?;
                let selector = parse_selector("a.comic-name")?;
                let link = document
                    .select(&selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing book link".to_owned()))?;
                abs_url(&base, link, "href")
            }
            _ => return Ok(None),
        };
        let path = strip_domain(&book_url);
        let (document, base) = self
            .get_document(format!("{}{path}", self.base_url()))
            .await?;
        let mut manga = parse_details(&document, &base, &path)?;
        manga.initialized = true;
        Ok(Some(manga))
    }
}

#[async_trait]
impl Source for MangaXiaoSi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "注意：搜索时不支持分类过滤".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            select("题材", GENRES.to_vec()),
            select(
                "地区",
                AREAS.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            ),
            select(
                "进度",
                STATUSES.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            ),
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::ListPreference {
            key: Some(PREF_MIRROR.to_owned()),
            title: Some("镜像站点".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.base_url_index()),
            default: Some("0".to_owned()),
            entries: MIRRORS
                .iter()
                .map(|mirror| mirror.trim_start_matches("https://").to_owned())
                .collect(),
            entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(selected) = value
            && let Ok(mut mirror) = self.mirror.lock()
        {
            *mirror = selected
                .parse::<usize>()
                .unwrap_or(0)
                .min(MIRRORS.len() - 1);
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self
            .get_document(format!("{}/rank", self.base_url()))
            .await?;
        let sections = parse_selector(".mh-list.col3.top-cat > li")?;
        let titles = parse_selector(".title")?;
        let needle = "总榜";
        let section = document
            .select(&sections)
            .find(|element| {
                element
                    .select(&titles)
                    .any(|title| crate::html::jsoup_text(title).contains(needle))
            })
            .ok_or_else(|| SourceError::Other("missing popularity section".to_owned()))?;
        let items = parse_selector(".mh-item, .mh-itme-top")?;
        let mut mangas = Vec::new();
        for element in section.select(&items) {
            if let Some(manga) = parse_manga_from_element(element, &base, "h2.title a")? {
                mangas.push(manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(format!("{}/update?page={page}", self.base_url()))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{}/search", self.base_url()))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut().append_pair("keyword", query);
            return self.manga_list(url.into()).await;
        }
        let mut states = [0_usize; 3];
        for change in filters {
            if let Some(state) = change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
                && let Ok(position) = usize::try_from(change.position)
                && position >= 2
                && let Some(slot) = states.get_mut(position - 2)
            {
                *slot = state;
            }
        }
        let mut url = Url::parse(&format!("{}/booklist", self.base_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("tag", genre_part(states[0]));
            pairs.append_pair("area", area_part(states[1]));
            pairs.append_pair("end", status_part(states[2]));
        }
        self.manga_list(url.into()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_document(self.manga_url(&manga)).await?;
        let mut details = parse_details(&document, &base, &manga.url)?;
        details.initialized = true;
        let mut chapters = parse_chapters(&document, &base)?;
        let date = update_date(&document)?;
        if date != 0
            && let Some(first) = chapters.first_mut()
        {
            first.date_upload = date;
        }
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_document(self.chapter_url(chapter)).await?;
        parse_pages(&document, &base)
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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

impl MangaXiaoSi {
    fn base_url_index(&self) -> String {
        self.mirror
            .lock()
            .map_or(0, |mirror| *mirror)
            .min(MIRRORS.len() - 1)
            .to_string()
    }
}

fn select(name: &str, values: Vec<&str>) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values.into_iter().map(str::to_owned).collect(),
        default: 0,
    }
}

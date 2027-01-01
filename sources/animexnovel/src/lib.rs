mod dto;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::dto::{ChapterDto, MangaDto};
use crate::html::{abs_url, doc_base_url, http_url, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.animexnovel.com";
const SOURCE_ID: i64 = 3_639_622_845_750_368_999;
const SOURCE_NAME: &str = "AnimeXNovel";
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";
const PREFERRED_PAGE_SIZE: &str = "21";
const CONTAINER_SELECTOR: &str =
    ".spice-block-img-gallery, .wp-block-gallery, .spnc-entry-content, .leitor-cascata";
const SUPPORTED_TYPES: &[&str] = &["Mangá", "Manhwa", "Manhua"];
const FILTER_SECTIONS: &[&str] = &[
    "grp-alfabeto",
    "grp-demografia",
    "grp-classificacao",
    "grp-categorias",
    "grp-tags",
];

static LAST_MANGA: Mutex<Option<SManga>> = Mutex::new(None);
static CHAPTER_SUFFIX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("(?i)Cap.tulo").ok());

type FilterGroup = (String, Vec<(String, String)>);

pub struct AnimeXNovel {
    info: SourceInfo,
    net: Net,
    filter_groups: Mutex<Option<Vec<FilterGroup>>>,
}

impl AnimeXNovel {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self {
            info,
            net,
            filter_groups: Mutex::new(None),
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        chapter
            .memo
            .get("link")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments = url.path_segments().map_or(0, |segments| {
            segments.filter(|part| !part.is_empty()).count()
        });
        let host_matches = url
            .host_str()
            .is_some_and(|host| BASE_URL.ends_with(&host.to_lowercase()));
        if segments != 2 || !host_matches {
            return Ok(None);
        }
        let manga = SManga {
            url: strip_domain(url.as_str()),
            ..SManga::default()
        };
        let update = self
            .fetch_manga_update(manga, Vec::new(), true, false)
            .await?;
        Ok(Some(update.manga))
    }

    async fn fetch_manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let text = response.text();
        let (updated, category) = {
            let doc = Html::parse_document(&text);
            let updated = if fetch_details {
                let selector = parse_selector("#axn-data")?;
                let data = doc
                    .select(&selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing manga data".to_owned()))?;
                let raw: String = data.text().collect();
                let mut details = serde_json::from_str::<MangaDto>(&raw)
                    .map_err(|error| SourceError::Other(format!("invalid manga json: {error}")))?
                    .to_smanga();
                details.url = strip_domain(&response.url);
                details
            } else {
                manga
            };
            let category_selector = parse_selector("[data-categoria]")?;
            let category = doc
                .select(&category_selector)
                .next()
                .and_then(|element| element.attr("data-categoria"))
                .map(str::to_owned);
            (updated, category)
        };
        let chapters = if fetch_chapters {
            match category {
                Some(category) => self.chapter_list(&category).await?,
                None => Vec::new(),
            }
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn chapter_list(&self, category: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = 1_i32;
        loop {
            let mut url = Url::parse(&format!("{BASE_URL}/wp-json/axn/v1/chapters"))
                .map_err(|error| SourceError::Other(format!("invalid chapters url: {error}")))?;
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid chapters url path".to_owned()))?
                .push(category);
            url.query_pairs_mut().append_pair("page", &page.to_string());
            page += 1;
            let response = self.net.send(Request::get(url.as_str())).await?.success()?;
            let current = Self::parse_chapter_page(&response.body)?;
            if current.is_empty() {
                break;
            }
            chapters.extend(current);
        }
        chapters.reverse();
        Ok(chapters)
    }

    fn parse_chapter_page(body: &[u8]) -> Result<Vec<SChapter>, SourceError> {
        let page: Vec<ChapterDto> = serde_json::from_slice(body)
            .map_err(|error| SourceError::Other(format!("invalid chapters json: {error}")))?;
        Ok(page
            .into_iter()
            .map(|chapter| chapter.to_schapter())
            .filter(|chapter| {
                CHAPTER_SUFFIX
                    .as_ref()
                    .is_some_and(|regex| regex.is_match(&chapter.name))
            })
            .collect())
    }

    fn page_form(&self, page: i32, query: &str, filters: &[FilterChange]) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("action".to_owned(), "axn_filter_obras".to_owned()),
            ("posts_per_page".to_owned(), PREFERRED_PAGE_SIZE.to_owned()),
            ("search".to_owned(), query.to_owned()),
            ("paged".to_owned(), page.to_string()),
        ];
        let mut letter: Option<String> = None;
        let mut terms: Vec<String> = Vec::new();
        for (title, id) in self.selected_groups(filters) {
            if title.to_lowercase().contains("ordem") {
                letter = Some(id);
            } else {
                terms.push(id);
            }
        }
        if let Some(letter) = letter {
            pairs.push(("letra".to_owned(), letter));
        }
        for term in terms {
            pairs.push(("terms[]".to_owned(), term));
        }
        pairs
    }

    fn selected_groups(&self, filters: &[FilterChange]) -> Vec<(String, String)> {
        let Some(groups) = self.cached_filter_groups() else {
            return Vec::new();
        };
        let mut selected = Vec::new();
        for change in filters {
            let Ok(position) = usize::try_from(change.position) else {
                continue;
            };
            if position % 2 != 0 {
                continue;
            }
            let Some((title, values)) = groups.get(position / 2) else {
                continue;
            };
            let Some(inner) = change.group_change.as_deref() else {
                continue;
            };
            if inner.check_box_state != Some(true) {
                continue;
            }
            let Ok(index) = usize::try_from(inner.position) else {
                continue;
            };
            let Some((_, id)) = values.get(index) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            selected.push((title.clone(), id.clone()));
        }
        selected
    }

    async fn post_cards(&self, pairs: Vec<(String, String)>) -> Result<Vec<SManga>, SourceError> {
        let body: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let request = Request::post(
            format!("{BASE_URL}/wp-admin/admin-ajax.php"),
            body.into_bytes(),
        )
        .header("Content-Type", "application/x-www-form-urlencoded");
        let response = self.net.send(request).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let selector = parse_selector("a.axn-card")?;
        let mut mangas = Vec::new();
        for card in doc.select(&selector) {
            mangas.push(manga_from_element(&doc, card, &base)?);
        }
        Ok(mangas)
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let pairs = self.page_form(page, query, filters);
        let mut mangas = self.post_cards(pairs).await?;
        let has_next_page = mangas.len() > 1;
        if has_next_page {
            let last = mangas.pop();
            if let Ok(mut guard) = LAST_MANGA.lock() {
                *guard = last;
            }
        } else if let Ok(guard) = LAST_MANGA.lock()
            && let Some(last) = guard.as_ref()
        {
            mangas.push(last.clone());
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn popular_page(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut pairs = self.page_form(page, "", &[]);
        for kind in SUPPORTED_TYPES {
            pairs.push(("terms[]".to_owned(), (*kind).to_owned()));
        }
        let mut mangas = self.post_cards(pairs).await?;
        let has_next_page = mangas.len() > 1;
        if has_next_page {
            let last = mangas.pop();
            if let Ok(mut guard) = LAST_MANGA.lock() {
                *guard = last;
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn latest_page(&self) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let divs = parse_selector("div")?;
        let cards = parse_selector(".axn-piz-card")?;
        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for div in doc.select(&divs) {
            if !jsoup_text(div).to_lowercase().contains("últimos mangás") {
                continue;
            }
            let Some(sibling) = next_element_sibling(div) else {
                continue;
            };
            if !has_class(sibling, "axn-piz-container") {
                continue;
            }
            for card in sibling.select(&cards) {
                if !seen.insert(std::ptr::from_ref(card.value()).addr()) {
                    continue;
                }
                mangas.push(manga_from_element(&doc, card, &base)?);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn cached_filter_groups(&self) -> Option<Vec<FilterGroup>> {
        self.filter_groups
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    async fn load_filter_groups(&self) -> Result<Vec<FilterGroup>, SourceError> {
        if let Some(groups) = self.cached_filter_groups() {
            return Ok(groups);
        }
        let (doc, _base) = self.get_doc(&format!("{BASE_URL}/pesquisar")).await?;
        let groups = Self::parse_filter_groups(&doc)?;
        if let Ok(mut guard) = self.filter_groups.lock() {
            *guard = Some(groups.clone());
        }
        Ok(groups)
    }

    fn parse_filter_groups(doc: &Html) -> Result<Vec<FilterGroup>, SourceError> {
        let mut groups = Vec::new();
        for section in FILTER_SECTIONS {
            let selector = parse_selector(&format!("#{section}"))?;
            let Some(element) = doc.select(&selector).next() else {
                continue;
            };
            let Some(title) = section_title(element) else {
                continue;
            };
            let chips = parse_selector(".axn-chip")?;
            let values = element
                .select(&chips)
                .map(|chip| {
                    (
                        jsoup_text(chip),
                        chip.attr("data-value").unwrap_or("").to_owned(),
                    )
                })
                .collect();
            groups.push((title, values));
        }
        Ok(groups)
    }

    fn build_filters(groups: Option<&[FilterGroup]>) -> Vec<Filter> {
        let Some(groups) = groups else {
            return vec![Filter::Header {
                name: FILTER_HINT.to_owned(),
            }];
        };
        let mut filters = Vec::new();
        for (index, (title, values)) in groups.iter().enumerate() {
            if index != 0 {
                filters.push(Filter::Separator {
                    name: String::new(),
                });
            }
            filters.push(Filter::Group {
                name: title.clone(),
                filters: values
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: name.clone(),
                        default: false,
                    })
                    .collect(),
            });
        }
        filters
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

fn manga_from_element(
    doc: &Html,
    element: ElementRef<'_>,
    base: &Url,
) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("h2, h3, .search-content")?;
    let title = select_first_including_self(doc, element, &title_selector)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let img_selector = parse_selector("img")?;
    let thumbnail_url = select_first_including_self(doc, element, &img_selector)
        .map(|img| abs_url(base, img, "src"));
    let link_selector = parse_selector("a")?;
    let link = select_first_including_self(doc, element, &link_selector)
        .ok_or_else(|| SourceError::Other("missing manga url".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(title)),
        thumbnail_url,
        ..SManga::default()
    })
}

fn select_first_including_self<'a>(
    doc: &'a Html,
    element: ElementRef<'a>,
    selector: &Selector,
) -> Option<ElementRef<'a>> {
    let self_matches = doc
        .select(selector)
        .any(|candidate| std::ptr::eq(candidate.value(), element.value()));
    if self_matches {
        return Some(element);
    }
    element.select(selector).next()
}

fn next_element_sibling(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    element.next_siblings().find_map(ElementRef::wrap)
}

fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element
        .attr("class")
        .is_some_and(|names| names.split_whitespace().any(|name| name == class))
}

fn section_title(section: ElementRef<'_>) -> Option<String> {
    section.prev_siblings().find_map(|node| {
        let element = ElementRef::wrap(node)?;
        if has_class(element, "filter-section-title") {
            Some(jsoup_text(element))
        } else {
            None
        }
    })
}

#[async_trait]
impl Source for AnimeXNovel {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(groups) = self.cached_filter_groups() {
            return Ok(Self::build_filters(Some(&groups)));
        }
        let _preload = self.load_filter_groups().await;
        Ok(Self::build_filters(None))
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
        self.popular_page(page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.latest_page().await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return Ok(MangasPage {
                mangas: self.get_manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.search_page(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_manga_update(manga, chapters, fetch_details, fetch_chapters)
            .await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(Self::chapter_url(chapter)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::chapter_url(chapter)?;
        let (doc, base) = self.get_doc(&url).await?;
        let container_selector = parse_selector(CONTAINER_SELECTOR)?;
        let container = doc
            .select(&container_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing page container".to_owned()))?;
        let img_selector = parse_selector("img")?;
        Ok(container
            .select(&img_selector)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

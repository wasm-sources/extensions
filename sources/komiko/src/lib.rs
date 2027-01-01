mod date;
mod dto;
mod markdown;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{CatalogueDto, FiltersDto, GenreDto, ProductDto, strip_api_prefix};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const PAGE_SIZE: i32 = 48;
const SORT_POPULARITY: i32 = 0;
const SORT_RELEASE: i32 = 2;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

struct CatalogueQuery<'a> {
    page: i32,
    page_size: i32,
    sort: i32,
    query: &'a str,
    genres: &'a [i32],
    all_genres: bool,
    init: bool,
}

pub struct Komiko {
    config: Site,
    info: SourceInfo,
    api_url: String,
    net: Net,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl Komiko {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let api_url = config
            .api_url
            .clone()
            .unwrap_or_else(|| default_api_url(&config.base_url));
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            api_url,
            net,
            genres: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn catalogue_url(&self, req: &CatalogueQuery<'_>) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/catalogue/", self.api_url))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("type", "manga");
            if !req.genres.is_empty() {
                let joined = req
                    .genres
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                pairs.append_pair("genres", &joined);
                if req.all_genres {
                    pairs.append_pair("genres_mode", "et");
                }
            }
            pairs
                .append_pair("q", req.query)
                .append_pair("init", if req.init { "true" } else { "false" })
                .append_pair("tri", &req.sort.to_string())
                .append_pair("pageSize", &req.page_size.to_string())
                .append_pair("pageIndex", &(req.page - 1).to_string());
            if self.config.ebook_only {
                pairs.append_pair("ebook", "1");
            }
        }
        Ok(url)
    }

    async fn get_api<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = response.text();
        let json = strip_api_prefix(&body);
        serde_json::from_str(json)
            .map_err(|error| SourceError::Other(format!("failed to parse API JSON: {error}")))
    }

    async fn catalogue(
        &self,
        page: i32,
        sort: i32,
        query: &str,
        genres: &[i32],
        all_genres: bool,
    ) -> Result<MangasPage, SourceError> {
        let url = self.catalogue_url(&CatalogueQuery {
            page,
            page_size: PAGE_SIZE,
            sort,
            query,
            genres,
            all_genres,
            init: false,
        })?;
        let data: CatalogueDto = self.get_api(url.into()).await?;
        let has_next_page = page * PAGE_SIZE < data.nb;
        Ok(MangasPage {
            mangas: data
                .produits
                .into_iter()
                .map(dto::CatalogueProductDto::into_smanga)
                .collect(),
            has_next_page,
        })
    }

    async fn product(&self, ref_id: &str) -> Result<ProductDto, SourceError> {
        self.get_api(format!("{}/produit/?id={ref_id}", self.api_url))
            .await
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        let url_host = url
            .host_str()
            .map(|host| host.strip_prefix("www.").unwrap_or(host));
        let base_host = base
            .host_str()
            .map(|host| host.strip_prefix("www.").unwrap_or(host));
        if url_host != base_host {
            return Ok(None);
        }
        let path = url.path().trim_matches('/');
        let product_prefix = format!("{}/", self.config.product_path);
        let ref_id = if path.starts_with(&product_prefix) {
            path.rsplit_once('/').map_or(path, |(_, after)| after)
        } else if let Some(rest) = path.strip_prefix("lecteur-ebook/") {
            rest.split('/').next().unwrap_or_default()
        } else {
            return Ok(None);
        };
        if ref_id.is_empty() || !ref_id.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
        Ok(self
            .product(ref_id)
            .await?
            .produit
            .map(|product| product.to_smanga()))
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let url = self.catalogue_url(&CatalogueQuery {
            page: 1,
            page_size: 1,
            sort: SORT_POPULARITY,
            query: "",
            genres: &[],
            all_genres: false,
            init: true,
        })?;
        let data: FiltersDto = self.get_api(url.into()).await?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(data.genres.clone());
        }
        Ok(data.genres)
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!(
            "{}/{}/{}",
            self.config.base_url, self.config.product_path, manga.url
        )
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}/lecteur-ebook/{}", self.config.base_url, chapter.url)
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

fn default_api_url(base_url: &str) -> String {
    let host = Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    format!("https://api.{host}/v2")
}

fn sort_filter() -> Filter {
    Filter::Select {
        name: "Trier par".to_owned(),
        values: vec![
            "Popularité".to_owned(),
            "Titre".to_owned(),
            "Date de parution".to_owned(),
        ],
        default: 0,
    }
}

fn genre_mode_filter() -> Filter {
    Filter::Select {
        name: "Genres cochés".to_owned(),
        values: vec!["Au moins un".to_owned(), "Tous".to_owned()],
        default: 0,
    }
}

fn genre_filter(genres: &[GenreDto]) -> Filter {
    Filter::Group {
        name: "Genres".to_owned(),
        filters: genres
            .iter()
            .map(|genre| Filter::CheckBox {
                name: genre.name(),
                default: false,
            })
            .collect(),
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for Komiko {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalogue(page, SORT_POPULARITY, "", &[], false).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalogue(page, SORT_RELEASE, "", &[], false).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .unwrap_or(SORT_POPULARITY);
        let all_genres = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            == Some(1);
        let mut selected_genres = Vec::new();
        let genre_changes: Vec<&FilterChange> = filters
            .iter()
            .filter(|change| change.position == 2)
            .filter_map(|change| change.group_change.as_deref())
            .collect();
        if !genre_changes.is_empty() {
            let genres = self.load_genres().await?;
            let mut checked = vec![false; genres.len()];
            for change in genre_changes {
                if let Some(val) = change.check_box_state
                    && let Ok(index) = usize::try_from(change.position)
                    && let Some(slot) = checked.get_mut(index)
                {
                    *slot = val;
                }
            }
            for (genre, is_checked) in genres.iter().zip(checked) {
                if is_checked {
                    selected_genres.push(genre.id);
                }
            }
        }
        self.catalogue(page, sort, query, &selected_genres, all_genres)
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            let mut list = vec![sort_filter()];
            if !genres.is_empty() {
                list.push(genre_mode_filter());
                list.push(genre_filter(&genres));
            }
            return Ok(list);
        }
        let _preload = self.load_genres().await;
        Ok(vec![
            sort_filter(),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let ref_id = manga
            .url
            .rsplit_once('/')
            .map_or(manga.url.as_str(), |(_, after)| after);
        let answer = self.product(ref_id).await?;
        let Some(product) = answer.produit else {
            return Err(SourceError::Other(answer.message.unwrap_or_default()));
        };
        Ok(MangaUpdate {
            manga: product.to_smanga(),
            chapters: product.to_chapters(),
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
        let pages = chapter
            .memo
            .get("pages")
            .and_then(Value::as_array)
            .ok_or_else(|| SourceError::Other("missing pages in chapter memo".to_owned()))?;
        pages
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let image_url = value
                    .as_str()
                    .ok_or_else(|| SourceError::Other("invalid page URL in memo".to_owned()))?;
                let index = i32::try_from(index)
                    .map_err(|_error| SourceError::Other("page index overflow".to_owned()))?;
                Ok(Page {
                    index,
                    url: String::new(),
                    image_url: Some(image_url.to_owned()),
                    music_key: None,
                })
            })
            .collect()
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_api_url_strips_www_and_adds_v2() {
        assert_eq!(
            default_api_url("https://www.komiko.io"),
            "https://api.komiko.io/v2"
        );
        assert_eq!(
            default_api_url("https://komiko.io"),
            "https://api.komiko.io/v2"
        );
    }

    #[test]
    fn catalogue_urls_match_site_config() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let komiko = Komiko::new(
            sites::site("komiko").map_err(SourceError::Other)?,
            net.clone(),
            Arc::clone(&clock),
        );
        let hotmanga = Komiko::new(
            sites::site("hotmanga").map_err(SourceError::Other)?,
            net,
            clock,
        );

        assert_eq!(
            komiko
                .catalogue_url(&CatalogueQuery {
                    page: 1,
                    page_size: 48,
                    sort: 0,
                    query: "",
                    genres: &[],
                    all_genres: false,
                    init: false,
                })?
                .as_str(),
            "https://api.komiko.io/v2/catalogue/?type=manga&q=&init=false&tri=0&pageSize=48&pageIndex=0&ebook=1"
        );
        assert_eq!(
            hotmanga
                .catalogue_url(&CatalogueQuery {
                    page: 2,
                    page_size: 48,
                    sort: 2,
                    query: "love",
                    genres: &[1, 4],
                    all_genres: true,
                    init: false,
                })?
                .as_str(),
            "https://api.hot-manga.fr/v1/catalogue/?type=manga&genres=1%2C+4&genres_mode=et&q=love&init=false&tri=2&pageSize=48&pageIndex=1"
        );
        Ok(())
    }
}

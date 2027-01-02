mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, Preference, SChapter, SManga,
    Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Chapter, ChapterContent, Genre, ListPagedManga, Manga, PagedManga};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://klz9.com";
const CLIENT_ID: &str = "KL9K40zaSyC9K40vOMLLbEcepIFBhUKXwELqxlwTEF";
const FILTER_FETCH_HINT: &str = "「リセット」をタップしてフィルターを読み込む";
const STATUS_POSITION: usize = 0;
const GENRE_POSITION: usize = 1;
const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
];
const FILTER_IMAGES: &[&str] = &[
    "https://1.bp.blogspot.com/-ZMyVQcnjYyE/W2cRdXQb15I/AAAAAAACDnk/8X1Hm7wmhz4hLvpIzTNBHQnhuKu05Qb0gCHMYCw/s0/LHScan.png",
    "https://s4.imfaclub.com/images/20190814/Credit_LHScan_5d52edc2409e7.jpg",
    "https://s4.imfaclub.com/images/20200112/5e1ad960d67b2_5e1ad962338c7.jpg",
];
const IMAGE_HOSTS: &[(&str, &str)] = &[
    ("imfaclub.com", "j1.jfimv2.xyz"),
    ("s2.imfaclub.com", "j2.jfimv2.xyz"),
    ("s4.imfaclub.com", "j4.jfimv2.xyz"),
    ("ihlv1.xyz", "j1.jfimv2.xyz"),
    ("s2.ihlv1.xyz", "j2.jfimv2.xyz"),
    ("s4.ihlv1.xyz", "j4.jfimv2.xyz"),
    ("h1.klimv1.xyz", "j1.jfimv2.xyz"),
    ("h2.klimv1.xyz", "j2.jfimv2.xyz"),
    ("h4.klimv1.xyz", "j4.jfimv2.xyz"),
];

pub struct KissLove {
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<String>>>,
}

impl KissLove {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 6_304_246_026_723_672_697,
                name: "KissLove".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("KissLove ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            genres: Mutex::new(None),
        }
    }

    fn api_url(path: &str) -> Result<Url, SourceError> {
        Url::parse(&format!("{BASE_URL}/{path}"))
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn signed_request(&self, url: &str) -> Request {
        let timestamp = ((self.now)() / 1000).to_string();
        let payload = format!("{timestamp}.{CLIENT_ID}");
        let signature =
            Sha256::digest(payload.as_bytes())
                .iter()
                .fold(String::new(), |mut hex, byte| {
                    let _formatted = write!(hex, "{byte:02x}");
                    hex
                });
        Request::get(url)
            .header("X-Client-Sig", signature)
            .header("X-Client-Ts", timestamp)
    }

    async fn get(&self, url: &Url) -> Result<Response, SourceError> {
        self.net
            .send(self.signed_request(url.as_str()))
            .await?
            .success()
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn genres(&self) -> Result<Vec<String>, SourceError> {
        if let Some(cached) = self.cached_genres() {
            return Ok(cached);
        }
        let url = Self::api_url("api/genres")?;
        let response = self.get(&url).await?;
        let parsed: Vec<Genre> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid genres JSON: {error}")))?;
        let names: Vec<String> = parsed.into_iter().map(|genre| genre.name).collect();
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(names.clone());
        }
        Ok(names)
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

fn status_filter() -> Filter {
    Filter::Select {
        name: "Status".to_owned(),
        values: STATUS_OPTIONS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn genre_filter(genres: &[String]) -> Filter {
    Filter::Group {
        name: "Genre".to_owned(),
        filters: genres
            .iter()
            .map(|genre| Filter::CheckBox {
                name: genre.clone(),
                default: false,
            })
            .collect(),
    }
}

fn chapter_suffix(chapter: &SChapter) -> &str {
    chapter
        .url
        .rsplit_once('/')
        .map_or(chapter.url.as_str(), |(_, suffix)| suffix)
}

fn page_id(chapter: &SChapter) -> &str {
    chapter
        .url
        .rsplit_once('/')
        .map_or(chapter.url.as_str(), |(head, _)| head)
}

fn page_lines(content: &str) -> Vec<String> {
    content
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|line| !line.is_empty() && !FILTER_IMAGES.contains(line))
        .map(str::to_owned)
        .collect()
}

fn apply_genre_change(checked: &mut [bool], change: &FilterChange) {
    let Some(child) = change.group_change.as_deref() else {
        return;
    };
    let Some(state) = child.check_box_state else {
        return;
    };
    if let Some(slot) = usize::try_from(child.position)
        .ok()
        .and_then(|position| checked.get_mut(position))
    {
        *slot = state;
    }
}

fn image_host(host: &str) -> &str {
    IMAGE_HOSTS
        .iter()
        .find(|(from, _)| *from == host)
        .map_or(host, |(_, to)| *to)
}

fn to_page(index: usize, raw: &str) -> Result<Page, SourceError> {
    let mut url = Url::parse(raw)
        .map_err(|error| SourceError::Other(format!("invalid image url {raw}: {error}")))?;
    if let Some(host) = url.host_str().map(str::to_owned) {
        let mapped = image_host(&host).to_owned();
        url.set_host(Some(&mapped))
            .map_err(|_error| SourceError::Other(format!("invalid image host {mapped}")))?;
    }
    Ok(Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: String::new(),
        image_url: Some(url.to_string()),
        music_key: None,
    })
}

#[async_trait]
impl Source for KissLove {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut out = vec![status_filter()];
        match self.cached_genres() {
            Some(genres) if !genres.is_empty() => out.push(genre_filter(&genres)),
            Some(_) => {}
            None => {
                out.push(Filter::Separator {
                    name: String::new(),
                });
                out.push(Filter::Header {
                    name: FILTER_FETCH_HINT.to_owned(),
                });
            }
        }
        Ok(out)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: ext_common::api::PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::api_url("api/manga/trending-daily")?;
        let response = self.get(&url).await?;
        let result: Vec<Manga> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid manga list JSON: {error}")))?;
        Ok(MangasPage {
            mangas: result.iter().map(Manga::to_s_manga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Self::api_url("api/manga")?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("limit", "36");
        let response = self.get(&url).await?;
        let result: PagedManga = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid paged manga JSON: {error}")))?;
        Ok(MangasPage {
            mangas: result.items.iter().map(Manga::to_s_manga).collect(),
            has_next_page: result.current_page < result.total_pages,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.genres().await.unwrap_or_default();
        let mut status = String::new();
        let mut checked = vec![false; genres.len()];
        for change in filters {
            match usize::try_from(change.position) {
                Ok(STATUS_POSITION) => {
                    if let Some(value) = change
                        .select_state
                        .and_then(|state| usize::try_from(state).ok())
                        .and_then(|state| STATUS_OPTIONS.get(state))
                    {
                        value.1.clone_into(&mut status);
                    }
                }
                Ok(GENRE_POSITION) => apply_genre_change(&mut checked, change),
                _ => {}
            }
        }
        let genre = genres
            .iter()
            .zip(&checked)
            .filter(|(_, on)| **on)
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let mut url = Self::api_url("api/manga/list")?;
        {
            let mut query_pairs = url.query_pairs_mut();
            query_pairs
                .append_pair("search", query)
                .append_pair("sort", "Popular")
                .append_pair("order", "desc")
                .append_pair("page", &page.to_string())
                .append_pair("status", &status);
            if !genres.is_empty() {
                query_pairs.append_pair("genre", &genre);
            }
        }
        let response = self.get(&url).await?;
        let result: ListPagedManga = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid search JSON: {error}")))?;
        Ok(MangasPage {
            mangas: result
                .items
                .iter()
                .map(dto::MangaEntry::to_s_manga)
                .collect(),
            has_next_page: result.current_page < result.total_pages,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut url = Self::api_url("api/manga/slug")?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push(&manga.url);
        let response = self.get(&url).await?;
        let result: Manga = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid manga JSON: {error}")))?;
        let mut chapters: Vec<&Chapter> = result.chapters.iter().collect();
        chapters.sort_by(|left, right| right.number.total_cmp(&left.number));
        let slug = result.slug.clone();
        let mut updated = result.to_s_manga();
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: chapters
                .into_iter()
                .map(|chapter| SChapter {
                    url: format!(
                        "{}/{}-chapter-{}",
                        chapter.id,
                        slug,
                        dto::double(chapter.number)
                    ),
                    chapter_number: chapter.number.to_string().parse().unwrap_or(-1.0),
                    number: Some(ext_common::metadata::chapter_number_string(chapter.number)),
                    name: chapter.chapter_name(),
                    date_upload: chapter.last_update.as_deref().map_or(0, |raw| {
                        chrono::DateTime::parse_from_rfc3339(raw)
                            .map_or(0, |date| date.timestamp_millis())
                    }),
                    ..SChapter::default()
                })
                .collect(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/{}.html", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/{}.html", chapter_suffix(chapter))))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut url = Self::api_url("api/chapter")?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push(page_id(chapter));
        let response = self.get(&url).await?;
        let result: ChapterContent = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid chapter JSON: {error}")))?;
        page_lines(&result.content)
            .iter()
            .enumerate()
            .map(|(index, line)| to_page(index, line))
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
    fn chapter_suffixes_and_page_ids_split_on_the_last_slash() {
        let chapter = SChapter {
            url: "442683/one-piece-raw-chapter-1201.0".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(chapter_suffix(&chapter), "one-piece-raw-chapter-1201.0");
        assert_eq!(page_id(&chapter), "442683");
        let bare = SChapter {
            url: "442683".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(page_id(&bare), "442683");
    }

    #[test]
    fn page_lines_drop_blank_lines_and_credits() {
        let content = "https://a.example/1.jpg\n\rhttps://a.example/2.jpg\n\nhttps://s4.imfaclub.com/images/20200112/5e1ad960d67b2_5e1ad962338c7.jpg\n";
        assert_eq!(
            page_lines(content),
            vec![
                "https://a.example/1.jpg".to_owned(),
                "https://a.example/2.jpg".to_owned(),
            ]
        );
    }

    #[test]
    fn image_hosts_are_mapped_by_exact_host() {
        assert_eq!(image_host("h1.klimv1.xyz"), "j1.jfimv2.xyz");
        assert_eq!(image_host("s4.ihlv1.xyz"), "j4.jfimv2.xyz");
        assert_eq!(image_host("j1.jfimv2.xyz"), "j1.jfimv2.xyz");
    }

    #[test]
    fn pages_swap_the_host_and_keep_the_index() {
        let page = to_page(3, "https://h2.klimv1.xyz/images/1.jpg").unwrap();
        assert_eq!(page.index, 3);
        assert_eq!(
            page.image_url.as_deref(),
            Some("https://j2.jfimv2.xyz/images/1.jpg")
        );
    }

    #[test]
    fn page_urls_keep_the_leading_slash_encoded() {
        let mut url = KissLove::api_url("api/manga/slug").unwrap();
        url.path_segments_mut().unwrap().push("/zzzz-missing");
        assert_eq!(
            url.as_str(),
            "https://klz9.com/api/manga/slug/%2Fzzzz-missing"
        );
    }
}

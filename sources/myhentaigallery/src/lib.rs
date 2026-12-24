#[cfg(target_arch = "wasm32")]
mod wasm;

mod catalog;
mod html;
mod parse;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://myhentaigallery.com";
const BASE_HOST: &str = "myhentaigallery.com";
const SOURCE_ID: i64 = 7_327_582_601_422_280_123;
const DEFAULT_SORT: &str = "gpage";
const SORT_POSITION: i32 = 2;
const CATEGORY_POSITION: i32 = 4;
const ARTIST_POSITION: i32 = 8;
const PARODY_POSITION: i32 = 9;

pub struct MyHentaiGallery {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    tag_cache: Mutex<HashMap<String, Vec<(String, String)>>>,
}

impl MyHentaiGallery {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MyHentaiGallery".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MyHentaiGallery ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            tag_cache: Mutex::new(HashMap::new()),
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base, response))
    }

    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_doc(url).await?;
        parse::listing(&doc, &base)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(BASE_HOST) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        let id = match segments.first().copied() {
            Some("gallery") => segments.get(2).copied(),
            Some("g" | "a") => segments.get(1).copied(),
            _ => None,
        };
        let Some(id) = id.filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()))
        else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/g/{id}"),
            ..SManga::default()
        };
        let (doc, base, _) = self.get_doc(format!("{BASE_URL}/g/{id}")).await?;
        Ok(Some(parse::details(&doc, &base, &manga)?))
    }

    async fn lookup_tag_id(
        &self,
        uri_part: &str,
        name: &str,
    ) -> Result<Option<String>, SourceError> {
        if !self
            .tag_cache
            .lock()
            .is_ok_and(|cache| cache.contains_key(uri_part))
        {
            let (doc, _, _) = self.get_doc(format!("{BASE_URL}/tag/{uri_part}")).await?;
            let lookup = parse::tag_lookup(&doc, uri_part)?;
            if let Ok(mut cache) = self.tag_cache.lock() {
                cache.insert(uri_part.to_owned(), lookup);
            }
        }
        let normalized = parse::normalize_tag_name(name);
        Ok(self.tag_cache.lock().ok().and_then(|cache| {
            cache.get(uri_part).and_then(|lookup| {
                lookup
                    .iter()
                    .rev()
                    .find(|(label, _)| *label == normalized)
                    .map(|(_, id)| id.clone())
            })
        }))
    }

    async fn resolve_tag_id(&self, uri_part: &str, value: &str) -> Result<String, SourceError> {
        let trimmed = value.trim();
        if let Ok(id) = trimmed.parse::<i64>() {
            return Ok(id.to_string());
        }
        if let Some(link) = parse::parse_tag_url(trimmed) {
            if link.namespace != uri_part {
                return Err(SourceError::Other(format!(
                    "Expected a {uri_part} URL, got a {} URL",
                    link.namespace
                )));
            }
            return Ok(link.id);
        }
        self.lookup_tag_id(uri_part, trimmed).await?.ok_or_else(|| {
            SourceError::Other(format!(
                "No {uri_part} \"{trimmed}\" was found. Use the exact tag name, numeric ID, or full MyHentaiGallery tag URL."
            ))
        })
    }

    async fn genre_search_url(
        &self,
        query: &str,
        page: i32,
    ) -> Result<Option<String>, SourceError> {
        let (uri_part, name) = if let Some(name) = query.strip_prefix(parse::ARTIST_GENRE_PREFIX) {
            ("artist", name)
        } else if let Some(name) = query.strip_prefix(parse::PARODY_GENRE_PREFIX) {
            ("parody", name)
        } else {
            return Ok(None);
        };
        let id = self
            .lookup_tag_id(uri_part, name)
            .await?
            .ok_or_else(|| SourceError::Other(format!("No {uri_part} \"{name}\" was found.")))?;
        Ok(Some(format!("{BASE_URL}/a/{uri_part}/{id}/{page}")))
    }
}

fn selected_index(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .filter(|change| change.position == position)
        .find_map(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn entered(changes: &[FilterChange], position: i32) -> String {
    changes
        .iter()
        .filter(|change| change.position == position)
        .find_map(|change| change.text_state.clone())
        .unwrap_or_default()
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "NOTE: Ignored if using text search!".to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Sort By".to_owned(),
            values: catalog::SORTS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Category".to_owned(),
            values: catalog::CATEGORIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Use one category/artist/parody filter at a time".to_owned(),
        },
        Filter::Header {
            name: "Artists/Parodies accept ID, tag URL, or exact name".to_owned(),
        },
        Filter::Text {
            name: "Artists".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Parodies".to_owned(),
            default: String::new(),
        },
    ]
}

#[async_trait]
impl Source for MyHentaiGallery {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{BASE_URL}/views/{page}")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{BASE_URL}/gpage/{page}")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = self.genre_search_url(query, page).await? {
            return self.list(url).await;
        }
        if !query.trim().is_empty() {
            return self
                .list(format!(
                    "{BASE_URL}/search/{page}?query={}",
                    query::encode(query)
                ))
                .await;
        }
        let artists = entered(changes, ARTIST_POSITION);
        let parodies = entered(changes, PARODY_POSITION);
        let tag_filter = if !artists.trim().is_empty() {
            Some(("artist", artists))
        } else if !parodies.trim().is_empty() {
            Some(("parody", parodies))
        } else {
            None
        };
        if let Some((uri_part, value)) = tag_filter {
            let id = self.resolve_tag_id(uri_part, &value).await?;
            return self
                .list(format!("{BASE_URL}/a/{uri_part}/{id}/{page}"))
                .await;
        }
        let category = selected_index(changes, CATEGORY_POSITION)
            .and_then(|index| catalog::CATEGORIES.get(index))
            .map_or("", |(_, id)| *id);
        if !category.is_empty() {
            return self
                .list(format!("{BASE_URL}/g/category/{category}/{page}"))
                .await;
        }
        let sort = selected_index(changes, SORT_POSITION)
            .and_then(|index| catalog::SORTS.get(index))
            .map_or(DEFAULT_SORT, |(_, path)| *path);
        self.list(format!("{BASE_URL}/{sort}/{page}")).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, response) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let details = parse::details(&doc, &base, &manga)?;
        let chapters = vec![parse::chapter(&response.url)];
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base, _) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        parse::pages(&doc, &base)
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
            let _ = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

mod query {
    const QUERY_SAFE: &[u8] = b"-._~*";
    const HEX: [&str; 16] = [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "F",
    ];

    pub fn encode(raw: &str) -> String {
        let bytes = raw.as_bytes();
        let mut out = String::with_capacity(raw.len());
        let mut index = 0;
        while index < bytes.len() {
            let byte = bytes[index];
            if byte.is_ascii_alphanumeric() || QUERY_SAFE.contains(&byte) {
                out.push(char::from(byte));
            } else {
                out.push('%');
                out.push_str(HEX[usize::from(byte >> 4)]);
                out.push_str(HEX[usize::from(byte & 0x0f)]);
            }
            index += 1;
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn encodes_like_a_query_component() {
            assert_eq!(encode("love"), "love");
            assert_eq!(encode("a b"), "a%20b");
            assert_eq!(encode("a&b"), "a%26b");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn filter_positions_match_the_original_list() {
        let filters = filter_list();
        assert!(matches!(filters[2], Filter::Select { .. }));
        assert!(matches!(filters[4], Filter::Select { .. }));
        assert!(matches!(filters[8], Filter::Text { .. }));
        assert!(matches!(filters[9], Filter::Text { .. }));
    }

    #[test]
    fn reads_select_and_text_changes() {
        let changes = vec![
            select(SORT_POSITION, 3),
            FilterChange {
                position: ARTIST_POSITION,
                text_state: Some(" ghettoyouth ".to_owned()),
                ..FilterChange::default()
            },
        ];
        assert_eq!(selected_index(&changes, SORT_POSITION), Some(3));
        assert_eq!(entered(&changes, ARTIST_POSITION), " ghettoyouth ");
        assert_eq!(entered(&changes, PARODY_POSITION), "");
    }
}

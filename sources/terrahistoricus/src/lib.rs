#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comic.hypergryph.com";
const SOURCE_ID: i64 = 4_585_134_706_567_717_130;
const TOPIC_KEYS: &[&str; 2] = &["terra-historicus", "talos-ii-historicus"];
const TOPIC_KEY: &str = "topicKey";
const EPISODE_TYPES: &[&str] = &["", "正篇", "番外", "贺图", "公告"];

#[derive(Deserialize)]
struct ResultWrapper<T> {
    data: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Episode {
    cid: Option<String>,
    #[serde(rename = "type")]
    kind: i32,
    short_title: Option<String>,
    title: String,
    page_infos: Option<Vec<Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comic {
    cid: String,
    #[serde(rename = "type")]
    kind: i32,
    cover: String,
    title: String,
    subtitle: Option<String>,
    authors: Vec<String>,
    keywords: Option<Vec<String>>,
    introduction: Option<String>,
    episodes: Option<Vec<Episode>>,
    update_time: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecentUpdate {
    cover_url: String,
    comic_cid: String,
    title: String,
}

#[derive(Deserialize)]
struct PageData {
    url: String,
}

pub struct TerraHistoricus {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl TerraHistoricus {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "泰拉记事社".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("泰拉记事社 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn topic_key(page: i32) -> Result<&'static str, SourceError> {
        usize::try_from(page - 1)
            .ok()
            .and_then(|index| TOPIC_KEYS.get(index).copied())
            .ok_or_else(|| SourceError::Other(format!("no topic key for page {page}")))
    }

    fn has_next(topic_key: &str) -> bool {
        TOPIC_KEYS.last() != Some(&topic_key)
    }

    fn memo(topic_key: &str) -> Map<String, Value> {
        let mut memo = Map::new();
        memo.insert(TOPIC_KEY.to_owned(), Value::String(topic_key.to_owned()));
        memo
    }

    fn memo_topic_key(memo: &Map<String, Value>) -> Option<&str> {
        memo.get(TOPIC_KEY).and_then(Value::as_str)
    }

    async fn fetch<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let wrapper: ResultWrapper<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(wrapper.data)
    }

    async fn find_topic_key(&self, cid: &str) -> Result<&'static str, SourceError> {
        for topic_key in TOPIC_KEYS {
            let comics: Vec<Comic> = self
                .fetch(&format!("{BASE_URL}/api/comic?topicKey={topic_key}"))
                .await?;
            if comics.iter().any(|comic| comic.cid == cid) {
                return Ok(topic_key);
            }
        }
        Ok(TOPIC_KEYS[0])
    }

    async fn page_image_url(&self, page_api_url: &str) -> Result<String, SourceError> {
        let data: PageData = self.fetch(page_api_url).await?;
        Ok(data.url)
    }

    async fn fresh_page_image(&self, page_api_url: &str) -> Result<String, SourceError> {
        let mut url = Url::parse(page_api_url)
            .map_err(|error| SourceError::Other(format!("invalid page url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("_", &(self.now)().to_string());
        self.page_image_url(url.as_str()).await
    }
}

impl Comic {
    fn description(&self) -> Option<String> {
        let mut result = String::new();
        if let Some(subtitle) = self.subtitle.as_deref().filter(|text| !text.is_empty()) {
            result.push('「');
            result.push_str(subtitle);
            result.push_str("」\n");
        }
        if let Some(introduction) = &self.introduction {
            result.push_str(introduction);
        }
        (!result.is_empty()).then_some(result)
    }

    fn genres(&self) -> Vec<String> {
        let mut genres = match self.kind {
            2 => vec!["相簿".to_owned()],
            3 => vec!["四格".to_owned()],
            _ => Vec::new(),
        };
        genres.extend(self.keywords.iter().flatten().cloned());
        genres
    }

    fn to_manga(&self, topic_key: &str) -> SManga {
        SManga {
            url: format!("/api/comic/{}", self.cid),
            title: Some(self.title.clone()),
            author: Some(self.authors.join("、")),
            thumbnail_url: Some(self.cover.clone()),
            description: self.description(),
            genre: Some(self.genres().join(", ").replace('，', ", ")),
            memo: TerraHistoricus::memo(topic_key),
            ..SManga::default()
        }
    }

    fn to_chapters(&self, topic_key: &str) -> Result<Vec<SChapter>, SourceError> {
        let episodes = self
            .episodes
            .as_ref()
            .ok_or_else(|| SourceError::Other("missing episodes".to_owned()))?;
        let mut chapters = Vec::new();
        for episode in episodes {
            let cid = episode
                .cid
                .as_deref()
                .ok_or_else(|| SourceError::Other("missing episode cid".to_owned()))?;
            let name = if episode.kind != 1 {
                let label = usize::try_from(episode.kind)
                    .ok()
                    .and_then(|kind| EPISODE_TYPES.get(kind).copied())
                    .unwrap_or_default();
                format!("{label} {}", episode.title)
            } else if episode.short_title.as_deref().is_none_or(str::is_empty) {
                episode.title.clone()
            } else {
                format!(
                    "{} {}",
                    episode.short_title.as_deref().unwrap_or_default(),
                    episode.title
                )
            };
            chapters.push(SChapter {
                url: format!("/api/comic/{}/episode/{cid}", self.cid),
                name,
                memo: TerraHistoricus::memo(topic_key),
                ..SChapter::default()
            });
        }
        if let Some(first) = chapters.first_mut() {
            first.date_upload = self.update_time.unwrap_or(0) * 1000;
        }
        Ok(chapters)
    }
}

impl RecentUpdate {
    fn to_manga(&self, topic_key: &str) -> SManga {
        SManga {
            url: format!("/api/comic/{}", self.comic_cid),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover_url.clone()),
            memo: TerraHistoricus::memo(topic_key),
            ..SManga::default()
        }
    }
}

fn encode_fragment(fragment: &str) -> String {
    let mut out = String::with_capacity(fragment.len());
    for ch in fragment.chars() {
        match ch {
            ' ' | '"' | '#' | '<' | '>' => {
                let mut buffer = [0_u8; 4];
                for byte in ch.encode_utf8(&mut buffer).as_bytes() {
                    let _formatted = write!(out, "%{byte:02X}");
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

#[async_trait]
impl Source for TerraHistoricus {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        let topic_key = Self::topic_key(page)?;
        let comics: Vec<Comic> = self
            .fetch(&format!("{BASE_URL}/api/comic?topicKey={topic_key}"))
            .await?;
        Ok(MangasPage {
            mangas: comics
                .iter()
                .map(|comic| comic.to_manga(topic_key))
                .collect(),
            has_next_page: Self::has_next(topic_key),
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let topic_key = Self::topic_key(page)?;
        let updates: Vec<RecentUpdate> = self
            .fetch(&format!("{BASE_URL}/api/recentUpdate?topicKey={topic_key}"))
            .await?;
        Ok(MangasPage {
            mangas: updates
                .iter()
                .map(|update| update.to_manga(topic_key))
                .collect(),
            has_next_page: Self::has_next(topic_key),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mangas_page = self.popular(page).await?;
        let mangas = mangas_page
            .mangas
            .iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.contains(query))
            })
            .cloned()
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: mangas_page.has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let comic: Comic = self.fetch(&url).await?;
        let topic_key = match Self::memo_topic_key(&manga.memo) {
            Some(topic_key) => topic_key.to_owned(),
            None => self.find_topic_key(&comic.cid).await?.to_owned(),
        };
        let mut details = comic.to_manga(&topic_key);
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapters = comic.to_chapters(&topic_key)?;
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
        let manga_url = manga.map(|manga| {
            Self::memo_topic_key(&manga.memo).map_or_else(
                || format!("{BASE_URL}{}", strip_api_prefix(&manga.url)),
                |topic_key| {
                    let cid = manga.url.rsplit('/').next().unwrap_or_default();
                    format!("{BASE_URL}/{topic_key}/comic/{cid}")
                },
            )
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(Self::memo_topic_key(&chapter.memo).map_or_else(
                    || format!("{BASE_URL}{}", strip_api_prefix(&chapter.url)),
                    |topic_key| format!("{BASE_URL}/{topic_key}{}", strip_api_prefix(&chapter.url)),
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let episode: Episode = self.fetch(&format!("{BASE_URL}{}", chapter.url)).await?;
        let count = episode.page_infos.map_or(0, |infos| infos.len());
        Ok((0..count)
            .map(|index| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: format!("{BASE_URL}{}/page?pageNum={}", chapter.url, index + 1),
                image_url: None,
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let image_url = self.page_image_url(&page.url).await?;
        Url::parse(&image_url)
            .map_err(|error| SourceError::Other(format!("invalid image url: {error}")))?;
        Ok(format!("{image_url}#{}", encode_fragment(&page.url)))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let mut url = self.image_url(page).await?;
        let mut response = self.net.send(Request::get(&url)).await?;
        if response.code == 403 {
            url = self.fresh_page_image(&page.url).await?;
            response = self.net.send(Request::get(&url)).await?;
        }
        let fetched = response.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

fn strip_api_prefix(url: &str) -> &str {
    url.strip_prefix("/api").unwrap_or(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_manga_and_chapter_urls() {
        assert_eq!(
            format!(
                "{BASE_URL}/{}/comic/{}",
                "terra-historicus",
                "/api/comic/3114".rsplit('/').next().unwrap()
            ),
            "https://comic.hypergryph.com/terra-historicus/comic/3114"
        );
        assert_eq!(
            strip_api_prefix("/api/comic/3114/episode/6303"),
            "/comic/3114/episode/6303"
        );
        assert_eq!(strip_api_prefix("/other"), "/other");
    }

    #[test]
    fn maps_topic_keys_to_pages() {
        assert_eq!(TerraHistoricus::topic_key(1).unwrap(), "terra-historicus");
        assert_eq!(
            TerraHistoricus::topic_key(2).unwrap(),
            "talos-ii-historicus"
        );
        assert!(TerraHistoricus::topic_key(3).is_err());
        assert!(TerraHistoricus::topic_key(0).is_err());
        assert!(TerraHistoricus::has_next("terra-historicus"));
        assert!(!TerraHistoricus::has_next("talos-ii-historicus"));
    }

    #[test]
    fn builds_descriptions_and_genres() {
        let comic: Comic = serde_json::from_str(
            r#"{"cid":"1","type":2,"cover":"c","title":"t","subtitle":"sub","authors":["a"],
                "keywords":["k1","k2"],"introduction":"intro"}"#,
        )
        .unwrap();
        assert_eq!(comic.description().unwrap(), "「sub」\nintro");
        assert_eq!(
            comic.genres().join(", ").replace('，', ", "),
            "相簿, k1, k2"
        );
    }

    #[test]
    fn names_episodes_by_type() {
        let comic: Comic = serde_json::from_str(
            r#"{"cid":"1","type":1,"cover":"c","title":"t","authors":[],
                "updateTime":2,"episodes":[
                  {"cid":"9","type":2,"shortTitle":"s","title":"title"},
                  {"cid":"8","type":1,"shortTitle":"","title":"plain"},
                  {"cid":"7","type":1,"shortTitle":"07","title":"named"}]}"#,
        )
        .unwrap();
        let chapters = comic.to_chapters("topic").unwrap();
        assert_eq!(chapters.first().unwrap().name, "番外 title");
        assert_eq!(chapters.get(1).unwrap().name, "plain");
        assert_eq!(chapters.get(2).unwrap().name, "07 named");
        assert_eq!(chapters.first().unwrap().url, "/api/comic/1/episode/9");
        assert_eq!(chapters.first().unwrap().date_upload, 2000);
        assert_eq!(chapters.get(1).unwrap().date_upload, 0);
        assert_eq!(
            chapters
                .first()
                .unwrap()
                .memo
                .get("topicKey")
                .and_then(Value::as_str),
            Some("topic")
        );
    }

    #[test]
    fn encodes_page_fragments() {
        assert_eq!(
            encode_fragment("https://comic.hypergryph.com/api/comic/3114/page?pageNum=1"),
            "https://comic.hypergryph.com/api/comic/3114/page?pageNum=1"
        );
        assert_eq!(encode_fragment("a#b c"), "a%23b%20c");
    }
}

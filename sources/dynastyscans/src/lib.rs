mod browse;
mod details;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::{Deserialize, de::DeserializeOwned};
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://dynasty-scans.com";
const LIMITS: [&str; 4] = ["2", "5", "10", "all"];
const TYPES: [&str; 5] = ["Series", "Chapter", "Anthology", "Doujin", "Issue"];
const DIRS: [&str; 5] = ["series", "chapters", "anthologies", "doujins", "issues"];
type Result<T> = std::result::Result<T, SourceError>;

pub struct DynastyScans {
    info: SourceInfo,
    net: Net,
    limit: AtomicUsize,
    #[cfg(not(target_arch = "wasm32"))]
    rate: ext_common::RateLimit,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
    permalink: String,
    #[serde(rename = "type")]
    kind: String,
}
#[derive(Deserialize)]
struct Chapter {
    title: String,
    permalink: String,
    tags: Vec<Tag>,
    #[serde(default)]
    released_on: String,
    #[serde(default)]
    pages: Vec<Image>,
}
#[derive(Deserialize)]
struct Image {
    url: String,
}

fn error(e: impl Into<String>) -> SourceError {
    SourceError::Other(e.into())
}
fn absolute(path: &str) -> Result<Url> {
    Url::parse(BASE)
        .and_then(|base| base.join(path))
        .map_err(|e| error(e.to_string()))
}
fn cover(file: &str) -> Result<String> {
    let url = absolute(file)?;
    let path = url.path();
    let prefix = if path.starts_with("/system/") {
        ""
    } else {
        "/system/tag_contents_covers/000"
    };
    Ok(format!("{BASE}{prefix}{path}#thumbnail"))
}
fn cached(dir: &str, slug: &str) -> Option<String> {
    static COVERS: LazyLock<serde_json::Value> =
        LazyLock::new(|| serde_json::from_str(include_str!("covers.json")).unwrap_or_default());
    if dir == "chapters" {
        return Some(format!(
            "https://keiyoushi-chapter-cover/?permalink={}",
            encode(slug)
        ));
    }
    cover(COVERS.get(dir)?.get(slug)?.as_str()?).ok()
}
fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
        .replace('*', "%2A")
}

impl DynastyScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            net,
            limit: AtomicUsize::default(),
            #[cfg(not(target_arch = "wasm32"))]
            rate: ext_common::RateLimit::default(),
            info: SourceInfo {
                id: 669_095_474_988_166_464,
                name: "Dynasty Scans".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Dynasty Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn send(&self, request: Request) -> Result<Response> {
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(self.net, Net::Host(_)) && !request.url.ends_with("#thumbnail") {
            self.rate.wait(1, 1);
        }
        self.net.send(request).await
    }
    async fn json<T: DeserializeOwned>(&self, req: Request) -> Result<T> {
        let r = self
            .send(req.header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_str(&r.text()).map_err(|e| error(e.to_string()))
    }
    async fn chapter(&self, slug: &str) -> Result<Chapter> {
        self.json(Request::get(format!("{BASE}/chapters/{slug}.json")))
            .await
    }
    fn limit(&self) -> &'static str {
        LIMITS
            .get(self.limit.load(Ordering::Relaxed))
            .unwrap_or(&LIMITS[0])
    }
}

#[async_trait]
impl Source for DynastyScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn preferences(&self) -> Result<Vec<Preference>> {
        let preference = Preference::ListPreference {
            key: Some("chapterFetchLimit".into()),
            title: Some("Chapters Fetch Limit".into()),
            summary: Some(concat!(
                "Limits how many pages of an entry are fetched for chapter list\n",
                "Mostly applies to Doujins\n\nMore pages mean slower loading of chapter list\n\n",
                "Currently fetching %s"
            ).into()),
            visible: true,
            enabled: true,
            current_value: Some(self.limit().into()),
            default: Some("2".into()),
            entries: LIMITS.map(|v|format!("{v} pages")).to_vec(),
            entry_values: LIMITS.map(String::from).to_vec(),
        };
        Ok(vec![preference])
    }
    async fn set_preference(&self, position: usize, value: PrefValue) -> Result<Vec<Preference>> {
        if let (0, PrefValue::Text(v)) = (position, value)
            && let Some(i) = LIMITS.iter().position(|s| *s == v)
        {
            self.limit.store(i, Ordering::Relaxed);
        }
        self.preferences().await
    }
    async fn filters(&self) -> Result<Vec<Filter>> {
        browse::filters()
    }
    async fn popular(&self, _page: i32) -> Result<MangasPage> {
        let html = self
            .send(Request::get(format!("{BASE}/")))
            .await?
            .success()?
            .text();
        browse::popular(&html)
    }
    async fn latest(&self, page: i32) -> Result<MangasPage> {
        self.added(page).await
    }
    async fn search(&self, page: i32, query: &str, filters: &[FilterChange]) -> Result<MangasPage> {
        self.find(page, query.trim(), filters).await
    }
    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate> {
        self.update(&manga.url, chapters, fetch_chapters).await
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>> {
        let slug = chapter
            .url
            .strip_prefix("/chapters/")
            .filter(|s| !s.contains('/'))
            .ok_or_else(|| error("Refresh Chapter List"))?;
        (0..)
            .zip(self.chapter(slug).await?.pages)
            .map(|(index, img)| {
                Ok(Page {
                    index,
                    url: String::new(),
                    image_url: Some(absolute(&img.url)?.into()),
                    music_key: None,
                })
            })
            .collect()
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>)> {
        Ok((
            manga.map(|m| format!("{BASE}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}{}", c.url)))
                .collect(),
        ))
    }
    async fn image_url(&self, page: &Page) -> Result<String> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(&self, page: &Page, progress: Option<Sender<i32>>) -> Result<Fetched> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched> {
        let parsed = Url::parse(url).map_err(|e| error(e.to_string()))?;
        let target = if parsed.host_str() == Some("keiyoushi-chapter-cover") {
            let (_, slug) = parsed
                .query_pairs()
                .find(|(k, _)| k == "permalink")
                .ok_or_else(|| error("Missing permalink"))?;
            let chapter = self.chapter(&slug).await?;
            cover(
                &chapter
                    .pages
                    .first()
                    .ok_or_else(|| error("Missing cover"))?
                    .url,
            )?
        } else {
            url.to_owned()
        };
        Ok(self
            .send(Request::get(target))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
#[tokio::test]
async fn lookup_and_limit() {
    let source = DynastyScans::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
    for slug in ["story_ch12", "story_volume_1"] {
        let result = source
            .search(1, &format!("{BASE}/chapters/{slug}"), &[])
            .await
            .unwrap();
        assert_eq!(result.mangas.first().unwrap().url, "/series/story");
    }
    let result = source
        .search(1, "https://example.com/series/story", &[])
        .await
        .unwrap();
    assert_eq!(result.mangas.len(), 0);
    source
        .set_preference(0, PrefValue::Text("all".into()))
        .await
        .unwrap();
    assert_eq!(source.limit(), "all");
}

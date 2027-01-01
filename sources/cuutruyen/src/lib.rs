#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    COVER_DESKTOP, COVER_MOBILE, ChapterListResponse, ChapterReaderResponse, MangaDetailResponse,
    MangaListResponse,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const MIRRORS: [&str; 2] = ["https://cuutruyen.net", "https://hetcuutruyen.net"];
const SOURCE_ID: i64 = 8_222_087_175_453_285_202;
const PAGE_SIZE: i32 = 24;
const LATEST_PAGE_SIZE: i32 = 30;
const PREF_MIRROR: &str = "preferred_mirror";
const PREF_COVER: &str = "preferred_cover";
const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";

struct Prefs {
    mirror: usize,
    cover: String,
}

pub struct Cuutruyen {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
}

impl Cuutruyen {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "CuuTruyen".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("CuuTruyen ({})", lang.to_uppercase()),
                base_url: Some(MIRRORS[0].to_owned()),
                home_url: Some(MIRRORS[0].to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs {
                mirror: 0,
                cover: COVER_DESKTOP.to_owned(),
            }),
        }
    }

    fn base(&self) -> &'static str {
        let mirror = self
            .prefs
            .lock()
            .map_or(0, |prefs| prefs.mirror.min(MIRRORS.len() - 1));
        MIRRORS.get(mirror).copied().unwrap_or(MIRRORS[0])
    }

    fn uses_mobile_cover(&self) -> bool {
        self.prefs
            .lock()
            .is_ok_and(|prefs| prefs.cover == COVER_MOBILE)
    }

    fn preference_list(&self) -> Vec<Preference> {
        let (mirror, cover) = self.prefs.lock().map_or_else(
            |_| (0, COVER_DESKTOP.to_owned()),
            |prefs| (prefs.mirror, prefs.cover.clone()),
        );
        vec![
            Preference::ListPreference {
                key: Some(PREF_MIRROR.to_owned()),
                title: Some("Chọn tên miền".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(mirror.to_string()),
                default: Some("0".to_owned()),
                entries: MIRRORS.iter().map(|mirror| host_of(mirror)).collect(),
                entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
            },
            Preference::ListPreference {
                key: Some(PREF_COVER.to_owned()),
                title: Some("Chất lượng ảnh bìa".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(cover),
                default: Some(COVER_DESKTOP.to_owned()),
                entries: vec![
                    "Chất lượng cao (Desktop)".to_owned(),
                    "Chất lượng thấp (Mobile)".to_owned(),
                ],
                entry_values: vec![COVER_DESKTOP.to_owned(), COVER_MOBILE.to_owned()],
            },
        ]
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn mangas_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response: MangaListResponse = self.read(url).await?;
        let use_mobile = self.uses_mobile_cover();
        Ok(MangasPage {
            mangas: response
                .data
                .iter()
                .map(|item| item.to_smanga(use_mobile))
                .collect(),
            has_next_page: response.metadata.current_page < response.metadata.total_pages,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(self.base())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if segments.first() != Some(&"mangas") {
            return Ok(None);
        }
        let Some(manga_id) = segments.get(1).and_then(|id| id.parse::<i64>().ok()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: manga_id.to_string(),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }
}

fn host_of(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_else(|| url.to_owned())
}

fn query_url(base: &str, path: &str, pairs: &[(&str, String)]) -> Result<String, SourceError> {
    let mut url = Url::parse(base)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    url.set_path(path);
    let query = pairs
        .iter()
        .map(|(key, value)| {
            format!(
                "{key}={}",
                percent_encoding::utf8_percent_encode(value, QUERY)
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    url.set_query(Some(&query));
    Ok(url.to_string())
}

const QUERY: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

fn chapter_manga_id(chapter: &SChapter) -> Result<String, SourceError> {
    chapter
        .memo
        .get("mangaId")
        .and_then(|value| value.as_str())
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("missing manga id in chapter memo".to_owned()))
}

fn manga_url(base: &str, manga: &SManga) -> String {
    format!(
        "{base}/mangas/{}",
        manga.url.rsplit('/').next().unwrap_or_default()
    )
}

fn chapter_url(base: &str, chapter: &SChapter) -> Result<String, SourceError> {
    let manga_id = chapter_manga_id(chapter)?;
    Ok(format!("{base}/mangas/{manga_id}/chapters/{}", chapter.url))
}

#[async_trait]
impl Source for Cuutruyen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preference_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            match (position, value) {
                (0, PrefValue::Text(index)) => {
                    prefs.mirror = index.parse::<usize>().unwrap_or(0).min(MIRRORS.len() - 1);
                }
                (1, PrefValue::Text(cover)) => prefs.cover = cover,
                _ => {}
            }
        }
        Ok(self.preference_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = query_url(
            self.base(),
            "/api/v2/mangas/top",
            &[
                ("duration", "all".to_owned()),
                ("page", page.to_string()),
                ("per_page", PAGE_SIZE.to_string()),
            ],
        )?;
        self.mangas_page(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = query_url(
            self.base(),
            "/api/v2/mangas/recently_updated",
            &[
                ("page", page.to_string()),
                ("per_page", LATEST_PAGE_SIZE.to_string()),
            ],
        )?;
        self.mangas_page(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let url = query_url(
            self.base(),
            "/api/v2/mangas/search",
            &[
                ("q", query.to_owned()),
                ("tags", String::new()),
                ("page", page.to_string()),
                ("per_page", PAGE_SIZE.to_string()),
            ],
        )?;
        self.mangas_page(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base = self.base();
        let manga_id = manga.url.rsplit('/').next().unwrap_or_default().to_owned();

        let response: MangaDetailResponse = self
            .read(&format!("{base}/api/v2/mangas/{manga_id}"))
            .await?;
        let teams = response.data.teams();
        let details = response.data.to_smanga(self.uses_mobile_cover());
        let chapter_list = if fetch_chapters {
            let mut response: ChapterListResponse = self
                .read(&format!("{base}/api/v2/mangas/{manga_id}/chapters"))
                .await?;
            response
                .data
                .sort_by_key(|item| std::cmp::Reverse(item.sort_order()));
            response
                .data
                .iter()
                .map(|chapter| SChapter {
                    scanlators: teams.clone(),
                    ..chapter.to_schapter(&manga_id)
                })
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base();
        let manga_url = manga.map(|manga| manga_url(base, manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| chapter_url(base, chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response: ChapterReaderResponse = self
            .read(&format!("{}/api/v2/chapters/{}", self.base(), chapter.url))
            .await?;
        let mut pages = response.data.pages;
        pages.sort_by_key(|page| page.order);
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image_url_with_drm()),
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
        let url = self.image_url(page).await?;
        let target = url.split('#').next().unwrap_or(&url).to_owned();
        let fetched = self.fetch_to_file(&target).await?;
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

    fn source() -> Cuutruyen {
        Cuutruyen::new("vi", Net::Tape("unused".into()), Arc::new(|| 0))
    }

    #[test]
    fn query_urls_keep_the_kotlin_parameter_order() {
        let url = query_url(
            MIRRORS[0],
            "/api/v2/mangas/search",
            &[
                ("q", "a b".to_owned()),
                ("tags", String::new()),
                ("page", "1".to_owned()),
                ("per_page", "24".to_owned()),
            ],
        )
        .unwrap();
        assert_eq!(
            url,
            "https://cuutruyen.net/api/v2/mangas/search?q=a%20b&tags=&page=1&per_page=24"
        );
    }

    #[test]
    fn chapter_urls_come_from_the_memo_manga_id() {
        let chapter = SChapter {
            url: "100260".to_owned(),
            memo: serde_json::json!({"mangaId": "152"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(MIRRORS[0], &chapter).unwrap(),
            "https://cuutruyen.net/mangas/152/chapters/100260"
        );
        let bare = SChapter {
            url: "1".to_owned(),
            ..SChapter::default()
        };
        assert!(chapter_url(MIRRORS[0], &bare).is_err());
    }

    #[tokio::test]
    async fn the_mirror_preference_switches_the_base_url() {
        let source = source();
        assert_eq!(source.base(), MIRRORS[0]);
        let preferences = source
            .set_preference(0, PrefValue::Text("1".to_owned()))
            .await
            .unwrap();
        assert_eq!(source.base(), MIRRORS[1]);
        assert!(matches!(
            preferences.first(),
            Some(Preference::ListPreference { current_value: Some(current), entries, .. })
                if current == "1" && entries.as_slice() == ["cuutruyen.net", "hetcuutruyen.net"]
        ));
    }

    #[tokio::test]
    async fn the_cover_preference_switches_the_thumbnail_source() {
        let source = source();
        assert!(!source.uses_mobile_cover());
        let preferences = source
            .set_preference(1, PrefValue::Text(COVER_MOBILE.to_owned()))
            .await
            .unwrap();
        assert!(source.uses_mobile_cover());
        assert!(matches!(
            preferences.get(1),
            Some(Preference::ListPreference { current_value: Some(current), .. })
                if current == COVER_MOBILE
        ));
    }
}

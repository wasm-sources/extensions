#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://one-piece-fans2.com";
const PREF_THUMBNAIL_URL: &str = "pref_thumbnail_url";
const SOURCE_ID_EN: i64 = 6_602_141_352_900_990_132;
const SOURCE_ID_ES: i64 = 3_010_838_382_018_156_522;

#[derive(Deserialize)]
struct Fansub {
    path: String,
    title: String,
}

pub struct Onepiecefans {
    info: SourceInfo,
    net: Net,
    thumbnail_url: Mutex<String>,
}

impl Onepiecefans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "es" {
            SOURCE_ID_ES
        } else {
            SOURCE_ID_EN
        };
        Self {
            info: SourceInfo {
                id,
                name: "One Piece Fans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("One Piece Fans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            thumbnail_url: Mutex::new(default_thumbnail_url()),
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    fn thumbnail(&self) -> String {
        self.thumbnail_url
            .lock()
            .map_or_else(|_| default_thumbnail_url(), |guard| guard.clone())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.thumbnail();
        vec![Preference::EditTextPreference {
            key: Some(PREF_THUMBNAIL_URL.to_owned()),
            title: Some("Thumbnail URL".to_owned()),
            summary: Some("Custom thumbnail image URL".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(default_thumbnail_url()),
            dialog_title: Some("Set Thumbnail URL".to_owned()),
            dialog_message: None,
            text: None,
        }]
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

fn default_thumbnail_url() -> String {
    format!("{BASE_URL}/images/luffy.png")
}

fn is_valid_thumbnail(value: &str) -> bool {
    value.trim().is_empty() || Url::parse(value.trim()).is_ok()
}

#[async_trait]
impl Source for Onepiecefans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && is_valid_thumbnail(&text)
            && let Ok(mut guard) = self.thumbnail_url.lock()
        {
            text.trim().clone_into(&mut guard);
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let config: HashMap<String, Vec<Fansub>> = self
            .get_json(&format!("{BASE_URL}/fansubs-config.json"))
            .await?;
        let thumbnail = self.thumbnail();
        let mangas = config
            .get(&self.info.lang)
            .map_or_else(Vec::new, |fansubs| {
                fansubs
                    .iter()
                    .map(|fansub| SManga {
                        url: fansub.path.clone(),
                        title: Some(format!("One Piece ({})", fansub.title)),
                        thumbnail_url: Some(thumbnail.clone()),
                        status: 0,
                        update_strategy: UpdateStrategy::AlwaysUpdate,
                        initialized: true,
                        ..SManga::default()
                    })
                    .collect()
            });
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.popular(page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let numbers: Vec<String> = self
            .get_json(&format!(
                "{BASE_URL}/server.php?lang={}&folderName={}",
                self.info.lang, manga.url
            ))
            .await?;
        let chapters = numbers
            .into_iter()
            .map(|number| SChapter {
                url: format!("{}/{number}", manga.url),
                name: format!("Chapter {number}"),
                ..SChapter::default()
            })
            .collect();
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
        let manga_url = manga.map(|manga| manga_url(self.info.lang.as_str(), &manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(self.info.lang.as_str(), &chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (folder, number) = split_chapter_url(&chapter.url)?;
        let images: Vec<String> = self
            .get_json(&format!(
                "{BASE_URL}/server.php?lang={}&folderName={folder}&chapter={number}",
                self.info.lang
            ))
            .await?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, file)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page_image_url(
                    self.info.lang.as_str(),
                    folder,
                    number,
                    &file,
                )),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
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

fn manga_url(lang: &str, url: &str) -> String {
    format!("{BASE_URL}/manga/{lang}/{url}")
}

fn chapter_url(lang: &str, url: &str) -> String {
    format!("{BASE_URL}/manga/{lang}/{url}")
}

fn split_chapter_url(url: &str) -> Result<(&str, &str), SourceError> {
    url.split_once('/')
        .ok_or_else(|| SourceError::Other(format!("invalid chapter url {url}")))
}

fn page_image_url(lang: &str, folder: &str, number: &str, file: &str) -> String {
    if let Ok(url) = Url::parse(file)
        && matches!(url.scheme(), "http" | "https")
    {
        return url.into();
    }
    format!("{BASE_URL}/mangafiles/{lang}/{folder}/{number}/{file}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_urls_split_on_the_first_slash() {
        assert_eq!(
            split_chapter_url("all/1201").expect("split"),
            ("all", "1201")
        );
        assert_eq!(
            split_chapter_url("nested/folder/12").expect("split"),
            ("nested", "folder/12")
        );
        assert!(split_chapter_url("all").is_err());
    }

    #[test]
    fn page_images_resolve_local_files_and_preserve_external_urls() {
        assert_eq!(
            page_image_url("en", "all", "1201", "https://cdn.example/op_1201_00a.png"),
            "https://cdn.example/op_1201_00a.png"
        );
        assert_eq!(
            page_image_url("es", "todos", "5", "05.png"),
            "https://one-piece-fans2.com/mangafiles/es/todos/5/05.png"
        );
    }

    #[test]
    fn site_urls_prefix_the_language() {
        assert_eq!(
            manga_url("en", "all"),
            "https://one-piece-fans2.com/manga/en/all"
        );
        assert_eq!(
            chapter_url("es", "todos/1201"),
            "https://one-piece-fans2.com/manga/es/todos/1201"
        );
    }

    #[test]
    fn thumbnail_values_must_be_blank_or_a_url() {
        assert!(is_valid_thumbnail(""));
        assert!(is_valid_thumbnail("  "));
        assert!(is_valid_thumbnail("https://example.com/a.png"));
        assert!(!is_valid_thumbnail("not a url"));
    }
}

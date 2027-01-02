mod dto;
mod proto;
mod texts;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::dto::{ApiResponse, LANGUAGE_ENGLISH, Popup, Success, Title, TitleDetail};
use crate::texts::{Texts, filter_hint, texts};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://jumpg-webapi.tokyo-cdn.com/api";
const BASE_URL: &str = "https://mangaplus.shueisha.co.jp";
const NOT_FOUND_SUBJECT: &str = "Not Found";

const QUALITY_PREF_KEY: &str = "imageResolution";
const SPLIT_PREF_KEY: &str = "splitImage";
const SUBTITLE_ONLY_KEY: &str = "subtitleOnly";
const QUALITY_ENTRY_VALUES: &[&str] = &["low", "high", "super_high"];
const QUALITY_DEFAULT: &str = "super_high";
const SPLIT_DEFAULT: bool = true;
const SUBTITLE_ONLY_DEFAULT: bool = false;

const TYPES: &[&str; 3] = &["serializing", "completed", "one-shot"];

const SOURCE_IDS: &[(&str, i64, &str, i32)] = &[
    ("de", 1_893_513_843_840_146_580, "deu", dto::LANGUAGE_GERMAN),
    ("en", 1_998_944_621_602_463_790, "eng", LANGUAGE_ENGLISH),
    (
        "es",
        1_286_073_245_950_890_830,
        "esp",
        dto::LANGUAGE_SPANISH,
    ),
    ("fr", 7_642_759_409_549_978_864, "fra", dto::LANGUAGE_FRENCH),
    (
        "id",
        932_564_577_108_614_127,
        "ind",
        dto::LANGUAGE_INDONESIAN,
    ),
    (
        "pt-BR",
        3_444_662_672_352_788_181,
        "ptb",
        dto::LANGUAGE_PORTUGUESE_BR,
    ),
    (
        "ru",
        3_520_485_566_708_512_181,
        "rus",
        dto::LANGUAGE_RUSSIAN,
    ),
    ("th", 6_345_211_913_721_743_017, "tha", dto::LANGUAGE_THAI),
    (
        "vi",
        4_696_259_977_267_090_434,
        "vie",
        dto::LANGUAGE_VIETNAMESE,
    ),
];

#[derive(Clone, Copy)]
enum Failure {
    Generic,
    Title,
    Chapter,
}

struct Prefs {
    quality: String,
    split: bool,
    subtitle_only: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            quality: QUALITY_DEFAULT.to_owned(),
            split: SPLIT_DEFAULT,
            subtitle_only: SUBTITLE_ONLY_DEFAULT,
        }
    }
}

pub struct Mangaplus {
    info: SourceInfo,
    lang: String,
    net: Net,
    api_lang: &'static str,
    language: i32,
    prefs: Mutex<Prefs>,
}

impl Mangaplus {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let (id, api_lang, language) = SOURCE_IDS
            .iter()
            .find(|(code, _, _, _)| *code == lang)
            .map_or((0, "eng", LANGUAGE_ENGLISH), |(_, id, api, code)| {
                (*id, *api, *code)
            });
        Self {
            info: SourceInfo {
                id,
                name: "MANGA Plus by SHUEISHA".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MANGA Plus by SHUEISHA ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
            api_lang,
            language,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn texts(&self) -> &'static Texts {
        texts(&self.lang)
    }

    fn pref_key(&self, base: &str) -> String {
        format!("{base}_{}", self.lang)
    }

    async fn get_api(&self, path: &str) -> Result<ApiResponse, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{API_URL}/{path}")))
            .await?
            .success()?;
        dto::decode(&response.body)
            .ok_or_else(|| SourceError::Other(self.texts().unknown_error.to_owned()))
    }

    fn success(&self, response: ApiResponse, failure: Failure) -> Result<Success, SourceError> {
        if let Some(success) = response.success {
            return Ok(success);
        }
        let popup = response
            .error
            .as_ref()
            .and_then(|error| error.lang_popup(self.language));
        let message = match failure {
            Failure::Generic => popup
                .filter(|popup| !popup.body.is_empty())
                .map_or_else(|| self.texts().unknown_error, |popup| popup.body.as_str()),
            Failure::Title => self.special_message(popup, self.texts().title_removed),
            Failure::Chapter => self.special_message(popup, self.texts().chapter_expired),
        };
        Err(SourceError::Other(message.to_owned()))
    }

    fn special_message<'a>(&self, popup: Option<&'a Popup>, not_found: &'a str) -> &'a str {
        match popup {
            Some(popup) if popup.subject == NOT_FOUND_SUBJECT => not_found,
            Some(popup) if !popup.body.is_empty() => &popup.body,
            _ => self.texts().unknown_error,
        }
    }

    fn filter_by_lang(&self, titles: Vec<Title>) -> Vec<Title> {
        let mut seen = HashSet::new();
        titles
            .into_iter()
            .filter(|title| {
                title.id != 0 && title.language == self.language && seen.insert(title.id)
            })
            .collect()
    }

    async fn title_details(&self, title_id: &str) -> Result<TitleDetail, SourceError> {
        let response = self
            .get_api(&format!(
                "title_detailV3?title_id={title_id}&clang={}",
                self.api_lang
            ))
            .await?;
        let success = self.success(response, Failure::Title)?;
        success
            .title_detail
            .ok_or_else(|| SourceError::Other(self.texts().title_removed.to_owned()))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let texts = self.texts();
        let prefs = self.prefs.lock().ok();
        let quality = prefs
            .as_ref()
            .map_or_else(|| QUALITY_DEFAULT.to_owned(), |prefs| prefs.quality.clone());
        let split = prefs.as_ref().is_none_or(|prefs| prefs.split);
        let subtitle_only = prefs.as_ref().is_some_and(|prefs| prefs.subtitle_only);
        drop(prefs);
        vec![
            Preference::ListPreference {
                key: Some(self.pref_key(QUALITY_PREF_KEY)),
                title: Some(texts.image_quality.to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(quality),
                default: Some(QUALITY_DEFAULT.to_owned()),
                entries: vec![
                    texts.image_quality_low.to_owned(),
                    texts.image_quality_medium.to_owned(),
                    texts.image_quality_high.to_owned(),
                ],
                entry_values: QUALITY_ENTRY_VALUES
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
            },
            Preference::SwitchPreference {
                key: Some(self.pref_key(SPLIT_PREF_KEY)),
                title: Some(texts.split_double_pages.to_owned()),
                summary: Some(texts.split_double_pages_summary.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(split),
                default: SPLIT_DEFAULT,
            },
            Preference::SwitchPreference {
                key: Some(self.pref_key(SUBTITLE_ONLY_KEY)),
                title: Some(texts.subtitle_only.to_owned()),
                summary: Some(texts.subtitle_only_summary.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(subtitle_only),
                default: SUBTITLE_ONLY_DEFAULT,
            },
        ]
    }

    fn quality(&self) -> String {
        self.prefs.lock().map_or_else(
            |_| QUALITY_DEFAULT.to_owned(),
            |prefs| prefs.quality.clone(),
        )
    }

    fn split_images(&self) -> bool {
        self.prefs.lock().is_ok_and(|prefs| prefs.split)
    }

    fn subtitle_only(&self) -> bool {
        self.prefs.lock().is_ok_and(|prefs| prefs.subtitle_only)
    }
}

#[async_trait]
impl Source for Mangaplus {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: ["Serializing", "Completed", "One-shot"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: filter_hint(&self.lang).to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            match (position, value) {
                (0, PrefValue::Text(value)) => prefs.quality = value,
                (1, PrefValue::Bool(value)) => prefs.split = value,
                (2, PrefValue::Bool(value)) => prefs.subtitle_only = value,
                _ => {}
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response = self
            .get_api(&format!(
                "title_list/rankingV2?lang={}&type=hottest&clang={}",
                self.api_lang, self.api_lang
            ))
            .await?;
        let success = self.success(response, Failure::Generic)?;
        let ranking = success
            .title_ranking
            .ok_or_else(|| SourceError::Other(self.texts().unknown_error.to_owned()))?;
        let titles = ranking
            .ranked
            .into_iter()
            .flat_map(|ranked| ranked.titles)
            .collect();
        Ok(MangasPage {
            mangas: self
                .filter_by_lang(titles)
                .iter()
                .map(Title::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response = self
            .get_api(&format!(
                "web/web_homeV4?lang={}&clang={}",
                self.api_lang, self.api_lang
            ))
            .await?;
        let success = self.success(response, Failure::Generic)?;
        let home = success
            .web_home
            .ok_or_else(|| SourceError::Other(self.texts().unknown_error.to_owned()))?;
        let mut entries: Vec<dto::UpdatedTitle> = home
            .groups
            .into_iter()
            .flat_map(|group| group.titles)
            .collect();
        if let Some(featured) = home.featured {
            entries.push(
                featured.title.ok_or_else(|| {
                    SourceError::Other("missing featured update title".to_owned())
                })?,
            );
        }
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated_at));
        let titles = entries
            .into_iter()
            .flat_map(|entry| entry.latest_chapters)
            .map(|chapter| chapter.title)
            .collect();
        Ok(MangasPage {
            mangas: self
                .filter_by_lang(titles)
                .iter()
                .map(Title::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut type_state = 0;
        for change in filters {
            if change.position == 0
                && let Some(index) = change
                    .select_state
                    .and_then(|index| usize::try_from(index).ok())
            {
                type_state = index;
            }
        }
        let use_all_titles = !query.is_empty() && type_state == 0;
        let titles = if use_all_titles {
            let response = self.get_api("title_list/allV2").await?;
            let success = self.success(response, Failure::Generic)?;
            let all = success
                .all_titles
                .ok_or_else(|| SourceError::Other(self.texts().unknown_error.to_owned()))?;
            all.groups
                .into_iter()
                .flat_map(|group| group.titles)
                .collect()
        } else {
            let kind = TYPES.get(type_state).copied().unwrap_or(TYPES[0]);
            let response = self
                .get_api(&format!(
                    "title_list/all_v3?type={kind}&lang={}&clang={}",
                    self.api_lang, self.api_lang
                ))
                .await?;
            let success = self.success(response, Failure::Generic)?;
            let all = success
                .all_titles_v3
                .ok_or_else(|| SourceError::Other(self.texts().unknown_error.to_owned()))?;
            all.titles.into_iter().map(|entry| entry.title).collect()
        };
        let query_lower = query.to_lowercase();
        let mangas = self
            .filter_by_lang(titles)
            .iter()
            .filter(|title| {
                query.is_empty()
                    || title.name.to_lowercase().contains(&query_lower)
                    || title
                        .author
                        .as_deref()
                        .is_some_and(|author| author.to_lowercase().contains(&query_lower))
            })
            .map(Title::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let title_id = manga.url.rsplit('/').next().unwrap_or_default();
        let detail = self.title_details(title_id).await?;
        if detail.title.language != self.language {
            return Err(SourceError::Other(self.texts().not_available.to_owned()));
        }
        let subtitle_only = self.subtitle_only();
        let mut chapters: Vec<SChapter> = detail
            .chapter_list()
            .filter(|chapter| !chapter.is_expired())
            .map(|chapter| chapter.to_schapter(subtitle_only))
            .collect();
        chapters.reverse();
        let mut updated = detail.to_smanga();
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", web_path(&manga.url))),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", web_path(&chapter.url))))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter.url.rsplit('/').next().unwrap_or_default();
        let split = if self.split_images() { "yes" } else { "no" };
        let response = self
            .get_api(&format!(
                "manga_viewer_v3?chapter_id={chapter_id}&split={split}&img_quality={}&clang={}",
                self.quality(),
                self.api_lang
            ))
            .await?;
        let success = self.success(response, Failure::Chapter)?;
        let viewer = success
            .manga_viewer
            .ok_or_else(|| SourceError::Other(self.texts().unknown_error.to_owned()))?;
        let view_token = viewer.view_token.unwrap_or_default();
        let mut pages = Vec::new();
        for page in viewer.pages.into_iter().filter_map(|page| page.manga_page) {
            let image_url = match page.encryption_key {
                Some(key) => format!("{}#{key}", page.image_url),
                None => page.image_url,
            };
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: view_token.clone(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
        let clean = url.split('#').next().unwrap_or(&url);
        let request = Request::get(clean).header("Plus-Vw-Token", page.url.clone());
        let fetched = self.net.send(request).await?.success()?.into_fetched();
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

fn web_path(path: &str) -> &str {
    path.get(1..).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::web_path;

    #[test]
    fn web_paths_drop_the_hash_scheme_prefix() {
        assert_eq!(web_path("#/titles/100020"), "/titles/100020");
        assert_eq!(web_path("#/viewer/1031265"), "/viewer/1031265");
        assert_eq!(web_path(""), "");
    }
}

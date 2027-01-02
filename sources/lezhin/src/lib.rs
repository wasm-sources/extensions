mod dto;
mod markdown;
mod nextjs;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ApiResult, Content, DetailsBody, Episode, EpisodeData, Search};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const PAGE_SIZE: i32 = 100;
const PREF_SHOW_PAID: &str = "show_paid";
const SORTS: &[&str; 3] = &["POPULAR", "LATEST", "LATEST_BOM"];

const SOURCE_ID_ES: i64 = 8_262_325_273_690_516_375;
const SOURCE_ID_FR: i64 = 4_022_871_548_881_758_868;
const SOURCE_ID_DE: i64 = 2_274_594_792_484_880_609;
const SOURCE_ID_TH: i64 = 6_959_977_568_265_193_162;

const BASE_URL_ES: &str = "https://www.lezhin.es";
const BASE_URL_FR: &str = "https://www.lezhinfr.com";
const BASE_URL_DE: &str = "https://www.lezhinde.com";
const BASE_URL_TH: &str = "https://www.lezhinth.com";

struct Texts {
    series_unavailable: &'static str,
    episode_unavailable: &'static str,
    login_required: &'static str,
    purchase_required: &'static str,
    show_paid_title: &'static str,
    show_paid_summary: &'static str,
    sort: &'static str,
    sort_new: &'static str,
    schedule: &'static str,
    days: &'static [&'static str],
    sort_popular: &'static str,
    sort_latest: &'static str,
    free_only: &'static str,
    filter_hint: &'static str,
}

static TEXTS_EN: Texts = Texts {
    sort_new: "New series",
    schedule: "Schedule",
    days: &[
        "All",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
        "Every ten days",
        "Completed",
    ],
    series_unavailable: "Series not found. Check it in WebView",
    episode_unavailable: "Episode not found. Check it in WebView",
    login_required: "Log in via WebView to read this episode",
    purchase_required: "This episode has to be bought or rented on the site",
    show_paid_title: "Show paid episodes",
    show_paid_summary: "Lists episodes that cost coins, marked 🔒",
    sort: "Sort",
    sort_popular: "Popular",
    sort_latest: "Latest",
    free_only: "Free only",
    filter_hint: "Tap 'Reset' to load filters",
};

static TEXTS_DE: Texts = Texts {
    sort_new: "Neue Serien",
    schedule: "Erscheinungstag",
    days: &[
        "Alle",
        "Montag",
        "Dienstag",
        "Mittwoch",
        "Donnerstag",
        "Freitag",
        "Samstag",
        "Sonntag",
        "Alle zehn Tage",
        "Abgeschlossen",
    ],
    series_unavailable: "Serie nicht gefunden. Prüfe sie in der WebView",
    episode_unavailable: "Folge nicht gefunden. Prüfe sie in der WebView",
    login_required: "Melde dich in der WebView an, um diese Folge zu lesen",
    purchase_required: "Diese Folge muss auf der Website gekauft oder ausgeliehen werden",
    show_paid_title: "Kostenpflichtige Folgen anzeigen",
    show_paid_summary: "Zeigt Folgen, die Coins kosten, mit 🔒 markiert",
    sort: "Sortieren",
    sort_popular: "Beliebt",
    sort_latest: "Neueste",
    free_only: "Nur gratis",
    filter_hint: "Tippe auf „Zurücksetzen“, um die Filter zu laden",
};

static TEXTS_ES: Texts = Texts {
    sort_new: "Nuevas series",
    schedule: "Publicación",
    days: &[
        "Todas",
        "Lunes",
        "Martes",
        "Miércoles",
        "Jueves",
        "Viernes",
        "Sábado",
        "Domingo",
        "Cada diez días",
        "Completadas",
    ],
    series_unavailable: "Serie no encontrada. Compruébala en WebView",
    episode_unavailable: "Episodio no encontrado. Compruébalo en WebView",
    login_required: "Inicia sesión en WebView para leer este episodio",
    purchase_required: "Este episodio hay que comprarlo o alquilarlo en el sitio",
    show_paid_title: "Mostrar episodios de pago",
    show_paid_summary: "Muestra los episodios que cuestan monedas, marcados con 🔒",
    sort: "Ordenar",
    sort_popular: "Populares",
    sort_latest: "Recientes",
    free_only: "Solo gratis",
    filter_hint: "Pulse 'Restablecer' para cargar los filtros",
};

static TEXTS_FR: Texts = Texts {
    sort_new: "Nouvelles séries",
    schedule: "Parution",
    days: &[
        "Toutes",
        "Lundi",
        "Mardi",
        "Mercredi",
        "Jeudi",
        "Vendredi",
        "Samedi",
        "Dimanche",
        "Tous les dix jours",
        "Terminées",
    ],
    series_unavailable: "Série introuvable. Vérifiez-la dans la WebView",
    episode_unavailable: "Épisode introuvable. Vérifiez-le dans la WebView",
    login_required: "Connectez-vous dans la WebView pour lire cet épisode",
    purchase_required: "Cet épisode doit être acheté ou loué sur le site",
    show_paid_title: "Afficher les épisodes payants",
    show_paid_summary: "Affiche les épisodes qui coûtent des coins, marqués 🔒",
    sort: "Trier",
    sort_popular: "Populaires",
    sort_latest: "Récents",
    free_only: "Gratuits uniquement",
    filter_hint: "Tap 'Reset' to load filters",
};

static TEXTS_TH: Texts = Texts {
    sort_new: "เรื่องใหม่",
    schedule: "วันอัปเดต",
    days: &[
        "ทั้งหมด",
        "วันจันทร์",
        "วันอังคาร",
        "วันพุธ",
        "วันพฤหัสบดี",
        "วันศุกร์",
        "วันเสาร์",
        "วันอาทิตย์",
        "ทุกสิบวัน",
        "จบแล้ว",
    ],
    series_unavailable: "ไม่พบเรื่องนี้ ลองเปิดดูใน WebView",
    episode_unavailable: "ไม่พบตอนนี้ ลองเปิดดูใน WebView",
    login_required: "เข้าสู่ระบบใน WebView เพื่ออ่านตอนนี้",
    purchase_required: "ตอนนี้ต้องซื้อหรือเช่าบนเว็บไซต์",
    show_paid_title: "แสดงตอนที่ต้องจ่าย",
    show_paid_summary: "แสดงตอนที่ต้องใช้เหรียญ พร้อมเครื่องหมาย 🔒",
    sort: "เรียงตาม",
    sort_popular: "ยอดนิยม",
    sort_latest: "อัปเดตล่าสุด",
    free_only: "เฉพาะเรื่องฟรี",
    filter_hint: "Tap 'Reset' to load filters",
};

fn texts(lang: &str) -> &'static Texts {
    match lang {
        "de" => &TEXTS_DE,
        "es" => &TEXTS_ES,
        "fr" => &TEXTS_FR,
        "th" => &TEXTS_TH,
        _ => &TEXTS_EN,
    }
}

pub struct Lezhin {
    info: SourceInfo,
    lang: String,
    balcony_id: &'static str,
    base_url: &'static str,
    net: Net,
    search_cursor: Mutex<Option<String>>,
    show_paid: Mutex<bool>,
}

impl Lezhin {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let (id, base_url, balcony_id) = match lang {
            "es" => (SOURCE_ID_ES, BASE_URL_ES, "LEZHIN_ES"),
            "fr" => (SOURCE_ID_FR, BASE_URL_FR, "LEZHINFR_COM"),
            "de" => (SOURCE_ID_DE, BASE_URL_DE, "LEZHINDE_COM"),
            _ => (SOURCE_ID_TH, BASE_URL_TH, "LEZHINTH_COM"),
        };
        Self {
            info: SourceInfo {
                id,
                name: "Lezhin".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Lezhin ({})", lang.to_uppercase()),
                base_url: Some(base_url.to_owned()),
                home_url: Some(base_url.to_owned()),
            },
            lang: lang.to_owned(),
            balcony_id,
            base_url,
            net,
            search_cursor: Mutex::new(None),
            show_paid: Mutex::new(false),
        }
    }

    fn texts(&self) -> &'static Texts {
        texts(&self.lang)
    }

    fn api_url(&self, segments: &[&str]) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/api/balcony-api-v2", self.base_url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .extend(segments);
        Ok(url)
    }

    fn api_request(&self, url: &str, from: Option<&str>) -> Request {
        self.with_api_headers(Request::get(url), from)
    }

    fn with_api_headers(&self, request: Request, from: Option<&str>) -> Request {
        let referer = from.map_or_else(
            || format!("{}/", self.base_url),
            |path| format!("{}{path}", self.base_url),
        );
        request
            .header("x-balcony-id", self.balcony_id)
            .header("x-platform", "WEB")
            .header("Referer", referer)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &Url,
        from: Option<&str>,
    ) -> Result<T, SourceError> {
        let response = self
            .net
            .send(self.api_request(url.as_str(), from))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn browse(
        &self,
        page: i32,
        sort: &str,
        free_only: bool,
        schedule: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let ids = self.browse_ids(sort, free_only, schedule).await?;
        let offset = (page - 1)
            .checked_mul(PAGE_SIZE)
            .ok_or_else(|| SourceError::Other("page out of range".to_owned()))?;
        let offset = usize::try_from(offset)
            .map_err(|_error| SourceError::Other("page out of range".to_owned()))?;
        let page_ids: Vec<i64> = ids
            .iter()
            .copied()
            .skip(offset)
            .take(usize::try_from(PAGE_SIZE).unwrap_or(usize::MAX))
            .collect();
        if page_ids.is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let body = DetailsBody {
            ids: &page_ids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(","),
            thumbnail_type: "MAIN",
            content_type: "COMIC",
        };
        let body =
            serde_json::to_vec(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let url = self.api_url(&["contents", "tab", "details"])?;
        let request = self
            .with_api_headers(Request::post(url.as_str(), body), None)
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        let cards: ApiResult<Vec<dto::ListItem>> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let has_next_page =
            i64::from(page) * i64::from(PAGE_SIZE) < i64::try_from(ids.len()).unwrap_or(i64::MAX);
        Ok(MangasPage {
            mangas: cards.data.iter().map(dto::ListItem::to_smanga).collect(),
            has_next_page,
        })
    }

    async fn browse_ids(
        &self,
        sort: &str,
        free_only: bool,
        schedule: Option<&str>,
    ) -> Result<Vec<i64>, SourceError> {
        let mut url = self.api_url(&["contents", "tab", "genre", "COMIC"])?;
        url.query_pairs_mut().append_pair("sort", sort);
        let ids: ApiResult<Vec<i64>> = self.get_json(&url, None).await?;
        let mut ids = ids.data;
        for url in [
            free_only
                .then(|| self.api_url(&["contents", "tab", "free", "comic"]))
                .transpose()?,
            schedule
                .map(|day| {
                    self.api_url(&["contents", "tab", "schedule", "comic"])
                        .map(|mut url| {
                            url.query_pairs_mut().append_pair("groupMenu", day);
                            url
                        })
                })
                .transpose()?,
        ]
        .into_iter()
        .flatten()
        {
            let tab: ApiResult<Vec<i64>> = self.get_json(&url, None).await?;
            let allowed: std::collections::HashSet<_> = tab.data.into_iter().collect();
            ids.retain(|id| allowed.contains(id));
        }
        Ok(ids)
    }

    fn cursor(&self) -> Option<String> {
        self.search_cursor
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    fn store_cursor(&self, cursor: Option<String>) {
        if let Ok(mut guard) = self.search_cursor.lock() {
            *guard = cursor;
        }
    }

    async fn search_query(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        if page == 1 {
            self.store_cursor(None);
        } else if self.cursor().is_none() {
            self.request_search_page(1, query).await?;
        }
        self.request_search_page(page, query).await
    }

    async fn request_search_page(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let mut url = self.api_url(&["search", "all"])?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("searchText", query)
                .append_pair("isIncludeAdult", "true")
                .append_pair("size", &PAGE_SIZE.to_string())
                .append_pair("isCheckDevice", "true")
                .append_pair("contentsThumbnailType", "MAIN")
                .append_pair("sort", "POPULAR")
                .append_pair("page", if page == 1 { "0" } else { "1" });
        }
        let url = match self.cursor() {
            Some(cursor) => Url::parse(&format!("{url}&nextPagination={cursor}"))
                .map_err(|error| SourceError::Other(error.to_string()))?,
            None => url,
        };
        let result: ApiResult<Search> = self.get_json(&url, Some("/search")).await?;
        self.store_cursor(result.data.next_pagination.clone());
        Ok(MangasPage {
            mangas: result
                .data
                .contents
                .iter()
                .map(dto::ListItem::to_smanga)
                .collect(),
            has_next_page: result.data.has_next,
        })
    }

    async fn api_content(&self, alias: &str) -> Result<Content, SourceError> {
        let mut segments = vec!["contents"];
        segments.extend(alias.split('/'));
        let mut url = self.api_url(&segments)?;
        url.query_pairs_mut().append_pair("isNotLoginAdult", "true");
        let result: ApiResult<Option<Content>> = self
            .get_json(&url, Some(&format!("/detail/{alias}")))
            .await?;
        result
            .data
            .ok_or_else(|| SourceError::Other(self.texts().series_unavailable.to_owned()))
    }

    async fn unlocked_episodes(
        &self,
        manga: &SManga,
    ) -> Result<std::collections::HashSet<String>, SourceError> {
        let session_url = Url::parse(&format!("{}/api/auth/session", self.base_url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let session: serde_json::Map<String, serde_json::Value> =
            self.get_json(&session_url, None).await?;
        if session.is_empty() {
            return Ok(std::collections::HashSet::new());
        }
        let url = self.manga_url(manga)?;
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let content: dto::SeriesPageContent =
            nextjs::extract_next_data(&response.text(), "ssrDetail")
                .ok_or_else(|| SourceError::Other(self.texts().series_unavailable.to_owned()))?;
        Ok(content
            .episodes
            .into_iter()
            .filter(|episode| !episode.is_paid())
            .map(|episode| episode.alias)
            .collect())
    }

    async fn episode(&self, chapter_url: &str) -> Result<Episode, SourceError> {
        let mut segments = vec!["contents", "viewer"];
        segments.extend(chapter_url.split('/'));
        let mut api = self.api_url(&segments)?;
        api.query_pairs_mut().append_pair("isNotLoginAdult", "true");
        let response: ApiResult<Option<Episode>> = self.get_json(&api, None).await?;
        if let Some(episode) = response.data {
            return Ok(episode);
        }
        let url = self.chapter_url(chapter_url)?;
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let data: Option<EpisodeData> = nextjs::extract_next_data(&response.text(), "episodeData");
        if let Some(data) = data {
            if let Some(episode) = data.result {
                return Ok(episode);
            }
            let code = data.error.map(|error| error.code);
            return Err(SourceError::Other(
                match code.as_deref() {
                    Some("NOT_LOGIN_USER") => self.texts().login_required,
                    Some("UNAUTHORIZED_CONTENTS") => self.texts().purchase_required,
                    _ => self.texts().episode_unavailable,
                }
                .to_owned(),
            ));
        }
        Err(SourceError::Other(
            self.texts().episode_unavailable.to_owned(),
        ))
    }

    fn manga_url(&self, manga: &SManga) -> Result<Url, SourceError> {
        let mut url =
            Url::parse(self.base_url).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            segments.push("detail").push(&manga.url);
        }
        Ok(url)
    }

    fn chapter_url(&self, chapter_url: &str) -> Result<Url, SourceError> {
        let mut url =
            Url::parse(self.base_url).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            segments.push("viewer");
            for segment in chapter_url.split('/') {
                segments.push(segment);
            }
        }
        Ok(url)
    }

    fn is_show_paid(&self) -> bool {
        self.show_paid.lock().is_ok_and(|guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let texts = self.texts();
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_PAID.to_owned()),
            title: Some(texts.show_paid_title.to_owned()),
            summary: Some(texts.show_paid_summary.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.is_show_paid()),
            default: false,
        }]
    }
}

#[async_trait]
impl Source for Lezhin {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let texts = self.texts();
        Ok(vec![
            Filter::Select {
                name: texts.sort.to_owned(),
                values: vec![
                    texts.sort_popular.to_owned(),
                    texts.sort_latest.to_owned(),
                    texts.sort_new.to_owned(),
                ],
                default: 0,
            },
            Filter::CheckBox {
                name: texts.free_only.to_owned(),
                default: false,
            },
            Filter::Select {
                name: texts.schedule.to_owned(),
                values: texts.days.iter().map(|v| (*v).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: texts.filter_hint.to_owned(),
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
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.show_paid.lock()
        {
            *guard = value;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "POPULAR", false, None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "LATEST", false, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            return self.search_query(page, query).await;
        }
        let mut sort = SORTS[0];
        let mut free_only = false;
        let mut schedule = None;
        for change in filters {
            match change.position {
                0 => {
                    if let Some(index) = change.select_state {
                        sort = usize::try_from(index)
                            .ok()
                            .and_then(|index| SORTS.get(index).copied())
                            .unwrap_or(SORTS[0]);
                    }
                }
                1 => {
                    if let Some(value) = change.check_box_state {
                        free_only = value;
                    }
                }
                2 => {
                    schedule = change
                        .select_state
                        .and_then(|i| usize::try_from(i).ok())
                        .and_then(|i| {
                            [
                                "",
                                "MONDAY",
                                "TUESDAY",
                                "WEDNESDAY",
                                "THURSDAY",
                                "FRIDAY",
                                "SATURDAY",
                                "SUNDAY",
                                "TEN",
                                "COMPLETE",
                            ]
                            .get(i)
                            .copied()
                        })
                        .filter(|v| !v.is_empty());
                }
                _ => {}
            }
        }
        self.browse(page, sort, free_only, schedule).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let content = self.api_content(&manga.url).await?;
        let updated = if fetch_details {
            content.to_smanga(&manga.memo, self.texts().schedule)
        } else {
            manga.clone()
        };

        let chapters = if fetch_chapters {
            let show_paid = self.is_show_paid();
            let unlocked = self.unlocked_episodes(&manga).await?;
            let mut list: Vec<SChapter> = content
                .episodes
                .iter()
                .filter(|episode| {
                    show_paid || !episode.is_paid() || unlocked.contains(&episode.alias)
                })
                .map(|episode| {
                    episode.to_schapter(
                        &manga.url,
                        &content.title,
                        unlocked.contains(&episode.alias),
                    )
                })
                .collect();
            list.reverse();
            list
        } else {
            chapters
        };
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
        let manga_url = manga.map(|manga| self.manga_url(manga)).transpose()?;
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(self.chapter_url(&chapter.url)?.to_string()));
        }
        Ok((manga_url.map(|url| url.to_string()), chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let episode = self.episode(&chapter.url).await?;
        let mut pages = Vec::with_capacity(episode.images.len());
        for (index, image) in episode.images.iter().enumerate() {
            let mut url =
                Url::parse(&image.path).map_err(|error| SourceError::Other(error.to_string()))?;
            url.set_fragment(Some(&chapter.url));
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.to_string()),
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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

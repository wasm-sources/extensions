mod dto;
mod filters;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    KemonoAnnouncementDto, KemonoCreatorDto, KemonoFancardDto, KemonoFavoritesDto, KemonoPostDto,
    KemonoPostResponseDto, KemonoTagDto, POST_DATE_ADDED, POST_DATE_EDITED, POST_DATE_PUBLISHED,
    is_image_file, service_name,
};
use crate::filters::{ParsedFilters, default_filter_list};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub const PROMPT: &str = "You can change how many posts to load in the extension preferences.";

const API_PATH: &str = "api/v1";
const DISCORD: &str = "discord";
const PAGE_POST_LIMIT: usize = 50;
const PAGE_CREATORS_LIMIT: usize = 50;

const POST_PAGES_PREF: &str = "POST_PAGES";
const POST_PAGES_DEFAULT: usize = 1;
const POST_PAGES_MAX: usize = 200;

const FETCHED_PAGES_MEMO: &str = "fetchedPages";
const FETCHED_DATE_MEMO: &str = "fetchedDatePref";

const POST_DATE_PREF: &str = "POST_DATE_PREF";
const USE_LOW_RES_IMG: &str = "USE_LOW_RES_IMG";
const FALLBACK_LOW_RES_IMG: &str = "FALLBACK_LOW_RES_IMG";
const INCLUDE_ZIP_IMAGES_PREF: &str = "INCLUDE_ZIP_IMAGES";
const SHOW_FANCARDS_PREF: &str = "SHOW_FANCARDS";

#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors four independent boolean preferences"
)]
#[derive(Clone, Debug)]
struct Prefs {
    post_pages: usize,
    post_date: String,
    use_low_res_img: bool,
    fallback_low_res_img: bool,
    include_zip_images: bool,
    show_fancards: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            post_pages: POST_PAGES_DEFAULT,
            post_date: POST_DATE_PUBLISHED.to_owned(),
            use_low_res_img: false,
            fallback_low_res_img: true,
            include_zip_images: false,
            show_fancards: false,
        }
    }
}

pub struct Kemono {
    config: Site,
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
    file_servers_unreachable: AtomicBool,
}

impl Kemono {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            prefs: Mutex::new(Prefs::default()),
            file_servers_unreachable: AtomicBool::new(false),
        }
    }

    fn prefs(&self) -> Prefs {
        self.prefs
            .lock()
            .map_or_else(|_| Prefs::default(), |guard| guard.clone())
    }

    fn img_url(&self) -> String {
        self.config.base_url.replace("//", "//img.")
    }

    fn icon_url(&self) -> String {
        if self.config.icons_on_img_host {
            self.img_url()
        } else {
            self.config.base_url.clone()
        }
    }

    fn has_fancards(&self) -> bool {
        self.config.types.iter().any(|t| t == "Pixiv Fanbox")
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn api_request(url: impl Into<String>) -> Request {
        Request::get(url).header("Accept", "text/css")
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Self::api_request(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn fetch_optional_list<T: DeserializeOwned>(&self, url: String) -> Vec<T> {
        match self.net.send(Self::api_request(url)).await {
            Ok(response) if response.is_success() => {
                serde_json::from_slice(&response.body).unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    async fn fetch_favorites<T: DeserializeOwned>(
        &self,
        fav_type: &str,
    ) -> Result<Vec<T>, SourceError> {
        let url = format!(
            "{}/{API_PATH}/account/favorites?type={fav_type}",
            self.config.base_url
        );
        let response = self.net.send(Self::api_request(url)).await?;
        if response.code == 401 {
            return Err(SourceError::Other(
                "Log in via WebView to use Favorites".to_owned(),
            ));
        }
        let response = response.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn fetch_creator_or_null(
        &self,
        service: &str,
        user: &str,
    ) -> Result<Option<KemonoCreatorDto>, SourceError> {
        let mut url = self.base()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .extend(API_PATH.split('/'))
            .push(service)
            .push("user")
            .push(user)
            .push("profile");
        let response = self.net.send(Self::api_request(url.to_string())).await?;
        if response.code == 404 {
            return Ok(None);
        }
        let response = response.success()?;
        serde_json::from_slice(&response.body)
            .map(Some)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn fetch_post(&self, path: &str) -> Result<KemonoPostDto, SourceError> {
        let url = format!("{}/{API_PATH}{path}", self.config.base_url);
        let obj: Map<String, Value> = self.get_json(url).await?;
        parse_post_object(obj)
    }

    async fn fetch_post_or_null(&self, path: &str) -> Result<Option<KemonoPostDto>, SourceError> {
        let url = format!("{}/{API_PATH}{path}", self.config.base_url);
        let response = self.net.send(Self::api_request(url)).await?;
        if response.code == 404 {
            return Ok(None);
        }
        let response = response.success()?;
        let obj: Map<String, Value> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))?;
        parse_post_object(obj).map(Some)
    }

    async fn fetch_links(&self, service: &str, user: &str) -> Vec<KemonoCreatorDto> {
        let url = format!(
            "{}/{API_PATH}/{service}/user/{user}/links",
            self.config.base_url
        );
        self.fetch_optional_list::<KemonoCreatorDto>(url)
            .await
            .into_iter()
            .filter(|link| link.service != DISCORD)
            .collect()
    }

    async fn retry_get(&self, url: &str) -> Result<Response, SourceError> {
        let mut code = 0u16;
        for attempt in 0u32..3 {
            let response = self.net.send(Self::api_request(url)).await?;
            if response.is_success() {
                return Ok(response);
            }
            code = response.code;
            if !(500..=599).contains(&code) {
                return Err(SourceError::Http { code });
            }
            if attempt < 2 {
                sleep_secs(1u64 << attempt).await;
            }
        }
        Err(SourceError::Http { code })
    }

    async fn search_with_defaults(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
        default_sort: usize,
    ) -> Result<MangasPage, SourceError> {
        let parsed = ParsedFilters::from_changes(&self.config.types, changes, default_sort);
        if parsed.is_posts_mode {
            return self.search_posts(page, query, &parsed).await;
        }
        self.search_creators(page, query, &parsed).await
    }

    async fn search_creators(
        &self,
        page: i32,
        query: &str,
        filters: &ParsedFilters,
    ) -> Result<MangasPage, SourceError> {
        let favorites: HashMap<(String, String), i64> = if filters.fav.is_some() {
            self.fetch_favorites::<KemonoFavoritesDto>("artist")
                .await?
                .into_iter()
                .map(|fav| ((fav.service, fav.id), fav.faved_seq))
                .collect()
        } else {
            HashMap::new()
        };

        let url = format!("{}/{API_PATH}/creators", self.config.base_url);
        let all_creators: Vec<KemonoCreatorDto> = self.get_json(url).await?;
        let trimmed = query.trim();
        let needle = trimmed.to_lowercase();

        let mut filtered: Vec<KemonoCreatorDto> = all_creators
            .into_iter()
            .filter(|creator| creator_matches(creator, trimmed, &needle, filters, &favorites))
            .collect();

        sort_creators(&mut filtered, filters, &favorites)?;

        let start = usize::try_from(page.saturating_sub(1))
            .unwrap_or(0)
            .saturating_mul(PAGE_CREATORS_LIMIT);
        if start >= filtered.len() {
            return Ok(MangasPage::default());
        }
        let end = (start + PAGE_CREATORS_LIMIT).min(filtered.len());
        let icon_url = self.icon_url();
        let mangas = filtered
            .get(start..end)
            .ok_or_else(|| SourceError::Other("invalid filtered index".to_owned()))?
            .iter()
            .map(|creator| creator.to_smanga(&icon_url))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: end < filtered.len(),
        })
    }

    async fn search_posts(
        &self,
        page: i32,
        query: &str,
        filters: &ParsedFilters,
    ) -> Result<MangasPage, SourceError> {
        let prefs = self.prefs();
        let trimmed = query.trim();
        let img_url = self.img_url();
        let icon_url = self.icon_url();
        let offset = usize::try_from(page.saturating_sub(1))
            .unwrap_or(0)
            .saturating_mul(PAGE_POST_LIMIT);

        if filters.fav == Some(true) {
            let mut favorites: Vec<KemonoPostDto> = self
                .fetch_favorites::<KemonoPostDto>("post")
                .await?
                .into_iter()
                .filter(|post| {
                    post_is_listed(post, filters, prefs.include_zip_images) && post.matches(trimmed)
                })
                .collect();
            favorites.sort_by_key(|a| std::cmp::Reverse(a.faved_seq));
            if offset >= favorites.len() {
                return Ok(MangasPage::default());
            }
            let end = (offset + PAGE_POST_LIMIT).min(favorites.len());
            let mangas = favorites
                .get(offset..end)
                .ok_or_else(|| SourceError::Other("invalid favorites index".to_owned()))?
                .iter()
                .map(|post| {
                    post.to_smanga(
                        None,
                        &self.config.base_url,
                        &img_url,
                        &icon_url,
                        &prefs.post_date,
                    )
                })
                .collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: end < favorites.len(),
            });
        }

        let mut url = self.base()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .extend(API_PATH.split('/'))
            .push("posts");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("o", &offset.to_string());
            if !trimmed.is_empty() {
                pairs.append_pair("q", trimmed);
            }
        }

        let favorited: HashSet<String> = if filters.fav == Some(false) {
            self.fetch_favorites::<KemonoPostDto>("post")
                .await?
                .into_iter()
                .map(|post| post.post_path())
                .collect()
        } else {
            HashSet::new()
        };

        let raw: Value = self.get_json(url.to_string()).await?;
        let posts_val = match raw {
            Value::Object(mut obj) => obj.remove("posts").unwrap_or(Value::Object(obj)),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_)) => other,
        };
        let posts: Vec<KemonoPostDto> = serde_json::from_value(posts_val)
            .map_err(|error| SourceError::Other(format!("invalid posts json: {error}")))?;
        let has_next_page = posts.len() == PAGE_POST_LIMIT;
        let mangas = posts
            .into_iter()
            .filter(|post| {
                post_is_listed(post, filters, prefs.include_zip_images)
                    && !favorited.contains(&post.post_path())
            })
            .map(|post| {
                post.to_smanga(
                    None,
                    &self.config.base_url,
                    &img_url,
                    &icon_url,
                    &prefs.post_date,
                )
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segs| segs.filter(|s| !s.is_empty()).collect());
        if segments.len() < 3
            || *segments.first().ok_or(SourceError::NotFound)? == DISCORD
            || *segments.get(1).ok_or(SourceError::NotFound)? != "user"
        {
            return Ok(None);
        }
        let (service, user) = (
            *segments.first().ok_or(SourceError::NotFound)?,
            *segments.get(2).ok_or(SourceError::NotFound)?,
        );
        let icon_url = self.icon_url();
        if segments.len() == 3 {
            let creator = self.fetch_creator_or_null(service, user).await?;
            return Ok(creator.map(|c| c.to_smanga(&icon_url)));
        }
        if segments.len() == 5 && *segments.get(3).ok_or(SourceError::NotFound)? == "post" {
            let post_path = format!(
                "/{service}/user/{user}/post/{}",
                *segments.get(4).ok_or(SourceError::NotFound)?
            );
            let creator = self.fetch_creator_or_null(service, user).await?;
            let Some(post) = self.fetch_post_or_null(&post_path).await? else {
                return Ok(None);
            };
            let prefs = self.prefs();
            let mut manga = post.to_smanga(
                creator.as_ref().map(|c| c.name.as_str()),
                &self.config.base_url,
                &self.img_url(),
                &icon_url,
                &prefs.post_date,
            );
            manga.initialized = true;
            return Ok(Some(manga));
        }
        Ok(None)
    }

    async fn fetch_creator_details(
        &self,
        manga: &SManga,
        service: &str,
        user: &str,
    ) -> Result<SManga, SourceError> {
        let profile = self.fetch_creator_or_null(service, user).await?;
        let tags_url = format!(
            "{}/{API_PATH}/{service}/user/{user}/tags",
            self.config.base_url
        );
        let ann_url = format!(
            "{}/{API_PATH}/{service}/user/{user}/announcements",
            self.config.base_url
        );
        let tags: Vec<KemonoTagDto> = self.fetch_optional_list(tags_url).await;
        let announcements: Vec<KemonoAnnouncementDto> = self.fetch_optional_list(ann_url).await;
        let links = self.fetch_links(service, user).await;

        let Some(creator) = profile else {
            return Ok(manga.clone());
        };
        let mut detailed = creator.to_detailed_smanga(
            &self.config.base_url,
            &self.icon_url(),
            &tags,
            &announcements,
            &links,
        );
        detailed.memo.clone_from(&manga.memo);
        Ok(detailed)
    }

    async fn fetch_chapter_list(
        &self,
        manga: &SManga,
        service: &str,
        user: &str,
        chapters: &[SChapter],
        prefs: &Prefs,
    ) -> Result<(Vec<SChapter>, Option<usize>), SourceError> {
        let pages = prefs.post_pages.min(POST_PAGES_MAX);
        let show_fancards = service == "fanbox" && self.has_fancards() && prefs.show_fancards;
        let post_chapters: Vec<SChapter> = chapters
            .iter()
            .filter(|ch| !ch.url.ends_with("/fancards"))
            .cloned()
            .collect();
        let fetched_pages = manga
            .memo
            .get(FETCHED_PAGES_MEMO)
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        let fetched_date_pref = manga.memo.get(FETCHED_DATE_MEMO).and_then(Value::as_str);

        let new_only = fetched_pages == pages
            && fetched_date_pref == Some(prefs.post_date.as_str())
            && !post_chapters.is_empty();
        let known: HashSet<String> = post_chapters.iter().map(|ch| ch.url.clone()).collect();

        let mut offset = 0usize;
        let mut has_next_page = true;
        let mut new_posts = Vec::new();
        let max_pages = if new_only { POST_PAGES_MAX } else { pages };
        let mut hit_known = false;

        while has_next_page && offset < max_pages * PAGE_POST_LIMIT {
            let url = format!(
                "{}/{API_PATH}{}/posts?o={offset}",
                self.config.base_url, manga.url
            );
            let response = self.retry_get(&url).await?;
            let page_posts: Vec<KemonoPostDto> = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("invalid posts json: {error}")))?;
            let page_len = page_posts.len();
            for post in page_posts {
                let chapter = post.to_schapter(&prefs.post_date);
                if new_only && known.contains(&chapter.url) {
                    hit_known = true;
                    break;
                }
                if post.has_content(prefs.include_zip_images) {
                    new_posts.push(chapter);
                }
            }
            if hit_known {
                break;
            }
            offset += PAGE_POST_LIMIT;
            has_next_page = page_len == PAGE_POST_LIMIT;
        }

        if hit_known {
            new_posts.extend(post_chapters);
        } else {
            let loaded: HashSet<String> = new_posts.iter().map(|ch| ch.url.clone()).collect();
            new_posts.extend(
                post_chapters
                    .into_iter()
                    .filter(|ch| !loaded.contains(&ch.url)),
            );
        }
        let mut final_chapters = new_posts;

        if show_fancards && let Some(fancards_chapter) = self.fetch_fancards_chapter(user).await {
            final_chapters.push(fancards_chapter);
        }

        let total = final_chapters.len();
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "chapter_number is f32 in SChapter"
        )]
        for (idx, chapter) in final_chapters.iter_mut().enumerate() {
            let n = total - idx;
            chapter.chapter_number = n as f32;
            chapter.number = Some(n.to_string());
        }

        Ok((final_chapters, (!new_only).then_some(pages)))
    }

    async fn fetch_fancards_chapter(&self, user: &str) -> Option<SChapter> {
        let url = format!(
            "{}/{API_PATH}/fanbox/user/{user}/fancards",
            self.config.base_url
        );
        let fancards: Vec<KemonoFancardDto> = self
            .fetch_optional_list::<KemonoFancardDto>(url)
            .await
            .into_iter()
            .filter(KemonoFancardDto::is_valid_image)
            .collect();
        if fancards.is_empty() {
            return None;
        }
        let date_upload = fancards
            .iter()
            .map(KemonoFancardDto::added_date)
            .max()
            .unwrap_or(0);
        Some(SChapter {
            url: format!("/fanbox/user/{user}/fancards"),
            name: "Fancards".to_owned(),
            date_upload,
            ..SChapter::default()
        })
    }

    fn to_thumbnail_url(&self, raw_url: &str) -> Option<String> {
        let parsed = Url::parse(raw_url).ok()?;
        let first_segment = parsed.path_segments()?.next()?;
        let img_url = self.img_url();
        if first_segment == "data" && is_image_file(parsed.path()) {
            return Some(format!("{img_url}/thumbnail{}", parsed.path()));
        }
        if first_segment == "f"
            && let Some(fragment) = parsed.fragment()
            && is_image_file(fragment)
        {
            return Some(format!("{img_url}/thumbnail/data{fragment}"));
        }
        None
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let prefs = self.prefs();
        let page_entries: Vec<String> = (1..=POST_PAGES_MAX)
            .map(|n| format!("{n} pages ({} posts)", n * PAGE_POST_LIMIT))
            .collect();
        let page_values: Vec<String> = (1..=POST_PAGES_MAX).map(|n| n.to_string()).collect();
        let mut list = vec![
            Preference::ListPreference {
                key: Some(POST_PAGES_PREF.to_owned()),
                title: Some("Maximum posts to load".to_owned()),
                summary: Some(
                    "Loading more posts costs more time and network traffic.\nCurrently: %s"
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.post_pages.to_string()),
                default: Some(POST_PAGES_DEFAULT.to_string()),
                entries: page_entries,
                entry_values: page_values,
            },
            Preference::ListPreference {
                key: Some(POST_DATE_PREF.to_owned()),
                title: Some("Preferred Post Date".to_owned()),
                summary: Some("Choose which date to use for chapters.\nCurrently: %s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.post_date),
                default: Some(POST_DATE_PUBLISHED.to_owned()),
                entries: vec![
                    "Added Date".to_owned(),
                    "Published Date".to_owned(),
                    "Edited Date".to_owned(),
                ],
                entry_values: vec![
                    POST_DATE_ADDED.to_owned(),
                    POST_DATE_PUBLISHED.to_owned(),
                    POST_DATE_EDITED.to_owned(),
                ],
            },
            Preference::SwitchPreference {
                key: Some(USE_LOW_RES_IMG.to_owned()),
                title: Some("Use low resolution images".to_owned()),
                summary: Some(
                    "Reduce load time significantly by loading thumbnails instead of full-resolution images."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.use_low_res_img),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(FALLBACK_LOW_RES_IMG.to_owned()),
                title: Some("Fallback to low resolution images".to_owned()),
                summary: Some(
                    "If a full size image fails to load, automatically try loading the low resolution thumbnail instead."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.fallback_low_res_img),
                default: true,
            },
            Preference::SwitchPreference {
                key: Some(INCLUDE_ZIP_IMAGES_PREF.to_owned()),
                title: Some("Include images from ZIP attachments".to_owned()),
                summary: Some(
                    "Read images inside a post's .zip attachments as extra pages. Costs a few extra requests per ZIP; 7z, rar and password-protected archives are skipped."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.include_zip_images),
                default: false,
            },
        ];
        if self.has_fancards() {
            list.push(Preference::SwitchPreference {
                key: Some(SHOW_FANCARDS_PREF.to_owned()),
                title: Some("Include Fanbox Fancards".to_owned()),
                summary: Some("Add a Fancards chapter for Pixiv Fanbox creators.".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.show_fancards),
                default: false,
            });
        }
        list
    }
}

fn creator_matches(
    creator: &KemonoCreatorDto,
    trimmed_query: &str,
    needle: &str,
    filters: &ParsedFilters,
    favorites: &HashMap<(String, String), i64>,
) -> bool {
    if creator.service == DISCORD {
        return false;
    }
    let s_name = service_name(&creator.service).to_lowercase();
    let include_type = filters.type_included.is_empty() || filters.type_included.contains(&s_name);
    let exclude_type = !filters.type_excluded.is_empty() && filters.type_excluded.contains(&s_name);
    let matches_query = trimmed_query.is_empty()
        || creator.name.to_lowercase().contains(needle)
        || creator
            .public_id
            .as_deref()
            .is_some_and(|id| id.to_lowercase().contains(needle))
        || creator.id == trimmed_query;
    let is_favorited = match filters.fav {
        Some(true) => favorites.contains_key(&(creator.service.clone(), creator.id.clone())),
        Some(false) => !favorites.contains_key(&(creator.service.clone(), creator.id.clone())),
        None => true,
    };
    include_type && !exclude_type && is_favorited && matches_query
}

fn sort_creators(
    creators: &mut [KemonoCreatorDto],
    filters: &ParsedFilters,
    favorites: &HashMap<(String, String), i64>,
) -> Result<(), SourceError> {
    let asc = filters.sort_asc;
    match filters.sort_key {
        "pop" => creators.sort_by(|a, b| cmp_dir(a.favorited.cmp(&b.favorited), asc)),
        "tit" => {
            creators
                .sort_by(|a, b| cmp_dir(a.name.to_lowercase().cmp(&b.name.to_lowercase()), asc));
        }
        "serv" => creators.sort_by(|a, b| cmp_dir(a.service.cmp(&b.service), asc)),
        "new" => creators.sort_by(|a, b| cmp_dir(a.indexed_date().cmp(&b.indexed_date()), asc)),
        "fav" => {
            if filters.fav != Some(true) {
                return Err(SourceError::Other(
                    "Please check 'Favorites Only' Filter".to_owned(),
                ));
            }
            creators.sort_by(|a, b| {
                let fa = favorites
                    .get(&(a.service.clone(), a.id.clone()))
                    .copied()
                    .unwrap_or(0);
                let fb = favorites
                    .get(&(b.service.clone(), b.id.clone()))
                    .copied()
                    .unwrap_or(0);
                cmp_dir(fa.cmp(&fb), asc)
            });
        }
        _ => creators.sort_by(|a, b| cmp_dir(a.updated_date().cmp(&b.updated_date()), asc)),
    }
    Ok(())
}

fn cmp_dir(ord: std::cmp::Ordering, asc: bool) -> std::cmp::Ordering {
    if asc { ord } else { ord.reverse() }
}

fn post_is_listed(post: &KemonoPostDto, filters: &ParsedFilters, include_zips: bool) -> bool {
    let s_name = service_name(&post.service).to_lowercase();
    let include_type = filters.type_included.is_empty() || filters.type_included.contains(&s_name);
    let exclude_type = !filters.type_excluded.is_empty() && filters.type_excluded.contains(&s_name);
    include_type && !exclude_type && post.has_content(include_zips)
}

fn parse_post_object(obj: Map<String, Value>) -> Result<KemonoPostDto, SourceError> {
    if obj.contains_key("post") {
        let wrapped: KemonoPostResponseDto = serde_json::from_value(Value::Object(obj))
            .map_err(|error| SourceError::Other(format!("invalid post response json: {error}")))?;
        let servers = wrapped.servers();
        let mut post = wrapped.post;
        post.fill_servers(&servers);
        Ok(post)
    } else {
        serde_json::from_value(Value::Object(obj))
            .map_err(|error| SourceError::Other(format!("invalid post json: {error}")))
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[cfg(not(target_arch = "wasm32"))]
async fn sleep_secs(secs: u64) {
    tokio::time::sleep(Duration::from_secs(secs)).await;
}

#[cfg(target_arch = "wasm32")]
fn sleep_secs(secs: u64) -> std::future::Ready<()> {
    std::thread::sleep(Duration::from_secs(secs));
    std::future::ready(())
}

#[async_trait]
impl Source for Kemono {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with_defaults(page, "", &[], 0).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with_defaults(page, "", &[], 2).await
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
        self.search_with_defaults(page, query, filters, 0).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(default_filter_list(&self.config.types))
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
                (0, PrefValue::Text(v)) => {
                    if let Ok(n) = v.parse::<usize>() {
                        prefs.post_pages = n.clamp(1, POST_PAGES_MAX);
                    }
                }
                (1, PrefValue::Text(v)) => prefs.post_date = v,
                (2, PrefValue::Bool(v)) => prefs.use_low_res_img = v,
                (3, PrefValue::Bool(v)) => prefs.fallback_low_res_img = v,
                (4, PrefValue::Bool(v)) => prefs.include_zip_images = v,
                (5, PrefValue::Bool(v)) if self.has_fancards() => prefs.show_fancards = v,
                _ => {}
            }
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let full_url = format!("{}{}", self.config.base_url, manga.url);
        let parsed = Url::parse(&full_url)
            .map_err(|error| SourceError::Other(format!("invalid manga url: {error}")))?;
        let segments: Vec<&str> = parsed
            .path_segments()
            .map_or_default(|segs| segs.filter(|s| !s.is_empty()).collect());
        if segments.len() < 3 {
            return Err(SourceError::Other("invalid manga path".to_owned()));
        }
        let (service, user) = (
            *segments.first().ok_or(SourceError::NotFound)?,
            *segments.get(2).ok_or(SourceError::NotFound)?,
        );
        let prefs = self.prefs();

        if segments.len() == 5 && *segments.get(3).ok_or(SourceError::NotFound)? == "post" {
            let creator = if fetch_details {
                self.fetch_creator_or_null(service, user).await?
            } else {
                None
            };
            let post = self.fetch_post(&manga.url).await?;
            let mut updated_manga = if fetch_details {
                post.to_smanga(
                    creator
                        .as_ref()
                        .map(|c| c.name.as_str())
                        .or(manga.author.as_deref()),
                    &self.config.base_url,
                    &self.img_url(),
                    &self.icon_url(),
                    &prefs.post_date,
                )
            } else {
                manga
            };
            updated_manga.initialized = true;
            let updated_chapters = if fetch_chapters {
                if post.has_content(prefs.include_zip_images) {
                    let mut ch = post.to_schapter(&prefs.post_date);
                    "Post".clone_into(&mut ch.name);
                    ch.chapter_number = 1.0;
                    ch.number = Some("1".to_owned());
                    vec![ch]
                } else {
                    Vec::new()
                }
            } else {
                chapters
            };
            return Ok(MangaUpdate {
                manga: updated_manga,
                chapters: updated_chapters,
                related: None,
            });
        }

        let mut updated_manga = if fetch_details {
            let mut detailed = self.fetch_creator_details(&manga, service, user).await?;
            detailed.initialized = true;
            detailed
        } else {
            manga.clone()
        };

        let updated_chapters = if fetch_chapters {
            let (new_chapters, fetched_pages) = self
                .fetch_chapter_list(&manga, service, user, &chapters, &prefs)
                .await?;
            if let Some(pages) = fetched_pages
                && !new_chapters.is_empty()
            {
                updated_manga
                    .memo
                    .insert(FETCHED_PAGES_MEMO.to_owned(), Value::from(pages));
                updated_manga
                    .memo
                    .insert(FETCHED_DATE_MEMO.to_owned(), Value::from(prefs.post_date));
                updated_manga
                    .memo
                    .insert("fetchedVersion".to_owned(), Value::from(2_i32));
            }
            new_chapters
        } else {
            chapters
        };

        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| format!("{}{}", self.config.base_url, m.url));
        let chapter_urls = chapters
            .iter()
            .map(|ch| Some(format!("{}{}", self.config.base_url, ch.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let img_url = self.img_url();
        if chapter.url.ends_with("/fancards") {
            let url = format!("{}/{API_PATH}{}", self.config.base_url, chapter.url);
            let fancards: Vec<KemonoFancardDto> = self.get_json(url).await?;
            return Ok(fancards
                .into_iter()
                .filter(KemonoFancardDto::is_valid_image)
                .enumerate()
                .map(|(i, card)| Page {
                    index: i32::try_from(i).unwrap_or(0),
                    url: String::new(),
                    image_url: Some(card.thumbnail_url(&img_url)),
                    music_key: None,
                })
                .collect());
        }

        let post = self.fetch_post(&chapter.url).await?;
        let prefs = self.prefs();
        let files = post
            .images()
            .into_iter()
            .map(|img| img.image_url(&img_url, post.has_full, prefs.fallback_low_res_img));
        let pages = post
            .content_images(&self.config.base_url)
            .into_iter()
            .chain(files)
            .enumerate()
            .map(|(i, image_url)| Page {
                index: i32::try_from(i).unwrap_or(0),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect();
        Ok(pages)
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
        let prefs = self.prefs();
        let target_url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let thumbnail = self.to_thumbnail_url(&target_url);
        let fetched = if prefs.use_low_res_img
            && let Some(url) = thumbnail.as_ref()
        {
            let response = self.net.send(Request::get(url)).await?;
            if response.is_success() || response.code == 429 {
                response.success()?.into_fetched()
            } else {
                self.net
                    .send(Request::get(&target_url))
                    .await?
                    .success()?
                    .into_fetched()
            }
        } else if let Some(fallback_url) = thumbnail.filter(|_| prefs.fallback_low_res_img) {
            let is_file_server = Url::parse(&target_url)
                .ok()
                .and_then(|u| u.path_segments()?.next().map(str::to_owned))
                .as_deref()
                == Some("data");
            let mut failed_with_io = false;
            let mut primary_ok = None;
            if !is_file_server || !self.file_servers_unreachable.load(Ordering::Relaxed) {
                match self.net.send(Request::get(&target_url)).await {
                    Ok(resp) if resp.is_success() || resp.code == 429 => {
                        primary_ok = Some(resp.success()?.into_fetched());
                    }
                    Ok(_) => {}
                    Err(SourceError::Io { .. }) => {
                        failed_with_io = true;
                    }
                    Err(err) => return Err(err),
                }
            }
            if let Some(fetched) = primary_ok {
                fetched
            } else {
                let fallback = self.net.send(Request::get(fallback_url)).await?;
                if is_file_server
                    && (failed_with_io || self.file_servers_unreachable.load(Ordering::Relaxed))
                    && fallback.code == 404
                {
                    return Err(SourceError::Other(
                        "Image server unreachable, try another network".into(),
                    ));
                }
                let fallback = fallback.success()?;
                if is_file_server && failed_with_io {
                    self.file_servers_unreachable.store(true, Ordering::Relaxed);
                }
                fallback.into_fetched()
            }
        } else {
            self.net
                .send(Request::get(target_url))
                .await?
                .success()?
                .into_fetched()
        };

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_urls_rewrite_data_and_temp_paths() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Kemono::new(sites::site("coomer").unwrap(), net, clock);
        assert_eq!(
            source.to_thumbnail_url("https://n3.coomer.st/data/ab/cd/file.jpg"),
            Some("https://img.coomer.st/thumbnail/data/ab/cd/file.jpg".to_owned())
        );
        assert_eq!(
            source.to_thumbnail_url("https://t1.coomer.st/f/abc#/ab/cd/file.png"),
            Some("https://img.coomer.st/thumbnail/data/ab/cd/file.png".to_owned())
        );
        assert_eq!(
            source.to_thumbnail_url("https://n3.coomer.st/data/ab/cd/archive.zip"),
            None
        );
    }

    #[test]
    fn fancards_preference_only_appears_for_fanbox_sites() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let coomer = Kemono::new(
            sites::site("coomer").unwrap(),
            net.clone(),
            Arc::clone(&clock),
        );
        let pawchive = Kemono::new(sites::site("pawchive").unwrap(), net, clock);
        assert_eq!(coomer.build_preferences().len(), 5);
        assert_eq!(pawchive.build_preferences().len(), 6);
    }
}

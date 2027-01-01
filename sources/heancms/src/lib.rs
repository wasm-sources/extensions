mod dto;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::dto::{
    ChapterPayloadDto, ErrorsDto, FORMAT_MEMO, GenreDto, PagePayloadDto, QuerySearchDto, SeriesDto,
    TokenPayloadDto, to_absolute_url,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const ACCEPT_JSON: &str = "application/json, text/plain, */*";
const PER_PAGE_CHAPTERS: &str = "1000";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SHOW_PAID_CHAPTERS_PREF: &str = "pref_show_paid_chap";
const USER_PREF: &str = "pref_user";
const PASSWORD_PREF: &str = "pref_password";

const STATUSES: &[(&str, &str)] = &[
    ("All", "All"),
    ("Ongoing", "Ongoing"),
    ("On hiatus", "Hiatus"),
    ("Dropped", "Dropped"),
    ("Completed", "Completed"),
];

const SORT_PROPERTIES: &[(&str, &str)] = &[
    ("Title", "title"),
    ("Views", "total_views"),
    ("Latest", "latest"),
    ("Created at", "created_at"),
];

#[derive(Default)]
struct PrefsState {
    show_paid_chapters: bool,
    user: String,
    password: String,
    token_data: TokenPayloadDto,
}

pub struct HeanCms {
    config: Site,
    api_url: String,
    cdn_url: String,
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<PrefsState>,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl HeanCms {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let api_url = config.resolved_api_url();
        let cdn_url = config.resolved_cdn_url();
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
            api_url,
            cdn_url,
            info,
            net,
            now,
            prefs: Mutex::new(PrefsState::default()),
            genres: Mutex::new(None),
        }
    }

    fn query_url(
        &self,
        page: i32,
        query: &str,
        status: &str,
        order: &str,
        order_by: &str,
        tag_ids: &str,
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}/query", self.api_url))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("query_string", query)
            .append_pair("status", status)
            .append_pair("order", order)
            .append_pair("orderBy", order_by)
            .append_pair("series_type", "Comic")
            .append_pair("page", &page.to_string())
            .append_pair("perPage", "12")
            .append_pair("tags_ids", tag_ids)
            .append_pair("adult", "true");
        Ok(url.into())
    }

    async fn get_json<T: DeserializeOwned>(&self, request: Request) -> Result<T, SourceError> {
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json response: {error}")))
    }

    async fn fetch_search_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let result: QuerySearchDto = self.get_json(Request::get(url)).await?;
        let mangas = result
            .data
            .into_iter()
            .map(|series| {
                let format = series.format();
                series.to_smanga(
                    &self.cdn_url,
                    &self.config.cover_path,
                    &self.config.manga_sub_directory,
                    format,
                    self.config.rating_max,
                )
            })
            .collect();
        let has_next_page = result
            .meta
            .as_ref()
            .is_some_and(dto::PageMetaDto::has_next_page);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        if let Ok(guard) = self.genres.lock()
            && let Some(genres) = guard.as_ref()
        {
            return Ok(genres.clone());
        }
        let url = format!("{}/tags", self.api_url);
        let genres: Vec<GenreDto> = self.get_json(Request::get(url)).await?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn fetch_manga_details(
        &self,
        slug: &str,
        known_format: Option<&str>,
    ) -> Result<SManga, SourceError> {
        let url = format!("{}/series/{slug}", self.api_url);
        let request = Request::get(url).header("Accept", ACCEPT_JSON);
        let series: SeriesDto = self.get_json(request).await?;

        let badge_format = if let Some(known) = known_format {
            Some(known.to_owned())
        } else if self.config.fetch_badge {
            let search_url =
                self.query_url(1, &series.title, "All", "desc", "total_views", "[]")?;
            let search: QuerySearchDto = self.get_json(Request::get(search_url)).await?;
            search
                .data
                .into_iter()
                .find(|item| item.id == series.id)
                .map(|item| item.format().to_owned())
        } else {
            None
        };

        let format = badge_format.as_deref().unwrap_or_else(|| series.format());
        Ok(series.to_smanga(
            &self.cdn_url,
            &self.config.cover_path,
            &self.config.manga_sub_directory,
            format,
            self.config.rating_max,
        ))
    }

    async fn fetch_chapters(
        &self,
        series_id: &str,
        series_slug: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let show_paid = self
            .prefs
            .lock()
            .is_ok_and(|prefs| prefs.show_paid_chapters);
        let current_timestamp = (self.now)();

        let mut raw_chapters = Vec::new();
        let mut page = 1_i32;
        loop {
            let mut url = Url::parse(&format!("{}/chapter/query", self.api_url))
                .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
            url.query_pairs_mut()
                .append_pair("page", &page.to_string())
                .append_pair("perPage", PER_PAGE_CHAPTERS)
                .append_pair("series_id", series_id);
            let request = Request::get(url.as_str()).header("Accept", ACCEPT_JSON);
            let result: ChapterPayloadDto = self.get_json(request).await?;
            let has_next = result.meta.has_next_page();
            raw_chapters.extend(result.data);
            if !has_next {
                break;
            }
            page += 1;
        }

        Ok(raw_chapters
            .into_iter()
            .filter(|ch| ch.price == Some(0) || show_paid)
            .map(|ch| {
                ch.to_schapter(
                    series_slug,
                    &self.config.manga_sub_directory,
                    &self.cdn_url,
                    &self.config.cover_path,
                )
            })
            .filter(|ch| ch.date_upload <= current_timestamp)
            .collect())
    }

    async fn auth_token(&self) -> Result<Option<String>, SourceError> {
        if !self.config.enable_login {
            return Ok(None);
        }
        let (user, password, token_data) = {
            let prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            (
                prefs.user.clone(),
                prefs.password.clone(),
                prefs.token_data.clone(),
            )
        };
        if user.is_empty() || password.is_empty() {
            return Ok(None);
        }
        if !token_data.is_expired((self.now)()) {
            return Ok(token_data.token);
        }

        let body: String = form_urlencoded::Serializer::new(String::new())
            .append_pair("email", &user)
            .append_pair("password", &password)
            .finish();
        let request = Request::post(format!("{}/login", self.api_url), body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded");
        let response = self.net.send(request).await?;
        if !(200..300).contains(&response.code) {
            let parsed: ErrorsDto = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("invalid error json: {error}")))?;
            let message = parsed
                .errors
                .and_then(|errors| errors.into_iter().next())
                .map_or_else(
                    || "Unknown error occurred while logging in".to_owned(),
                    |err| err.message,
                );
            return Err(SourceError::Other(message));
        }

        let result: TokenPayloadDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid token json: {error}")))?;
        let token = result.token.clone();
        if let Ok(mut prefs) = self.prefs.lock() {
            prefs.token_data = result;
        }
        Ok(token)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(slug) = segments.get(1).copied() else {
            return Ok(None);
        };
        let mut manga = self.fetch_manga_details(slug, None).await?;
        manga.initialized = true;
        Ok(Some(manga))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        let after_slash = manga.url.rsplit('/').next().unwrap_or(&manga.url);
        let slug = after_slash.split('#').next().unwrap_or(after_slash);
        format!(
            "{}/{}/{slug}",
            self.config.base_url, self.config.manga_sub_directory
        )
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        let before_hash = chapter
            .url
            .rsplit_once('#')
            .map_or(chapter.url.as_str(), |(before, _)| before);
        format!("{}{before_hash}", self.config.base_url)
    }

    async fn selected_tag_ids(&self, filters: &[FilterChange]) -> Result<String, SourceError> {
        let mut checked = std::collections::BTreeMap::new();
        for change in filters {
            if change.position == 2
                && let Some(inner) = change.group_change.as_deref()
                && let Some(state) = inner.check_box_state
            {
                checked.insert(inner.position, state);
            }
        }
        let checked_positions: Vec<usize> = checked
            .into_iter()
            .filter_map(|(pos, state)| state.then(|| usize::try_from(pos).ok()).flatten())
            .collect();
        if checked_positions.is_empty() {
            return Ok("[]".to_owned());
        }
        let genres = self.load_genres().await?;
        let ids: Vec<String> = checked_positions
            .into_iter()
            .filter_map(|pos| genres.get(pos).map(|genre| genre.id.to_string()))
            .collect();
        Ok(format!("[{}]", ids.join(",")))
    }

    fn base_filters() -> Vec<Filter> {
        vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Sort {
                name: "Sort By".to_owned(),
                values: SORT_PROPERTIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: Some(SortSelection {
                    index: 1,
                    ascending: false,
                }),
            },
        ]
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

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for HeanCms {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.query_url(page, "", "All", "desc", "total_views", "[]")?;
        self.fetch_search_page(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.query_url(page, "", "All", &self.config.latest_sort_by, "latest", "[]")?;
        self.fetch_search_page(url).await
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

        let status = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| STATUSES.get(index))
            .map_or("All", |(_, value)| *value);

        let sort_state = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.sort_state.as_ref());

        let order = if sort_state.is_some_and(|sort| sort.ascending) {
            "asc"
        } else {
            "desc"
        };
        let order_by = sort_state
            .and_then(|sort| usize::try_from(sort.index).ok())
            .and_then(|index| SORT_PROPERTIES.get(index))
            .map_or("total_views", |(_, value)| *value);

        let tag_ids = self.selected_tag_ids(filters).await?;
        let url = self.query_url(page, query, status, order, order_by, &tag_ids)?;
        self.fetch_search_page(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = Self::base_filters();
        let Some(genres) = self.cached_genres() else {
            let _preload = self.load_genres().await;
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
            return Ok(filters);
        };
        if !genres.is_empty() {
            filters.push(Filter::Group {
                name: "Genres".to_owned(),
                filters: genres
                    .into_iter()
                    .map(|genre| Filter::CheckBox {
                        name: genre.name,
                        default: false,
                    })
                    .collect(),
            });
        }
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self
            .prefs
            .lock()
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
        let summary = if prefs.show_paid_chapters {
            "Paid chapters will appear."
        } else {
            "Only free chapters will be displayed."
        };
        let mut list = vec![Preference::SwitchPreference {
            key: Some(SHOW_PAID_CHAPTERS_PREF.to_owned()),
            title: Some("Display paid chapters".to_owned()),
            summary: Some(summary.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(prefs.show_paid_chapters),
            default: false,
        }];
        if self.config.enable_login {
            list.push(Preference::EditTextPreference {
                key: Some(USER_PREF.to_owned()),
                title: Some("Username/Email".to_owned()),
                summary: Some("Ignored if empty.".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.user.clone()),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            });
            list.push(Preference::EditTextPreference {
                key: Some(PASSWORD_PREF.to_owned()),
                title: Some("Password".to_owned()),
                summary: Some("Ignored if empty.".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.password.clone()),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            });
            drop(prefs);
        }
        Ok(list)
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        {
            let mut prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            match (position, value) {
                (0, PrefValue::Bool(val)) => prefs.show_paid_chapters = val,
                (1, PrefValue::Text(val)) if self.config.enable_login => {
                    prefs.user = val;
                    prefs.token_data = TokenPayloadDto::default();
                }
                (2, PrefValue::Text(val)) if self.config.enable_login => {
                    prefs.password = val;
                    prefs.token_data = TokenPayloadDto::default();
                }
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !manga.url.contains('#') {
            return Err(SourceError::Other(format!(
                "The URL of the series has changed. Migrate from {} to {} to update the URL",
                self.config.name, self.config.name
            )));
        }

        let after_slash = manga.url.rsplit('/').next().unwrap_or(&manga.url);
        let slug = after_slash
            .split('#')
            .next()
            .unwrap_or(after_slash)
            .to_owned();
        let series_id = manga.url.rsplit('#').next().unwrap_or_default().to_owned();

        let mut updated_manga = if fetch_details {
            let known_format = manga.memo.get(FORMAT_MEMO).and_then(Value::as_str);
            self.fetch_manga_details(&slug, known_format).await?
        } else {
            manga
        };
        updated_manga.initialized = true;

        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(&series_id, &slug).await?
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
        let manga_url = manga.map(|item| self.manga_url(item));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let from = format!("/{}/", self.config.manga_sub_directory);
        let url = format!(
            "{}{}",
            self.api_url,
            chapter.url.replace(&from, "/chapter/")
        );
        let mut request = Request::get(url);
        if let Some(token) = self.auth_token().await? {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let result: PagePayloadDto = self.get_json(request).await?;

        if result.paywall && result.chapter.chapter_data.is_none() {
            return Err(SourceError::Other("Paid chapter unavailable.".to_owned()));
        }

        let images = result
            .chapter
            .chapter_data
            .and_then(|data| data.images)
            .unwrap_or_default();

        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(to_absolute_url(
                    &img,
                    &self.cdn_url,
                    &self.config.cover_path,
                )),
                music_key: None,
            })
            .collect())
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_url_encodes_params_like_okhttp() -> Result<(), SourceError> {
        let source = HeanCms::new(
            sites::site("luascans").map_err(SourceError::Other)?,
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        );
        let url = source.query_url(1, "", "All", "desc", "total_views", "[]")?;
        assert_eq!(
            url,
            "https://api.luacomic.org/query?query_string=&status=All&order=desc&orderBy=total_views&series_type=Comic&page=1&perPage=12&tags_ids=%5B%5D&adult=true"
        );
        Ok(())
    }

    #[test]
    fn urls_strip_hash_ids() {
        let source = HeanCms::new(
            sites::site("luascans").unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        );
        let manga = SManga {
            url: "/series/test-slug#77".to_owned(),
            ..SManga::default()
        };
        let chapter = SChapter {
            url: "/series/test-slug/chapter-1#500".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.manga_url(&manga),
            "https://luacomic.org/series/test-slug"
        );
        assert_eq!(
            source.chapter_url(&chapter),
            "https://luacomic.org/series/test-slug/chapter-1"
        );
    }
}

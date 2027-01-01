mod dto;
mod html;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterDetailDto, ErrorDto, FiltersDto, ListDto, LoginRequestDto, LoginResponseDto, MangaDto,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
type FilterPairs = Vec<(String, String)>;

#[derive(Default)]
struct AuthState {
    email: String,
    password: String,
    cached_token: Option<String>,
    token_expiry_ms: i64,
}

#[derive(Clone)]
struct CachedFilters {
    genres: Vec<(String, String)>,
    tags: Vec<(String, String)>,
}

pub struct GreenShit {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    auth: Mutex<AuthState>,
    filters: Mutex<Option<CachedFilters>>,
}

impl GreenShit {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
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
            now,
            auth: Mutex::new(AuthState::default()),
            filters: Mutex::new(None),
        }
    }

    fn supports_filter_fetching(&self) -> bool {
        self.config.supports_filters
            && (self.config.genres_list.is_empty() || self.config.tags_list.is_empty())
    }

    fn base_request(&self, request: Request) -> Request {
        request
            .header("Referer", format!("{}/", self.config.base_url))
            .header("scan-id", &self.config.scan_id)
    }

    async fn login_and_get_token(&self, email: &str, password: &str) -> Option<String> {
        let payload = LoginRequestDto {
            login: email.trim().to_owned(),
            senha: password.to_owned(),
            tipo_usuario: "usuario".to_owned(),
        };
        let body = serde_json::to_vec(&payload).ok()?;
        let req = self
            .base_request(Request::post(
                format!("{}/auth/login", self.config.api_url),
                body,
            ))
            .header("Accept", "application/json")
            .header("Content-Type", "application/json");
        let resp = self.net.send(req).await.ok()?;
        if !(200..300).contains(&resp.code) {
            return None;
        }
        let auth: LoginResponseDto = serde_json::from_slice(&resp.body).ok()?;
        let expiry = (self.now)().saturating_add(auth.expires_in.saturating_mul(1000));
        if let Ok(mut guard) = self.auth.lock() {
            guard.cached_token = Some(auth.access_token.clone());
            guard.token_expiry_ms = expiry;
        }
        Some(auth.access_token)
    }

    async fn valid_token(&self) -> Option<String> {
        let (email, password) = {
            let guard = self.auth.lock().ok()?;
            if let Some(token) = &guard.cached_token
                && (self.now)() < guard.token_expiry_ms
            {
                return Some(token.clone());
            }
            if guard.email.is_empty() || guard.password.is_empty() {
                return None;
            }
            (guard.email.clone(), guard.password.clone())
        };
        self.login_and_get_token(&email, &password).await
    }

    async fn send_authed(&self, request: Request) -> Result<Response, SourceError> {
        let base_req = self.base_request(request);
        let token = self.valid_token().await;
        let first_req = match &token {
            Some(tok) if !tok.is_empty() => base_req
                .clone()
                .header("Authorization", format!("Bearer {tok}")),
            _ => return self.net.send(base_req).await,
        };
        let response = self.net.send(first_req).await?;
        if response.code != 401 {
            return Ok(response);
        }
        if let Ok(mut guard) = self.auth.lock() {
            guard.cached_token = None;
            guard.token_expiry_ms = 0;
        }
        let retry_req = match self.valid_token().await {
            Some(tok) if !tok.is_empty() => {
                base_req.header("Authorization", format!("Bearer {tok}"))
            }
            _ => base_req,
        };
        self.net.send(retry_req).await
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.send_authed(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    fn parse_api_url(&self, path: &str) -> Result<Url, SourceError> {
        Url::parse(&format!("{}{path}", self.config.api_url))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))
    }

    async fn fetch_manga(&self, id: &str) -> Result<MangaDto, SourceError> {
        self.get_json(format!("{}/obras/{id}", self.config.api_url))
            .await
    }

    fn manga_url(&self, manga: &SManga) -> String {
        if self.config.has_quirk(Quirk::KeepSingularMangaUrl) {
            format!("{}{}", self.config.base_url, manga.url)
        } else {
            format!(
                "{}{}",
                self.config.base_url,
                manga.url.replace("obra/", "obras/")
            )
        }
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    fn cached_filters(&self) -> Option<CachedFilters> {
        self.filters.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_filters(&self) -> Result<CachedFilters, SourceError> {
        if let Some(cached) = self.cached_filters() {
            return Ok(cached);
        }
        let dto: FiltersDto = self
            .get_json(format!("{}/obras/filtros", self.config.api_url))
            .await?;
        let cached = CachedFilters {
            genres: dto.genres_list(),
            tags: dto.tags_list(),
        };
        if let Ok(mut guard) = self.filters.lock() {
            *guard = Some(cached.clone());
        }
        Ok(cached)
    }

    fn effective_genres_and_tags(
        &self,
        fetched: Option<&CachedFilters>,
    ) -> (FilterPairs, FilterPairs) {
        let genres = if self.config.genres_list.is_empty() {
            fetched.map_or_else(Vec::new, |f| f.genres.clone())
        } else {
            self.config.genres_list.clone()
        };
        let tags = if self.config.tags_list.is_empty() {
            fetched.map_or_else(Vec::new, |f| f.tags.clone())
        } else {
            self.config.tags_list.clone()
        };
        (genres, tags)
    }

    fn build_filter_list(&self, fetched: Option<&CachedFilters>) -> Vec<Filter> {
        if !self.config.supports_filters {
            return Vec::new();
        }
        let mut out = Vec::new();
        if !self.config.formats_list.is_empty() {
            out.push(select_filter("Formato", &self.config.formats_list));
        }
        if !self.config.status_list.is_empty() {
            out.push(select_filter("Status", &self.config.status_list));
        }
        if !self.config.orders_list.is_empty() {
            out.push(select_filter("Ordenar Por", &self.config.orders_list));
        }
        let (genres, tags) = self.effective_genres_and_tags(fetched);
        if !genres.is_empty() {
            out.push(checkbox_group("Gêneros", &genres));
        }
        if !tags.is_empty() {
            out.push(checkbox_group("Tags", &tags));
        }
        out
    }

    fn apply_search_filters(
        &self,
        url: &mut Url,
        changes: &[FilterChange],
        fetched: Option<&CachedFilters>,
    ) {
        if !self.config.supports_filters {
            return;
        }
        let mut pos = 0_i32;
        if !self.config.formats_list.is_empty() {
            let value = selected_value(&self.config.formats_list, changes, pos);
            if !value.is_empty() {
                url.query_pairs_mut().append_pair("formt_id", value);
            }
            pos += 1;
        }
        if !self.config.status_list.is_empty() {
            let value = selected_value(&self.config.status_list, changes, pos);
            if !value.is_empty() {
                url.query_pairs_mut().append_pair("stt_id", value);
            }
            pos += 1;
        }
        if !self.config.orders_list.is_empty() {
            let value = selected_value(&self.config.orders_list, changes, pos);
            if !value.is_empty() {
                url.query_pairs_mut().append_pair("orderBy", value);
            }
            pos += 1;
        }
        let (genres, tags) = self.effective_genres_and_tags(fetched);
        if !genres.is_empty() {
            let selected = checked_values(&genres, changes, pos);
            if selected.is_empty() {
                url.query_pairs_mut().append_pair("todos_generos", "1");
            } else {
                for genre in selected {
                    url.query_pairs_mut().append_pair("gen_id", genre);
                }
            }
            pos += 1;
        }
        if !tags.is_empty() {
            for tag in checked_values(&tags, changes, pos) {
                url.query_pairs_mut().append_pair("tag_ids", tag);
            }
        }
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (email, password) = self.auth.lock().map_or_else(
            |_| (String::new(), String::new()),
            |g| (g.email.clone(), g.password.clone()),
        );
        vec![
            Preference::EditTextPreference {
                key: Some(self.config.email_pref_key()),
                title: Some("Email".to_owned()),
                summary: Some("Email para login automático".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(email),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(self.config.password_pref_key()),
                title: Some("Senha".to_owned()),
                summary: Some("Senha para login automático".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(password),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ]
    }

    async fn fetch_manga_list(&self, url: Url) -> Result<MangasPage, SourceError> {
        let dto: ListDto<Vec<MangaDto>> = self.get_json(url.into()).await?;
        let has_next_page = dto.has_next_page();
        let mangas = dto
            .obras
            .iter()
            .map(|manga| manga.to_s_manga(&self.config.cdn_api_url, false))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.len() < 2
            || !matches!(
                *segments.first().ok_or(SourceError::NotFound)?,
                "obra" | "obras"
            )
        {
            return Ok(None);
        }
        let Ok(id) = segments.get(1).ok_or(SourceError::NotFound)?.parse::<i32>() else {
            return Ok(None);
        };
        let dto = self.fetch_manga(&id.to_string()).await?;
        Ok(Some(dto.to_s_manga(&self.config.cdn_api_url, true)))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .send_authed(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn filter_fetch_hint(lang: &str) -> &'static str {
    match lang {
        "ar" => "اضغط على 'إعادة تعيين' لتحميل الفلاتر",
        "de" => "Tippe auf „Zurücksetzen“, um die Filter zu laden",
        "es" => "Pulse 'Restablecer' para cargar los filtros",
        "ja" => "「リセット」をタップしてフィルターを読み込む",
        "pt-BR" => "Toque em 'Redefinir' para carregar os filtros",
        "ru" => "Нажмите «Сбросить», чтобы загрузить фильтры",
        "uk" => "Натисніть «Скинути», щоб завантажити фільтри",
        _ => "Tap 'Reset' to load filters",
    }
}

fn select_filter(name: &str, options: &[(String, String)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options.iter().map(|(label, _)| label.clone()).collect(),
        default: 0,
    }
}

fn checkbox_group(name: &str, options: &[(String, String)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: label.clone(),
                default: false,
            })
            .collect(),
    }
}

fn selected_value<'a>(
    options: &'a [(String, String)],
    changes: &[FilterChange],
    position: i32,
) -> &'a str {
    let idx = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    options.get(idx).map_or("", |(_, val)| val.as_str())
}

fn checked_values<'a>(
    options: &'a [(String, String)],
    changes: &[FilterChange],
    position: i32,
) -> Vec<&'a str> {
    let mut state = vec![false; options.len()];
    for change in changes {
        if change.position == position
            && let Some(inner) = change.group_change.as_deref()
            && let Some(checked) = inner.check_box_state
            && let Ok(idx) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(idx)
        {
            *slot = checked;
        }
    }
    options
        .iter()
        .zip(state)
        .filter_map(|((_, value), checked)| checked.then_some(value.as_str()))
        .collect()
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn substring_after<'a>(text: &'a str, delimiter: &str) -> &'a str {
    text.split_once(delimiter).map_or(text, |(_, rest)| rest)
}

#[async_trait]
impl Source for GreenShit {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.parse_api_url("/obras/ranking")?;
        url.query_pairs_mut()
            .append_pair("tipo", "visualizacoes_geral")
            .append_pair("limite", &self.config.limit_per_page)
            .append_pair("pagina", &page.to_string())
            .append_pair("gen_id", &self.config.default_genre_id);
        self.fetch_manga_list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.parse_api_url("/obras/atualizacoes")?;
        url.query_pairs_mut()
            .append_pair("pagina", &page.to_string())
            .append_pair("limite", &self.config.limit_per_page)
            .append_pair("gen_id", &self.config.default_genre_id);
        self.fetch_manga_list(url).await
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
        let fetched = if self.supports_filter_fetching() {
            self.load_filters().await.ok()
        } else {
            None
        };
        let mut url = self.parse_api_url("/obras/buscar")?;
        url.query_pairs_mut()
            .append_pair("limite", &self.config.limit_per_page)
            .append_pair("pagina", &page.to_string());
        if !query.is_empty() {
            url.query_pairs_mut().append_pair("obr_nome", query);
        }
        self.apply_search_filters(&mut url, filters, fetched.as_ref());
        self.fetch_manga_list(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if !self.supports_filter_fetching() {
            return Ok(self.build_filter_list(None));
        }
        if let Some(cached) = self.cached_filters() {
            return Ok(self.build_filter_list(Some(&cached)));
        }
        let _preload = self.load_filters().await;
        let mut out = self.build_filter_list(None);
        if !out.is_empty() {
            out.push(Filter::Separator {
                name: String::new(),
            });
        }
        out.push(Filter::Header {
            name: filter_fetch_hint(&self.config.lang).to_owned(),
        });
        Ok(out)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut guard) = self.auth.lock() {
            match (position, value) {
                (0, PrefValue::Text(email)) => {
                    guard.email = email;
                    guard.cached_token = None;
                    guard.token_expiry_ms = 0;
                }
                (1, PrefValue::Text(password)) => {
                    guard.password = password;
                    guard.cached_token = None;
                    guard.token_expiry_ms = 0;
                }
                _ => {}
            }
        }
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = substring_after(&manga.url, "/obra/")
            .split('/')
            .next()
            .unwrap_or("");
        let dto = self.fetch_manga(id).await?;
        let mut seen = HashSet::new();
        let mut chapters: Vec<SChapter> = dto
            .chapters
            .iter()
            .map(dto::ChapterSimpleDto::to_s_chapter)
            .filter(|chapter| seen.insert(chapter.url.clone()))
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        Ok(MangaUpdate {
            manga: dto.to_s_manga(&self.config.cdn_api_url, true),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| self.manga_url(m));
        let chapter_urls = chapters.iter().map(|c| Some(self.chapter_url(c))).collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = substring_after(&chapter.url, "/capitulo/");
        let response = self
            .send_authed(Request::get(format!(
                "{}/capitulos/{chapter_id}",
                self.config.api_url
            )))
            .await?;
        if response.code == 403 {
            let message = serde_json::from_slice::<ErrorDto>(&response.body)
                .map_or_else(|_| "Faça login".to_owned(), |err| err.message);
            return Err(SourceError::Other(message));
        }
        let response = response.success()?;
        let dto: ChapterDetailDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))?;
        Ok(dto.to_page_list(&self.config.cdn_url))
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
    fn manga_url_respects_keep_singular_quirk() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let manga = SManga {
            url: "/obra/15472".to_owned(),
            ..SManga::default()
        };

        let vegitoons = GreenShit::new(
            sites::site("vegitoons").unwrap(),
            net.clone(),
            Arc::clone(&clock),
        );
        assert_eq!(
            vegitoons.manga_url(&manga),
            "https://vegitoons.black/obra/15472"
        );

        let verdinha = GreenShit::new(sites::site("verdinha").unwrap(), net, clock);
        assert_eq!(
            verdinha.manga_url(&manga),
            "https://verdinha.wtf/obras/15472"
        );
    }

    #[test]
    fn absolute_url_accepts_http_and_https_only() {
        assert!(absolute_url("https://vegitoons.black/obra/1").is_some());
        assert!(absolute_url("http://vegitoons.black/obras/1").is_some());
        assert!(absolute_url("ftp://vegitoons.black/obra/1").is_none());
        assert!(absolute_url("love").is_none());
    }
}

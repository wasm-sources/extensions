mod date;
mod decrypt;
mod html;
mod markdown;
mod parse;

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
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::decrypt::extract_image_urls;
use crate::html::{doc_base_url, fallback_cover_urls, parse_selector, strip_domain};
use crate::parse::{
    FilterOption, apply_tusach_details, find_chapter_manga_link, parse_chapters_page,
    parse_details, parse_filter_tabs, parse_manga_grid, parse_manga_list, parse_medam_chapters,
    parse_medam_details, parse_medam_filter_list, parse_medam_popular, parse_popular,
    parse_search_json,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const LOGIN_NOTICE: &str = "đăng nhập</strong> để xem nội dung chương này";
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "Tên miền tự chọn";
const CUSTOM_URL_DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";
const SEARCH_FILTER_HINT: &str = "Bộ lọc sẽ bị bỏ qua khi tìm kiếm";
const LOAD_FILTERS_HINT: &str = "Tap 'Reset' to load filters";
const FILTER_ALL: &str = "Tất cả";
const PANOMIC_PASSCODE_COOKIE: &str =
    "a3_site_passcode_token=0d9678e234bc5f4234834a559f1c0157b3d933222d4b147ae2d6e1ac58a1dae0";

pub struct Koi {
    config: Site,
    info: SourceInfo,
    net: Net,
    base_url: Mutex<String>,
    filter_data: Mutex<Option<Vec<Vec<FilterOption>>>>,
}

impl Koi {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: config.custom_base_url,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        let base_url = Mutex::new(config.base_url.clone());
        Self {
            config,
            info,
            net,
            base_url,
            filter_data: Mutex::new(None),
        }
    }

    fn current_base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| self.config.base_url.clone(), |guard| guard.clone())
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.current_base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.current_base_url(), chapter.url)
    }

    fn prepare_request(&self, mut request: Request) -> Request {
        if self.config.has_quirk(Quirk::PanomicPasscode) {
            request
                .headers
                .push(("Cookie".to_owned(), PANOMIC_PASSCODE_COOKIE.to_owned()));
        }
        request
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        self.net.send(self.prepare_request(request)).await
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn without_novels(&self, mut page: MangasPage) -> MangasPage {
        if self.config.has_quirk(Quirk::ExcludeNovels) {
            let needle = format!("/{}/novel-", self.config.manga_path);
            page.mangas.retain(|m| !m.url.contains(&needle));
        }
        page
    }

    async fn get_filter_manga_list(
        &self,
        path: &str,
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let base_url = self.current_base_url();
        if self.config.has_quirk(Quirk::MeDamTruyenLayout) {
            let mut url = Url::parse(&format!("{base_url}{path}"))
                .map_err(|err| SourceError::Other(format!("invalid filter url: {err}")))?;
            url.query_pairs_mut()
                .append_pair("trang", &page.to_string());
            let (doc, base) = self.get_doc(url.into()).await?;
            return parse_medam_filter_list(&doc, &base);
        }
        let url = if page == 1 {
            format!("{base_url}{path}")
        } else {
            format!("{base_url}{}/page/{page}/", path.trim_end_matches('/'))
        };
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base, &self.config.manga_path)
    }

    async fn fetch_remaining_chapters(
        &self,
        mut chapters: Vec<SChapter>,
        first_base_url: String,
        mut next_url: Option<String>,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut visited = HashSet::new();
        visited.insert(first_base_url);

        while let Some(url) = next_url {
            if !visited.insert(url.clone()) {
                break;
            }
            let (page_chapters, next) = {
                let (doc, base) = self.get_doc(url).await?;
                parse_chapters_page(&doc, &base)?
            };
            chapters.extend(page_chapters);
            next_url = next;
        }

        let mut seen = HashSet::new();
        chapters.retain(|ch| seen.insert(ch.url.clone()));
        Ok(chapters)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_parsed = Url::parse(&self.current_base_url())
            .map_err(|err| SourceError::Other(format!("invalid base url: {err}")))?;
        if url.host_str() != base_parsed.host_str() {
            return Ok(None);
        }

        let medam = self.config.has_quirk(Quirk::MeDamTruyenLayout);
        if medam {
            let non_empty: Vec<&str> = url
                .path_segments()
                .map_or_default(|segs| segs.filter(|s| !s.is_empty()).collect());
            let is_chapter = non_empty.len() == 1
                && non_empty
                    .first()
                    .ok_or_else(|| SourceError::Other("invalid non_empty index".to_owned()))?
                    .to_lowercase()
                    .contains("-chap-");
            if non_empty.first().copied() != Some(self.config.manga_path.as_str()) && !is_chapter {
                return Ok(None);
            }
        }

        let first_segment = url.path_segments().and_then(|mut segs| segs.next());
        let manga_url = if first_segment == Some(self.config.manga_path.as_str()) {
            url.clone()
        } else {
            let (doc, base) = self.get_doc(url.to_string()).await?;
            let Some(found) = find_chapter_manga_link(
                &doc,
                &base,
                &self.config.chapter_manga_link_selector,
                medam,
            )?
            else {
                return Ok(None);
            };
            let Ok(parsed) = Url::parse(&found) else {
                return Ok(None);
            };
            if parsed.path_segments().and_then(|mut s| s.next())
                != Some(self.config.manga_path.as_str())
            {
                return Ok(None);
            }
            parsed
        };

        let second_segment = manga_url.path_segments().and_then(|mut segs| segs.nth(1));
        if second_segment.is_none_or(str::is_empty) {
            return Ok(None);
        }

        let manga = SManga {
            url: strip_domain(manga_url.as_str()),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }

    async fn load_filter_data(&self) -> Result<Vec<Vec<FilterOption>>, SourceError> {
        if let Ok(guard) = self.filter_data.lock()
            && let Some(data) = guard.as_ref()
        {
            return Ok(data.clone());
        }
        let (doc, base) = self
            .get_doc(format!("{}/", self.current_base_url()))
            .await?;
        let data = parse_filter_tabs(&doc, &base, &self.config.filter_tabs)?;
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(data)
    }

    fn cached_filter_data(&self) -> Option<Vec<Vec<FilterOption>>> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    async fn build_filters(&self) -> Vec<Filter> {
        let mut out = vec![Filter::Header {
            name: SEARCH_FILTER_HINT.to_owned(),
        }];
        let Some(tabs) = self.cached_filter_data() else {
            let _preload = self.load_filter_data().await;
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: LOAD_FILTERS_HINT.to_owned(),
            });
            return out;
        };
        for (idx, options) in tabs.into_iter().enumerate() {
            if options.is_empty() {
                continue;
            }
            let Some((name, _)) = self.config.filter_tabs.get(idx) else {
                continue;
            };
            let mut values = Vec::with_capacity(options.len() + 1);
            values.push(FILTER_ALL.to_owned());
            values.extend(options.into_iter().map(|opt| opt.name));
            out.push(Filter::Select {
                name: name.clone(),
                values,
                default: 0,
            });
        }
        out
    }

    async fn selected_filter_path(
        &self,
        filters: &[FilterChange],
    ) -> Result<Option<String>, SourceError> {
        if filters.is_empty() {
            return Ok(None);
        }
        let tabs = self.load_filter_data().await?;
        let non_empty: Vec<&Vec<FilterOption>> =
            tabs.iter().filter(|opts| !opts.is_empty()).collect();
        for change in filters {
            let Some(state) = change.select_state else {
                continue;
            };
            if state <= 0 || change.position == 0 {
                continue;
            }
            let Ok(tab_idx) = usize::try_from(change.position - 1) else {
                continue;
            };
            let opt_idx = usize::try_from(state).unwrap_or(0).saturating_sub(1);
            if let Some(opt) = non_empty.get(tab_idx).and_then(|opts| opts.get(opt_idx)) {
                return Ok(Some(opt.path.clone()));
            }
        }
        Ok(None)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        if !self.config.custom_base_url {
            return Vec::new();
        }
        let current = self.current_base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some(CUSTOM_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(self.config.base_url.clone()),
            dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
            dialog_message: Some(CUSTOM_URL_DIALOG_MESSAGE.to_owned()),
            text: None,
        }]
    }

    async fn wp_rest_page_list(&self, chapter_url: &str) -> Result<Vec<Page>, SourceError> {
        #[derive(serde::Deserialize)]
        struct ChapterPost {
            content: ChapterContent,
        }
        #[derive(serde::Deserialize)]
        struct ChapterContent {
            rendered: String,
            protected: bool,
        }
        let parsed = Url::parse(chapter_url)
            .map_err(|err| SourceError::Other(format!("invalid chapter url: {err}")))?;
        let slug = parsed
            .path_segments()
            .and_then(|mut segs| segs.rfind(|s| !s.is_empty()))
            .ok_or_else(|| SourceError::Other("missing chapter slug".to_owned()))?;
        let base_url = self.current_base_url();
        let mut api_url = Url::parse(&format!("{base_url}/wp-json/wp/v2/posts"))
            .map_err(|err| SourceError::Other(format!("invalid rest url: {err}")))?;
        api_url
            .query_pairs_mut()
            .append_pair("slug", slug)
            .append_pair("_fields", "content");
        let response = self
            .send(Request::get(api_url.to_string()))
            .await?
            .success()?;
        let posts: Vec<ChapterPost> = serde_json::from_str(&response.text())
            .map_err(|err| SourceError::Other(format!("chapter post json: {err}")))?;
        let post = posts
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("Không tìm thấy chương".to_owned()))?;
        if post.content.protected {
            return Err(SourceError::Other("Chương này yêu cầu mật khẩu".to_owned()));
        }
        let base_http = Url::parse(&base_url)
            .map_err(|err| SourceError::Other(format!("invalid base url: {err}")))?;
        let doc = Html::parse_fragment(&post.content.rendered);
        let img_sel = parse_selector("img")?;
        let mut pages = Vec::new();
        for img in doc.select(&img_sel) {
            let Some(src) = img.value().attr("src") else {
                continue;
            };
            let Ok(mut img_url) = parsed.join(src) else {
                continue;
            };
            if img_url.set_scheme(base_http.scheme()).is_err()
                || base_http
                    .host_str()
                    .is_some_and(|host| img_url.set_host(Some(host)).is_err())
            {
                continue;
            }
            let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            pages.push(Page {
                index,
                url: chapter_url.to_owned(),
                image_url: Some(img_url.into()),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn fetch_cover(&self, url: &str) -> Result<Fetched, SourceError> {
        let mut response = self.send(Request::get(url)).await?;
        if matches!(response.code, 401 | 404) {
            for fallback in fallback_cover_urls(url) {
                response = self.send(Request::get(fallback)).await?;
                if !matches!(response.code, 401 | 404) {
                    break;
                }
            }
        }
        Ok(response.success()?.into_fetched())
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn has_json_content_type(response: &Response) -> bool {
    response.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type") && value.contains("application/json")
    })
}

#[async_trait]
impl Source for Koi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let base_url = self.current_base_url();
        let page = if self.config.has_quirk(Quirk::MeDamTruyenLayout) {
            let (doc, base) = self.get_doc(format!("{base_url}/")).await?;
            parse_medam_popular(&doc, &base)?
        } else {
            let url = format!("{base_url}/{}/", self.config.popular_path);
            let (doc, base) = self.get_doc(url).await?;
            parse_popular(&doc, &base, &self.config.manga_path)?
        };
        Ok(self.without_novels(page))
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let result = if self.config.has_quirk(Quirk::MeDamTruyenLayout) {
            self.get_filter_manga_list("/truyen-moi-cap-nhat/", page)
                .await?
        } else {
            let base_url = self.current_base_url();
            let url = if page == 1 {
                format!("{base_url}/")
            } else {
                format!("{base_url}/page/{page}/")
            };
            let (doc, base) = self.get_doc(url).await?;
            parse_manga_grid(&doc, &base, &self.config.manga_path)?
        };
        Ok(self.without_novels(result))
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
        if !query.trim().is_empty() {
            let form_body: String = form_urlencoded::Serializer::new(String::new())
                .append_pair("action", "searchtax")
                .append_pair("keyword", query)
                .finish();
            let url = format!("{}/wp-admin/admin-ajax.php", self.current_base_url());
            let mut request = Request::post(url, form_body.into_bytes());
            request.headers.push((
                "Content-Type".to_owned(),
                "application/x-www-form-urlencoded".to_owned(),
            ));
            let response = self.send(request).await?.success()?;
            let result = if has_json_content_type(&response) {
                parse_search_json(&response.text(), &self.config.manga_path)?
            } else {
                let doc = Html::parse_document(&response.text());
                let base = doc_base_url(&doc, &response.url)?;
                parse_manga_list(&doc, &base, &self.config.manga_path)?
            };
            return Ok(self.without_novels(result));
        }

        if let Some(path) = self.selected_filter_path(filters).await? {
            let result = self.get_filter_manga_list(&path, page).await?;
            return Ok(self.without_novels(result));
        }
        self.latest(page).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters().await)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let medam = self.config.has_quirk(Quirk::MeDamTruyenLayout);
        let (mut details, first_base_url, first_chapters, next_url) = {
            let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
            let mut details = if medam {
                parse_medam_details(&doc, &base)?
            } else {
                parse_details(&doc, &base)?
            };
            if self.config.has_quirk(Quirk::WpRestPages) {
                apply_tusach_details(&doc, &mut details)?;
            }
            let (first_chapters, next_url) = if !fetch_chapters {
                (chapters, None)
            } else if medam {
                (parse_medam_chapters(&doc, &base)?, None)
            } else {
                parse_chapters_page(&doc, &base)?
            };
            (details, base.as_str().to_owned(), first_chapters, next_url)
        };
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapters = if fetch_chapters && !medam {
            self.fetch_remaining_chapters(first_chapters, first_base_url, next_url)
                .await?
        } else {
            first_chapters
        };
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
        let manga_url = manga.map(|m| self.manga_url(m));
        let chapter_urls = chapters
            .iter()
            .map(|ch| Some(self.chapter_url(ch)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = self.chapter_url(chapter);
        if self.config.has_quirk(Quirk::WpRestPages) {
            return self.wp_rest_page_list(&chapter_url).await;
        }
        let response = self.send(Request::get(&chapter_url)).await?.success()?;
        let html = response.text();
        if html.contains(LOGIN_NOTICE) {
            return Err(SourceError::Other(
                "Chương này cần đăng nhập vào tài khoản phù hợp bằng webview để xem".to_owned(),
            ));
        }
        let doc = Html::parse_document(&html);
        let base = doc_base_url(&doc, &response.url)?;
        let lock_sel = parse_selector("form.post-password-form")?;
        if doc.select(&lock_sel).next().is_some() {
            return Err(SourceError::Other("Chương này yêu cầu mật khẩu".to_owned()));
        }
        let images = extract_image_urls(&html, &doc, &base)?;
        let mut pages = Vec::with_capacity(images.len());
        for (idx, image_url) in images.into_iter().enumerate() {
            let index = i32::try_from(idx).unwrap_or(i32::MAX);
            pages.push(Page {
                index,
                url: chapter_url.clone(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let mut request = Request::get(url);
        if self.config.has_quirk(Quirk::MeDamTruyenLayout) && !page.url.is_empty() {
            request
                .headers
                .push(("Referer".to_owned(), page.url.clone()));
        }
        let fetched = self.send(request).await?.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_cover(url).await
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if self.config.custom_base_url
            && position == 0
            && let PrefValue::Text(raw) = value
        {
            let trimmed = raw.trim().trim_end_matches('/');
            let updated = if trimmed.is_empty() {
                self.config.base_url.clone()
            } else {
                trimmed.to_owned()
            };
            if let Ok(mut guard) = self.base_url.lock() {
                *guard = updated;
            }
        }
        Ok(self.build_preferences())
    }
}

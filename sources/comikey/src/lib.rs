mod parse;
mod reader;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, SortSelection, Source, SourceError, SourceInfo,
    WebView,
};
use ext_common::{Net, RateLimit, Request, Response};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use url::Url;

#[derive(Clone, Copy)]
pub struct Config {
    id: i64,
    lang: &'static str,
    base: &'static str,
}

const BASE: &str = "https://comikey.com";
pub const SOURCES: [Config; 5] = [
    Config {
        id: 2_769_857_481_066_602_061,
        lang: "en",
        base: BASE,
    },
    Config {
        id: 374_080_003_312_345_029,
        lang: "es",
        base: BASE,
    },
    Config {
        id: 1_684_620_622_390_751_911,
        lang: "id",
        base: BASE,
    },
    Config {
        id: 4_174_862_482_785_095_737,
        lang: "pt-BR",
        base: BASE,
    },
    Config {
        id: 4_923_846_262_931_005_728,
        lang: "pt-BR",
        base: "https://br.comikey.com",
    },
];

pub struct Comikey {
    info: SourceInfo,
    config: Config,
    net: Net,
    webview: Arc<dyn WebView>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    hide_locked: AtomicBool,
    limit: RateLimit,
    reader_lock: tokio::sync::Mutex<()>,
}

fn error(e: impl Into<String>) -> SourceError {
    SourceError::Other(e.into())
}

enum Fetch {
    Document,
    Xhr,
    Image,
}

impl Fetch {
    fn request(&self, base: &str, url: &str) -> Result<Request, SourceError> {
        let url = Url::parse(url).map_err(|e| SourceError::Other(e.to_string()))?;
        let request = Request::get(url.as_str());
        let request = match self {
            Self::Xhr => request.header("Accept","*/*").header("Priority","u=1, i"),
            Self::Document => request
                .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7")
                .header("Upgrade-Insecure-Requests", "1")
                .header("Priority", "u=0, i"),
            Self::Image => request
                .header("Accept", "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8")
                .header("Priority", "i"),
        };
        if url.scheme() != "https" {
            return Ok(request);
        }
        let site = match url.host_str() {
            Some(host) if Some(host) == base.strip_prefix("https://") && url.port().is_none() => {
                "same-origin"
            }
            Some(host) if host == "comikey.com" || host.ends_with(".comikey.com") => "same-site",
            _ => "cross-site",
        };
        let request = request
            .header("Referer", format!("{base}/"))
            .header("Sec-Fetch-Site", site);
        Ok(match self {
            Self::Xhr => request
                .header("Origin", base)
                .header("Sec-Fetch-Dest", "empty")
                .header("Sec-Fetch-Mode", "cors"),
            Self::Document => request
                .header("Sec-Fetch-Dest", "document")
                .header("Sec-Fetch-Mode", "navigate")
                .header("Sec-Fetch-User", "?1"),
            Self::Image => {
                let request = request
                    .header("Sec-Fetch-Dest", "image")
                    .header("Sec-Fetch-Mode", "no-cors");
                if site == "cross-site" {
                    request.header("Sec-Fetch-Storage-Access", "active")
                } else {
                    request
                }
            }
        })
    }
}

const DEFAULT_SORT: SortSelection = SortSelection {
    index: 2,
    ascending: false,
};

impl Comikey {
    #[must_use]
    pub fn new(
        config: Config,
        net: Net,
        webview: Arc<dyn WebView>,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        let name = if config.base == BASE {
            "Comikey"
        } else {
            "Comikey Brasil"
        };
        Self {
            info: SourceInfo {
                id: config.id,
                name: name.into(),
                lang: config.lang.into(),
                display_name: format!("{name} ({})", config.lang.to_uppercase()),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(config.base.into()),
                home_url: Some(config.base.into()),
            },
            config,
            net,
            webview,
            now: Arc::new(now),
            hide_locked: AtomicBool::default(),
            limit: RateLimit::default(),
            reader_lock: tokio::sync::Mutex::new(()),
        }
    }

    async fn get(&self, url: &str, kind: Fetch) -> Result<Response, SourceError> {
        self.limit.wait(3, 1);
        self.net
            .send(kind.request(self.config.base, url)?)
            .await?
            .success()
    }

    fn localized<'a>(&self, en: &'a str, pt: &'a str) -> &'a str {
        if self.config.lang == "pt-BR" { pt } else { en }
    }

    fn types(&self) -> [&'static str; 7] {
        [
            self.localized("All", "Todos"),
            "Manga",
            "Webtoon",
            self.localized("New", "Novo"),
            self.localized("Complete", "Completo"),
            self.localized("Exclusive", "Exclusivo"),
            "Simulpub",
        ]
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}/comics/", self.config.base))
            .map_err(|e| error(e.to_string()))?;
        let mut params = url.query_pairs_mut();
        if page > 1 {
            params.append_pair("page", &page.to_string());
        }
        if query.encode_utf16().count() >= 2 {
            params.append_pair("q", query);
        }
        let sort = filters
            .iter()
            .rev()
            .find(|f| f.position == 2)
            .and_then(|f| f.sort_state)
            .unwrap_or(DEFAULT_SORT);
        let field = match sort.index {
            0 => "updated",
            1 => "name",
            2 => "views",
            3 => "chapters",
            _ => "",
        };
        let prefix = if sort.ascending { "" } else { "-" };
        params.append_pair("order", &format!("{prefix}{field}"));
        if let Some(index) = filters
            .iter()
            .rev()
            .find(|f| f.position == 3)
            .and_then(|f| f.select_state)
            .and_then(|i| usize::try_from(i).ok())
            && index > 0
            && let Some(kind) = self.types().get(index)
        {
            params.append_pair("filter", &kind.to_lowercase());
        }
        drop(params);
        Ok(url.as_str().replace('+', "%20"))
    }

    async fn list(&self, url: &str) -> Result<MangasPage, SourceError> {
        parse::list(&self.get(url, Fetch::Document).await?)
    }

    fn path(&self, url: &Url) -> Result<Option<String>, SourceError> {
        if url.host_str() != self.config.base.strip_prefix("https://") {
            return Err(error("Unsupported url"));
        }
        Ok(parse::segments(url).map(|(slug, id)| format!("/comics/{slug}/{id}")))
    }

    async fn by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(path) = self.path(url)? else {
            return Ok(None);
        };
        let response = self
            .get(&format!("{}{path}", self.config.base), Fetch::Document)
            .await?;
        Ok(Some(parse::details(&response, self.config.base)?.manga))
    }
}

#[async_trait]
impl Source for Comikey {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!(
            "{}/comics/?order=-views&page={page}",
            self.config.base
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!("{}/comics/?page={page}", self.config.base))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.list(&self.search_url(page, query, filters)?).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: self
                    .localized(
                        "Please use at least 2 characters when searching by title.",
                        "Use pelo menos 2 caracteres ao pesquisar por título.",
                    )
                    .into(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Sort {
                name: self.localized("Sort by", "Ordenar por").into(),
                values: [
                    self.localized("Last updated", "Última atualização"),
                    self.localized("Name", "Nome"),
                    self.localized("Popularity", "Popularidade"),
                    self.localized("Chapter count", "Capítulos"),
                ]
                .map(String::from)
                .into(),
                default: Some(DEFAULT_SORT),
            },
            Filter::Select {
                name: self.localized("Filter by", "Filtrar por").into(),
                values: self.types().map(String::from).into(),
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _: bool,
        requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .get(
                &format!("{}{}", self.config.base, manga.url),
                Fetch::Document,
            )
            .await?;
        let mut detail = parse::details(&response, self.config.base)?;
        detail.manga.initialized = true;
        let chapters = if requested {
            let location = Url::parse(&response.url).map_err(|e| error(e.to_string()))?;
            let (slug, id) = parse::segments(&location).ok_or(SourceError::NotFound)?;
            let url = parse::episodes_url(id, self.config.lang, detail.token.as_deref())?;
            let data = self.get(&url, Fetch::Xhr).await?;
            parse::chapters(
                &data.body,
                slug,
                self.config.lang,
                detail.webtoon,
                self.hide_locked.load(Ordering::Relaxed),
                (self.now)(),
            )?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: detail.manga,
            chapters,
            related: Some(detail.related),
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.config.base;
        Ok((
            manga.map(|m| format!("{base}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{base}{}", c.url)))
                .collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https") && matches!(self.path(&u), Ok(Some(_)))
        }))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let url = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        let manga = self.by_url(&url).await?.ok_or(SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let _guard = self.reader_lock.lock().await;
        reader::pages(
            self.webview.as_ref(),
            self.config.base,
            &chapter.url,
            (self.now)(),
        )
        .await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let image = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url, Fetch::Image).await?.into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some("hide_locked_chapters".into()),
            title: Some(
                self.localized("Hide locked chapters", "Ocultar capítulos bloqueados")
                    .into(),
            ),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked.load(Ordering::Relaxed)),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Bool(hide)) = (position, value) {
            self.hide_locked.store(hide, Ordering::Relaxed);
        }
        self.preferences().await
    }
}

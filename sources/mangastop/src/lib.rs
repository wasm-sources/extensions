#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{BuscaDto, LeitorDto, MangaListDto, ObraDto, PostIdDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangastop.net";
const SITE_HOST: &str = "mangastop.net";
const SOURCE_ID: i64 = 924_359_643_993_288_771;
const PER_PAGE: &str = "24";
const DEFAULT_SORT: &str = "mais-populares";
const SORT_POSITION: i32 = 1;
const TYPE_POSITION: i32 = 2;
const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Populares", DEFAULT_SORT),
    ("Recentes", "recentes"),
    ("Mais favoritadas", "mais-favoritadas"),
];
const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Mangá", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
    ("Comic", "Comic"),
    ("Pornhwa", "Pornhwa"),
];

pub struct Mangastop {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
}

impl Mangastop {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga Stop".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga Stop ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if !matches!(self.net, Net::Tape(_)) {
            self.rate.wait(2, 1);
        }
        self.net.send(request).await?.success()
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &Url) -> Result<T, SourceError> {
        let response = self.send(Request::get(url.as_str())).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_list(
        &self,
        endpoint: &str,
        page: i32,
        type_value: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut query = vec![
            ("pagina", page.to_string()),
            ("por_pagina", PER_PAGE.to_owned()),
        ];
        if !type_value.is_empty() {
            query.push(("tipo", type_value.to_owned()));
        }
        let url = api_url(&[endpoint], &query)?;
        let list: MangaListDto = self.get_json(&url).await?;
        Ok(list.into_page())
    }

    async fn busca(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let url = api_url(
            &["busca"],
            &[
                ("q", query.to_owned()),
                ("tipo", "obras".to_owned()),
                ("pagina", page.to_string()),
                ("por_pagina", PER_PAGE.to_owned()),
            ],
        )?;
        let result: BuscaDto = self.get_json(&url).await?;
        Ok(result.into_page())
    }

    async fn fetch_obra(&self, id: &str) -> Result<ObraDto, SourceError> {
        self.get_json(&api_url(&["obra", id], &[])?).await
    }

    async fn fetch_leitor(&self, id: &str) -> Result<LeitorDto, SourceError> {
        self.get_json(&api_url(&["leitor", id], &[])?).await
    }

    async fn resolve_id(&self, path: &str) -> Result<Option<String>, SourceError> {
        if is_id(path) {
            return Ok(Some(path.to_owned()));
        }
        let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
        let (kind, slug) = match segments.as_slice() {
            [first, id, ..] if matches!(*first, "obra" | "leitor") => {
                return Ok(id.parse::<i64>().ok().map(|id| id.to_string()));
            }
            [first, slug, ..] if *first == "manga" => ("manga", *slug),
            [slug] if !slug.is_empty() => ("posts", *slug),
            _ => return Ok(None),
        };
        let url = site_url(
            &["wp-json", "wp", "v2", kind],
            &[("slug", slug.to_owned()), ("_fields", "id".to_owned())],
        )?;
        let posts: Vec<PostIdDto> = self.get_json(&url).await?;
        Ok(posts.first().map(|post| post.id.to_string()))
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str().map(strip_www) != Some(SITE_HOST) {
            return Ok(None);
        }
        let Some(id) = self.resolve_id(url.path()).await? else {
            return Ok(None);
        };
        let first = url
            .path_segments()
            .and_then(|mut segments| segments.next())
            .unwrap_or_default();
        let manga_id = match first {
            "obra" | "manga" => id,
            _ => self.fetch_leitor(&id).await?.manga_id.to_string(),
        };
        Ok(Some(self.fetch_obra(&manga_id).await?.to_smanga()))
    }

    async fn mangas_by_url(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let mangas = self.manga_by_url(url).await?.into_iter().collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }
}

fn strip_www(host: &str) -> &str {
    host.strip_prefix("www.").unwrap_or(host)
}

fn site_url(path: &[&str], query: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
        .extend(path);
    if !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));
        if let Some(encoded) = url.query().map(|query| query.replace('+', "%20")) {
            url.set_query(Some(&encoded));
        }
    }
    Ok(url)
}

fn api_url(segments: &[&str], query: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut path = vec!["wp-json", "mangastop", "v1"];
    path.extend_from_slice(segments);
    site_url(&path, query)
}

fn is_id(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|character| character.is_ascii_digit())
}

fn known_id(manga: &SManga) -> Option<String> {
    if is_id(&manga.url) {
        return Some(manga.url.clone());
    }
    manga
        .memo
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn manga_url(manga: &SManga) -> String {
    known_id(manga).map_or_else(
        || format!("{BASE_URL}{}", manga.url),
        |id| format!("{BASE_URL}/obra/{id}"),
    )
}

fn chapter_url(chapter: &SChapter) -> String {
    if is_id(&chapter.url) {
        format!("{BASE_URL}/leitor/{}", chapter.url)
    } else {
        format!("{BASE_URL}{}", chapter.url)
    }
}

fn site_link(query: &str) -> Option<Url> {
    let query = query.trim();
    let candidate = if query.starts_with('/') {
        format!("{BASE_URL}{query}")
    } else if query.starts_with(&format!("{SITE_HOST}/"))
        || query.starts_with(&format!("www.{SITE_HOST}/"))
    {
        format!("https://{query}")
    } else {
        query.to_owned()
    };
    Url::parse(&candidate)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn select_state(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn select_value(
    filters: &[FilterChange],
    position: i32,
    options: &[(&'static str, &'static str)],
    default: &'static str,
) -> &'static str {
    select_state(filters, position)
        .and_then(|state| options.get(state))
        .map_or(default, |(_, value)| value)
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Os filtros não se aplicam à busca por texto".to_owned(),
        },
        select_filter("Ordenar por", SORT_OPTIONS),
        select_filter("Tipo", TYPE_OPTIONS),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Toque em 'Redefinir' para carregar os filtros".to_owned(),
        },
    ]
}

#[async_trait]
impl Source for Mangastop {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list("mais-populares", page, "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list("recentes", page, "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = site_link(query) {
            return self.mangas_by_url(&url).await;
        }
        if !query.trim().is_empty() {
            return self.busca(page, query.trim()).await;
        }
        let type_value = select_value(filters, TYPE_POSITION, TYPE_OPTIONS, "");
        let sort = select_value(filters, SORT_POSITION, SORT_OPTIONS, DEFAULT_SORT);
        self.fetch_list(sort, page, type_value).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = match known_id(&manga) {
            Some(id) => id,
            None => self
                .resolve_id(&manga.url)
                .await?
                .ok_or_else(|| SourceError::Other("Obra não encontrada".to_owned()))?,
        };
        let obra = self.fetch_obra(&id).await?;
        Ok(MangaUpdate {
            manga: obra.to_smanga(),
            chapters: obra.to_chapters(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = self
            .resolve_id(&chapter.url)
            .await?
            .ok_or_else(|| SourceError::Other("Capítulo não encontrado".to_owned()))?;
        let leitor = self.fetch_leitor(&id).await?;
        Ok(leitor
            .imagens
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.url),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_urls_keep_the_site_parameter_order() {
        let url = api_url(
            &["busca"],
            &[
                ("q", "one piece".to_owned()),
                ("tipo", "obras".to_owned()),
                ("pagina", "2".to_owned()),
                ("por_pagina", PER_PAGE.to_owned()),
            ],
        )
        .map(|url| url.to_string())
        .ok();
        assert_eq!(
            url.as_deref(),
            Some(
                "https://mangastop.net/wp-json/mangastop/v1/busca?q=one%20piece&tipo=obras&pagina=2&por_pagina=24"
            )
        );
    }

    #[test]
    fn site_links_are_recognised_with_or_without_scheme() {
        assert!(site_link("mangastop.net/obra/12").is_some());
        assert!(site_link("/manga/some-slug/").is_some());
        assert!(site_link("love").is_none());
    }
}

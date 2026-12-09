mod dto;
mod filters;
mod prefs;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    BookIndexDto, ChallengeDto, DetailsDto, DetailsRenderOpts, GenreDto, GroupSearchDto,
    IntegrityDto, MetadataDto, SearchDto, SourcesDto, StaffSearchDto, TagDto,
};
use crate::filters::{OrderedObject, build_filter_list, build_search_params};
use crate::prefs::Prefs;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kagane.moe";
const API_URL: &str = "https://kagane.moe/api/v2";

pub const IDS: &[(&str, i64)] = &[
    ("en", 4_024_736_764_982_024_684),
    ("ja", 1_157_710_231_944_574_609),
    ("ko", 1_720_654_391_539_317_254),
    ("zh", 538_178_062_602_483_073),
    ("es", 6_291_099_060_619_088_371),
    ("es-419", 3_249_170_492_103_400_191),
    ("fr", 6_053_574_930_456_302_165),
    ("de", 253_007_717_341_293_260),
    ("pt", 3_281_832_279_225_761_326),
    ("pt-BR", 8_929_946_374_100_381_402),
    ("ru", 8_751_507_648_303_673_848),
    ("it", 1_471_532_184_931_679_941),
    ("id", 7_702_420_917_357_144_001),
    ("vi", 8_791_972_639_916_297_003),
    ("th", 2_006_734_767_320_263_070),
    ("pl", 1_008_382_500_205_235_233),
    ("hi", 9_016_992_318_016_575_502),
    ("ar", 7_861_921_616_625_741_963),
];

struct IntegrityState {
    token: String,
    exp_ms: i64,
}

pub struct Kagane {
    info: SourceInfo,
    net: Net,
    clock: Clock,
    prefs: RwLock<Prefs>,
    meta: RwLock<Option<MetadataDto>>,
    integrity: RwLock<IntegrityState>,
}

impl Kagane {
    #[must_use]
    pub fn new(lang: &str, net: Net, clock: Clock) -> Self {
        let id = IDS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(0, |(_, id)| *id);
        Self {
            info: SourceInfo {
                id,
                name: "Kagane".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Kagane ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            clock,
            prefs: RwLock::new(Prefs::default()),
            meta: RwLock::new(None),
            integrity: RwLock::new(IntegrityState {
                token: String::new(),
                exp_ms: i64::MIN,
            }),
        }
    }

    fn read_prefs(&self) -> Prefs {
        self.prefs.read().map_or_default(|guard| guard.clone())
    }

    fn read_meta(&self) -> Option<MetadataDto> {
        self.meta.read().ok().and_then(|guard| guard.clone())
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request {
                method: "GET".to_owned(),
                url,
                headers: Vec::new(),
                body: None,
            })
            .await?;
        if response.code >= 400 {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn post_json<T: DeserializeOwned>(
        &self,
        url: String,
        body: Vec<u8>,
        extra_headers: Vec<(String, String)>,
    ) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request {
                method: "POST".to_owned(),
                url,
                headers: extra_headers,
                body: Some(body),
            })
            .await?;
        if response.code >= 400 {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self
            .net
            .send(Request {
                method: "GET".to_owned(),
                url: url.to_owned(),
                headers: vec![("Origin".to_owned(), BASE_URL.to_owned())],
                body: None,
            })
            .await?;
        if response.code >= 400 {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let content_type = response
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map_or_else(|| "application/octet-stream".to_owned(), |(_, v)| v.clone());
        Ok(Fetched {
            content_type,
            body: response.body,
        })
    }

    async fn ensure_metadata(&self) -> Option<MetadataDto> {
        if let Some(meta) = self.read_meta() {
            return Some(meta);
        }
        let genres = self
            .get_json::<Vec<GenreDto>>(format!("{API_URL}/genres/list"))
            .await
            .ok()?;
        let tags = self
            .get_json::<Vec<TagDto>>(format!("{API_URL}/tags/list"))
            .await
            .ok()?;
        let sources_body = b"{\"source_types\":null}".to_vec();
        let sources = self
            .post_json::<SourcesDto>(format!("{API_URL}/sources/list"), sources_body, Vec::new())
            .await
            .ok()?;
        let meta = MetadataDto {
            genres: genres.into_iter().map(|g| (g.id, g.genre_name)).collect(),
            tags: tags
                .into_iter()
                .map(|t| (t.tag_name.to_lowercase(), t.id))
                .collect(),
            sources: sources.sources,
        };
        if let Ok(mut guard) = self.meta.write() {
            *guard = Some(meta.clone());
        }
        Some(meta)
    }

    async fn search_internal(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        default_sort: Option<(usize, bool)>,
    ) -> Result<MangasPage, SourceError> {
        let prefs = self.read_prefs();
        let meta = self.read_meta();
        let mut params = build_search_params(
            &self.info.lang,
            query,
            filters,
            &prefs,
            meta.as_ref(),
            default_sort,
        )?;

        self.resolve_member_filter(&params.staff_query, "staff", &mut params.body, true)
            .await?;
        self.resolve_member_filter(&params.group_query, "groups", &mut params.body, false)
            .await?;

        let body = serde_json::to_vec(&params.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;

        let mut url = Url::parse(&format!("{API_URL}/search/series"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &(page - 1).to_string());
            pairs.append_pair("size", "35");
            if !params.sort_param.is_empty() {
                pairs.append_pair("sort", &params.sort_param);
            }
        }

        let dto: SearchDto = self.post_json(url.to_string(), body, Vec::new()).await?;
        let sources: HashMap<String, String> =
            meta.as_ref().map_or_default(MetadataDto::source_map);
        let mangas = dto
            .content
            .iter()
            .map(|book| book.to_smanga(API_URL, prefs.show_source(), &sources, prefs.clean_title))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: !dto.last,
        })
    }

    async fn resolve_member_filter(
        &self,
        input: &str,
        key: &str,
        body: &mut OrderedObject,
        is_staff: bool,
    ) -> Result<(), SourceError> {
        if input.trim().is_empty() {
            return Ok(());
        }
        let mut include = Vec::new();
        let mut exclude = Vec::new();
        for entry in input.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (is_exclude, name) = if let Some(rest) = entry.strip_prefix('-') {
                (true, rest.trim())
            } else {
                (false, entry)
            };
            if name.is_empty() {
                continue;
            }
            let ids = if is_staff {
                self.search_staff(name).await?
            } else {
                self.search_groups(name).await?
            };
            for id in ids {
                if is_exclude {
                    if !exclude.contains(&id) {
                        exclude.push(id);
                    }
                } else if !include.contains(&id) {
                    include.push(id);
                }
            }
        }
        if !include.is_empty() || !exclude.is_empty() {
            let mut obj = Map::new();
            obj.insert(
                "values".to_owned(),
                Value::Array(include.into_iter().map(Value::from).collect()),
            );
            if !exclude.is_empty() {
                obj.insert(
                    "exclude".to_owned(),
                    Value::Array(exclude.into_iter().map(Value::from).collect()),
                );
            }
            body.insert(key, Value::Object(obj));
        }
        Ok(())
    }

    async fn search_staff(&self, name: &str) -> Result<Vec<String>, SourceError> {
        let mut req_body = Map::new();
        req_body.insert("name".to_owned(), Value::from(name));
        let bytes = serde_json::to_vec(&Value::Object(req_body))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let dto: StaffSearchDto = self
            .post_json(format!("{API_URL}/search/staff"), bytes, Vec::new())
            .await?;
        Ok(dto
            .content
            .into_iter()
            .filter(|s| {
                s.name.eq_ignore_ascii_case(name)
                    || s.native_name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                    || s.alternate_names
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(name))
            })
            .map(|s| s.staff_id)
            .collect())
    }

    async fn search_groups(&self, name: &str) -> Result<Vec<String>, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/groups/search"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("q", name)
            .append_pair("limit", "8");
        let dto: GroupSearchDto = self.get_json(url.to_string()).await?;
        Ok(dto
            .items
            .into_iter()
            .filter(|g| g.title.eq_ignore_ascii_case(name))
            .map(|g| g.group_id)
            .collect())
    }

    async fn get_integrity_token(&self) -> Result<String, SourceError> {
        let now_ms = (self.clock)();
        if let Ok(guard) = self.integrity.read()
            && guard.exp_ms >= now_ms
            && !guard.token.is_empty()
        {
            return Ok(guard.token.clone());
        }
        let dto: IntegrityDto = self
            .post_json(
                format!("{BASE_URL}/api/integrity"),
                b"\"\"".to_vec(),
                Vec::new(),
            )
            .await?;
        let token = dto.token.clone();
        if let Ok(mut guard) = self.integrity.write() {
            guard.token = dto.token;
            guard.exp_ms = dto.exp.saturating_mul(1000);
        }
        Ok(token)
    }

    async fn get_challenge(&self, chapter_id: &str) -> Result<ChallengeDto, SourceError> {
        let token = self.get_integrity_token().await?;
        let url = format!("{API_URL}/books/{chapter_id}?intent=Read");
        let headers = vec![("x-integrity-token".to_owned(), token)];
        self.post_json(url, Vec::new(), headers).await
    }

    fn manga_url(manga: &SManga) -> String {
        let slug = memo_string(&manga.memo, "slug");
        let segment = match slug {
            Some(s) => format!("{s}-{}", manga.url),
            None => manga.url.clone(),
        };
        format!("{BASE_URL}/series/{segment}")
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let slug = memo_string(&chapter.memo, "seriesSlug");
        let parts: Vec<&str> = chapter.url.split('/').collect();
        match slug {
            Some(s) if parts.len() == 5 => {
                format!(
                    "{BASE_URL}/series/{s}-{}/reader/{}",
                    take_last_36(parts[2]),
                    parts[4]
                )
            }
            _ => format!("{BASE_URL}{}", chapter.url),
        }
    }
}

fn memo_string(memo: &Map<String, Value>, key: &str) -> Option<String> {
    memo.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn take_last_36(s: &str) -> &str {
    let len = s.len();
    if len <= 36 {
        s
    } else {
        s.get(len - 36..).unwrap_or(s)
    }
}

fn use_source_chapter_number(format: Option<&str>) -> bool {
    matches!(
        format,
        Some("Dark Horse Comics" | "Flame Comics" | "MangaDex" | "Square Enix Manga")
    )
}

#[async_trait]
impl Source for Kagane {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_internal(page, "", &[], Some((1, false))).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_internal(page, "", &[], Some((6, false))).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_internal(page, query, filters, None).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let prefs = self.read_prefs();
        let meta = self.read_meta();
        Ok(build_filter_list(&self.info.lang, &prefs, meta.as_ref()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series_id = manga.url.clone();
        let prefs = self.read_prefs();
        let updated_manga = if fetch_details {
            let dto: DetailsDto = self
                .get_json(format!("{API_URL}/series/{series_id}"))
                .await?;
            let meta = self.ensure_metadata().await;
            let source_map = meta.as_ref().map(MetadataDto::source_map);
            let source_name = dto
                .source_id
                .as_deref()
                .and_then(|id| source_map.as_ref().and_then(|m| m.get(id)))
                .map(String::as_str);
            let opts = DetailsRenderOpts {
                api_url: API_URL,
                source_name,
                base_url: BASE_URL,
                show_edition: prefs.show_edition(),
                show_source: prefs.show_source(),
                show_details: prefs.show_details,
                clean_title: prefs.clean_title,
            };
            let mut smanga = dto.to_smanga(&opts);
            let mut memo = Map::new();
            if let Some(tid) = dto.tracker_id.as_deref().filter(|s| !s.is_empty()) {
                memo.insert("trackerId".to_owned(), Value::from(tid));
            }
            memo.insert(
                "format".to_owned(),
                Value::from(dto.format.as_deref().unwrap_or("")),
            );
            if let Some(slug) = dto.slug.as_deref().filter(|s| !s.trim().is_empty()) {
                memo.insert("slug".to_owned(), Value::from(slug));
            }
            smanga.memo = memo;
            smanga
        } else {
            manga
        };

        let updated_chapters = if fetch_chapters {
            let index: BookIndexDto = self
                .get_json(format!(
                    "{API_URL}/series/{series_id}/books/index?fields=List"
                ))
                .await?;
            let mut books = index.to_books()?;
            books.sort_by(|a, b| b.number.total_cmp(&a.number));
            let format = memo_string(&updated_manga.memo, "format").or_else(|| {
                updated_manga
                    .genre
                    .as_deref()
                    .and_then(|g| g.split(", ").next())
                    .map(str::to_owned)
            });
            let use_num = use_source_chapter_number(format.as_deref());
            let slug = memo_string(&updated_manga.memo, "slug");
            books
                .iter()
                .map(|book| {
                    book.to_schapter(
                        &series_id,
                        slug.as_deref(),
                        use_num,
                        &prefs.chapter_title_mode,
                    )
                })
                .collect()
        } else {
            chapters
        };

        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.url.contains(';') {
            return Err(SourceError::Other(
                "Outdated chapter URL. Please refresh the chapter list".to_owned(),
            ));
        }
        let full_url = format!("{BASE_URL}{}", chapter.url);
        let parsed =
            Url::parse(&full_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let last_seg = parsed
            .path_segments()
            .and_then(Iterator::last)
            .unwrap_or_default();
        let chapter_id = take_last_36(last_seg);
        let challenge = self.get_challenge(chapter_id).await?;
        let prefs = self.read_prefs();
        let quality = if prefs.data_saver {
            "datasaver"
        } else {
            "original"
        };
        let pages = challenge.manifest.map_or_default(|m| m.pages);
        let mut out = Vec::with_capacity(pages.len());
        for page in pages {
            let ext = page.ext.as_deref().unwrap_or("jxl");
            let mut url = Url::parse(&format!(
                "{}/api/v2/books/page/{quality}/{chapter_id}/{}.{ext}",
                challenge.cache_url, page.page_id
            ))
            .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut()
                .append_pair("token", &challenge.access_token);
            let url_str = url.to_string();
            out.push(Page {
                index: page.page_no,
                url: url_str.clone(),
                image_url: Some(url_str),
            });
        }
        Ok(out)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        Ok(page.image_url.clone().unwrap_or_else(|| page.url.clone()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_bytes(&url).await?;
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_bytes(url).await
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self.read_prefs();
        let genres: BTreeMap<String, String> =
            self.read_meta().map_or_default(|m| m.genre_pref_map());
        Ok(prefs.to_preferences(&genres))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut guard) = self.prefs.write() {
            guard.apply_position(position, value);
        }
        self.preferences().await
    }
}

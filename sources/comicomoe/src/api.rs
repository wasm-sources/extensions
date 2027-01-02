use ext_common::api::{Fetched, MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::{Net, Request, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;

use crate::dto::{
    AccessDto, AtsuDto, AuthorTitlesDto, ChapterInfoDto, ChapterListDto, DirectDto, MangaDto,
    MangaListDto, MetadataDto, OpenBody, ProviderDto, SessionDto,
};
use crate::{BASE_URL, CHAPTER_PAGE_SIZE, Comicomoe, MAX_RESULTS, PAGE_SIZE, SESSION_CACHE_SIZE};

const EXPIRED_SESSION_RETRIES: usize = 2;
const EXPIRED_STATUS: u16 = 410;
const XHR_HEADER: &str = "X-Requested-With";
const XHR_VALUE: &str = "XMLHttpRequest";

#[derive(Default)]
pub struct Query(Vec<(String, String)>);

impl Query {
    pub fn source() -> Self {
        let mut query = Self::default();
        query.push("source", "all");
        query
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "the value is converted to text and not kept"
    )]
    pub fn push(&mut self, key: &str, value: impl ToString) {
        self.0.push((key.to_owned(), value.to_string()));
    }

    pub fn set(&mut self, key: &str, value: impl ToString) {
        self.0.retain(|(name, _)| name != key);
        self.push(key, value);
    }
}

pub(crate) fn base_url() -> Result<Url, SourceError> {
    Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn site_path(segments: &[&str]) -> Result<String, SourceError> {
    let mut url = base_url()?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
        .extend(segments);
    Ok(url.to_string())
}

fn api_url(segments: &[&str], query: &Query) -> Result<Url, SourceError> {
    let mut url = base_url()?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
        .push("api")
        .extend(segments);
    if !query.0.is_empty() {
        url.query_pairs_mut().extend_pairs(
            query
                .0
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        );
        let encoded = url.query().map(|query| query.replace('+', "%20"));
        url.set_query(encoded.as_deref());
    }
    Ok(url)
}

fn manga_api(id: &str, rest: &[&str], query: &Query) -> Result<Url, SourceError> {
    let mut segments = vec!["manga", id];
    segments.extend_from_slice(rest);
    api_url(&segments, query)
}

fn parse_json<T: DeserializeOwned>(body: &[u8]) -> Result<T, SourceError> {
    serde_json::from_slice(body)
        .map_err(|error| SourceError::Other(format!("invalid JSON: {error}")))
}

fn offset_for(page: i32) -> i64 {
    (i64::from(page) - 1) * PAGE_SIZE
}

fn path_segments(url: &Url) -> Vec<&str> {
    url.path_segments().map_or_else(Vec::new, Iterator::collect)
}

fn is_site(url: &Url) -> Result<bool, SourceError> {
    Ok(url.host_str() == base_url()?.host_str())
}

fn without_fragment(url: &Url) -> Url {
    let mut plain = url.clone();
    plain.set_fragment(None);
    plain
}

fn fragment_fields(url: &Url) -> Vec<String> {
    url.fragment().map_or_else(Vec::new, |fragment| {
        fragment.split('|').map(str::to_owned).collect()
    })
}

fn page_image_url(
    session: &SessionDto,
    chapter_id: &str,
    index: usize,
) -> Result<Url, SourceError> {
    let page = session
        .pages
        .get(index)
        .ok_or_else(|| SourceError::Other(format!("missing page {index}")))?;
    let mut url = base_url()?
        .join(page)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let drm: String = session
        .drm_data
        .get(index)
        .and_then(|data| data.as_deref())
        .map_or_default(|data| data.chars().filter(|c| !c.is_whitespace()).collect());
    let fragment = [chapter_id, session.reader_source_id.as_str(), drm.as_str()].join("|");
    url.set_fragment(Some(&fragment));
    Ok(url)
}

fn page_request_parts(url: &Url) -> Result<(String, usize), SourceError> {
    let segments = path_segments(url);
    let [.., session_id, index] = segments.as_slice() else {
        return Err(SourceError::Other("unexpected page url".to_owned()));
    };
    let index = index
        .parse::<usize>()
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(((*session_id).to_owned(), index))
}

impl Comicomoe {
    pub async fn send(&self, request: Request) -> Result<Response, SourceError> {
        self.send_raw(request).await?.success()
    }

    async fn send_raw(&self, request: Request) -> Result<Response, SourceError> {
        if !matches!(self.net, Net::Tape(_)) {
            self.rate.wait(3, 2);
        }
        self.net.send(request).await
    }

    async fn get_json<T: DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        let request = Request::get(url.as_str()).header(XHR_HEADER, XHR_VALUE);
        let response = self.send(request).await?;
        parse_json(&response.body)
    }

    fn push_content_ratings(&self, query: &mut Query) {
        for rating in self.selected_ratings() {
            query.push("contentRating", rating);
        }
    }

    pub async fn browse(&self, page: i32, mut query: Query) -> Result<MangasPage, SourceError> {
        let offset = offset_for(page);
        query.push("limit", PAGE_SIZE);
        query.push("offset", offset);
        let result: MangaListDto = self.get_json(api_url(&["manga"], &query)?).await?;
        let base = base_url()?;
        let has_next_page =
            offset + PAGE_SIZE < result.total && offset + 2 * PAGE_SIZE <= MAX_RESULTS;
        Ok(MangasPage {
            mangas: result
                .items
                .iter()
                .map(|manga| manga.to_smanga(&base, None))
                .collect(),
            has_next_page,
        })
    }

    pub async fn latest_page(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut query = Query::default();
        query.push("sort", "latest");
        query.push("language", &self.site_language);
        query.push("languages", &self.site_language);
        self.push_content_ratings(&mut query);
        query.push("limit", PAGE_SIZE);
        query.push("offset", offset_for(page));
        let mangas: Vec<MangaDto> = self
            .get_json(api_url(&["stats", "titles"], &query)?)
            .await?;
        let base = base_url()?;
        let has_next_page = i64::try_from(mangas.len()).is_ok_and(|len| len == PAGE_SIZE);
        Ok(MangasPage {
            mangas: mangas
                .iter()
                .map(|manga| manga.to_smanga(&base, None))
                .collect(),
            has_next_page,
        })
    }

    pub async fn search_by_url(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let segments = path_segments(url);
        if is_site(url)?
            && let ["author", author_id, ..] = segments.as_slice()
        {
            let author: AuthorTitlesDto = self
                .get_json(api_url(&["authors", author_id], &Query::default())?)
                .await?;
            let base = base_url()?;
            return Ok(MangasPage {
                mangas: author
                    .titles
                    .iter()
                    .map(|manga| manga.to_smanga(&base, None))
                    .collect(),
                has_next_page: false,
            });
        }
        let mangas = self.manga_by_url(url).await?.into_iter().collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if !is_site(url)? {
            return Ok(None);
        }
        let segments = path_segments(url);
        let manga_id = match segments.as_slice() {
            ["manga", id, ..] => (*id).to_owned(),
            ["reader", chapter_id, ..] => {
                let info: ChapterInfoDto = self
                    .get_json(api_url(&["chapters", chapter_id], &Query::default())?)
                    .await?;
                info.chapter.manga_id
            }
            _ => return Ok(None),
        };
        Ok(Some(self.manga_details(&manga_id).await?))
    }

    pub async fn manga_details(&self, id: &str) -> Result<SManga, SourceError> {
        let details: MangaDto = self
            .get_json(manga_api(id, &[], &Query::default())?)
            .await?;
        let meta_url = manga_api(id, &["metadata"], &Query::default())?;
        let meta_resp = self
            .send(Request::get(meta_url.as_str()).header(XHR_HEADER, XHR_VALUE))
            .await?;
        let metadata: Option<MetadataDto> = if meta_resp.code == 204 {
            None
        } else {
            Some(parse_json(&meta_resp.body)?)
        };
        Ok(SManga {
            initialized: true,
            ..details.to_smanga(&base_url()?, metadata.as_ref())
        })
    }

    pub async fn chapter_list(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let providers: Vec<ProviderDto> = self
            .get_json(manga_api(id, &["sources"], &Query::default())?)
            .await?;
        let mut chapters = Vec::new();
        for provider in providers
            .iter()
            .filter(|provider| provider.readable_chapter_count > 0)
        {
            chapters.extend(self.provider_chapters(id, provider).await?);
        }
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        Ok(chapters)
    }

    async fn provider_chapters(
        &self,
        id: &str,
        provider: &ProviderDto,
    ) -> Result<Vec<SChapter>, SourceError> {
        let first = self.chapter_page(id, provider, 0).await?;
        let total = first.total;
        let mut items = first.items;
        let mut offset = CHAPTER_PAGE_SIZE;
        while offset < total {
            items.extend(self.chapter_page(id, provider, offset).await?.items);
            offset += CHAPTER_PAGE_SIZE;
        }
        Ok(items
            .iter()
            .map(|chapter| chapter.to_schapter(&provider.name))
            .collect())
    }

    async fn chapter_page(
        &self,
        id: &str,
        provider: &ProviderDto,
        offset: i64,
    ) -> Result<ChapterListDto, SourceError> {
        let mut query = Query::default();
        query.push("source", &provider.source_id);
        query.push("language", &self.site_language);
        query.push("limit", CHAPTER_PAGE_SIZE);
        query.push("offset", offset);
        self.get_json(manga_api(id, &["chapters"], &query)?).await
    }

    pub async fn load_pages(&self, chapter_id: &str) -> Result<Vec<Page>, SourceError> {
        let token = self.access_token(chapter_id).await?;
        let session = match self.open_session(chapter_id, &token, None).await {
            Ok(session) => session,
            Err(error @ SourceError::Http { .. }) => {
                if let Some(pages) = self.atsu_page_list(chapter_id, &token).await? {
                    return Ok(pages);
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let mut pages = Vec::with_capacity(session.pages.len());
        for index in 0..session.pages.len() {
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page_image_url(&session, chapter_id, index)?.to_string()),
                music_key: None,
            });
        }
        self.cache_session(chapter_id, session);
        Ok(pages)
    }

    async fn atsu_page_list(
        &self,
        chapter_id: &str,
        token: &str,
    ) -> Result<Option<Vec<Page>>, SourceError> {
        let mut query = Query::default();
        query.push("d", token);
        let url = api_url(&["reader", "chapters", chapter_id, "open"], &query)?;
        let body = serialize_body(&OpenBody {
            proxy_method: "direct",
            reader_source_id: None,
        })?;
        let request = Request::post(url.as_str(), body)
            .header("Content-Type", "application/json")
            .header(XHR_HEADER, XHR_VALUE);
        let response = match self.send(request).await {
            Ok(response) => response,
            Err(SourceError::Http { .. }) => return Ok(None),
            Err(SourceError::Other(msg)) if msg.starts_with("tape:") => return Ok(None),
            Err(error) => return Err(error),
        };
        let direct: DirectDto = parse_json(&response.body)?;
        let Some(source) = direct
            .browser_sources
            .into_iter()
            .find(|item| item.reader_source_id == "atsu")
        else {
            return Ok(None);
        };
        let Some((atsu_manga_id, atsu_chapter_id)) = source.external_chapter_id.split_once(':')
        else {
            return Ok(None);
        };
        let mut atsu_url = Url::parse("https://atsu.moe/api/read/chapter")
            .map_err(|error| SourceError::Other(format!("invalid atsu url: {error}")))?;
        atsu_url
            .query_pairs_mut()
            .append_pair("mangaId", atsu_manga_id)
            .append_pair("chapterId", atsu_chapter_id);
        let atsu: AtsuDto = self.get_json(atsu_url).await?;
        let cdn = Url::parse("https://cdn.atsu.moe/static/")
            .map_err(|error| SourceError::Other(format!("invalid atsu cdn: {error}")))?;
        let mut items = atsu.read_chapter.pages;
        items.sort_by_key(|page| page.number);
        let pages = items
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: cdn.join(&page.image).ok().map(Into::into),
                music_key: None,
            })
            .collect();
        Ok(Some(pages))
    }

    async fn access_token(&self, chapter_id: &str) -> Result<String, SourceError> {
        let access: AccessDto = self
            .get_json(api_url(
                &["reader", "access", chapter_id],
                &Query::default(),
            )?)
            .await?;
        Ok(access.token)
    }

    async fn open_session(
        &self,
        chapter_id: &str,
        token: &str,
        reader_source: Option<&str>,
    ) -> Result<SessionDto, SourceError> {
        let mut query = Query::default();
        query.push("d", token);
        let url = api_url(&["reader", "chapters", chapter_id, "open"], &query)?;
        let body = serialize_body(&OpenBody {
            proxy_method: "all",
            reader_source_id: reader_source,
        })?;
        let request = Request::post(url.as_str(), body)
            .header("Content-Type", "application/json")
            .header(XHR_HEADER, XHR_VALUE);
        let response = self.send(request).await?;
        parse_json(&response.body)
    }

    fn cached_session(&self, chapter_id: &str) -> Option<SessionDto> {
        let sessions = self.sessions.lock().ok()?;
        sessions
            .iter()
            .find(|(id, _)| id == chapter_id)
            .map(|(_, session)| session.clone())
    }

    fn cache_session(&self, chapter_id: &str, session: SessionDto) {
        let Ok(mut sessions) = self.sessions.lock() else {
            return;
        };
        sessions.retain(|(id, _)| id != chapter_id);
        sessions.push((chapter_id.to_owned(), session));
        if sessions.len() > SESSION_CACHE_SIZE {
            sessions.remove(0);
        }
    }

    async fn reopened_session(
        &self,
        chapter_id: &str,
        provider: &str,
        expired_session_id: &str,
    ) -> Result<SessionDto, SourceError> {
        if let Some(session) = self.cached_session(chapter_id).filter(|session| {
            session.session_id != expired_session_id && session.reader_source_id == provider
        }) {
            return Ok(session);
        }
        let token = self.access_token(chapter_id).await?;
        let session = self
            .open_session(chapter_id, &token, Some(provider))
            .await?;
        self.cache_session(chapter_id, session.clone());
        Ok(session)
    }

    pub async fn fetch_page(&self, image_url: &str) -> Result<Fetched, SourceError> {
        let mut target =
            Url::parse(image_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let fields = fragment_fields(&target);
        let (Some(chapter_id), Some(provider)) = (fields.first(), fields.get(1)) else {
            return Ok(self
                .send(Request::get(target.as_str()))
                .await?
                .into_fetched());
        };
        let (chapter_id, provider) = (chapter_id.clone(), provider.clone());
        let mut response = self
            .send_raw(Request::get(without_fragment(&target).as_str()))
            .await?;
        let mut retries = 0;
        while response.code == EXPIRED_STATUS && retries < EXPIRED_SESSION_RETRIES {
            retries += 1;
            let (session_id, index) = page_request_parts(&target)?;
            let session = self
                .reopened_session(&chapter_id, &provider, &session_id)
                .await?;
            target = page_image_url(&session, &chapter_id, index)?;
            response = self
                .send_raw(Request::get(without_fragment(&target).as_str()))
                .await?;
        }
        let response = response.success()?;
        let drm = fragment_fields(&target)
            .get(2)
            .filter(|data| !data.is_empty())
            .cloned();
        match drm {
            Some(drm) => Ok(Fetched {
                content_type: "image/jpeg".to_owned(),
                body: crate::descramble::unscramble(&response.body, &drm)?,
            }),
            None => Ok(response.into_fetched()),
        }
    }
}

fn serialize_body<T: Serialize>(body: &T) -> Result<Vec<u8>, SourceError> {
    serde_json::to_vec(body).map_err(|error| SourceError::Other(error.to_string()))
}

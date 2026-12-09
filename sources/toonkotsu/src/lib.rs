mod dto;
mod filters;
mod markdown;
mod nextjs;
mod preferences;
mod slice;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    BrowseDto, BrowseResultDto, ChapterDto, ChapterLikesDto, ChaptersDto, CoverDto, DescriptionDto,
    FilterTagDto, LdJsonDto, LdScriptDto, MangaPageDto, ReaderChapterDto, TagListDto, TagsDto,
};
use crate::filters::{build_filter_list, collect_filter_params};
use crate::markdown::MarkdownDescription;
use crate::nextjs::{RscDocument, extract_nextjs_response};
use crate::preferences::{ALL_UPLOADS, ONE_PER_CHAPTER, Settings};
use crate::slice::{is_sliced_svg, stitch_svg};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 3_504_033_188_132_514_684;
const SOURCE_NAME: &str = "Toonkotsu";
const SOURCE_LANG: &str = "en";
const BASE_URL: &str = "https://toonkotsu.com";

pub struct Toonkotsu {
    info: SourceInfo,
    settings: Settings,
    net: Net,
    tags: Mutex<Option<Vec<FilterTagDto>>>,
}

impl Toonkotsu {
    #[must_use]
    pub fn new(net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: SOURCE_LANG.to_owned(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{SOURCE_NAME} ({})", SOURCE_LANG.to_uppercase()),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self {
            info,
            settings: Settings::default(),
            net,
            tags: Mutex::new(None),
        }
    }

    async fn fetch_rsc(&self, url: &str) -> Result<Response, SourceError> {
        let rsc_url = append_rsc(url);
        self.net
            .send(Request::get(rsc_url).header("RSC", "1"))
            .await?
            .success()
    }

    async fn fetch_browse(&self, url: &str) -> Result<Option<BrowseResultDto>, SourceError> {
        let response = self.fetch_rsc(url).await?;
        let value = extract_nextjs_response(content_type(&response), &response.text(), &|el| {
            el.as_object()
                .is_some_and(|obj| obj.contains_key("filters") && obj.contains_key("result"))
        })?
        .ok_or_else(|| {
            SourceError::Other("The site didn't return its catalogue, try again".to_owned())
        })?;
        let dto: BrowseDto = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid browse payload: {error}")))?;
        Ok(dto.result)
    }

    async fn browse(
        &self,
        page: i32,
        mut params: Vec<(String, String)>,
    ) -> Result<MangasPage, SourceError> {
        self.apply_content_preferences(&mut params);
        if page > 1 {
            params.push(("page".to_owned(), (page - 1).to_string()));
        }
        let url = build_browse_url(&params)?;
        let result = if let Some(res) = self.fetch_browse(&url).await? {
            res
        } else {
            tokio::time::sleep(Duration::from_secs(8)).await;
            self.fetch_browse(&url).await?.ok_or_else(|| {
                SourceError::Other("The site is not answering right now, try again".to_owned())
            })?
        };
        let english = self.settings.english_covers();
        let mangas = result
            .items
            .iter()
            .map(|item| item.to_smanga(BASE_URL, english, None))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: result.has_next_page(),
        })
    }

    fn apply_content_preferences(&self, params: &mut Vec<(String, String)>) {
        let has_rating = params.iter().any(|(key, _)| key == "rating");
        if !self.settings.show_adult() && !has_rating {
            params.push(("rating".to_owned(), "safe,suggestive".to_owned()));
        }
        let blocked = self.settings.blocked_tags();
        if !blocked.is_empty() {
            let mut combined = Vec::new();
            let mut seen = HashSet::new();
            for existing in params
                .iter()
                .filter(|(key, _)| key == "without")
                .flat_map(|(_, val)| val.split(','))
            {
                if seen.insert(existing.to_owned()) {
                    combined.push(existing.to_owned());
                }
            }
            for tag in blocked {
                if seen.insert(tag.clone()) {
                    combined.push(tag);
                }
            }
            params.retain(|(key, _)| key != "without");
            params.push(("without".to_owned(), combined.join(",")));
        }
    }

    fn stored_id(manga: &SManga) -> &str {
        manga
            .memo
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(&manga.url)
    }

    async fn resolve_old_id(&self, path: &str) -> Result<String, SourceError> {
        let response = self
            .net
            .send(Request {
                method: "HEAD".to_owned(),
                url: format!("{BASE_URL}{path}"),
                ..Request::default()
            })
            .await?;
        let parsed = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid redirect url: {error}")))?;
        let segments: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() == Some("manga")
            && let Some(id) = segments.get(1).copied().filter(|id| !id.is_empty())
        {
            return Ok(id.to_owned());
        }
        Err(SourceError::Other(
            "This title is no longer on the site, migrate it".to_owned(),
        ))
    }

    async fn manga_id(&self, manga: &SManga) -> Result<String, SourceError> {
        let stored = Self::stored_id(manga);
        if stored.starts_with("/title/") {
            self.resolve_old_id(stored).await
        } else {
            Ok(stored.to_owned())
        }
    }

    async fn manga_details(&self, id: &str) -> Result<SManga, SourceError> {
        let response = self.fetch_rsc(&format!("{BASE_URL}/manga/{id}")).await?;
        let doc = RscDocument::parse(&response.text());
        let page_value = doc
            .find(&|el| {
                el.as_object().is_some_and(|obj| {
                    obj.contains_key("manga")
                        && obj.contains_key("collections")
                        && obj.contains_key("groups")
                })
            })
            .ok_or_else(|| {
                SourceError::Other("The site didn't return this title, try again".to_owned())
            })?;
        let page: MangaPageDto = serde_json::from_value(page_value)
            .map_err(|error| SourceError::Other(format!("invalid manga page payload: {error}")))?;
        let card = &page.manga;

        let synopsis: Option<DescriptionDto> = doc
            .find(&|el| {
                el.as_object()
                    .is_some_and(|obj| obj.len() == 1 && obj.contains_key("text"))
            })
            .and_then(|val| serde_json::from_value(val).ok());

        let tags: Option<TagListDto> = doc
            .find(&|el| {
                el.as_object()
                    .and_then(|obj| obj.get("tags"))
                    .and_then(Value::as_array)
                    .and_then(|items| items.first())
                    .and_then(Value::as_object)
                    .is_some_and(|first| first.contains_key("spoiler"))
            })
            .and_then(|val| serde_json::from_value(val).ok());

        let ld_json: Option<LdJsonDto> = doc
            .find(&|el| {
                el.as_object()
                    .and_then(|obj| obj.get("type"))
                    .and_then(Value::as_str)
                    == Some("application/ld+json")
            })
            .and_then(|val| serde_json::from_value::<LdScriptDto>(val).ok())
            .and_then(|script| serde_json::from_str::<LdJsonDto>(&script.content.json).ok());

        let trackers = doc.find(&|el| {
            el.as_object()
                .and_then(|obj| obj.get("data-links"))
                .and_then(Value::as_str)
                == Some("trackers")
        });

        let cover: Option<CoverDto> = doc
            .find(&|el| {
                el.as_object().is_some_and(|obj| {
                    obj.get("mangaId").and_then(Value::as_str) == Some(id)
                        && obj.get("editions").is_some_and(Value::is_object)
                })
            })
            .and_then(|val| serde_json::from_value(val).ok());

        let show_spoilers = self.settings.spoiler_tags();
        let mut manga = card.to_smanga(
            BASE_URL,
            self.settings.english_covers(),
            cover.as_ref().and_then(|item| item.editions.as_ref()),
        );

        let mut combined_genres = card.genres();
        if let Some(tag_list) = tags {
            for tag in tag_list.tags {
                if show_spoilers || !tag.spoiler {
                    combined_genres.push(tag.name);
                }
            }
        }
        let mut seen_genres = HashSet::new();
        let deduped_genres: Vec<String> = combined_genres
            .into_iter()
            .filter(|genre| seen_genres.insert(genre.to_lowercase()))
            .collect();
        manga.genre = (!deduped_genres.is_empty()).then(|| deduped_genres.join(", "));
        manga.description = build_manga_description(
            card,
            synopsis.as_ref().map(|item| item.text.as_str()),
            trackers.as_ref(),
            ld_json.as_ref(),
        );
        manga.initialized = true;
        Ok(manga)
    }

    async fn chapter_list(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(
                Request::get(format!("{BASE_URL}/api/chapters/{id}"))
                    .header("Referer", format!("{BASE_URL}/manga/{id}")),
            )
            .await?
            .success()?;
        let data: ChaptersDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid chapters json: {error}")))?;
        let hidden = self.settings.hidden_groups();
        let shown: Vec<&ChapterDto> = data
            .chapters
            .iter()
            .filter(|chapter| !hidden.iter().any(|group| chapter.is_from_group(group)))
            .collect();

        let mode = self.settings.chapter_list();
        if mode == ALL_UPLOADS {
            return Ok(shown
                .into_iter()
                .rev()
                .flat_map(|chapter| {
                    std::iter::once(chapter.to_schapter()).chain(chapter.other_uploads())
                })
                .collect());
        }

        let selected: Vec<&ChapterDto> = if mode == ONE_PER_CHAPTER {
            let preferred = self.settings.preferred_groups();
            let likes = self.fetch_chapter_likes(id).await;
            select_one_per_chapter(&shown, data.numbers_reset, &preferred, &likes)
        } else {
            shown
        };

        Ok(selected
            .into_iter()
            .rev()
            .map(ChapterDto::to_schapter)
            .collect())
    }

    async fn fetch_chapter_likes(&self, id: &str) -> HashMap<String, i32> {
        let Ok(response) = self
            .net
            .send(
                Request::get(format!("{BASE_URL}/api/chapter-likes/{id}"))
                    .header("Referer", format!("{BASE_URL}/manga/{id}")),
            )
            .await
        else {
            return HashMap::new();
        };
        if !(200..300).contains(&response.code) {
            return HashMap::new();
        }
        serde_json::from_slice::<ChapterLikesDto>(&response.body).map_or_default(|dto| dto.likes)
    }

    fn cached_tags(&self) -> Option<Vec<FilterTagDto>> {
        self.tags.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_tags(&self) -> Result<Vec<FilterTagDto>, SourceError> {
        if let Some(cached) = self.cached_tags() {
            return Ok(cached);
        }
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/api/tags")))
            .await?
            .success()?;
        let dto: TagsDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid tags json: {error}")))?;
        if let Ok(mut guard) = self.tags.lock() {
            *guard = Some(dto.tags.clone());
        }
        Ok(dto.tags)
    }

    async fn search_by_url(&self, url: &Url, page: i32) -> Result<Option<MangasPage>, SourceError> {
        if !is_site_url(url) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(first) = segments.first().copied() else {
            return Ok(None);
        };
        let Some(slug) = segments.get(1).copied().filter(|seg| !seg.is_empty()) else {
            return Ok(None);
        };
        let browse_params = match first {
            "tag" => Some(("tags", slug, "follows")),
            "tags" => Some(("btags", slug.split('-').next().unwrap_or(slug), "follows")),
            "author" => Some(("by", slug, "follows")),
            "group" => Some(("group", slug, "updated")),
            _ => None,
        };
        if let Some((param, value, sort)) = browse_params {
            return Ok(Some(
                self.browse(
                    page,
                    vec![
                        (param.to_owned(), value.to_owned()),
                        ("sort".to_owned(), sort.to_owned()),
                    ],
                )
                .await?,
            ));
        }
        let manga_id = match first {
            "manga" => slug.to_owned(),
            "read" => slug.split('~').next().unwrap_or(slug).to_owned(),
            "title" => self.resolve_old_id(&format!("/title/{slug}")).await?,
            _ => return Ok(None),
        };
        let manga = self.manga_details(&manga_id).await?;
        Ok(Some(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        }))
    }
}

fn select_one_per_chapter<'a>(
    shown: &[&'a ChapterDto],
    numbers_reset: bool,
    preferred: &[String],
    likes: &HashMap<String, i32>,
) -> Vec<&'a ChapterDto> {
    let mut keys: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<&'a ChapterDto>> = HashMap::new();
    for &chapter in shown {
        let key = chapter.key(numbers_reset);
        if !groups.contains_key(&key) {
            keys.push(key.clone());
        }
        groups.entry(key).or_default().push(chapter);
    }
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        if let Some(mut bucket) = groups.remove(&key) {
            bucket.sort_by(|a, b| {
                let rank_a = preferred
                    .iter()
                    .position(|name| a.is_from_group(name))
                    .unwrap_or(preferred.len());
                let rank_b = preferred
                    .iter()
                    .position(|name| b.is_from_group(name))
                    .unwrap_or(preferred.len());
                let likes_a = likes.get(&a.id).copied().unwrap_or(0);
                let likes_b = likes.get(&b.id).copied().unwrap_or(0);
                rank_a.cmp(&rank_b).then_with(|| likes_b.cmp(&likes_a))
            });
            if let Some(best) = bucket.first().copied() {
                out.push(best);
            }
        }
    }
    out
}

fn build_manga_description(
    card: &dto::MangaDto,
    synopsis: Option<&str>,
    trackers: Option<&Value>,
    ld_json: Option<&LdJsonDto>,
) -> Option<String> {
    let year_str = card.year.map(|year| year.to_string());
    let links = trackers.map_or_default(find_links);
    let mut alt_titles = Vec::new();
    if let Some(alt) = &card.alt_title {
        alt_titles.push(alt.clone());
    }
    if let Some(native) = &card.native {
        alt_titles.push(native.clone());
    }
    if let Some(ld) = ld_json {
        alt_titles.extend(ld.alternate_name.iter().cloned());
    }
    let mut md = MarkdownDescription::default();
    md.rating(card.rating);
    md.info(&[year_str.as_deref()]);
    md.markdown(synopsis);
    md.links(&links);
    md.alt_titles(&alt_titles);
    md.build()
}

fn find_links(element: &Value) -> Vec<(String, Option<String>)> {
    match element {
        Value::Object(map) => {
            let href = map
                .get("children")
                .and_then(Value::as_array)
                .and_then(|children| children.get(3))
                .and_then(Value::as_object)
                .and_then(|props| props.get("href"))
                .and_then(Value::as_str);
            let label = map.get("label").and_then(Value::as_str);
            if let (Some(label), Some(href)) = (label, href) {
                vec![(label.to_owned(), Some(href.to_owned()))]
            } else {
                map.values().flat_map(find_links).collect()
            }
        }
        Value::Array(items) => items.iter().flat_map(find_links).collect(),
        _ => Vec::new(),
    }
}

fn append_rsc(url: &str) -> String {
    if url.contains('?') {
        format!("{url}&_rsc")
    } else {
        format!("{url}?_rsc")
    }
}

fn build_browse_url(params: &[(String, String)]) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/browse"))
        .map_err(|error| SourceError::Other(format!("invalid browse url: {error}")))?;
    {
        let mut pairs = url.query_pairs_mut();
        for (key, value) in params {
            pairs.append_pair(key, value);
        }
    }
    if let Some(query) = url.query().map(|q| q.replace('+', "%20")) {
        url.set_query(Some(&query));
    }
    Ok(url.into())
}

fn http_url(query: &str) -> Option<Url> {
    let trimmed = query.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        Url::parse(trimmed).ok()
    } else {
        None
    }
}

fn is_site_url(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.strip_prefix("www.").unwrap_or(host);
    Url::parse(BASE_URL)
        .ok()
        .and_then(|base| base.host_str().map(str::to_owned))
        .is_some_and(|base_host| host == base_host)
}

fn content_type(response: &Response) -> &str {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-type"))
        .map_or("", |(_, val)| val.as_str())
}

#[async_trait]
impl Source for Toonkotsu {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, vec![("sort".to_owned(), "follows".to_owned())])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, vec![("sort".to_owned(), "updated".to_owned())])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query)
            && let Some(result) = self.search_by_url(&url, page).await?
        {
            return Ok(result);
        }
        let mut params = Vec::new();
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            params.push(("q".to_owned(), trimmed.to_owned()));
        }
        let cached = self.cached_tags();
        params.extend(collect_filter_params(filters, cached.as_deref()));
        self.browse(page, params).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(tags) = self.cached_tags() {
            return Ok(build_filter_list(Some(&tags)));
        }
        let _ = self.load_tags().await;
        Ok(build_filter_list(None))
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = self.manga_id(&manga).await?;
        let memo = if manga.url == id {
            manga.memo.clone()
        } else {
            let mut map = Map::new();
            map.insert("id".to_owned(), Value::String(id.clone()));
            map
        };
        let updated_manga = if fetch_details {
            let mut details = self.manga_details(&id).await?;
            details.url = manga.url;
            details.memo = memo;
            details
        } else {
            manga.memo = memo;
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.chapter_list(&id).await?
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
        let manga_url = manga.map(|item| {
            let stored = Self::stored_id(item);
            if stored.starts_with("/title/") {
                format!("{BASE_URL}{stored}")
            } else {
                format!("{BASE_URL}/manga/{stored}")
            }
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/read/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.url.starts_with('/') {
            return Err(SourceError::Other("Refresh the chapter list".to_owned()));
        }
        let pages = if let Some(count) = chapter.memo.get("pages").and_then(Value::as_i64) {
            i32::try_from(count).unwrap_or(0)
        } else {
            let response = self
                .fetch_rsc(&format!("{BASE_URL}/read/{}", chapter.url))
                .await?;
            let value =
                extract_nextjs_response(content_type(&response), &response.text(), &|el| {
                    el.as_object().is_some_and(|obj| {
                        obj.get("id").and_then(Value::as_str) == Some(chapter.url.as_str())
                            && obj.contains_key("pages")
                    })
                })?
                .ok_or_else(|| {
                    SourceError::Other("This upload is no longer available".to_owned())
                })?;
            let dto: ReaderChapterDto = serde_json::from_value(value)
                .map_err(|error| SourceError::Other(format!("invalid reader payload: {error}")))?;
            dto.pages
        };
        let count = usize::try_from(pages).unwrap_or(0);
        Ok((0..count)
            .map(|index| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}/api/page/{}/data/{index}", chapter.url)),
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
        let raw_url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let response = self.net.send(Request::get(&raw_url)).await?.success()?;
        let fetched = if is_sliced_svg(content_type(&response), &raw_url) {
            Fetched {
                content_type: "image/jpeg".to_owned(),
                body: stitch_svg(&response.body)?,
            }
        } else {
            response.into_fetched()
        };
        if let Some(tx) = progress {
            let _ = tx.send(100).await;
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

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }
}

mod dto;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::NaiveDateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use percent_encoding::percent_decode_str;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::{Position, Url, form_urlencoded};

use dto::{Cover, Details, Entry, SearchResult, Subtype, Tag};
use html::{Document, decode_entities, first, selector, text};

const BASE_URL: &str = "https://futapo.com";
const FEATURED: (&str, &str) = ("_embed", "wp:featuredmedia");
const PAGE_SELECTOR: &str = ".entry-content a[href*='/wp-content/']:has(img)";
const ARTIST_TAG: &str = "(artist) ";
const DOCUMENT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
const IMAGE: &str = "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8";
const XHR: &str = "*/*";

pub struct Futapo {
    info: SourceInfo,
    net: Net,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    tags: Mutex<Option<(i64, Vec<Tag>)>>,
    tag_failures: tokio::sync::Mutex<u8>,
}

impl Futapo {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 6_194_377_622_357_855_889,
                name: "Futapo".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Futapo ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(format!("{BASE_URL}/?s=")),
            },
            net,
            now,
            tags: Mutex::new(None),
            tag_failures: tokio::sync::Mutex::new(0),
        }
    }

    async fn get(&self, url: String, accept: &str) -> Result<Response, SourceError> {
        let request = Request::get(url)
            .header("Referer", format!("{BASE_URL}/"))
            .header("Accept", accept);
        let request = if accept == IMAGE {
            request
        } else {
            request.header("Cache-Control", "max-age=600")
        };
        let response = self.net.send(request).await?;
        if response.code == 403
            && String::from_utf8_lossy(
                response
                    .body
                    .get(..response.body.len().min(8192))
                    .ok_or_else(|| SourceError::Other("invalid body index".to_owned()))?,
            )
            .contains("lsrecaptcha-form")
        {
            return Err(other(
                "Open in WebView from Browse to pass the site's bot check",
            ));
        }
        response.success()
    }

    async fn entries(
        &self,
        subtype: Subtype,
        page: i32,
        query: &str,
        tag: Option<i32>,
    ) -> Result<MangasPage, SourceError> {
        let page_string = page.to_string();
        let tag = tag.map(|id| id.to_string());
        let mut params = vec![
            ("per_page", "24"),
            ("page", &page_string),
            ("_fields", "link,title,_links,_embedded"),
            FEATURED,
        ];
        if !query.trim().is_empty() {
            params.push(("search", query));
        }
        if let Some(tag) = tag.as_deref() {
            params.push(("tags", tag));
        }
        let response = self.get(api_url(subtype.endpoint(), &params), XHR).await?;
        Ok(MangasPage {
            has_next_page: page < total_pages(&response)?,
            mangas: json::<Vec<Entry>>(&response)?
                .into_iter()
                .map(|entry| {
                    manga(
                        &entry.link,
                        decode_entities(&entry.title.rendered),
                        entry.media.cover(),
                    )
                })
                .collect(),
        })
    }

    async fn search_all(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let page_string = page.to_string();
        let mut params = vec![
            ("type", "post"),
            ("subtype", "page,post"),
            ("per_page", "24"),
            ("page", &page_string),
            ("_fields", "id,title,url,subtype"),
        ];
        if !query.trim().is_empty() {
            params.push(("search", query));
        }
        let response = self.get(api_url("search", &params), XHR).await?;
        let has_next_page = page < total_pages(&response)?;
        let results = json::<Vec<SearchResult>>(&response)?;
        let mut covers = HashMap::new();
        if let Some(first) = results.first() {
            for subtype in [
                first.subtype,
                if first.subtype == Subtype::Page {
                    Subtype::Post
                } else {
                    Subtype::Page
                },
            ] {
                let ids: Vec<_> = results
                    .iter()
                    .filter(|r| r.subtype == subtype)
                    .map(|r| r.id.to_string())
                    .collect();
                if !ids.is_empty() {
                    covers.extend(self.fetch_covers(subtype, &ids).await?);
                }
            }
        }
        let mangas = results
            .into_iter()
            .map(|result| {
                manga(
                    &result.url,
                    decode_entities(&result.title),
                    covers.get(&result.id).cloned().flatten(),
                )
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_covers(
        &self,
        subtype: Subtype,
        ids: &[String],
    ) -> Result<impl Iterator<Item = (i32, Option<String>)>, SourceError> {
        let url = api_url(
            subtype.endpoint(),
            &[
                ("include", &ids.join(",")),
                ("per_page", &ids.len().to_string()),
                ("_fields", "id,_links,_embedded"),
                FEATURED,
            ],
        );
        let response = self.get(url, XHR).await?;
        Ok(json::<Vec<Cover>>(&response)?
            .into_iter()
            .map(|cover| (cover.id, cover.media.cover())))
    }

    async fn fetch_tags(&self) -> Result<Vec<Tag>, SourceError> {
        let first = self.get(tags_url(1), XHR).await?;
        let pages = total_pages(&first)?;
        let mut tags = json::<Vec<Tag>>(&first)?;
        for page in 2..=pages {
            tags.extend(json::<Vec<Tag>>(&self.get(tags_url(page), XHR).await?)?);
        }
        Ok(tags)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(url) = entry_url(url)? else {
            return Ok(None);
        };
        let response = self.get(url.into(), DOCUMENT).await?;
        let doc = Document::new(&response)?;
        if !doc.is_comic()? && !doc.has("body.single-post")? {
            return Ok(None);
        }
        let canonical = doc.abs(first(&doc.html, "link[rel=canonical]")?, "href");
        let title = text(first(&doc.html, "h1.entry-title")?);
        Ok(Some(manga(&canonical, title, doc.first_image()?)))
    }
}

#[async_trait]
impl Source for Futapo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let now = (self.now)();
        let mut filters = vec![select(
            "Type",
            ["All", "Comics", "Blog posts"].map(str::to_owned).to_vec(),
        )];
        let fresh = if let Some((updated, tags)) =
            self.tags.lock().map_err(|e| other(e.to_string()))?.as_ref()
        {
            let values = std::iter::once("Any".to_owned())
                .chain(tags.iter().map(|tag| decode_entities(&tag.name)))
                .collect();
            filters.push(select("Tag (blog posts)", values));
            now.saturating_sub(*updated) <= 259_200_000
        } else {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            });
            false
        };
        if !fresh
            && let Ok(mut failures) = self.tag_failures.try_lock()
            && *failures < 3
        {
            match self.fetch_tags().await {
                Ok(tags) => {
                    *self.tags.lock().map_err(|e| other(e.to_string()))? =
                        Some(((self.now)(), tags));
                    *failures = 0;
                }
                Err(_) => *failures += 1,
            }
        }
        Ok(filters)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.entries(Subtype::Page, page, "", None).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let state = |position| {
            filters
                .iter()
                .rev()
                .find(|change| change.position == position)
                .and_then(|change| change.select_state)
        };
        let tag = state(1)
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| {
                self.tags
                    .lock()
                    .ok()?
                    .as_ref()?
                    .1
                    .get(index)
                    .map(|tag| tag.id)
            });
        let subtype = match (tag, state(0)) {
            (Some(_), _) | (_, Some(2)) => Subtype::Post,
            (_, Some(1)) => Subtype::Page,
            _ => return self.search_all(page, query).await,
        };
        self.entries(subtype, page, query, tag).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(other(
                "getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)",
            ));
        }
        let response = self.get(public_url(&manga.url), DOCUMENT).await?;
        let rest_url = {
            let doc = Document::new(&response)?;
            let rest = first(&doc.html, "link[rel=alternate][type='application/json']")?;
            with_query(
                &doc.abs(rest, "href"),
                &[("_fields", "date_gmt,title,_links,_embedded"), FEATURED],
            )
        };
        let details = json::<Details>(&self.get(rest_url, XHR).await?)?;
        let doc = Document::new(&response)?;
        let title = decode_entities(&details.title.rendered);
        let (artist, genre) = if doc.is_comic()? {
            comic_metadata(&title)
        } else {
            doc.post_metadata()?
        };
        manga.title = Some(title);
        manga.artist.clone_from(&artist);
        manga.author = artist;
        manga.genre = genre;
        manga.description = doc.description()?;
        if let Some(cover) = details.media.cover().or(doc.first_image()?) {
            manga.thumbnail_url = Some(cover);
        }
        manga.status = 2;
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        manga.initialized = true;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Chapter".to_owned(),
            chapter_number: -1.0,
            date_upload: parse_date(&details.date_gmt),
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| public_url(&m.url)),
            chapters.iter().map(|c| Some(public_url(&c.url))).collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self.get(public_url(&chapter.url), DOCUMENT).await?;
        let doc = Document::new(&response)?;
        Ok(doc
            .html
            .select(&selector(PAGE_SELECTOR)?)
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(doc.abs(link, "href")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        self.fetch_thumbnail(&self.image_url(page).await?).await
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url.to_owned(), IMAGE).await?.into_fetched())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

fn other(message: impl Into<String>) -> SourceError {
    SourceError::Other(message.into())
}

fn manga(link: &str, title: String, thumbnail_url: Option<String>) -> SManga {
    let url = Url::parse(link).map_or_else(
        |_| link.to_owned(),
        |url| url[Position::BeforePath..].to_owned(),
    );
    SManga {
        url,
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    }
}

fn public_url(path: &str) -> String {
    format!("{BASE_URL}{path}")
}

fn select(name: &str, values: Vec<String>) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values,
        default: 0,
    }
}

fn json<T: DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_slice(&response.body).map_err(|error| other(error.to_string()))
}

fn total_pages(response: &Response) -> Result<i32, SourceError> {
    response
        .header("X-WP-TotalPages")
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| other("Missing or invalid X-WP-TotalPages"))
}

fn api_url(endpoint: &str, params: &[(&str, &str)]) -> String {
    with_query(&format!("{BASE_URL}/wp-json/wp/v2/{endpoint}"), params)
}

fn with_query(url: &str, params: &[(&str, &str)]) -> String {
    let (url, fragment) = url
        .split_once('#')
        .map_or((url, None), |(url, fragment)| (url, Some(fragment)));
    let mut result = url.to_owned();
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish();
    result.push(if url.contains('?') { '&' } else { '?' });
    result.push_str(&query.replace('+', "%20"));
    if let Some(fragment) = fragment {
        result.push('#');
        result.push_str(fragment);
    }
    result
}

fn tags_url(page: i32) -> String {
    api_url(
        "tags",
        &[
            ("per_page", "100"),
            ("page", &page.to_string()),
            ("hide_empty", "true"),
            ("orderby", "name"),
            ("_fields", "id,name"),
        ],
    )
}

fn entry_url(url: &Url) -> Result<Option<Url>, SourceError> {
    let mut entry = Url::parse(BASE_URL).map_err(|error| other(error.to_string()))?;
    if url.host_str() != entry.host_str() {
        return Ok(None);
    }
    let segments: Vec<_> = url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .map(|s| percent_decode_str(s).decode_utf8_lossy())
        .collect();
    let slug = match segments.as_slice() {
        [slug] => slug,
        [year, month, day, slug]
            if [year, month, day]
                .iter()
                .all(|part| part.parse::<i32>().is_ok()) =>
        {
            slug
        }
        _ => return Ok(None),
    };
    entry
        .path_segments_mut()
        .map_err(|()| other("Invalid base URL"))?
        .clear()
        .push(slug)
        .push("");
    Ok(Some(entry))
}

fn parse_date(date: &str) -> i64 {
    ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(date, format).ok())
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

fn comic_metadata(title: &str) -> (Option<String>, Option<String>) {
    let artist = title
        .to_ascii_lowercase()
        .rmatch_indices(" by ")
        .find_map(|(index, _)| {
            let name = &title[index + 4..];
            (!name.is_empty()).then(|| name.split(" and ").collect::<Vec<_>>().join(", "))
        });
    let mut remainder = title;
    let mut labels = Vec::new();
    while let Some((label, rest)) = remainder.strip_prefix('[').and_then(|s| s.split_once(']')) {
        if label.is_empty() {
            break;
        }
        labels.push(label);
        remainder = rest;
    }
    (artist, (!labels.is_empty()).then(|| labels.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wordpress_dates_are_utc() {
        assert_eq!(parse_date("1970-01-02T00:00:01.234"), 86_401_234);
        assert_eq!(parse_date("1970-01-02T00:00"), 86_400_000);
        assert_eq!(parse_date("invalid"), 0);
    }

    #[test]
    fn wordpress_query_uses_okhttp_component_encoding() {
        assert_eq!(
            with_query(
                "https://example.org/?original=1#link",
                &[("search", "a b+é,~*")]
            ),
            "https://example.org/?original=1&search=a%20b%2B%C3%A9%2C%7E*#link"
        );
    }

    #[test]
    fn legacy_links_resolve_to_the_canonical_slug() {
        let url = Url::parse(&format!("{BASE_URL}/2020/12/01/one%2Ftwo/?old=1")).unwrap();
        assert_eq!(entry_url(&url).unwrap().unwrap().path(), "/one%2Ftwo/");
        let url = Url::parse(&format!("{BASE_URL}/category/example/")).unwrap();
        assert!(entry_url(&url).unwrap().is_none());
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod html;
mod parse;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://reinbachart.com";
const API_ROOT: &str = "https://reinbachart.com/wp-json/wp/v2";
const SOURCE_ID: i64 = 1_672_989_880_638_806_108;
const PER_PAGE: usize = 100;
const MAX_PAGES: i32 = 20;
const CATEGORY_FIELDS: &str = "id,name,slug,count,parent,link";
const MARKER_FIELDS: &str = "id,date,title,link";
const PAGE_FIELDS: &str = "id,title,content";

pub struct Reinbach {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    cover_cache: Mutex<HashMap<i32, String>>,
}

impl Reinbach {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Reinbach Art".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Reinbach Art ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            cover_cache: Mutex::new(HashMap::new()),
        }
    }

    async fn get(&self, url: String) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    async fn cover_for(&self, category_id: i32) -> Result<Option<String>, SourceError> {
        if let Ok(cache) = self.cover_cache.lock()
            && let Some(cover) = cache.get(&category_id)
        {
            return Ok(Some(cover.clone()));
        }
        let body = self
            .get(format!(
                "{API_ROOT}/posts?categories={category_id}&per_page=1&orderby=date&order=asc&_fields=content"
            ))
            .await?;
        let contents: Vec<parse::WpContent> = parse::parse_json(&body)?;
        let cover = contents
            .first()
            .and_then(|entry| parse::image_url(&entry.content.rendered));
        if let Some(cover) = &cover
            && let Ok(mut cache) = self.cover_cache.lock()
        {
            cache.insert(category_id, cover.clone());
        }
        Ok(cover)
    }

    async fn categories(&self) -> Result<Vec<SManga>, SourceError> {
        let body = self
            .get(format!(
                "{API_ROOT}/categories?per_page=100&orderby=count&order=desc&_fields={}",
                html::encode_query(CATEGORY_FIELDS)
            ))
            .await?;
        let categories: Vec<parse::WpCategory> = parse::parse_json(&body)?;
        let mut mangas = Vec::new();
        for category in categories
            .iter()
            .filter(|category| parse::is_story(category))
        {
            let cover = self.cover_for(category.id).await?;
            mangas.push(parse::to_smanga(category, cover));
        }
        Ok(mangas)
    }

    async fn manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let Some(category_id) = manga.url.trim().parse::<i32>().ok() else {
            return Ok(manga.clone());
        };
        let body = self
            .get(format!("{API_ROOT}/categories/{category_id}"))
            .await?;
        let category: parse::WpCategory = parse::parse_json(&body)?;
        let title = html::unescape(&category.name);
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::from(category.slug.clone()));
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title.clone()),
            artist: Some(parse::AUTHOR.to_owned()),
            author: Some(parse::AUTHOR.to_owned()),
            description: Some(self.description_for(&category.slug, &title).await),
            genres: parse::GENRES.iter().map(|v| (*v).to_owned()).collect(),
            status: 1,
            thumbnail_url: self.cover_for(category.id).await?,
            update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo,
            ..Default::default()
        })
    }

    async fn description_for(&self, slug: &str, title: &str) -> String {
        if slug == parse::TRW_SLUG
            && let Ok(Some(description)) = self.scraped_description().await
        {
            return description;
        }
        format!(
            "{title} is an adult webcomic written and drawn by {}, published page by page at {BASE_URL}.",
            parse::AUTHOR
        )
    }

    async fn scraped_description(&self) -> Result<Option<String>, SourceError> {
        let body = self
            .get(format!("{API_ROOT}/pages?slug=characters&_fields=content"))
            .await?;
        let contents: Vec<parse::WpContent> = parse::parse_json(&body)?;
        let Some(content) = contents.first() else {
            return Ok(None);
        };
        Ok(parse::scraped_description(&content.content.rendered))
    }

    async fn chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let Some(category_id) = manga.url.trim().parse::<i32>().ok() else {
            return Ok(Vec::new());
        };
        let body = self
            .get(format!(
                "{API_ROOT}/posts?categories={category_id}&search=Chapter&per_page=100&orderby=date&order=asc&_fields={}",
                html::encode_query(MARKER_FIELDS)
            ))
            .await?;
        let markers: Vec<parse::WpPostMarker> = parse::parse_json(&body)?;
        Ok(parse::chapters(markers, category_id))
    }
}

fn manga_url(manga: &SManga) -> String {
    match manga.memo.get("slug").and_then(Value::as_str) {
        Some(slug) => format!("{BASE_URL}/category/{slug}/"),
        None => format!("{BASE_URL}{}", manga.url),
    }
}

fn chapter_url(chapter: &SChapter) -> String {
    match chapter.memo.get("path").and_then(Value::as_str) {
        Some(path) => format!("{BASE_URL}{path}"),
        None => format!("{BASE_URL}{}", chapter.url),
    }
}

#[async_trait]
impl Source for Reinbach {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.popular(page).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let stories = self.categories().await?;
        let term = query.trim();
        if term.is_empty() {
            return Ok(MangasPage {
                mangas: stories,
                has_next_page: false,
            });
        }
        let needle = term.to_lowercase();
        let genre_matches = parse::GENRES
            .iter()
            .any(|genre| genre.to_lowercase().contains(&needle));
        let mangas = stories
            .into_iter()
            .filter(|manga| {
                genre_matches
                    || manga
                        .title
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(&needle)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if fetch_details {
            self.manga_details(&manga).await?
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.chapter_list(&manga).await?
        } else {
            chapters
        };
        let mut updated_manga = updated_manga;
        if fetch_details {
            updated_manga.initialized = true;
        }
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
        Ok((
            manga.map(manga_url),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let category_id = chapter
            .memo
            .get("category")
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                SourceError::Other("Invalid chapter, refresh the chapter list and retry".to_owned())
            })?;
        let after = html::encode_query(&date::format_wp_date(chapter.date_upload - 1_000));
        let mut urls = Vec::new();
        let mut page = 1;
        let mut first_batch = true;
        let mut done = false;
        while !done && page <= MAX_PAGES {
            let body = self
                .get(format!(
                    "{API_ROOT}/posts?categories={category_id}&after={after}&per_page=100&page={page}&orderby=date&order=asc&_fields={}",
                    html::encode_query(PAGE_FIELDS)
                ))
                .await?;
            let posts: Vec<parse::WpPostPage> = parse::parse_json(&body)?;
            for (index, post) in posts.iter().enumerate() {
                if parse::is_chapter_title(&html::unescape(&post.title.rendered)) {
                    if first_batch && index == 0 {
                        if let Some(url) = parse::image_url(&post.content.rendered) {
                            urls.push(url);
                        }
                        continue;
                    }
                    done = true;
                    break;
                }
                if let Some(url) = parse::image_url(&post.content.rendered) {
                    urls.push(url);
                }
            }
            first_batch = false;
            if done || posts.len() < PER_PAGE {
                break;
            }
            page += 1;
        }
        if urls.is_empty() {
            return Err(SourceError::Other("No pages found".to_owned()));
        }
        Ok(parse::to_pages(&urls))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(&url))
            .await?
            .success()?
            .into_fetched();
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
    fn manga_and_chapter_urls_come_from_the_memo() {
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::from("this-romantic-world"));
        let manga = SManga {
            url: "4".to_owned(),
            memo,
            ..SManga::default()
        };
        assert_eq!(
            manga_url(&manga),
            "https://reinbachart.com/category/this-romantic-world/"
        );
        let mut chapter_memo = Map::new();
        chapter_memo.insert("path".to_owned(), Value::from("/chapter-one/"));
        let chapter = SChapter {
            url: "34".to_owned(),
            memo: chapter_memo,
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter),
            "https://reinbachart.com/chapter-one/"
        );
    }

    #[test]
    fn urls_fall_back_to_the_stored_path() {
        let manga = SManga {
            url: "/zzzz-missing".to_owned(),
            ..SManga::default()
        };
        assert_eq!(manga_url(&manga), "https://reinbachart.com/zzzz-missing");
    }
}

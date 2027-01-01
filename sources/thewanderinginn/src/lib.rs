mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{PageDto, PostDto, TermDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://webcomic.wanderinginn.com";
const SOURCE_ID: i64 = 6_852_255_829_650_555_639;
const PREF_SHOW_LOCKED: &str = "show_locked_chapters";

struct Comic {
    title: &'static str,
    url: &'static str,
    category_id: i64,
    taxonomy: &'static str,
    term_path: &'static str,
    thumbnail: &'static str,
    author: Option<&'static str>,
    artist: Option<&'static str>,
    description: Option<&'static str>,
    status: i32,
}

const COMICS: &[Comic] = &[
    Comic {
        title: "The Wandering Inn",
        url: "/table-of-contents/",
        category_id: 1,
        taxonomy: "tags",
        term_path: "tag",
        thumbnail: "https://webcomic.wanderinginn.com/wp-content/uploads/2024/12/TWIComicPoster2024_wLogo_Websize.png",
        author: Some("pirateaba"),
        artist: Some("Dana \"ArtsyNada\" Johns"),
        description: Some(
            "This story begins with Erin Solstice, a young woman who is mysteriously transported to an unknown \
             world with unknown rules. With no idea where she is and nothing to help her, she stumbles upon an \
             abandoned inn and, in a twist of fate, becomes an [Innkeeper].",
        ),
        status: 1,
    },
    Comic {
        title: "The Wandering Inn Mini Comics",
        url: "/category/mini-comics/",
        category_id: 37,
        taxonomy: "collection",
        term_path: "collection",
        thumbnail: "https://webcomic.wanderinginn.com/wp-content/uploads/2025/11/BOCxTWI_thumbs_01_ty421-1.jpg",
        author: None,
        artist: None,
        description: None,
        status: 0,
    },
];

impl Comic {
    fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.url.to_owned(),
            title: Some(self.title.to_owned()),
            thumbnail_url: Some(self.thumbnail.to_owned()),
            author: self.author.map(str::to_owned),
            artist: self.artist.map(str::to_owned),
            description: self.description.map(str::to_owned),
            status: self.status,
            ..SManga::default()
        }
    }
}

pub(crate) fn parse_instant(text: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text).map_or(0, |date| date.timestamp_millis())
}

fn unescape_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices();
    while let Some((index, ch)) = chars.next() {
        if ch != '&' {
            out.push(ch);
            continue;
        }
        let rest = &text[index + 1..];
        let Some(end) = rest.find(';') else {
            out.push('&');
            continue;
        };
        let entity = &rest[..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        if let Some(decoded) = decoded {
            out.push(decoded);
            for _ in 0..=end {
                chars.next();
            }
        } else {
            out.push('&');
        }
    }
    out
}

fn api_url(route: &str) -> Result<Url, SourceError> {
    Url::parse(&format!("{BASE_URL}/wp-json/wp/v2/{route}"))
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn page_url(url: &Url, page: i64) -> Url {
    let mut url = url.clone();
    url.query_pairs_mut()
        .append_pair("per_page", "100")
        .append_pair("page", &page.to_string());
    url
}

fn xhr(url: &Url) -> Request {
    Request::get(url.to_string()).header("X-Requested-With", "XMLHttpRequest")
}

fn images_in(fragment: &str) -> Result<Vec<String>, SourceError> {
    let doc = Html::parse_fragment(fragment);
    let images = Selector::parse("img")
        .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))?;
    let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(doc
        .select(&images)
        .filter_map(|img| img.attr("src"))
        .map(|src| {
            let src = src.trim();
            if src.contains("://") {
                src.to_owned()
            } else {
                base.join(src).map_or_else(|_| src.to_owned(), Into::into)
            }
        })
        .collect())
}

fn chapters_from(
    terms: &[TermDto],
    posts: &[PostDto],
    comic: &Comic,
    show_locked: bool,
) -> Vec<SChapter> {
    let mut by_name: Vec<(&TermDto, Vec<&PostDto>)> = Vec::new();
    for post in posts {
        let title = unescape_entities(&post.title.rendered);
        let name = title
            .split(':')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let Some(term) = terms
            .iter()
            .find(|term| unescape_entities(&term.name) == name)
        else {
            continue;
        };
        match by_name.iter_mut().find(|(known, _)| known.id == term.id) {
            Some((_, pages)) => pages.push(post),
            None => by_name.push((term, vec![post])),
        }
    }
    let mut chapters = Vec::new();
    for (term, pages) in by_name {
        let locked = pages.iter().any(|post| post.is_locked());
        if locked && !show_locked {
            continue;
        }
        let name = unescape_entities(&term.name);
        let date_upload = pages.iter().map(|post| post.date()).min().unwrap_or(0);
        let mut memo = serde_json::Map::new();
        memo.insert("id".to_owned(), serde_json::Value::from(term.id));
        chapters.push(SChapter {
            url: format!("/{}/{}/", comic.term_path, term.slug),
            name: if locked { format!("🔒 {name}") } else { name },
            date_upload,
            memo,
            ..SChapter::default()
        });
    }
    chapters.sort_by_key(|chapter| std::cmp::Reverse(chapter.date_upload));
    chapters
}

impl Thewanderinginn {
    async fn fetch_all<T: DeserializeOwned>(&self, url: &Url) -> Result<Vec<T>, SourceError> {
        let response = self.net.send(xhr(&page_url(url, 1))).await?.success()?;
        let total_pages = response
            .header("x-wp-totalpages")
            .and_then(|value| value.parse::<i64>().ok())
            .ok_or_else(|| SourceError::Other("missing X-WP-TotalPages".to_owned()))?;
        let mut items: Vec<T> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("listing: {error}")))?;
        for page in 2..=total_pages {
            let body = self
                .net
                .send(xhr(&page_url(url, page)))
                .await?
                .success()?
                .text();
            let mut rest: Vec<T> = serde_json::from_str(&body)
                .map_err(|error| SourceError::Other(format!("listing: {error}")))?;
            items.append(&mut rest);
        }
        Ok(items)
    }
}

pub struct Thewanderinginn {
    info: SourceInfo,
    net: Net,
    show_locked: AtomicBool,
}

impl Thewanderinginn {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "The Wandering Inn".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("The Wandering Inn ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_locked: AtomicBool::new(false),
        }
    }

    fn is_showing_locked(&self) -> bool {
        self.show_locked.load(Ordering::Relaxed)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_LOCKED.to_owned()),
            title: Some("Show Patreon early access chapters".to_owned()),
            summary: Some(
                "List chapters that are still Patreon early access, marked 🔒. They open once they're free to read."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.is_showing_locked()),
            default: false,
        }]
    }
}

#[async_trait]
impl Source for Thewanderinginn {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
        {
            self.show_locked.store(value, Ordering::Relaxed);
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: COMICS.iter().map(Comic::to_s_manga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        Ok(MangasPage {
            mangas: COMICS
                .iter()
                .filter(|comic| comic.title.to_lowercase().contains(&needle))
                .map(Comic::to_s_manga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let comic = COMICS
            .iter()
            .find(|comic| comic.url == manga.url)
            .ok_or_else(|| SourceError::Other(format!("unknown comic url {}", manga.url)))?;
        let mut details = comic.to_s_manga();
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let mut posts_url = api_url("posts")?;
        posts_url
            .query_pairs_mut()
            .append_pair("categories", &comic.category_id.to_string())
            .append_pair("_fields", "date_gmt,title,class_list");
        let mut terms_url = api_url(comic.taxonomy)?;
        terms_url
            .query_pairs_mut()
            .append_pair("_fields", "id,name,slug");
        let terms: Vec<TermDto> = self.fetch_all(&terms_url).await?;
        let posts: Vec<PostDto> = self.fetch_all(&posts_url).await?;
        let chapters = chapters_from(&terms, &posts, comic, self.is_showing_locked());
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let comic = COMICS
            .iter()
            .find(|comic| chapter.url.starts_with(&format!("/{}/", comic.term_path)))
            .ok_or_else(|| SourceError::Other(format!("unknown chapter url {}", chapter.url)))?;
        let term_id = chapter
            .memo
            .get("id")
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| SourceError::Other("missing term id".to_owned()))?;
        let mut url = api_url("posts")?;
        url.query_pairs_mut()
            .append_pair(comic.taxonomy, &term_id.to_string())
            .append_pair("orderby", "date")
            .append_pair("order", "asc")
            .append_pair("per_page", "100")
            .append_pair("_fields", "content");
        let body = self.net.send(xhr(&url)).await?.success()?.text();
        let pages: Vec<PageDto> = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("pages: {error}")))?;
        let mut images = Vec::with_capacity(pages.len());
        for page in &pages {
            let found = images_in(&page.content.rendered)?;
            if found.is_empty() {
                return Err(SourceError::Other(
                    "Patreon early access: this chapter isn't free to read yet".to_owned(),
                ));
            }
            images.push(found);
        }
        Ok(images
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entities_are_unescaped() {
        assert_eq!(unescape_entities("Chapter &amp; 2"), "Chapter & 2");
        assert_eq!(unescape_entities("&#39;quoted&#39;"), "'quoted'");
        assert_eq!(unescape_entities("a & b"), "a & b");
    }

    #[test]
    fn chapters_group_by_term_and_sort_newest_first() {
        let terms = vec![
            TermDto {
                id: 50,
                name: "Chapter 26".to_owned(),
                slug: "chapter-26".to_owned(),
            },
            TermDto {
                id: 49,
                name: "Chapter 25".to_owned(),
                slug: "chapter-25".to_owned(),
            },
        ];
        let posts = vec![
            PostDto {
                date_gmt: "2026-08-10T10:10:10".to_owned(),
                title: crate::dto::RenderedDto {
                    rendered: "Chapter 25: Page 1".to_owned(),
                },
                class_list: Vec::new(),
            },
            PostDto {
                date_gmt: "2026-09-10T10:10:10".to_owned(),
                title: crate::dto::RenderedDto {
                    rendered: "Chapter 26: Page 1".to_owned(),
                },
                class_list: Vec::new(),
            },
        ];
        let chapters = chapters_from(&terms, &posts, COMICS.first().unwrap(), false);
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().url, "/tag/chapter-26/");
        assert_eq!(chapters.get(1).unwrap().url, "/tag/chapter-25/");
        assert_eq!(*chapters.first().unwrap().memo.get("id").unwrap(), 50);
    }

    #[test]
    fn locked_chapters_are_hidden_unless_asked_for() {
        let terms = vec![TermDto {
            id: 7,
            name: "Chapter 7".to_owned(),
            slug: "chapter-7".to_owned(),
        }];
        let posts = vec![PostDto {
            date_gmt: "2026-01-01T00:00:00".to_owned(),
            title: crate::dto::RenderedDto {
                rendered: "Chapter 7: Page 1".to_owned(),
            },
            class_list: vec!["post-password-required".to_owned()],
        }];
        assert_eq!(
            chapters_from(&terms, &posts, COMICS.first().unwrap(), false).len(),
            0
        );
        let shown = chapters_from(&terms, &posts, COMICS.first().unwrap(), true);
        assert_eq!(shown.first().unwrap().name, "🔒 Chapter 7");
    }

    #[test]
    fn page_urls_append_the_paging() {
        let url = api_url("tags").unwrap();
        assert_eq!(
            page_url(&url, 2).as_str(),
            "https://webcomic.wanderinginn.com/wp-json/wp/v2/tags?per_page=100&page=2"
        );
    }
}

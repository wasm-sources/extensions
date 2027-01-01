#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://jagodibuja.com";
const BASE_HOST: &str = "jagodibuja.com";
const POSTS_URL: &str = "https://jagodibuja.com/wp-json/wp/v2/posts";
const DEFAULT_FIELDS: &str = "date_gmt,modified,link,title";
const CONTENT_FIELDS: &str = "date_gmt,modified,link,title,content";

static STRIP_IMAGE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)^([0-9]+)(en)?(?:-[0-9]+(?:x[0-9]+)?)*\.[A-Za-z0-9_]+$").ok()
});

#[derive(Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(Deserialize)]
struct Post {
    #[serde(rename = "date_gmt")]
    date_gmt: String,
    modified: String,
    link: String,
    title: Rendered,
    content: Option<Rendered>,
}

impl Post {
    fn to_chapter(&self, name: Option<String>) -> SChapter {
        let url =
            Url::parse(&self.link).map_or_else(|_| self.link.clone(), |url| url.path().to_owned());
        SChapter {
            url,
            name: name.unwrap_or_else(|| unescape_entities(&self.title.rendered)),
            date_upload: parse_date(&self.date_gmt),
            ..SChapter::default()
        }
    }
}

struct Comic {
    url: &'static str,
    title: &'static str,
    cover: &'static str,
    category: Option<i32>,
    post: Option<&'static str>,
    strips: bool,
}

const ES_COMICS: &[Comic] = &[
    Comic {
        url: "/living-with-hipster-and-gamer-girl-es/",
        title: "Living with Hipstergirl and Gamergirl",
        cover: "2022/09/seccion-living-with-Hipster.png",
        category: Some(7),
        post: None,
        strips: true,
    },
    Comic {
        url: "/comic-lwhg/",
        title: "Living with Erika and Sophie",
        cover: "2026/10/fpface.webp",
        category: None,
        post: Some("comic-lwhg"),
        strips: false,
    },
    Comic {
        url: "/diario-magico/",
        title: "Diario mágico",
        cover: "2022/09/seccion-diario-magico.png",
        category: Some(27),
        post: None,
        strips: false,
    },
];

const EN_COMICS: &[Comic] = &[
    Comic {
        url: "/web-comic-living-with-hipstergirl-and-gamergirl-en/",
        title: "Living with Hipstergirl and Gamergirl",
        cover: "2022/09/seccion-living-with-Hipster-1.png",
        category: Some(28),
        post: None,
        strips: true,
    },
    Comic {
        url: "/comic-lwhg-pag-1-english/",
        title: "Living with Erika and Sophie",
        cover: "2026/10/fpface.webp",
        category: None,
        post: Some("comic-lwhg-pag-1-english"),
        strips: false,
    },
];

pub struct JagoDibuja {
    info: SourceInfo,
    net: Net,
}

impl JagoDibuja {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "es" {
            1_054_161_232_279_721_820
        } else {
            5_211_085_235_074_917_460
        };
        Self {
            info: SourceInfo {
                id,
                name: "Jago Dibuja".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Jago Dibuja ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn comics(&self) -> &'static [Comic] {
        if self.info.lang == "es" {
            ES_COMICS
        } else {
            EN_COMICS
        }
    }

    fn to_smanga(comic: &Comic) -> SManga {
        SManga {
            url: comic.url.to_owned(),
            title: Some(comic.title.to_owned()),
            thumbnail_url: Some(format!("{BASE_URL}/wp-content/uploads/{}", comic.cover)),
            artist: Some("Jago".to_owned()),
            author: Some("Jago".to_owned()),
            ..SManga::default()
        }
    }

    async fn posts(&self, query: &[(&str, &str)], fields: &str) -> Result<Vec<Post>, SourceError> {
        let mut posts = Vec::new();
        let mut page = 1;
        loop {
            let mut url =
                Url::parse(POSTS_URL).map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut pairs = url.query_pairs_mut();
                for (name, value) in query {
                    pairs.append_pair(name, value);
                }
                pairs
                    .append_pair("_fields", fields)
                    .append_pair("per_page", "100")
                    .append_pair("page", &page.to_string());
            }
            let response = self.get_json(url).await?;
            let total_pages = response
                .header("x-wp-totalpages")
                .and_then(|value| value.trim().parse::<i32>().ok())
                .unwrap_or(1);
            let parsed: Vec<Post> = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            posts.extend(parsed);
            page += 1;
            if page > total_pages {
                break;
            }
        }
        Ok(posts)
    }

    async fn get_json(&self, url: Url) -> Result<Response, SourceError> {
        let response = self
            .net
            .send(Request::get(url.as_str()).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        if response
            .header("content-type")
            .is_some_and(|value| value.starts_with("text/html"))
        {
            return Err(SourceError::Other(
                "Open WebView to get past the site's check, then retry".to_owned(),
            ));
        }
        Ok(response)
    }

    async fn new_strips(&self, after: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut numbers = HashSet::new();
        let mut chapters = Vec::new();
        let posts = self
            .posts(&[("search", "LWHG"), ("after", after)], CONTENT_FIELDS)
            .await?;
        for post in posts {
            let Some(content) = &post.content else {
                continue;
            };
            let image = fragment_first_attr(&content.rendered, "img", "src").unwrap_or_default();
            let filename = image.rsplit('/').next().unwrap_or_default();
            let Some(captures) = STRIP_IMAGE_RE
                .as_ref()
                .and_then(|pattern| pattern.captures(filename))
            else {
                continue;
            };
            let number = captures.get(1).map_or("", |value| value.as_str());
            let english = captures.get(2).is_some();
            if english != (self.info.lang == "en") || !numbers.insert(number.to_owned()) {
                continue;
            }
            let name = if self.info.lang == "en" {
                format!("LWHG comic #{number}")
            } else {
                format!("LWHG tira #{number}")
            };
            chapters.push(post.to_chapter(Some(name)));
        }
        Ok(chapters)
    }

    async fn post_chapters(&self, comic: &Comic) -> Result<Vec<SChapter>, SourceError> {
        let Some(category) = comic.category else {
            let slug = comic.post.unwrap_or_default();
            let posts = self.posts(&[("slug", slug)], CONTENT_FIELDS).await?;
            return Ok(posts.iter().map(|post| post.to_chapter(None)).collect());
        };
        let terms = category.to_string();
        let parts = self
            .posts(
                &[
                    ("categories[terms]", terms.as_str()),
                    ("categories[include_children]", "true"),
                ],
                DEFAULT_FIELDS,
            )
            .await?;
        let mut chapters = Vec::new();
        if comic.strips {
            let Some(latest) = parts.iter().map(|part| part.modified.as_str()).max() else {
                return Err(SourceError::Other(
                    "Collection contains no element matching the predicate.".to_owned(),
                ));
            };
            chapters.extend(self.new_strips(latest).await?);
        }
        chapters.extend(parts.iter().map(|post| post.to_chapter(None)));
        Ok(chapters)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for JagoDibuja {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.comics().iter().map(Self::to_smanga).collect(),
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
        let mangas = self
            .comics()
            .iter()
            .filter(|comic| comic.title.to_lowercase().contains(&needle))
            .map(Self::to_smanga)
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
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let Some(comic) = self.comics().iter().find(|comic| comic.url == manga.url) else {
            return Err(SourceError::Other(
                "Collection contains no element matching the predicate.".to_owned(),
            ));
        };
        let mut updated = Self::to_smanga(comic);
        updated.initialized = true;
        let list = if fetch_chapters {
            let mut list = self.post_chapters(comic).await?;
            let total = u16::try_from(list.len()).unwrap_or(u16::MAX);
            for (index, chapter) in list.iter_mut().enumerate() {
                let position = u16::try_from(index).unwrap_or(u16::MAX);
                let num = total - position;
                chapter.chapter_number = f32::from(num);
                chapter.number = Some(num.to_string());
            }
            list
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: list,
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
        let slug = chapter
            .url
            .trim_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        let mut posts = self.posts(&[("slug", slug)], CONTENT_FIELDS).await?;
        let Some(post) = posts.first_mut() else {
            return Err(SourceError::Other(
                "Collection contains no element matching the predicate.".to_owned(),
            ));
        };
        let Some(content) = post.content.take() else {
            return Err(SourceError::Other("Post without content".to_owned()));
        };
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let document = Html::parse_fragment(&content.rendered);
        let sel = selector("img")?;
        Ok(document
            .select(&sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(largest_image(&base, image)),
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

impl JagoDibuja {
    pub fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(BASE_HOST) {
            return Ok(None);
        }
        let path = url.path();
        Ok(self
            .comics()
            .iter()
            .find(|comic| comic.url == path)
            .map(|comic| {
                let mut manga = Self::to_smanga(comic);
                manga.initialized = true;
                manga
            }))
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn fragment_first_attr(html: &str, tag: &str, attr: &str) -> Option<String> {
    let document = Html::parse_fragment(html);
    let sel = selector(tag).ok()?;
    document
        .select(&sel)
        .next()
        .and_then(|element| element.attr(attr))
        .map(str::to_owned)
}

fn is_image_href(href: &str) -> bool {
    std::path::Path::new(href)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("webp")
        })
}

fn closest_image_link(base: &Url, image: ElementRef<'_>) -> Option<String> {
    for ancestor in image.ancestors() {
        let Some(element) = ElementRef::wrap(ancestor) else {
            continue;
        };
        if element.value().name().eq_ignore_ascii_case("a")
            && let Some(href) = element.attr("href")
            && is_image_href(href)
            && let Ok(resolved) = base.join(href)
        {
            return Some(resolved.to_string());
        }
    }
    None
}

fn largest_image(base: &Url, image: ElementRef<'_>) -> String {
    let srcset = image.attr("srcset").unwrap_or_default();
    if let Some(linked) = closest_image_link(base, image) {
        let filename = linked.rsplit_once('/').map_or(linked.as_str(), |(_, f)| f);
        if !srcset.contains(filename) {
            return linked;
        }
    }
    let mut best: Option<(i32, &str)> = None;
    for candidate in srcset.split(',') {
        let parts: Vec<&str> = candidate.trim().split(' ').collect();
        let [url, size] = parts.as_slice() else {
            continue;
        };
        let width = size
            .strip_suffix('w')
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or(0);
        if best.is_none_or(|(current, _)| width > current) {
            best = Some((width, *url));
        }
    }
    if let Some((_, url)) = best
        && let Ok(resolved) = base.join(url)
    {
        return resolved.to_string();
    }
    image.attr("src").map_or_else(String::new, |src| {
        base.join(src)
            .map_or_else(|_| src.to_owned(), |url| url.to_string())
    })
}

fn parse_date(value: &str) -> i64 {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S")
        .ok()
        .and_then(|time| Utc.from_local_datetime(&time).single())
        .map_or(0, |time| time.timestamp_millis())
}

fn unescape_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        rest = &rest[index..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = if let Some(hex) = entity
            .strip_prefix("#x")
            .or_else(|| entity.strip_prefix("#X"))
        {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = entity.strip_prefix('#') {
            dec.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                _ => None,
            }
        };
        if let Some(c) = decoded {
            out.push(c);
            rest = &rest[end + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_utc() {
        assert_eq!(
            parse_date("2026-12-03T01:40:59"),
            Utc.with_ymd_and_hms(2026, 12, 3, 1, 40, 59)
                .single()
                .map_or(0, |time| time.timestamp_millis())
        );
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn strip_images_are_matched_case_insensitively() {
        let pattern = STRIP_IMAGE_RE.as_ref().expect("pattern");
        let captures = pattern.captures("773en-688x1024.jpg").expect("match");
        assert_eq!(captures.get(1).map(|value| value.as_str()), Some("773"));
        assert!(captures.get(2).is_some());
        let captures = pattern.captures("771-2-460x1024.jpg").expect("match");
        assert_eq!(captures.get(1).map(|value| value.as_str()), Some("771"));
        assert!(captures.get(2).is_none());
        assert!(pattern.captures("cover.png").is_none());
    }

    #[test]
    fn the_largest_srcset_candidate_wins() {
        let document = Html::parse_fragment(
            r#"<img src="/a.jpg" srcset="/a-201x300.jpg 201w, /a-scaled.jpg 1721w, /a-688x1024.jpg 688w">"#,
        );
        let sel = selector("img").expect("selector");
        let image = document.select(&sel).next().expect("image");
        let base = Url::parse(BASE_URL).expect("base");
        assert_eq!(
            largest_image(&base, image),
            "https://jagodibuja.com/a-scaled.jpg"
        );
    }

    #[test]
    fn entities_are_decoded_for_titles() {
        assert_eq!(unescape_entities("A &amp; B"), "A & B");
        assert_eq!(unescape_entities("&#65;"), "A");
    }
}

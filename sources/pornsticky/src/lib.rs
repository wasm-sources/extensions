#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://pornsticky.com";
const SOURCE_ID: i64 = 5_052_420_760_211_841_842;
const SOURCE_NAME: &str = "PornSticky";
const PAGE_SIZE: usize = 160;
const PHOTO_SELECTOR: &str = "#container > li > a.ss-image";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const CATEGORY_HINT: &str = "A text search leaves the category out";
const LIST_PATH: &str = "a[href*=\"/pics/\"]";
const NEXT_SELECTOR: &str = "a.next";

static UNSEARCHABLE: std::sync::LazyLock<Option<Regex>> =
    std::sync::LazyLock::new(|| Regex::new("[^a-z0-9 ]").ok());
static SPACES: std::sync::LazyLock<Option<Regex>> =
    std::sync::LazyLock::new(|| Regex::new(" +").ok());
pub struct PornSticky {
    info: SourceInfo,
    net: Net,
    categories: Mutex<Option<Vec<Category>>>,
}

#[derive(Clone)]
struct Category {
    name: String,
    slug: String,
}

impl PornSticky {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            categories: Mutex::new(None),
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn cached_categories(&self) -> Option<Vec<Category>> {
        self.categories
            .lock()
            .ok()
            .and_then(|categories| categories.clone())
    }

    async fn load_categories(&self) -> Result<Vec<Category>, SourceError> {
        if let Some(categories) = self.cached_categories() {
            return Ok(categories);
        }
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/")))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let mut categories = parse_categories(&doc, &base)?;
        categories.sort_by_key(|category| category.name.to_lowercase());
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(categories.clone());
        }
        Ok(categories)
    }

    async fn selected_category(
        &self,
        filters: &[FilterChange],
    ) -> Result<Option<String>, SourceError> {
        let state = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .filter(|state| *state > 0);
        let Some(state) = state else {
            return Ok(None);
        };
        let categories = self.load_categories().await?;
        Ok(categories
            .get(state - 1)
            .map(|category| category.slug.clone()))
    }

    async fn get_gallery_list(
        &self,
        segments: &[&str],
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let url = list_url(segments, page)?;
        let response = self.net.send(Request::get(url)).await?;
        if response.code == 410 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let response = response.success()?;
        let (mangas, has_next_link) = {
            let doc = Html::parse_document(&response.text());
            let base = Url::parse(&response.url)
                .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
            parse_gallery_list(&doc, &base)?
        };
        let has_next_page = if has_next_link {
            true
        } else if mangas.len() >= PAGE_SIZE {
            let next = list_url(segments, page + 1)?;
            let mut request = Request::get(next);
            "HEAD".clone_into(&mut request.method);
            self.net.send(request).await?.is_success()
        } else {
            false
        };
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

fn list_url(segments: &[&str], page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
        for segment in segments {
            path.push(segment);
        }
        if page > 1 {
            path.push(&page.to_string());
        }
        path.push("");
    }
    Ok(url.into())
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn normalise_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_whitespace = false;
    for character in text.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
            if last_was_whitespace {
                continue;
            }
            out.push(' ');
            last_was_whitespace = true;
        } else {
            out.push(character);
            last_was_whitespace = false;
        }
    }
    out
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    normalise_whitespace(&raw)
        .trim_matches(|character: char| character <= ' ')
        .to_owned()
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn parse_gallery_list(doc: &Html, base: &Url) -> Result<(Vec<SManga>, bool), SourceError> {
    let link_sel = parse_selector(&format!("#container > li > {LIST_PATH}"))?;
    let img_sel = parse_selector("img")?;
    let next_sel = parse_selector(NEXT_SELECTOR)?;
    let mut mangas = Vec::new();
    let mut seen = HashSet::new();
    for link in doc.select(&link_sel) {
        let url = strip_domain(&abs_url(base, link, "href"));
        let title = link
            .attr("title")
            .ok_or_else(|| SourceError::Other("missing gallery title".to_owned()))?;
        let id = url.trim_end_matches('/').rsplit('-').next().unwrap_or("");
        let title = title
            .strip_suffix(&format!(" {id}"))
            .unwrap_or(title)
            .to_owned();
        let thumbnail_url = link
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "data-src"));
        if seen.insert(url.clone()) {
            mangas.push(SManga {
                url,
                title: Some(title),
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
    }
    Ok((mangas, doc.select(&next_sel).next().is_some()))
}

fn parse_categories(doc: &Html, base: &Url) -> Result<Vec<Category>, SourceError> {
    let link_sel = parse_selector("#container > li > a")?;
    let mut categories = Vec::new();
    for link in doc.select(&link_sel) {
        let name = link
            .attr("title")
            .ok_or_else(|| SourceError::Other("missing category title".to_owned()))?;
        let slug = Url::parse(&abs_url(base, link, "href"))
            .ok()
            .and_then(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.next().map(str::to_owned))
            })
            .unwrap_or_default();
        categories.push(Category {
            name: name.to_owned(),
            slug,
        });
    }
    Ok(categories)
}

fn photos(doc: &Html) -> Result<Vec<ElementRef<'_>>, SourceError> {
    let photo_sel = parse_selector(PHOTO_SELECTOR)?;
    Ok(doc.select(&photo_sel).collect())
}

fn genres(doc: &Html) -> Result<Option<String>, SourceError> {
    let genre_sel = parse_selector(".content-categories a:not(.person)")?;
    let joined = doc
        .select(&genre_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok((!joined.is_empty()).then_some(joined))
}

fn models(doc: &Html) -> Result<Option<String>, SourceError> {
    let model_sel = parse_selector("[data-models-related]")?;
    let joined = doc
        .select(&model_sel)
        .next()
        .and_then(|element| element.attr("data-models-related"))
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|model| !model.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|models| !models.is_empty());
    Ok(joined)
}

#[async_trait]
impl Source for PornSticky {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: CATEGORY_HINT.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_gallery_list(&["search", "porn"], page).await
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
        let slug = search_slug(query);
        let name = if slug.is_empty() {
            self.selected_category(filters).await?
        } else {
            Some(slug)
        };
        let Some(name) = name else {
            return self.popular(page).await;
        };
        self.get_gallery_list(&["search", &name], page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let title_sel = parse_selector(".breadcrumbs h1")?;
        let artist_sel = parse_selector(".breadcrumbs a")?;
        let img_sel = parse_selector("img")?;
        let gallery = photos(&doc)?;
        let title = doc
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing gallery title".to_owned()))?;
        let artist = doc.select(&artist_sel).next().map(jsoup_text);
        let thumbnail_url = manga.thumbnail_url.clone().or_else(|| {
            gallery
                .first()
                .and_then(|link| link.select(&img_sel).next())
                .map(|img| abs_url(&base, img, "data-src"))
        });
        let details = SManga {
            url: manga.url.clone(),
            title: Some(title),
            artist,
            author: models(&doc)?,
            description: Some(format!("{} photos", gallery.len())),
            genre: genres(&doc)?,
            status: 2,
            thumbnail_url,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        };
        let chapter = SChapter {
            url: manga.url,
            name: "Gallery".to_owned(),
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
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
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok(photos(&doc)?
            .into_iter()
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, link, "href")),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(&url))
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
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn search_slug(query: &str) -> String {
    let lowered = query.to_lowercase();
    let without = UNSEARCHABLE.as_ref().map_or_else(
        || lowered.clone(),
        |re| re.replace_all(&lowered, "").into_owned(),
    );
    let trimmed = without.trim();
    SPACES.as_ref().map_or_else(
        || trimmed.replace(' ', "-"),
        |re| re.replace_all(trimmed, "-").into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_drop_unsearchable_characters_and_join_words() {
        assert_eq!(search_slug("Big Tits!!"), "big-tits");
        assert_eq!(search_slug("  Multiple   Spaces  "), "multiple-spaces");
        assert_eq!(search_slug("!!!"), "");
    }

    #[test]
    fn list_urls_add_the_page_only_after_the_first() {
        assert_eq!(
            list_url(&["search", "porn"], 1).unwrap(),
            "https://pornsticky.com/search/porn/"
        );
        assert_eq!(
            list_url(&["search", "porn"], 2).unwrap(),
            "https://pornsticky.com/search/porn/2/"
        );
    }

    #[test]
    fn gallery_titles_drop_the_trailing_id() {
        let doc = Html::parse_fragment(
            r#"<ul id="container"><li><a href="https://pornsticky.com/pics/a-gallery-123/" title="A gallery 123"><img data-src="https://cdn/a.jpg"></a></li></ul>"#,
        );
        let base = Url::parse("https://pornsticky.com/search/porn/").unwrap();
        let (mangas, has_next) = parse_gallery_list(&doc, &base).unwrap();
        assert!(!has_next);
        assert_eq!(mangas.first().unwrap().url, "/pics/a-gallery-123/");
        assert_eq!(mangas.first().unwrap().title.as_deref(), Some("A gallery"));
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://cdn/a.jpg")
        );
    }

    #[test]
    fn duplicate_galleries_are_kept_once() {
        let doc = Html::parse_fragment(
            r#"<ul id="container">
                <li><a href="/pics/a-1/" title="A 1"></a></li>
                <li><a href="/pics/a-1/" title="A 1"></a></li>
            </ul>"#,
        );
        let base = Url::parse("https://pornsticky.com/search/porn/").unwrap();
        assert_eq!(parse_gallery_list(&doc, &base).unwrap().0.len(), 1);
    }

    #[test]
    fn categories_take_the_first_path_segment_as_the_slug() {
        let doc = Html::parse_fragment(
            r#"<ul id="container"><li><a href="https://pornsticky.com/amateur/" title="Amateur"></a></li></ul>"#,
        );
        let base = Url::parse("https://pornsticky.com/").unwrap();
        let categories = parse_categories(&doc, &base).unwrap();
        assert_eq!(categories.first().unwrap().name, "Amateur");
        assert_eq!(categories.first().unwrap().slug, "amateur");
    }
}

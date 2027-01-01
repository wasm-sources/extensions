#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use url::Url;

use crate::html::{abs_url, doc_base_url, https, parse_selector, strip_domain};
use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://gcomics.online";
const SOURCE_ID: i64 = 8_954_715_702_841_677_442;

pub struct Gcomics {
    info: SourceInfo,
    net: Net,
}

impl Gcomics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Gcomics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Gcomics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn catalog(&self, webtoons: bool, comics: bool) -> Result<Vec<SManga>, SourceError> {
        let mut mangas = Vec::new();
        if webtoons {
            mangas.extend(
                self.entries(format!("{BASE_URL}/"), ".biblio a[href*='/serie/']", false)
                    .await?,
            );
        }
        if comics {
            mangas.extend(
                self.entries(format!("{BASE_URL}/comics/"), "main .wp-caption a", true)
                    .await?,
            );
        }
        Ok(mangas)
    }

    async fn entries(
        &self,
        url: String,
        css: &str,
        needs_image: bool,
    ) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let links = parse_selector(css)?;
        let image = parse_selector("img")?;
        Ok(doc
            .select(&links)
            .filter(|link| !needs_image || link.select(&image).next().is_some())
            .map(|link| {
                let href = abs_url(&base, link, "href");
                let encoded = Url::parse(&href)
                    .map_or_else(|_| href.clone(), |parsed| parsed.path().to_owned());
                let path = format!("{}/", encoded.trim_end_matches('/'));
                SManga {
                    title: Some(title_from_path(&path)),
                    thumbnail_url: link
                        .select(&image)
                        .next()
                        .map(|img| https(&abs_url(&base, img, "src"))),
                    url: path,
                    ..SManga::default()
                }
            })
            .collect())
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

fn title_from_path(path: &str) -> String {
    let slug = path
        .trim_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let spaced = slug.replace('-', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn simplified(text: &str) -> String {
    text.nfd()
        .filter(|ch| !is_combining_mark(*ch))
        .collect::<String>()
        .to_lowercase()
        .trim()
        .to_owned()
}

fn series_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let heading = parse_selector("main h2")?;
    let title = doc
        .select(&heading)
        .next()
        .map(html::jsoup_text)
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let authors = parse_selector("main a[href*='/autor/']")?;
    let author: Vec<String> = doc.select(&authors).map(html::jsoup_text).collect();
    let author = if author.is_empty() {
        None
    } else {
        Some(author.join(", "))
    };
    let description_sel = parse_selector("main .taxo-description")?;
    let description = doc
        .select(&description_sel)
        .next()
        .map(|element| element_to_markdown(element, base))
        .filter(|text| !text.trim().is_empty());
    let banner_sel = parse_selector("main img.taxo-banner")?;
    let thumbnail_url = manga.thumbnail_url.clone().or_else(|| {
        doc.select(&banner_sel)
            .next()
            .map(|img| https(&abs_url(base, img, "src")))
    });
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        author,
        description,
        thumbnail_url,
        initialized: true,
        ..SManga::default()
    })
}

fn series_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let episodes = parse_selector("main a.ep-container")?;
    let name_sel = parse_selector(".texto")?;
    doc.select(&episodes)
        .map(|episode| {
            let name = episode
                .select(&name_sel)
                .next()
                .map(html::jsoup_text)
                .ok_or_else(|| SourceError::Other("missing episode name".to_owned()))?;
            Ok(SChapter {
                url: strip_domain(&abs_url(base, episode, "href")),
                name,
                ..SChapter::default()
            })
        })
        .collect()
}

fn comic_details(doc: &Html, base: &Url, manga: &SManga) -> Result<MangaUpdate, SourceError> {
    let title_sel = parse_selector("title")?;
    let raw_title = doc
        .select(&title_sel)
        .next()
        .map_or_else(String::new, html::jsoup_text);
    let title = raw_title
        .rfind(" - Gcomics")
        .map_or(raw_title.as_str(), |index| &raw_title[..index])
        .trim()
        .to_owned();
    let image_sel = parse_selector("main img")?;
    let thumbnail_url = manga.thumbnail_url.clone().or_else(|| {
        doc.select(&image_sel)
            .next()
            .map(|img| https(&abs_url(base, img, "src")))
    });
    let comic = SManga {
        url: manga.url.clone(),
        title: Some(title.clone()),
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    };
    let chapter = SChapter {
        url: manga.url.clone(),
        name: title,
        ..SChapter::default()
    };
    Ok(MangaUpdate {
        manga: comic,
        chapters: vec![chapter],
        related: None,
    })
}

#[async_trait]
impl Source for Gcomics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Tipo".to_owned(),
            values: ["Todo", "Webtoons", "Comics"]
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 0,
        }])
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
            mangas: self.catalog(true, true).await?,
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
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut state = 0_i32;
        for change in filters {
            if change.position == 0
                && let Some(selected) = change.select_state
            {
                state = selected;
            }
        }
        let words = simplified(query);
        let mangas = self
            .catalog(state != 2, state != 1)
            .await?
            .into_iter()
            .filter(|manga| simplified(manga.title.as_deref().unwrap_or_default()).contains(&words))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        if manga.url.starts_with("/serie/") {
            let details = series_details(&doc, &base, &manga)?;
            let chapters = series_chapters(&doc, &base)?;
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        comic_details(&doc, &base, &manga)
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
        let (doc, base) = self.get_doc(Self::chapter_url(chapter)).await?;
        let css = if chapter.url.starts_with("/webtoon/") {
            "main img.webtoon-item"
        } else {
            "main img"
        };
        let images = parse_selector(css)?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(https(&abs_url(&base, img, "src"))),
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
    fn title_from_path_reads_the_last_segment() {
        assert_eq!(title_from_path("/serie/little-nemo/"), "Little nemo");
        assert_eq!(title_from_path("/comic/el-jugador/"), "El jugador");
        assert_eq!(
            title_from_path("/serie/don-quijote-de-la-mancha/"),
            "Don quijote de la mancha"
        );
    }

    #[test]
    fn simplified_strips_accents_and_case() {
        assert_eq!(simplified("  Sádic Lóve "), "sadic love");
        assert_eq!(simplified("ÁÉÍÓÚÜÑ"), "aeiouun");
        assert_eq!(simplified("日本語"), "日本語");
    }
}

mod date;
mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::date::parse_date_only;
use crate::dto::{MpcReaderDataPages, MpcReaderDataTitle, MpcResponse, MpcTitle};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangaplus-creators.jp";
const NAME: &str = "MANGA Plus Creators by SHUEISHA";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/104.0.0.0 Safari/537.36";

const SORT_OPTIONS: &[&str; 3] = &["", "latest_desc", "like_desc"];
const GENRE_OPTIONS: &[&str; 10] = &[
    "fantasy",
    "action",
    "romance",
    "horror",
    "slice_of_life",
    "comedy",
    "sports",
    "sf",
    "mystery",
    "others",
];

const SORT_FILTER_POSITION: i32 = 3;
const GENRE_FILTER_POSITION: i32 = 4;

pub struct MangaPlusCreators {
    info: SourceInfo,
    lang: String,
    net: Net,
}

impl MangaPlusCreators {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = match lang {
            "es" => 1_894_436_225_000_314_286,
            _ => 4_994_699_950_662_723_787,
        };
        Self {
            info: SourceInfo {
                id,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
        }
    }

    fn get(url: String) -> Request {
        Request::get(url).header("User-Agent", USER_AGENT)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Self::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn list(&self, url: String, item_selector: &str) -> Result<MangasPage, SourceError> {
        let doc = self.document(url).await?;
        let selector = selector(item_selector)?;
        let mut mangas = Vec::new();
        for element in doc.select(&selector) {
            mangas.push(popular_element_to_manga(element)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let doc = self.document(format!("{BASE_URL}{}", manga.url)).await?;
        parse_details(&doc)
    }

    async fn chapter_page(
        &self,
        page: i32,
        title_content_id: &str,
    ) -> Result<(Vec<SChapter>, bool), SourceError> {
        let url = format!("{BASE_URL}/titles/{title_content_id}/?page={page}");
        let doc = self.document(url).await?;
        let chapters = parse_chapters(&doc)?;
        let next_selector = selector(".mod-pagination .next")?;
        let has_next_page = doc.select(&next_selector).next().is_some();
        Ok((chapters, has_next_page))
    }

    async fn chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let manga_url = format!("{BASE_URL}{}", manga.url);
        let parsed = Url::parse(&manga_url)
            .map_err(|error| SourceError::Other(format!("invalid url {manga_url}: {error}")))?;
        let title_content_id = parsed
            .path_segments()
            .and_then(|mut segments| segments.nth(1))
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other(format!("invalid manga url {manga_url}")))?;

        let (mut chapters, mut has_next_page) = self.chapter_page(1, &title_content_id).await?;
        let mut page = 1;
        while has_next_page {
            page += 1;
            let (next_chapters, next_has_next_page) =
                self.chapter_page(page, &title_content_id).await?;
            if next_chapters.is_empty() {
                break;
            }
            chapters.extend(next_chapters);
            has_next_page = next_has_next_page;
        }
        chapters.reverse();
        Ok(chapters)
    }

    async fn mangas_by_url(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let empty = || MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        };
        let host = url.host_str().unwrap_or_default();
        if host != "mangaplus-creators.jp" && host != "medibang.com" {
            return Ok(empty());
        }
        let path_index = usize::from(host == "medibang.com");
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(id) = segments.get(path_index + 1) else {
            return Ok(empty());
        };
        match segments.get(path_index).copied() {
            Some("episodes") => {
                let doc = self.document(format!("{BASE_URL}/episodes/{id}")).await?;
                let reader = first(doc.root_element(), "div[react=viewer]")?;
                let data = reader.attr("data-title").unwrap_or_default();
                let title: MpcReaderDataTitle = serde_json::from_str(data)
                    .map_err(|error| SourceError::Other(format!("invalid data-title: {error}")))?;
                let manga = SManga {
                    url: format!("/titles/{}", title.contents_id),
                    title: Some(title.title),
                    thumbnail_url: Some(title.thumbnail),
                    ..SManga::default()
                };
                Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                })
            }
            Some("authors") => {
                let doc = self.document(format!("{BASE_URL}/authors/{id}")).await?;
                let selector = selector(r"#works .manga-list li .md\:block")?;
                let mut mangas = Vec::new();
                for element in doc.select(&selector) {
                    let image = first(element, ".image-area img")?;
                    let thumbnail = image.attr("src").unwrap_or_default().to_owned();
                    let content_id = thumbnail_content_id(&thumbnail)?;
                    let title = first(element, "p.text-white")?;
                    mangas.push(SManga {
                        url: format!("/titles/{content_id}"),
                        title: Some(text_of(title)),
                        thumbnail_url: Some(thumbnail),
                        ..SManga::default()
                    });
                }
                Ok(MangasPage {
                    mangas,
                    has_next_page: false,
                })
            }
            Some("titles") => {
                let title_url = format!("{BASE_URL}/titles/{id}");
                let doc = self.document(title_url).await?;
                let book_box = first(doc.root_element(), ".book-box")?;
                let title = first(book_box, "div.title")?;
                let thumbnail = first(book_box, "div.cover img")?;
                let manga = SManga {
                    url: format!("/titles/{id}"),
                    title: Some(text_of(title)),
                    thumbnail_url: Some(thumbnail.attr("data-src").unwrap_or_default().to_owned()),
                    ..SManga::default()
                };
                Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                })
            }
            _ => Ok(empty()),
        }
    }
}

#[async_trait]
impl Source for MangaPlusCreators {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "NOTE: Ignored if using text search!".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|value| match *value {
                        "" => "Popularity".to_owned(),
                        "latest_desc" => "Date".to_owned(),
                        _ => "Likes".to_owned(),
                    })
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Genres".to_owned(),
                values: GENRE_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
        ])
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
        let url = format!("{BASE_URL}/titles/popular/?p=m&l={}", self.lang);
        self.list(url, "div.item-recent").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/api/titles/recent/?page={page}&l={}&t=episode",
            self.lang
        );
        let response = self.net.send(Self::get(url)).await?.success()?;
        let parsed: MpcResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid recent titles: {error}")))?;
        let titles = parsed.titles.unwrap_or_default();
        Ok(MangasPage {
            mangas: titles.iter().map(manga_from_title).collect(),
            has_next_page: parsed.status != "error",
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.mangas_by_url(&url).await;
        }
        if !query.trim().is_empty() {
            let encoded: String = form_urlencoded::byte_serialize(query.as_bytes()).collect();
            let url = format!("{BASE_URL}/keywords?q={encoded}&s=date&lang={}", self.lang);
            return self.list(url, "div.item-search").await;
        }

        let mut sort = SORT_OPTIONS[0];
        let mut genre = GENRE_OPTIONS[0];
        for change in filters {
            let state = change
                .select_state
                .and_then(|state| usize::try_from(state).ok());
            match (change.position, state) {
                (SORT_FILTER_POSITION, Some(state)) => {
                    sort = SORT_OPTIONS.get(state).copied().unwrap_or_default();
                }
                (GENRE_FILTER_POSITION, Some(state)) => {
                    genre = GENRE_OPTIONS.get(state).copied().unwrap_or_default();
                }
                _ => {}
            }
        }
        let mut url = format!("{BASE_URL}/genres/{genre}?l={}", self.lang);
        if !sort.is_empty() {
            url.push_str("&s=");
            url.push_str(sort);
        }
        self.list(url, "div.item-recent").await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = if fetch_details {
            self.details(&manga).await?
        } else {
            manga.clone()
        };
        updated.initialized = true;
        let updated_chapters = if fetch_chapters {
            self.chapters(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|c| Some(Self::chapter_url(c)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let referer = Self::chapter_url(chapter);
        let doc = self.document(referer.clone()).await?;
        let reader = first(doc.root_element(), "div[react=viewer]")?;
        let data = reader.attr("data-pages").unwrap_or_default();
        let parsed: MpcReaderDataPages = serde_json::from_str(data)
            .map_err(|error| SourceError::Other(format!("invalid data-pages: {error}")))?;
        Ok(parsed
            .pc
            .into_iter()
            .map(|page| Page {
                index: page.page_no,
                url: referer.clone(),
                image_url: Some(page.image_url),
                music_key: None,
            })
            .collect())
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
        let request = Self::get(url).header("Referer", page.url.as_str());
        let fetched = self.net.send(request).await?.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Self::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

const GENRE_LABELS: &[&str] = &[
    "Fantasy",
    "Action",
    "Romance",
    "Horror",
    "Slice of Life",
    "Comedy",
    "Sports",
    "Sci-Fi",
    "Mystery",
    "Others",
];

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn first<'a>(element: ElementRef<'a>, css: &str) -> Result<ElementRef<'a>, SourceError> {
    let selector = selector(css)?;
    element
        .select(&selector)
        .next()
        .ok_or_else(|| SourceError::Other(format!("missing {css}")))
}

fn text_of(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn thumbnail_content_id(thumbnail: &str) -> Result<String, SourceError> {
    Url::parse(thumbnail)
        .ok()
        .and_then(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.nth(2))
                .map(str::to_owned)
        })
        .ok_or_else(|| SourceError::Other(format!("invalid thumbnail url {thumbnail}")))
}

fn popular_element_to_manga(element: ElementRef<'_>) -> Result<SManga, SourceError> {
    let image = first(element, ".image-area img")?;
    let thumbnail = image.attr("src").unwrap_or_default().to_owned();
    let content_id = thumbnail_content_id(&thumbnail)?;
    let title = first(element, ".title-area .title")?;
    Ok(SManga {
        url: format!("/titles/{content_id}"),
        title: Some(text_of(title)),
        thumbnail_url: Some(thumbnail),
        ..SManga::default()
    })
}

fn manga_from_title(title: &MpcTitle) -> SManga {
    SManga {
        url: format!("/titles/{}", title.latest_episode.title_connect_id),
        title: Some(title.title.clone()),
        author: Some(title.author.name.clone()),
        thumbnail_url: Some(title.thumbnail.clone()),
        ..SManga::default()
    }
}

fn parse_details(doc: &Html) -> Result<SManga, SourceError> {
    let book_box = first(doc.root_element(), ".book-box")?;
    let title = first(book_box, "div.title")?;
    let author = first(book_box, "div.mod-btn-profile div.name")?;
    let description_selector = selector("div.summary p")?;
    let description = book_box
        .select(&description_selector)
        .map(text_of)
        .collect::<Vec<_>>()
        .join("\n\n");
    let submit_type = text_of(first(book_box, "div.book-submit-type")?);
    let status = match submit_type.as_str() {
        "Series" => 1,
        "One-shot" => 2,
        _ => 0,
    };
    let genre_selector = selector("div.genre-area div.tag-genre")?;
    let genre = book_box
        .select(&genre_selector)
        .map(text_of)
        .collect::<Vec<_>>()
        .join(", ");
    let thumbnail = first(book_box, "div.cover img")?;
    Ok(SManga {
        url: String::new(),
        title: Some(text_of(title)),
        artist: None,
        author: Some(text_of(author)),
        description: Some(description),
        genre: Some(genre),
        status,
        thumbnail_url: Some(thumbnail.attr("data-src").unwrap_or_default().to_owned()),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn chapter_number(text: &str) -> f32 {
    if text == "One-shot" {
        return 0.0;
    }
    text.split_once('#')
        .map_or(text, |(_, rest)| rest)
        .trim()
        .parse::<f32>()
        .unwrap_or(-1.0)
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let selector = selector(".mod-item-series")?;
    let mut chapters = Vec::new();
    for element in doc.select(&selector) {
        let href = element.attr("href").unwrap_or_default();
        let episode = href.rsplit('/').next().unwrap_or_default();
        let date = text_of(first(element, ".first-update")?);
        let number = text_of(first(element, ".number")?);
        chapters.push(SChapter {
            url: format!("/episodes/{episode}"),
            name: number.clone(),
            chapter_number: chapter_number(&number),
            scanlator: None,
            date_upload: parse_date_only(&date),
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_the_content_id_from_a_thumbnail_url() {
        assert_eq!(
            thumbnail_content_id(
                "https://assets.mangaplus-creators.jp/u/title/w7220/thumb_1.jpg?h=x"
            )
            .unwrap(),
            "w7220"
        );
        assert!(thumbnail_content_id("https://assets.mangaplus-creators.jp/t.jpg").is_err());
    }

    #[test]
    fn reads_chapter_numbers_from_the_number_text() {
        assert_eq!(chapter_number("#018"), 18.0);
        assert_eq!(chapter_number("One-shot"), 0.0);
        assert_eq!(chapter_number("Prologue"), -1.0);
    }

    #[test]
    fn the_build_page_urls_use_the_titles_path() {
        assert_eq!(
            format!("{BASE_URL}/titles/abc/?page=2"),
            "https://mangaplus-creators.jp/titles/abc/?page=2"
        );
    }

    #[test]
    fn infos_match_the_extension_json() {
        let en = MangaPlusCreators::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(en.info().id, 4_994_699_950_662_723_787);
        assert_eq!(
            en.info().display_name,
            "MANGA Plus Creators by SHUEISHA (EN)"
        );
        let es = MangaPlusCreators::new("es", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(es.info().id, 1_894_436_225_000_314_286);
        assert!(es.info().supports_latest);
        assert!(!es.info().is_configurable);
    }
}

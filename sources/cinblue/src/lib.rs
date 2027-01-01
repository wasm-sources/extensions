mod dto;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{BookDto, SearchDto};
use crate::markdown::Description;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://same.yui.pw/api/v6";
const BASE_URL: &str = "https://cin.blue";
const SORT_OPTIONS: &[(&str, &str); 4] = &[
    ("Popular: today", "popular-today"),
    ("Popular: this week", "popular-weekly"),
    ("Popular: all time", "popular"),
    ("Recent", "date"),
];

pub struct CinBlue {
    info: SourceInfo,
    lang: String,
    net: Net,
}

impl CinBlue {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = match lang {
            "en" => 6_252_997_692_648_633_798,
            "ja" => 282_017_109_666_936_520,
            "zh" => 7_995_694_354_716_275_847,
            _ => 5_232_709_760_718_559_121,
        };
        Self {
            info: SourceInfo {
                id,
                name: "Cin.blue".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Cin.blue ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
        }
    }

    fn language(&self) -> Option<&'static str> {
        match self.lang.as_str() {
            "en" => Some("english"),
            "ja" => Some("japanese"),
            "zh" => Some("chinese"),
            _ => None,
        }
    }

    fn search_url(&self, page: i32, query: &str, sort: &str) -> Result<String, SourceError> {
        let mut terms: Vec<String> = Vec::new();
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            terms.push(trimmed.to_owned());
        }
        if let Some(language) = self.language() {
            terms.push(format!("language:\"{language}\""));
        }
        let terms = if terms.is_empty() {
            "-".to_owned()
        } else {
            terms.join(" ")
        };
        let mut url = Url::parse(API_URL)
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push("search")
            .push(&terms)
            .push(&page.to_string())
            .push(sort);
        Ok(url.to_string())
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let url = self.search_url(page, query, sort)?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let result: SearchDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = result
            .result
            .iter()
            .map(|gallery| {
                Ok(SManga {
                    url: gallery.id().to_string(),
                    title: Some(gallery.title().main()?.to_owned()),
                    thumbnail_url: gallery.thumbnail().map(str::to_owned),
                    ..SManga::default()
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: i64::from(page) < result.num_pages,
        })
    }

    async fn get_book(&self, id: &str) -> Result<BookDto, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{API_URL}/book/{id}")))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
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

fn to_manga(book: &BookDto, lang: &str) -> Result<SManga, SourceError> {
    let mut description = Description::default();
    description.field("Parodies", &book.tag_names("parody"));
    description.field("Characters", &book.tag_names("character"));
    description.field("Groups", &book.tag_names("group"));
    description.field("Languages", &book.tag_names("language"));
    description.field("Categories", &book.tag_names("category"));
    description.field("Pages", &[book.num_pages().to_string()]);
    description.alt_titles(&book.title().others());
    Ok(SManga {
        url: book.id().to_string(),
        title: Some(book.title().main()?.to_owned()),
        thumbnail_url: book.thumbnail().map(str::to_owned),
        artist: book.artist(),
        author: book.author(),
        alt_titles: book.title().others(),
        genres: book.tag_names("tag"),
        language: if lang == "all" {
            ext_common::metadata::to_manga_language(
                book.tag_names("language")
                    .iter()
                    .filter_map(|s| language_tag(s)),
            )
        } else {
            None
        },
        extra_info: [
            ("Parodies", Some(book.tag_names("parody").join(", "))),
            ("Characters", Some(book.tag_names("character").join(", "))),
            ("Groups", Some(book.tag_names("group").join(", "))),
            ("Pages", Some(book.num_pages().to_string())),
            ("Languages", Some(book.tag_names("language").join(", "))),
            ("Categories", Some(book.tag_names("category").join(", "))),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|s| !s.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.into(),
                    value,
                })
        })
        .collect(),
        genre: book.genre(),
        description: description.build(),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

fn to_chapter(book: &BookDto) -> SChapter {
    SChapter {
        url: book.id().to_string(),
        name: "Chapter".to_owned(),
        scanlators: book.scanlator().into_iter().collect(),
        scanlator: book.scanlator(),
        date_upload: book.date_upload(),
        ..SChapter::default()
    }
}

#[async_trait]
impl Source for CinBlue {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Tags can be searched with tag:\"name\", artist:\"name\", parody:\"name\"... and left out with -tag:\"name\"".to_owned(),
            },
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", "popular-today").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", "date").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim()) {
            let mut mangas = Vec::new();
            let mut segments = url.path_segments().into_iter().flatten();
            if url.host_str() == Some("cin.blue")
                && matches!(segments.next(), Some("g" | "v"))
                && let Some(id) = segments.next().and_then(|s| s.parse::<i32>().ok())
            {
                let book = self.get_book(&id.to_string()).await?;
                if self.language().is_none_or(|lang| {
                    book.tag_names("language")
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(lang))
                }) {
                    mangas.push(to_manga(&book, &self.lang)?);
                }
            }
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let sort = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|index| SORT_OPTIONS.get(index))
            .map_or(SORT_OPTIONS[0].1, |(_, value)| *value);
        self.search_page(page, query, sort).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let book = self.get_book(&manga.url).await?;
        let mut details = to_manga(&book, &self.lang)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![to_chapter(&book)],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/v/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/v/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let book = self.get_book(&chapter.url).await?;
        Ok(book
            .pages()
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.t.clone()),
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn language_tag(name: &str) -> Option<&'static str> {
    include_str!("languages.txt")
        .lines()
        .filter_map(|line| line.split_once('='))
        .find_map(|(label, code)| label.eq_ignore_ascii_case(name.trim()).then_some(code))
}
#[cfg(test)]
mod tests {
    use super::*;

    fn source(lang: &str) -> CinBlue {
        CinBlue::new(lang, Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0))
    }

    #[test]
    fn search_urls_put_the_terms_in_the_path() {
        let all = source("all");
        assert_eq!(
            all.search_url(2, "", "popular-today").ok().as_deref(),
            Some("https://same.yui.pw/api/v6/search/-/2/popular-today")
        );
        let english = source("en");
        assert_eq!(
            english.search_url(1, " love ", "date").ok().as_deref(),
            Some("https://same.yui.pw/api/v6/search/love%20language:%22english%22/1/date")
        );
    }
}

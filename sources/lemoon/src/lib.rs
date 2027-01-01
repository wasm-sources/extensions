mod dto;
mod filters;
mod markdown;
mod query;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::dto::{ComicDetailsDto, ComicDto, ContentDto, EpisodeDto, PageDto};
use crate::filters::{build_filters, genre_name, selected_genres};
use crate::markdown::MarkdownDescription;
use crate::query::append_query;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lemoon.io";
const API_URL: &str = "https://api-srv.lemoon.io/api";
const SOURCE_ID: i64 = 2_363_849_104_410_739_815;
const PAGE_SIZE: i32 = 30;
const NEW_RELEASES_COLLECTION: &str = "1685422489-new-releases";
const MATURE_MESSAGE: &str = "Mature episode: log in to LEMOON in WebView to read it";

static ORIGINAL_COVER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^https://[^/]+/comic-cover/[^/]+").ok());

pub struct Lemoon {
    info: SourceInfo,
    net: Net,
}

impl Lemoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Lemoon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Lemoon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(
                Request::get(url.to_owned())
                    .header("app-name-code", "lemoon-web")
                    .header("app-version", "2.0.0"),
            )
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json from {url}: {error}")))
    }

    async fn get_all_pages<T: DeserializeOwned>(&self, base: &str) -> Result<Vec<T>, SourceError> {
        let mut items = Vec::new();
        let mut page = 0;
        loop {
            page += 1;
            let url = append_query(base, &[("pageNumber", page.to_string())]);
            let data: PageDto<T> = self.get_json(&url).await?;
            let has_next = data.has_next_page();
            items.extend(data.items);
            if !has_next {
                return Ok(items);
            }
        }
    }

    async fn get_comic_page(&self, base: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = append_query(
            base,
            &[
                ("pageNumber", page.to_string()),
                ("pageSize", PAGE_SIZE.to_string()),
            ],
        );
        let data: PageDto<ComicDto> = self.get_json(&url).await?;
        let has_next_page = data.has_next_page();
        Ok(MangasPage {
            mangas: data.items.into_iter().map(comic_to_manga).collect(),
            has_next_page,
        })
    }

    fn comic_list_url() -> String {
        append_query(
            &format!("{API_URL}/comic"),
            &[("format", "webtoon".to_owned())],
        )
    }

    async fn get_details(&self, id: &str) -> Result<SManga, SourceError> {
        let dto: ComicDetailsDto = self.get_json(&format!("{API_URL}/comic/{id}")).await?;
        Ok(details_to_manga(&dto))
    }

    async fn get_episodes(&self, comic_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let base = append_query(
            &format!("{API_URL}/episode"),
            &[
                ("comicTranslation", comic_id.to_owned()),
                ("order", "position-desc".to_owned()),
                ("pageSize", "100".to_owned()),
            ],
        );
        let episodes: Vec<EpisodeDto> = self.get_all_pages(&base).await?;
        Ok(episodes
            .into_iter()
            .map(|episode| {
                let episode = episode.into_episode();
                let mut memo = serde_json::Map::new();
                memo.insert("locked".to_owned(), Value::Bool(episode.locked));
                memo.insert("mature".to_owned(), Value::Bool(episode.mature));
                SChapter {
                    url: episode.url,
                    name: episode.name,
                    number: Some(episode.number.to_string()),
                    content_access: if episode.locked || episode.mature {
                        ext_common::api::ContentAccess::Locked
                    } else {
                        ext_common::api::ContentAccess::Open
                    },
                    chapter_number: episode.number,
                    scanlator: None,
                    date_upload: episode.date_upload,
                    memo,
                    ..Default::default()
                }
            })
            .collect())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

fn comic_to_manga(comic: ComicDto) -> SManga {
    let (url, title, thumbnail_url) = comic.into_parts();
    SManga {
        url,
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    }
}

fn details_to_manga(dto: &ComicDetailsDto) -> SManga {
    let mut description = MarkdownDescription::default();
    description.description(dto.description());
    description.field("Language", Some(&language_name(dto.locale())));
    let genre = dto
        .categories()
        .iter()
        .map(|category| genre_name(category))
        .collect::<Vec<_>>()
        .join(", ");
    let status = match dto.status() {
        "published" => 1,
        "completed" => 2,
        "paused" => 6,
        "canceled" => 5,
        _ => 0,
    };
    SManga {
        url: dto.public_id().to_owned(),
        title: Some(dto.title().to_owned()),
        thumbnail_url: dto.cover_url(),
        artist: None,
        author: dto.author(),
        description: description.build(),
        genres: genre
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        language: Some(dto.locale().to_owned()),
        extra_info: [("Language", Some(language_name(dto.locale())))]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.to_owned(),
                        value,
                    })
            })
            .collect(),
        genre: if genre.is_empty() { None } else { Some(genre) },
        status,
        update_strategy: if status == 2 {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        },
        initialized: true,
        memo: serde_json::Map::new(),
        ..Default::default()
    }
}

fn language_name(tag: &str) -> String {
    let language = tag
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let name = match language.as_str() {
        "en" => "English",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "it" => "Italian",
        "pt" => "Portuguese",
        "id" => "Indonesian",
        "th" => "Thai",
        "vi" => "Vietnamese",
        "zh" => "Chinese",
        "ja" => "Japanese",
        "ko" => "Korean",
        "ru" => "Russian",
        "ar" => "Arabic",
        "tr" => "Turkish",
        "ms" => "Malay",
        "hi" => "Hindi",
        "pl" => "Polish",
        "nl" => "Dutch",
        "sv" => "Swedish",
        "uk" => "Ukrainian",
        "ro" => "Romanian",
        "hu" => "Hungarian",
        "cs" => "Czech",
        "el" => "Greek",
        "he" => "Hebrew",
        "fa" => "Persian",
        "bn" => "Bengali",
        "ta" => "Tamil",
        "te" => "Telugu",
        _ => return tag.to_owned(),
    };
    name.to_owned()
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: scraper::ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &url::Url, el: scraper::ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<url::Url, SourceError> {
    let parsed = url::Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base) = doc.select(&selector).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn original_cover(url: &str) -> Option<String> {
    ORIGINAL_COVER
        .as_ref()
        .and_then(|re| re.find(url))
        .map(|found| found.as_str().to_owned())
}

fn card_to_manga(card: scraper::ElementRef<'_>, base: &url::Url) -> Result<SManga, SourceError> {
    let href = abs_url(base, card, "href");
    let url = url::Url::parse(&href)
        .ok()
        .and_then(|parsed| {
            parsed
                .path_segments()
                .and_then(|mut segments| segments.next_back())
                .map(|slug| slug.split('-').next().unwrap_or_default().to_owned())
        })
        .ok_or_else(|| SourceError::Other(format!("invalid series link {href}")))?;
    let title = card
        .select(&parse_selector("h2")?)
        .next()
        .map_or_else(String::new, jsoup_text);
    let thumbnail_url = card
        .select(&parse_selector("img")?)
        .next()
        .map(|image| abs_url(base, image, "src"))
        .and_then(|url| original_cover(&url));
    Ok(SManga {
        url,
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

#[async_trait]
impl Source for Lemoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        self.get_comic_page(&Self::comic_list_url(), page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/collections/{NEW_RELEASES_COLLECTION}"
            )))
            .await?
            .success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        let selector =
            parse_selector("section[aria-labelledby=collection-heading] a[href*='/series/']")?;
        let mangas = document
            .select(&selector)
            .map(|card| card_to_manga(card, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::comic_list_url();
        let query = query.trim();
        if !query.is_empty() {
            url = append_query(&url, &[("keywords", query.to_owned())]);
        }
        for genre in selected_genres(filters) {
            url = append_query(&url, &[("categories[]", genre)]);
        }
        self.get_comic_page(&url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            self.get_details(&manga.url).await?
        } else {
            SManga {
                initialized: true,
                ..manga.clone()
            }
        };
        let chapters = if fetch_chapters {
            self.get_episodes(&manga.url).await?
        } else {
            chapters
        };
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
            manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let flag = |key: &str| chapter.memo.get(key).and_then(Value::as_bool) == Some(true);
        if flag("mature") {
            return Err(SourceError::Other(MATURE_MESSAGE.to_owned()));
        }
        if flag("locked") {
            return Ok(Vec::new());
        }
        let episode_id = chapter.url.rsplit('/').next().unwrap_or_default();
        let base = append_query(
            &format!("{API_URL}/episode/{episode_id}/content"),
            &[
                ("order", "position-asc".to_owned()),
                ("pageSize", "60".to_owned()),
            ],
        );
        let contents: Vec<ContentDto> = self.get_all_pages(&base).await?;
        Ok(contents
            .into_iter()
            .enumerate()
            .map(|(index, content)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(content.into_url()),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
    fn the_language_field_uses_the_english_language_name() {
        assert_eq!(language_name("en"), "English");
        assert_eq!(language_name("pt-BR"), "Portuguese");
        assert_eq!(language_name("zh-Hans"), "Chinese");
        assert_eq!(language_name("xx"), "xx");
    }

    #[test]
    fn an_original_cover_is_the_prefix_of_the_resized_one() {
        assert_eq!(
            original_cover(
                "https://cdn.lemoon.io/comic-cover/6afd048e101b8871895727.jpg/w_640,q_60/x.webp"
            )
            .as_deref(),
            Some("https://cdn.lemoon.io/comic-cover/6afd048e101b8871895727.jpg")
        );
        assert_eq!(original_cover("https://cdn.lemoon.io/other/x.webp"), None);
    }

    #[test]
    fn a_published_comic_is_ongoing_and_updates_always() {
        let json = r#"{"public_id":"1","title":"Flower","description":"A description.",
            "status":"published","locale":"en","cover_image":null,
            "comic":{"categories":["boys_love"],"created_by":{"profile":null}}}"#;
        let dto: ComicDetailsDto = serde_json::from_str(json).unwrap();
        let manga = details_to_manga(&dto);
        assert_eq!(manga.status, 1);
        assert_eq!(manga.genre.as_deref(), Some("Boys Love"));
        assert_eq!(
            manga.description.as_deref(),
            Some("A description.\n\n**Language:** English")
        );
        assert_eq!(manga.update_strategy, UpdateStrategy::AlwaysUpdate);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;

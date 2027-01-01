#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://thegirlfromrandomchatting.com";
const SOURCE_ID: i64 = 7_628_399_752_617_522_749;
const MANGA_PATH: &str = "the-girl-from-random-chatting";
const MANGA_TITLE: &str = "The Girl from Random Chatting";
const AUTHOR: &str = "Eun Hyuk, Park";
const GENRE: &str = "Action, Drama, Comedy, Romance, Slice of Life, Shounen, Harem";
const CHAPTERS_PATH: &str = "/wp-json/mg/v1/chapters-list";
const SEARCH_TITLE: &str = "the girl from random chatting";
const DESCRIPTION: &str = "If you lived through – or are still living through – high school, you can relate to Joon-Woo. An outcast and a loner, his only joy comes from the hours he spends on his phone, randomly chatting with strangers. It’s all weird and meaningless, until Joon-Woo strikes gold – as he’s matched in a private chat with a pretty young girl his age. Jackpot! But when he discovers that this same pretty girl is actually his classmate Seung Ah, things get a little too real for a guy who’s never even remotely been kissed.\n(sourced from Webtoon)";

static COVER_FIGURE: LazyLock<Option<Selector>> = LazyLock::new(|| {
    Selector::parse("figure.wp-block-gallery figure.wp-block-image:last-child").ok()
});
static PAGE_NOSCRIPTS: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("p > noscript").ok());
static NOSCRIPT: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("noscript").ok());
static IMG: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("img").ok());

#[derive(Deserialize)]
struct ChapterDto {
    title: String,
    date: String,
    url: String,
}

impl ChapterDto {
    fn to_schapter(&self) -> Result<SChapter, SourceError> {
        let url = Url::parse(&self.url)
            .map_err(|error| SourceError::Other(error.to_string()))?
            .path_segments()
            .and_then(|mut segments| {
                segments
                    .rfind(|segment| !segment.is_empty())
                    .map(str::to_owned)
            })
            .ok_or_else(|| SourceError::Other(format!("no chapter slug in {}", self.url)))?;
        let name = self
            .title
            .split(", ")
            .nth(1)
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other(format!("no chapter name in {}", self.title)))?;
        let number = name
            .split(' ')
            .nth(1)
            .and_then(|number| number.parse::<f32>().ok())
            .ok_or_else(|| SourceError::Other(format!("no chapter number in {name}")))?;
        Ok(SChapter {
            url,
            name,
            chapter_number: number,
            date_upload: parse_instant(&self.date),
            scanlator: None,
            memo: serde_json::Map::new(),
            ..Default::default()
        })
    }
}

pub struct TheGirlFromRandomChattingMangaOnline {
    info: SourceInfo,
    net: Net,
}

impl TheGirlFromRandomChattingMangaOnline {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "The Girl from Random Chatting Manga Online".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!(
                    "The Girl from Random Chatting Manga Online ({})",
                    lang.to_uppercase()
                ),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn create_manga(&self) -> Result<SManga, SourceError> {
        let doc = self.get_document(format!("{BASE_URL}/")).await?;
        let thumbnail_url = COVER_FIGURE
            .as_ref()
            .and_then(|cover| doc.select(cover).next())
            .and_then(|figure| figure.select(NOSCRIPT.as_ref()?).next())
            .and_then(|noscript| {
                fragment_images(&noscript.text().collect::<String>())
                    .first()
                    .cloned()
            });
        Ok(SManga {
            url: MANGA_PATH.to_owned(),
            title: Some(MANGA_TITLE.to_owned()),
            thumbnail_url,
            artist: Some(AUTHOR.to_owned()),
            author: Some(AUTHOR.to_owned()),
            status: 2,
            description: Some(DESCRIPTION.to_owned()),
            genre: Some(GENRE.to_owned()),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        })
    }

    async fn fetch_chapters(&self) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{CHAPTERS_PATH}")))
            .await?
            .success()?;
        let chapters: Vec<ChapterDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        chapters.iter().map(ChapterDto::to_schapter).collect()
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/manga/{}", chapter.url)
    }
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn fragment_images(raw: &str) -> Vec<String> {
    let Some(sel) = IMG.as_ref() else {
        return Vec::new();
    };
    Html::parse_fragment(raw)
        .select(sel)
        .filter_map(|img| img.attr("src"))
        .map(str::to_owned)
        .collect()
}

#[async_trait]
impl Source for TheGirlFromRandomChattingMangaOnline {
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
            mangas: vec![self.create_manga().await?],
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
        let mangas = if SEARCH_TITLE.contains(&query.to_lowercase()) {
            vec![self.create_manga().await?]
        } else {
            Vec::new()
        };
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
            self.create_manga().await?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters().await?
        } else {
            chapters
        };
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
            manga.map(|_| BASE_URL.to_owned()),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let doc = self.get_document(Self::chapter_url(chapter)).await?;
        let sel = PAGE_NOSCRIPTS
            .as_ref()
            .ok_or_else(|| SourceError::Other("invalid selector p > noscript".to_owned()))?;
        Ok(doc
            .select(sel)
            .flat_map(|noscript| fragment_images(&noscript.text().collect::<String>()))
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dto(title: &str, date: &str, url: &str) -> ChapterDto {
        ChapterDto {
            title: title.to_owned(),
            date: date.to_owned(),
            url: url.to_owned(),
        }
    }

    #[test]
    fn chapters_read_the_slug_name_number_and_instant() {
        let chapter = dto(
            "The Girl from Random Chatting, Chapter 351",
            "2026-03-07T17:07:57+00:00",
            "https://thegirlfromrandomchatting.com/manga/the-girl-from-random-chatting-chapter-351/",
        )
        .to_schapter()
        .expect("chapter");
        assert_eq!(chapter.url, "the-girl-from-random-chatting-chapter-351");
        assert_eq!(chapter.name, "Chapter 351");
        assert_eq!(chapter.chapter_number, 351.0);
        assert_eq!(chapter.date_upload, 1_772_903_277_000);
    }

    #[test]
    fn bad_dates_fall_back_to_zero() {
        assert_eq!(parse_instant("not a date"), 0);
        assert_eq!(parse_instant("2026-03-07T17:07:57Z"), 1_772_903_277_000);
    }

    #[test]
    fn chapters_without_a_name_or_number_fail() {
        assert!(
            dto(
                "no comma",
                "2026-03-07T17:07:57Z",
                "https://x.test/manga/a/"
            )
            .to_schapter()
            .is_err()
        );
        assert!(
            dto(
                "Series, Chapter",
                "2026-03-07T17:07:57Z",
                "https://x.test/manga/a/"
            )
            .to_schapter()
            .is_err()
        );
    }

    #[test]
    fn cover_prefers_the_last_gallery_figure() {
        let doc = Html::parse_document(
            r#"<figure class="wp-block-gallery">
                 <figure class="wp-block-image"><noscript><img src="https://x.test/one.webp"></noscript></figure>
                 <figure class="wp-block-image"><noscript><img src="https://x.test/two.webp"></noscript></figure>
               </figure>"#,
        );
        let figure = doc
            .select(COVER_FIGURE.as_ref().expect("selector"))
            .next()
            .expect("figure");
        let raw: String = figure
            .select(NOSCRIPT.as_ref().expect("selector"))
            .next()
            .expect("noscript")
            .text()
            .collect();
        assert_eq!(
            fragment_images(&raw).first().map(String::as_str),
            Some("https://x.test/two.webp")
        );
    }

    #[test]
    fn noscript_fragments_keep_the_image_order() {
        let raw = r#"<img src="https://x.test/a.png"><img src="https://x.test/b.png">"#;
        assert_eq!(
            fragment_images(raw),
            ["https://x.test/a.png", "https://x.test/b.png"]
        );
    }

    #[test]
    fn page_urls_use_the_manga_path() {
        let chapter = SChapter {
            url: "chapter-1".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            TheGirlFromRandomChattingMangaOnline::chapter_url(&chapter),
            "https://thegirlfromrandomchatting.com/manga/chapter-1"
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://randowis.com";
const SOURCE_ID: i64 = 1_502_370_949_450_941_405;
const DATE_PATTERN: &str = "%d/%m/%Y";
const POSTS: &str = ".has-post-thumbnail";
const POST_TITLE: &str = ".elementor-post__title a";
const POST_DATE: &str = ".elementor-post-date";
const NEXT: &str = ".next";
const PAGE_IMAGES: &str = ".elementor-widget-theme-post-content img";

static POSTS_SELECTOR: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse(POSTS).ok());
static POST_TITLE_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(POST_TITLE).ok());
static POST_DATE_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(POST_DATE).ok());
static NEXT_SELECTOR: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse(NEXT).ok());
static PAGE_IMAGES_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(PAGE_IMAGES).ok());

pub struct Randowiz {
    info: SourceInfo,
    net: Net,
}

fn create_mangas() -> Vec<SManga> {
    vec![
        SManga {
            url: "/category/we-live-in-an-mmo/".to_owned(),
            title: Some("Randowiz: We live in an MMO!?".to_owned()),
            artist: Some("Randowiz".to_owned()),
            author: Some("Randowiz".to_owned()),
            status: 1,
            description: Some(
                "The world of 'Mamuon' where players and NPC's live together in harmony. Or do they? DO THEY?"
                    .to_owned(),
            ),
            thumbnail_url: Some(
                "https://i0.wp.com/randowis.com/wp-content/uploads/2016/02/MMO_CHP_001_CSP_000.jpg?resize=800%2C800&ssl=1"
                    .to_owned(),
            ),
            ..SManga::default()
        },
        SManga {
            url: "/category/short-comics/".to_owned(),
            title: Some("Randowiz: Short comics".to_owned()),
            artist: Some("Randowiz".to_owned()),
            author: Some("Randowiz".to_owned()),
            status: 1,
            description: Some("So short that i have to compensate..".to_owned()),
            thumbnail_url: Some(
                "https://i0.wp.com/randowis.com/wp-content/uploads/2021/10/Images_PNGs_Site_BOT-SUPPORT.png"
                    .to_owned(),
            ),
            ..SManga::default()
        },
        SManga {
            url: "/category/art/".to_owned(),
            title: Some("Randowiz: Illustations".to_owned()),
            artist: Some("Randowiz".to_owned()),
            author: Some("Randowiz".to_owned()),
            status: 1,
            description: Some("You like draw? I give you draw.".to_owned()),
            thumbnail_url: Some(
                "https://i0.wp.com/randowis.com/wp-content/uploads/2021/05/colour-studies-021-post.jpg"
                    .to_owned(),
            ),
            ..SManga::default()
        },
    ]
}

impl Randowiz {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Randowiz".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Randowiz ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let post_sel = selector(&POSTS_SELECTOR, POSTS)?;
        let mut chapters = Vec::new();
        let mut url = format!("{BASE_URL}{}", manga.url);
        loop {
            let (doc, base) = self.get_document(url).await?;
            for post in doc.select(post_sel) {
                let link = post
                    .select(selector(&POST_TITLE_SELECTOR, POST_TITLE)?)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing post title".to_owned()))?;
                chapters.push(SChapter {
                    name: jsoup_text(link),
                    url: strip_domain(&abs_url(&base, link, "href")),
                    date_upload: post
                        .select(selector(&POST_DATE_SELECTOR, POST_DATE)?)
                        .next()
                        .map_or(0, |date| parse_date(&jsoup_text(date))),
                    ..SChapter::default()
                });
            }
            let next = doc
                .select(selector(&NEXT_SELECTOR, NEXT)?)
                .next()
                .map_or_else(String::new, |next| abs_url(&base, next, "href"));
            if next.is_empty() {
                break;
            }
            url = next;
        }
        let total = chapters.len();
        for (index, chapter) in chapters.iter_mut().enumerate() {
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "SChapter.chapter_number is f32 (ADR-010)"
            )]
            let number = (total - index) as f32;
            chapter.chapter_number = number;
        }
        Ok(chapters)
    }
}

fn selector(
    selector: &'static LazyLock<Option<Selector>>,
    css: &str,
) -> Result<&'static Selector, SourceError> {
    selector
        .as_ref()
        .ok_or_else(|| SourceError::Other(format!("invalid selector {css}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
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
            out
        },
    )
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), DATE_PATTERN) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

#[async_trait]
impl Source for Randowiz {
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
            mangas: create_mangas(),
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
        let mangas = create_mangas()
            .into_iter()
            .filter(|manga| {
                manga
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
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let chapters = self.fetch_chapters(&manga).await?;
        Ok(MangaUpdate {
            manga,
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
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        Ok(doc
            .select(selector(&PAGE_IMAGES_SELECTOR, PAGE_IMAGES)?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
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

    #[test]
    fn dates_use_day_month_year() {
        assert_eq!(parse_date("09/02/2026"), parse_date("09/02/2026 "));
        assert_ne!(parse_date("09/02/2026"), 0);
        assert_eq!(parse_date("2026-02-09"), 0);
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn chapters_are_numbered_from_the_total() {
        let doc = Html::parse_document(
            r#"<article class="has-post-thumbnail">
                 <h3 class="elementor-post__title"><a href="https://randowis.com/2026/02/09/c-17/">
                   We Live In An MMO?! - CHAPTER 17 </a></h3>
                 <span class="elementor-post-date">09/02/2026</span>
               </article>
               <article class="has-post-thumbnail">
                 <h3 class="elementor-post__title"><a href="/2025/01/01/c-16/">Chapter 16</a></h3>
               </article>"#,
        );
        let mut chapters: Vec<SChapter> = doc
            .select(POSTS_SELECTOR.as_ref().expect("selector"))
            .map(|post| {
                let link = post
                    .select(POST_TITLE_SELECTOR.as_ref().expect("selector"))
                    .next()
                    .expect("link");
                SChapter {
                    name: jsoup_text(link),
                    url: strip_domain(link.attr("href").unwrap_or_default()),
                    date_upload: post
                        .select(POST_DATE_SELECTOR.as_ref().expect("selector"))
                        .next()
                        .map_or(0, |date| parse_date(&jsoup_text(date))),
                    ..SChapter::default()
                }
            })
            .collect();
        let total = chapters.len();
        for (index, chapter) in chapters.iter_mut().enumerate() {
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "test helper mirrors ADR-010"
            )]
            let number = (total - index) as f32;
            chapter.chapter_number = number;
        }
        assert_eq!(chapters.first().unwrap().url, "/2026/02/09/c-17/");
        assert_eq!(
            chapters.first().unwrap().name,
            "We Live In An MMO?! - CHAPTER 17"
        );
        assert_eq!(chapters.first().unwrap().chapter_number, 2.0);
        assert_eq!(chapters.get(1).unwrap().chapter_number, 1.0);
        assert_eq!(chapters.get(1).unwrap().date_upload, 0);
    }

    #[test]
    fn search_matches_titles_ignoring_case() {
        let mangas = create_mangas();
        assert!(
            mangas
                .first()
                .unwrap()
                .title
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .contains("mmo")
        );
        assert!(
            !mangas
                .first()
                .unwrap()
                .title
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .contains("love")
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod markdown;
mod parse;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangastash.org";
const SOURCE_ID: i64 = 5_621_160_175_015_051_314;
const PREF_RATING: &str = "content_rating";
const RATING_ALL: &str = "all";

const RATINGS: &[(&str, &str)] = &[
    ("Show all", RATING_ALL),
    ("Hide mature", "no_mature"),
    ("Safe only", "safe_only"),
];

type HidePreference = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const HIDDEN: &[HidePreference] = &[
    (
        "hide_genres",
        "Hidden genres",
        &[
            ("Action", "action"),
            ("Adventure", "adventure"),
            ("Comedy", "comedy"),
            ("Drama", "drama"),
            ("Fantasy", "fantasy"),
            ("Horror", "horror"),
            ("Isekai", "isekai"),
            ("Mystery", "mystery"),
            ("Romance", "romance"),
            ("School Life", "school-life"),
            ("Sci-Fi", "sci-fi"),
            ("Slice of Life", "slice-of-life"),
            ("Sports", "sports"),
            ("Thriller", "thriller"),
        ],
    ),
    (
        "hide_formats",
        "Hidden formats",
        &[
            ("4-Koma", "4-koma"),
            ("Manga", "manga"),
            ("Manhua", "manhua"),
            ("Manhwa", "manhwa"),
            ("One-shot", "one-shot"),
            ("Webtoon", "webtoon"),
        ],
    ),
    (
        "hide_demographics",
        "Hidden demographics",
        &[
            ("Josei", "josei"),
            ("Seinen", "seinen"),
            ("Shoujo", "shoujo"),
            ("Shounen", "shounen"),
        ],
    ),
];

#[derive(Default)]
struct Prefs {
    rating: String,
    hidden: [Vec<String>; 3],
}

pub struct Mangastash {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    prefs: Mutex<Prefs>,
}

impl Mangastash {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mangastash".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Mangastash ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            prefs: Mutex::new(Prefs {
                rating: RATING_ALL.to_owned(),
                ..Prefs::default()
            }),
        }
    }

    async fn listing(&self, url: String, card_selector: &str) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        parse::mangas_page(&doc, &base, card_selector)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let stored = self.prefs.lock().ok().map(|guard| Prefs {
            rating: guard.rating.clone(),
            hidden: guard.hidden.clone(),
        });
        let (rating, hidden) = match stored {
            Some(prefs) => (prefs.rating, prefs.hidden),
            None => (RATING_ALL.to_owned(), [Vec::new(), Vec::new(), Vec::new()]),
        };
        let mut preferences = vec![Preference::ListPreference {
            key: Some(PREF_RATING.to_owned()),
            title: Some("Content rating".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(rating),
            default: Some(RATING_ALL.to_owned()),
            entries: RATINGS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: RATINGS
                .iter()
                .map(|(_, value)| (*value).to_owned())
                .collect(),
        }];
        for (index, (key, title, options)) in HIDDEN.iter().enumerate() {
            preferences.push(Preference::MultiSelectListPreference {
                key: Some((*key).to_owned()),
                title: Some((*title).to_owned()),
                summary: Some("Left out of popular, latest and search".to_owned()),
                visible: true,
                enabled: true,
                current_value: hidden.get(index).cloned(),
                default: Some(Vec::new()),
                dialog_title: None,
                dialog_message: None,
                entries: options
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: options
                    .iter()
                    .map(|(_, value)| (*value).to_owned())
                    .collect(),
            });
        }
        preferences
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

fn manga_url(slug: &str) -> String {
    format!("{BASE_URL}/{}/", html::encode_path_segment(slug))
}

fn with_page(url: String, page: i32) -> String {
    if page > 1 {
        let separator = if url.contains('?') { '&' } else { '?' };
        format!("{url}{separator}page={page}")
    } else {
        url
    }
}

fn search_url(page: i32, query: &str) -> String {
    with_page(
        format!("{BASE_URL}/search?q={}", html::encode_query(query)),
        page,
    )
}

fn browse_url(page: i32, sort: Option<&str>) -> String {
    let url = match sort {
        Some(sort) => format!("{BASE_URL}/browse/?sort={}", html::encode_query(sort)),
        None => format!("{BASE_URL}/browse/"),
    };
    with_page(url, page)
}

#[async_trait]
impl Source for Mangastash {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(parse::filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            match (position, value) {
                (0, PrefValue::Text(rating)) => prefs.rating = rating,
                (index @ 1..=3, PrefValue::Multi(values)) => {
                    *prefs
                        .hidden
                        .get_mut(index - 1)
                        .ok_or(SourceError::NotFound)? = values;
                }
                _ => {}
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(
            browse_url(page, Some("popular-month")),
            ".series-grid a.series-card",
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(
            browse_url(page, Some("latest")),
            ".series-grid a.series-card",
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self
                .listing(browse_url(page, None), ".series-grid a.series-card")
                .await;
        }
        self.listing(search_url(page, query), "a.search-result-row")
            .await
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
            .send(Request::get(manga_url(&manga.url)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let series = parse::series(&doc, &base, &manga)?;
        Ok(MangaUpdate {
            manga: series.manga,
            chapters: series.chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| manga_url(&manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        parse::pages(&doc, &base)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manga_urls_encode_the_slug_as_one_segment() {
        assert_eq!(
            manga_url("romelia-senki"),
            "https://mangastash.org/romelia-senki/"
        );
        assert_eq!(
            manga_url("/zzzz-missing"),
            "https://mangastash.org/%2Fzzzz-missing/"
        );
    }

    #[test]
    fn pages_are_only_added_after_the_first() {
        assert_eq!(
            browse_url(1, Some("popular-month")),
            "https://mangastash.org/browse/?sort=popular-month"
        );
        assert_eq!(
            browse_url(2, Some("popular-month")),
            "https://mangastash.org/browse/?sort=popular-month&page=2"
        );
        assert_eq!(
            browse_url(1, Some("latest")),
            "https://mangastash.org/browse/?sort=latest"
        );
        assert_eq!(browse_url(3, None), "https://mangastash.org/browse/?page=3");
    }

    #[test]
    fn search_urls_encode_the_query() {
        assert_eq!(
            search_url(1, "love"),
            "https://mangastash.org/search?q=love"
        );
        assert_eq!(
            search_url(2, "love"),
            "https://mangastash.org/search?q=love&page=2"
        );
        assert_eq!(
            search_url(1, "a b"),
            "https://mangastash.org/search?q=a%20b"
        );
    }

    #[test]
    fn preferences_use_the_original_keys_and_defaults() {
        let source = Mangastash::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        let preferences = source.build_preferences();
        assert_eq!(preferences.len(), 4);
        assert!(matches!(
            *preferences.first().unwrap(),
            Preference::ListPreference { current_value: Some(ref value), .. } if value == RATING_ALL
        ));
        assert!(matches!(
            *preferences.get(1).unwrap(),
            Preference::MultiSelectListPreference { key: Some(ref key), .. } if key == "hide_genres"
        ));
    }
}

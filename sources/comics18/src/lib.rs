#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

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

const BASE_URL: &str = "https://comics18.org";
const SOURCE_ID: i64 = 264_249_399_620_309_998;
const VIP_DESCRIPTION: &str = "Cómic VIP: solo se muestra la vista previa gratuita.";
const CATEGORIES: &[(&str, Option<&str>); 11] = &[
    ("Todas", None),
    ("3D", Some("3d")),
    ("Dibujos", Some("dibujos")),
    ("Dragon Ball", Some("dragon-ball")),
    ("Furry", Some("furry")),
    ("Futanari", Some("futanari")),
    ("Gays", Some("gays")),
    ("Incesto", Some("de-incesto")),
    ("Los Simpson", Some("simpson")),
    ("Manga Hentai", Some("hentai")),
    ("Pokemon", Some("pokemon")),
];

static ARTIST_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\[([^\]]+)]\s*$").ok());

pub struct Comics18 {
    info: SourceInfo,
    net: Net,
}

impl Comics18 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Comics18".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Comics18 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let article_sel = selector("article:not(.tag-vip)")?;
        let link_sel = selector("a[href]")?;
        let title_sel = selector("h3")?;
        let img_sel = selector("img")?;
        let next_sel = selector("a.next.page-numbers")?;
        let mut mangas = Vec::new();
        for article in doc.select(&article_sel) {
            let Some(link) = article.select(&link_sel).next() else {
                continue;
            };
            let Some(title) = article.select(&title_sel).next().map(jsoup_text) else {
                continue;
            };
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(title),
                thumbnail_url: article
                    .select(&img_sel)
                    .next()
                    .map(|img| abs_url(&base, img, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }
}

fn list_url(path: &str, page: i32) -> String {
    if page > 1 {
        format!("{BASE_URL}/{path}page/{page}/")
    } else {
        format!("{BASE_URL}/{path}")
    }
}

fn search_url(query: &str, page: i32) -> String {
    let query_string = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("s", query)
        .finish()
        .replace('+', "%20");
    format!("{}?{query_string}", list_url("", page))
}

fn selected_category(filters: &[FilterChange]) -> Option<&'static str> {
    let index = filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    CATEGORIES
        .get(index)
        .copied()
        .unwrap_or((CATEGORIES[0].0, None))
        .1
}

#[async_trait]
impl Source for Comics18 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Los filtros se ignoran en la búsqueda por texto".to_owned(),
            },
            Filter::Select {
                name: "Categoría".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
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
        self.manga_list(&list_url("", page)).await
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
        let url = if !query.trim().is_empty() {
            search_url(query, page)
        } else if let Some(category) = selected_category(filters) {
            list_url(&format!("{category}/"), page)
        } else {
            list_url("", page)
        };
        self.manga_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: if is_vip_preview(&doc) {
                "Vista previa (VIP)".to_owned()
            } else {
                "Capítulo único".to_owned()
            },
            date_upload: published_time(&doc),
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let sel = selector(".entry-content p > img")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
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
        let url = self.image_url(page).await?;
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
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = selector("h1.title")?;
    let og_image_sel = selector("meta[property='og:image']")?;
    let genre_sel = selector(".st-post-tags a")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let author = ARTIST_RE
        .as_ref()
        .and_then(|re| re.captures(&title))
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned());
    let genre: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
    Ok(SManga {
        url: strip_domain(base.as_str()),
        title: Some(title),
        author,
        thumbnail_url: doc
            .select(&og_image_sel)
            .next()
            .and_then(|meta| meta.attr("content"))
            .map(str::to_owned),
        genre: Some(genre.join(", ")),
        description: is_vip_preview(doc).then(|| VIP_DESCRIPTION.to_owned()),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

fn is_vip_preview(doc: &Html) -> bool {
    selector(".swpm-partial-protection-msg").is_ok_and(|sel| doc.select(&sel).next().is_some())
}

fn published_time(doc: &Html) -> i64 {
    let Ok(sel) = selector("meta[property='article:published_time']") else {
        return 0;
    };
    let Some(content) = doc
        .select(&sel)
        .next()
        .and_then(|meta| meta.attr("content"))
    else {
        return 0;
    };
    parse_instant(content)
}

fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |dt| dt.timestamp_millis())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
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
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_url_handles_the_home_and_paged_forms() {
        assert_eq!(list_url("", 1), "https://comics18.org/");
        assert_eq!(list_url("", 2), "https://comics18.org/page/2/");
        assert_eq!(list_url("3d/", 1), "https://comics18.org/3d/");
        assert_eq!(list_url("3d/", 3), "https://comics18.org/3d/page/3/");
    }

    #[test]
    fn search_with_a_query_uses_the_s_parameter() {
        assert_eq!(
            search_url("example", 2),
            "https://comics18.org/page/2/?s=example"
        );
        assert_eq!(search_url("a b", 1), "https://comics18.org/?s=a%20b");
        assert_eq!(search_url("c+d", 1), "https://comics18.org/?s=c%2Bd");
    }

    #[test]
    fn category_index_maps_to_its_path() {
        let change = |state: i32| FilterChange {
            position: 1,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(selected_category(&[change(0)]), None);
        assert_eq!(selected_category(&[change(2)]), Some("dibujos"));
        assert_eq!(selected_category(&[]), None);
        assert_eq!(selected_category(&[change(99)]), None);
    }

    #[test]
    fn publish_instant_reads_the_offset() {
        assert_eq!(
            parse_instant("2024-02-29T12:34:56+02:00"),
            1_709_202_896_000
        );
        assert_eq!(parse_instant("1999-03-22T05:06:07Z"), 922_079_167_000);
        assert_eq!(parse_instant("not a date"), 0);
    }

    #[test]
    fn artist_regex_reads_the_trailing_bracket() {
        let caps = ARTIST_RE
            .as_ref()
            .and_then(|re| re.captures("Example Comic [Artist Name]"));
        assert_eq!(
            caps.and_then(|c| c.get(1)).map(|m| m.as_str()),
            Some("Artist Name")
        );
        let caps = ARTIST_RE
            .as_ref()
            .and_then(|re| re.captures("No artist here"));
        assert!(caps.is_none());
    }
}

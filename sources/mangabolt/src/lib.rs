#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use tokio::sync::mpsc::Sender;
use url::Url;
const BASE: &str = "https://mangabolt.com";
const GENRES: &[&str] = &[
    "Action",
    "Adventure",
    "Cars",
    "Comedy",
    "Dementia",
    "Demons",
    "Doujinshi",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Game",
    "Gender Bender",
    "Harem",
    "Historical",
    "Horror",
    "Isekai",
    "Josei",
    "Kids",
    "Magic",
    "Martial Arts",
    "Mecha",
    "Military",
    "Music",
    "Mystery",
    "Parody",
    "Police",
    "Psychological",
    "Romance",
    "Samurai",
    "School",
    "Sci-Fi",
    "Seinen",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Space",
    "Sports",
    "Supernatural",
    "Super Power",
    "Thriller",
    "Tragedy",
    "Vampire",
    "Yaoi",
    "Yuri",
];
const SORT: &[(&str, &str)] = &[
    ("Title A-Z", "title"),
    ("Newest added", "newest"),
    ("Recently updated", "updated"),
];
const STATUS: &[(&str, &str)] = &[
    ("All", ""),
    ("Publishing", "publishing"),
    ("Ongoing", "Ongoing"),
    ("Finished", "finished"),
    ("On hiatus", "on hiatus"),
    ("Discontinued", "discontinued"),
];
const TYPE: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Doujinshi", "doujinshi"),
    ("One-shot", "one-shot"),
    ("Novel", "novel"),
    ("OEL", "oel"),
    ("Unknown", "unknown"),
];
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct MangaBolt {
    info: SourceInfo,
    net: Net,
}
fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}
fn text(e: ElementRef<'_>) -> String {
    e.text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn absolute(base: &Url, e: ElementRef<'_>, attr: &str) -> String {
    e.attr(attr)
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}
fn selected<'a>(doc: &'a Html, selector: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&css(selector)?).next())
}
fn search_url(
    page: i32,
    query: &str,
    filters: &[FilterChange],
    latest: bool,
    popular: bool,
) -> Result<String, SourceError> {
    let mut url =
        Url::parse(&format!("{BASE}/search")).map_err(|e| SourceError::Other(e.to_string()))?;
    {
        let mut q = url.query_pairs_mut();
        if !query.trim().is_empty() {
            q.append_pair("q", query.trim());
        }
        if latest {
            q.append_pair("sort", "updated");
        } else if !popular {
            for f in filters.iter().filter(|f| f.position == 3) {
                if let Some(g) = &f.group_change
                    && g.check_box_state == Some(true)
                    && let Ok(i) = usize::try_from(g.position)
                    && let Some(genre) = GENRES.get(i)
                {
                    q.append_pair("genre[]", genre);
                }
            }
            for (position, key, values) in
                [(1, "status", STATUS), (2, "type", TYPE), (0, "sort", SORT)]
            {
                let i = filters
                    .iter()
                    .rev()
                    .find(|f| f.position == position)
                    .and_then(|f| f.select_state)
                    .and_then(|i| usize::try_from(i).ok())
                    .unwrap_or(0);
                if let Some((_, value)) = values.get(i)
                    && !value.is_empty()
                {
                    q.append_pair(key, value);
                }
            }
        }
        q.append_pair("page", &page.to_string());
    }
    Ok(url.into())
}
impl MangaBolt {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            info: SourceInfo {
                id: 2_479_028_501_198_536_052,
                name: "MangaBolt".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaBolt ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let r = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((Html::parse_document(&r.text()), base))
    }
    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(url).await?;
        let cover = css(".cover-link img")?;
        let mangas = doc
            .select(&css("article.series-card h3 a")?)
            .map(|a| {
                let thumbnail_url = a
                    .ancestors()
                    .filter_map(ElementRef::wrap)
                    .find(|e| e.value().name() == "article")
                    .and_then(|e| e.select(&cover).next())
                    .map(|e| absolute(&base, e, "src"));
                SManga {
                    url: a.attr("href").unwrap_or_default().into(),
                    title: Some(text(a)),
                    thumbnail_url,
                    ..SManga::default()
                }
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: selected(&doc, ".pagination a[rel=next]")?.is_some(),
        })
    }
    async fn lookup(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some("mangabolt.com")
            || url.path_segments().is_none_or(|p| p.count() < 3)
            || !url.path().starts_with("/series/")
        {
            return Ok(None);
        }
        let (doc, base) = self.doc(format!("{BASE}{}", url.path())).await?;
        let mut manga = details(
            SManga {
                url: url.path().into(),
                ..SManga::default()
            },
            &doc,
            &base,
        )?;
        manga.initialized = true;
        Ok(Some(manga))
    }
}
fn details(mut m: SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let overview = selected(doc, "section.series-overview")?
        .ok_or_else(|| SourceError::Other("overview missing".into()))?;
    let one = |s: &str| -> Result<Option<ElementRef<'_>>, SourceError> {
        Ok(overview.select(&css(s)?).next())
    };
    m.title = Some(text(
        one("h1")?.ok_or_else(|| SourceError::Other("title missing".into()))?,
    ));
    m.thumbnail_url = one(".series-cover img")?.map(|e| absolute(base, e, "src"));
    m.description = one(".series-description")?.map(text);
    m.genre = Some(
        overview
            .select(&css(".genre-list a")?)
            .map(text)
            .collect::<Vec<_>>()
            .join(", "),
    );
    m.status = match overview
        .select(&css(".series-facts dt")?)
        .find(|e| text(*e).contains("Status"))
        .and_then(|e| e.next_siblings().find_map(ElementRef::wrap))
        .filter(|e| e.value().name() == "dd")
        .map_or_default(text)
        .to_lowercase()
        .as_str()
    {
        "publishing" | "ongoing" => 1,
        "finished" => 2,
        "on hiatus" => 6,
        "discontinued" => 5,
        _ => 0,
    };
    Ok(m)
}
#[async_trait]
impl Source for MangaBolt {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut f = [("Sort by", SORT), ("Status", STATUS), ("Type", TYPE)]
            .iter()
            .map(|(name, items)| Filter::Select {
                name: (*name).into(),
                values: items.iter().map(|(s, _)| (*s).into()).collect(),
                default: 0,
            })
            .collect::<Vec<_>>();
        f.push(Filter::Group {
            name: "Genres (matches all selected)".into(),
            filters: GENRES
                .iter()
                .map(|s| Filter::CheckBox {
                    name: (*s).into(),
                    default: false,
                })
                .collect(),
        });
        Ok(f)
    }
    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn popular(&self, p: i32) -> Result<MangasPage, SourceError> {
        self.list(search_url(p, "", &[], false, true)?).await
    }
    async fn latest(&self, p: i32) -> Result<MangasPage, SourceError> {
        self.list(search_url(p, "", &[], true, false)?).await
    }
    async fn search(&self, p: i32, q: &str, f: &[FilterChange]) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(q) {
            return Ok(MangasPage {
                mangas: self.lookup(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.list(search_url(p, q, f, false, false)?).await
    }
    async fn manga_update(
        &self,
        m: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.doc(format!("{BASE}{}?chapters=all", m.url)).await?;
        let name = css(".chapter-row-copy")?;
        let time = css("time")?;
        let chapters = doc
            .select(&css("ol[data-full-chapters] li[data-chapter-entry] > a")?)
            .map(|a| SChapter {
                url: a.attr("href").unwrap_or_default().into(),
                name: a.select(&name).map(text).collect::<Vec<_>>().join(" "),
                date_upload: a
                    .select(&time)
                    .next()
                    .and_then(|e| e.attr("datetime"))
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map_or(0, |d| d.timestamp_millis()),
                ..SChapter::default()
            })
            .collect();
        let mut manga = details(m, &doc, &base)?;
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.doc(format!("{BASE}{}", c.url)).await?;
        Ok(doc
            .select(&css("[data-reader-stage] [data-page-slot] img")?)
            .zip(0..)
            .map(|(e, index)| Page {
                index,
                url: String::new(),
                image_url: Some(absolute(&base, e, "src")),
                music_key: None,
            })
            .collect())
    }
    async fn urls(
        &self,
        m: Option<&SManga>,
        c: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            m.map(|m| format!("{BASE}{}", m.url)),
            c.iter().map(|c| Some(format!("{BASE}{}", c.url))).collect(),
        ))
    }
    async fn image_url(&self, p: &Page) -> Result<String, SourceError> {
        p.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(
        &self,
        p: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let r = self.fetch_thumbnail(&self.image_url(p).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(r)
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
#[test]
fn search_paths() {
    assert_eq!(
        search_url(2, " a b ", &[], false, false).unwrap(),
        format!("{BASE}/search?q=a+b&sort=title&page=2")
    );
}

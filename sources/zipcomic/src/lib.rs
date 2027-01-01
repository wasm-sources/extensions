#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use chrono::TimeDelta;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://www.zipcomic.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct ZipComic {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}

fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs(base: &Url, el: ElementRef<'_>, key: &str) -> String {
    el.attr(key)
        .filter(|s| !s.is_empty())
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}

fn path(base: &Url, el: ElementRef<'_>) -> String {
    el.attr("href")
        .and_then(|s| base.join(s).ok())
        .map_or_default(|u| u[url::Position::BeforePath..].to_owned())
}

fn select(name: &str, items: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: items.iter().map(|(s, _)| (*s).into()).collect(),
        default: 0,
    }
}

impl ZipComic {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            net,
            now,
            info: SourceInfo {
                id: 5_701_332_871_722_346_370,
                name: "ZipComic".into(),
                lang: lang.into(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("ZipComic ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }

    async fn doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let r = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&r.text());
        let mut base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        if let Some(href) = doc
            .select(&css("base[href]")?)
            .next()
            .and_then(|el| el.attr("href"))
            && let Ok(u) = base.join(href)
        {
            base = u;
        }
        Ok((doc, base))
    }

    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(url).await?;
        let link = css("h3 > a")?;
        let img = css("img")?;
        let mangas = doc
            .select(&css(".block-content .row.push-50-t")?)
            .filter_map(|row| {
                let a = row.select(&link).next()?;
                Some(SManga {
                    url: path(&base, a),
                    title: Some(text(a)),
                    thumbnail_url: row.select(&img).next().map(|el| abs(&base, el, "src")),
                    ..SManga::default()
                })
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: doc
                .select(&css("ul.pagination li.active + li a")?)
                .next()
                .is_some(),
        })
    }

    async fn lookup(&self, mut url: Url, page: i32) -> Result<MangasPage, SourceError> {
        let result = MangasPage {
            mangas: vec![],
            has_next_page: false,
        };
        if !matches!(url.host_str(), Some("zipcomic.com" | "www.zipcomic.com")) {
            return Ok(result);
        }
        let slug = url.path().strip_prefix('/').unwrap_or_default();
        if matches!(
            slug.split('/').next(),
            Some("genre" | "status" | "author" | "artis" | "search")
        ) {
            url.set_scheme("https")
                .map_err(|()| SourceError::Unsupported)?;
            url.set_host(Some("www.zipcomic.com"))
                .map_err(|_error| SourceError::Unsupported)?;
            let params = url
                .query()
                .unwrap_or_default()
                .split('&')
                .filter(|s| !s.is_empty() && s.split('=').next() != Some("p"))
                .chain(std::iter::once(format!("p={page}").as_str()))
                .collect::<Vec<_>>()
                .join("&");
            url.set_query(Some(&params));
            return self.list(url.into()).await;
        }
        if slug.is_empty() || slug.contains('/') {
            return Ok(result);
        }
        let target = {
            let (doc, base) = self.doc(format!("{BASE}/{slug}")).await?;
            if doc.select(&css("#images")?).next().is_none() {
                return lookup_series(&doc, &base, url.path());
            }
            let Some(a) = doc
                .select(&css("ol.breadcrumb li:nth-last-child(2) a")?)
                .next()
            else {
                return Ok(result);
            };
            let target = abs(&base, a, "href");
            if target.is_empty() {
                return Ok(result);
            }
            target
        };
        let series = Url::parse(&target).map_err(|_error| SourceError::Unsupported)?;
        let (doc, base) = self.doc(target).await?;
        lookup_series(&doc, &base, series.path())
    }
}

const STATUS: &[(&str, &str)] = &[
    ("Any", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
];
const GENRE: &[(&str, &str)] = &[
    ("Any", ""),
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Anthology", "anthology"),
    ("Anthropomorphic", "anthropomorphic"),
    ("Biography", "biography"),
    ("Children", "children"),
    ("Comedy", "comedy"),
    ("Crime", "crime"),
    ("Drama", "drama"),
    ("Family", "family"),
    ("Fantasy", "fantasy"),
    ("Fighting", "fighting"),
    ("Graphic Novels", "graphic-novels"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Leading Ladies", "leading-ladies"),
    ("LGBTQ", "lgbtq"),
    ("Literature", "literature"),
    ("Manga", "manga"),
    ("Martial Arts", "martial-arts"),
    ("Mature", "mature"),
    ("Military", "military"),
    ("Mini-Series", "mini-series"),
    ("Movies & TV", "movies-tv"),
    ("Music", "music"),
    ("Mystery", "mystery"),
    ("Mythology", "mythology"),
    ("Personal", "personal"),
    ("Political", "political"),
    ("Post-Apocalyptic", "post-apocalyptic"),
    ("Psychological", "psychological"),
    ("Pulp", "pulp"),
    ("Religious", "religious"),
    ("Robots", "robots"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Sci-Fi", "sci-fi"),
    ("Slice of Life", "slice-of-life"),
    ("Sport", "sport"),
    ("Spy", "spy"),
    ("Superhero", "superhero"),
    ("Supernatural", "supernatural"),
    ("Suspense", "suspense"),
    ("Teen", "teen"),
    ("Thriller", "thriller"),
    ("Vampires", "vampires"),
    ("Video Games", "video-games"),
    ("War", "war"),
    ("Western", "western"),
    ("Zombies", "zombies"),
];
fn lookup_series(doc: &Html, base: &Url, slug: &str) -> Result<MangasPage, SourceError> {
    let mut mangas = vec![];
    if doc
        .select(&css(".block-content strong")?)
        .any(|s| text(s).to_ascii_lowercase().contains("status:"))
    {
        mangas.push(details(doc, base, slug.into())?);
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn details(doc: &Html, base: &Url, url: String) -> Result<SManga, SourceError> {
    let missing = || SourceError::Other("java.lang.NullPointerException: null".into());
    let title = doc
        .select(&css(".block-content .col-md-9 > h1")?)
        .next()
        .ok_or_else(missing)?;
    let info = title
        .parent()
        .and_then(ElementRef::wrap)
        .ok_or_else(missing)?;
    let strong = css("strong")?;
    let label = |name: &str| {
        info.select(&strong)
            .find(|el| text(*el).to_ascii_lowercase().contains(name))
    };
    let anchors = css("a")?;
    let links = |name: &str| {
        label(name)
            .and_then(|s| s.parent())
            .and_then(ElementRef::wrap)
            .map(|el| el.select(&anchors).map(text).collect::<Vec<_>>().join(", "))
            .filter(|s| !s.is_empty())
    };
    let field = |name: &str| {
        label(name)
            .and_then(|s| s.next_siblings().find_map(ElementRef::wrap))
            .map(text)
    };
    let mut md = MarkdownDescription::default();
    if let Some(div) = info
        .select(&css(":scope > div.push-10-t")?)
        .find(|el| el.select(&strong).next().is_none())
    {
        md.description_html(&div.inner_html(), base.as_str(), false);
    }
    Ok(SManga {
        url,
        title: Some(text(title)),
        thumbnail_url: doc
            .select(&css(".block-content .col-md-3 > img")?)
            .next()
            .map(|el| abs(base, el, "src")),
        author: links("author:"),
        artist: links("artis:"),
        alt_titles: field("other names:").into_iter().collect(),
        genres: links("genre:")
            .as_deref()
            .unwrap_or_default()
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        genre: links("genre:"),
        description: md.build(),
        status: match field("status:")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "ongoing" => 1,
            "completed" => 2,
            _ => 0,
        },
        initialized: true,
        ..SManga::default()
    })
}

fn relative(s: &str, now: i64) -> i64 {
    let Some((n, unit)) = s.strip_suffix(" ago").and_then(|s| s.split_once(' ')) else {
        return 0;
    };
    let n = match n {
        "a" | "an" => 1,
        _ if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) => {
            n.parse::<i32>().unwrap_or(1)
        }
        _ => return 0,
    };
    let duration = match unit.strip_suffix('s').unwrap_or(unit) {
        "second" => TimeDelta::seconds(1),
        "minute" => TimeDelta::minutes(1),
        "hour" => TimeDelta::hours(1),
        "day" => TimeDelta::days(1),
        "week" => TimeDelta::weeks(1),
        "month" => TimeDelta::days(30),
        "year" => TimeDelta::days(365),
        _ => return 0,
    };
    now.saturating_sub(i64::from(n).saturating_mul(duration.num_milliseconds()))
}

#[async_trait]
impl Source for ZipComic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "The genre is ignored when a status is chosen".into(),
            },
            select("Status", STATUS),
            select("Genre", GENRE),
        ])
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{BASE}/status/ongoing?p={page}")).await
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
        let query = query.trim();
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.lookup(url, page).await;
        }
        let mut params = vec![];
        if !query.is_empty() {
            params.push(format!(
                "kwd={}",
                url::form_urlencoded::byte_serialize(query.as_bytes())
                    .collect::<String>()
                    .replace('+', "%20")
                    .replace('~', "%7E")
            ));
        }
        for (position, key, values) in [(1, "status", STATUS), (2, "genre", GENRE)] {
            if let Some((_, value)) = filters
                .iter()
                .rev()
                .find(|f| f.position == position)
                .and_then(|f| f.select_state)
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| values.get(i))
                && !value.is_empty()
            {
                params.push(format!("{key}={value}"));
            }
        }
        if params.is_empty() {
            return self.popular(page).await;
        }
        self.list(format!("{BASE}/search?{}&p={page}", params.join("&")))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.doc(format!("{BASE}{}", manga.url)).await?;
        let manga = details(&doc, &base, manga.url)?;
        let link = css("td > a")?;
        let date = css("td:last-child")?;
        let mut chapters: Vec<_> = doc
            .select(&css(".block-content table tr")?)
            .filter_map(|row| {
                let a = row.select(&link).next()?;
                Some(SChapter {
                    url: path(&base, a),
                    name: text(a),
                    chapter_number: -1.,
                    date_upload: row
                        .select(&date)
                        .next()
                        .map_or(0, |d| relative(&text(d), (self.now)())),
                    ..SChapter::default()
                })
            })
            .collect();
        chapters.reverse();
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.doc(format!("{BASE}{}", chapter.url)).await?;
        Ok((0..)
            .zip(doc.select(&css("#images img")?))
            .map(|(index, img)| Page {
                index,
                url: String::new(),
                image_url: Some(abs(&base, img, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}{}", c.url)))
                .collect(),
        ))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

#[test]
fn relative_dates() {
    assert_eq!(relative("an hour ago", 3_600_001), 1);
    assert_eq!(relative("2 months ago", 0), -5_184_000_000);
    assert_eq!(relative("recent", 10), 0);
}

#[test]
fn series_lookup_requires_status() {
    let base = Url::parse(BASE).unwrap();
    let doc = Html::parse_document(
        "<div class='block-content'><div class='col-md-9'><h1>Example</h1><strong>Status:</strong><span>Completed</span><div class='push-10-t'>Synopsis</div></div></div>",
    );
    let result = lookup_series(&doc, &base, "/example").unwrap();
    assert_eq!(
        result.mangas.first().unwrap().description.as_deref(),
        Some("Synopsis")
    );
    assert_eq!(result.mangas.first().unwrap().status, 2);
    assert_eq!(
        lookup_series(&Html::parse_document("<h1>Missing</h1>"), &base, "/missing")
            .unwrap()
            .mangas
            .len(),
        0
    );
}

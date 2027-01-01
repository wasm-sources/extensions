#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://toonhey.com";
const NAME: &str = "ToonHey";
const LANG: &str = "en";
const ID: i64 = 5_192_468_917_881_435_636;

pub struct HeyToon {
    info: SourceInfo,
    net: Net,
}

impl HeyToon {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            info: SourceInfo {
                id: ID,
                name: NAME.to_owned(),
                lang: LANG.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", LANG.to_ascii_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            net,
        }
    }

    async fn document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("Referer", format!("{BASE}/")))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = parse_url(&response.url)?;
        let base = first(doc.root_element(), "base[href]")
            .and_then(|node| node.attr("href"))
            .and_then(|href| base.join(href).ok())
            .unwrap_or(base);
        Ok((doc, base))
    }

    async fn download(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", format!("{BASE}/")))
            .await?
            .success()?
            .into_fetched())
    }
}

fn error(message: impl Into<String>) -> SourceError {
    SourceError::Other(message.into())
}

fn parse_url(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|err| error(err.to_string()))
}

fn elements<'a>(root: ElementRef<'a>, css: &str) -> Vec<ElementRef<'a>> {
    Selector::parse(css).map_or_else(|_| Vec::new(), |selector| root.select(&selector).collect())
}

fn first<'a>(root: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
    root.select(&Selector::parse(css).ok()?).next()
}

fn text(node: ElementRef<'_>) -> String {
    node.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn absolute(node: ElementRef<'_>, key: &str, base: &Url) -> String {
    resolve(base, node.attr(key).unwrap_or_default())
}

fn resolve(base: &Url, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    base.join(raw).map_or_else(|_| String::new(), Into::into)
}

fn relative(raw: &str) -> String {
    let path = parse_url(raw).map_or_else(
        |_| raw.to_owned(),
        |url| url[url::Position::BeforePath..].to_owned(),
    );
    percent_encoding::percent_decode_str(&path)
        .decode_utf8_lossy()
        .into_owned()
}

fn make_pages(images: impl IntoIterator<Item = String>) -> Vec<Page> {
    images
        .into_iter()
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            image_url: Some(url),
            ..Page::default()
        })
        .collect()
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE}{}", chapter.url)
}

fn select(name: &str, options: &[&str]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options.iter().map(|value| (*value).to_owned()).collect(),
        default: 0,
    }
}

const SORTS: &[&str] = &["Most Recent", "Most Viewed"];
const GENRES: &[&str] = &[
    "All",
    "Detective",
    "Spin-Off",
    "Mommy",
    "Uncensored",
    "New",
    "In-Law",
    "Cheating",
    "MILF",
    "Harem",
    "College",
    "Business",
    "Supernatural",
    "Thriller",
    "Adventure",
    "Romance",
    "Drama",
];

#[derive(serde::Deserialize)]
struct Comic {
    #[serde(rename = "linkComic")]
    url: String,
    title: String,
    raw_thumb: Option<String>,
}

impl HeyToon {
    async fn browse(
        &self,
        page: i32,
        sort: usize,
        genre: usize,
    ) -> Result<MangasPage, SourceError> {
        let mut url = parse_url(&format!("{BASE}/en/genres"))?;
        if let Some(genre) = GENRES.get(genre).filter(|_| genre != 0) {
            url.path_segments_mut()
                .map_err(|()| error("invalid genres URL"))?
                .push(genre);
        }
        url.query_pairs_mut()
            .append_pair("orderBy", if sort == 1 { "views" } else { "latest" });
        if page > 1 {
            url.query_pairs_mut().append_pair("page", &page.to_string());
        }
        let (doc, base) = self.document(url.as_str()).await?;
        let root = doc.root_element();
        let mangas = elements(root, "div[class*=comicItem] a")
            .into_iter()
            .map(|link| {
                let image = first(link, "img:not([alt=badge])")
                    .ok_or_else(|| error("missing comic cover"))?;
                Ok(SManga {
                    url: relative(&absolute(link, "href", &base)),
                    title: Some(image.attr("title").unwrap_or_default().to_owned()),
                    thumbnail_url: Some(absolute(image, "data-src", &base)),
                    ..SManga::default()
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: first(root, ".wp-pagenavi .nextpostslink").is_some(),
        })
    }

    async fn query_search(&self, query: &str) -> Result<MangasPage, SourceError> {
        let mut url = parse_url(&format!("{BASE}/api/complete-search"))?;
        url.query_pairs_mut().append_pair("keyword", query);
        let request = Request::get(url.as_str())
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Referer", format!("{BASE}/"));
        let response = self.net.send(request).await?.success()?;
        let comics: Vec<Comic> =
            serde_json::from_slice(&response.body).map_err(|err| error(err.to_string()))?;
        Ok(MangasPage {
            mangas: comics
                .into_iter()
                .map(|comic| SManga {
                    url: relative(&comic.url),
                    title: Some(comic.title),
                    thumbnail_url: comic.raw_thumb,
                    ..SManga::default()
                })
                .collect(),
            has_next_page: false,
        })
    }
}

fn filter_index(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .rev()
        .filter(|change| change.position == position)
        .find_map(|change| {
            change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
        })
        .unwrap_or_default()
}

fn date_upload(node: ElementRef<'_>) -> i64 {
    use chrono::{Local, NaiveDate, TimeZone};
    NaiveDate::parse_from_str(&text(node), "%b %e, %Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| Local.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_chapters(root: ElementRef<'_>, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    elements(root, ".episodeListConPC a#episodeItemCon")
        .into_iter()
        .rev()
        .map(|episode| {
            let name = first(episode, ".comicInfo p.episodeStitle")
                .map(|node| {
                    let raw = text(node);
                    raw.strip_suffix(" - read").unwrap_or(&raw).to_owned()
                })
                .ok_or_else(|| error("missing episode title"))?;
            Ok(SChapter {
                url: relative(&absolute(episode, "href", base)),
                name,
                date_upload: first(episode, ".comicInfo .episodeDate").map_or(0, date_upload),
                ..SChapter::default()
            })
        })
        .collect()
}

#[async_trait]
impl Source for HeyToon {
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page != 1 {
            return self.browse(page.saturating_sub(1), 1, 0).await;
        }
        let (doc, base) = self.document(&format!("{BASE}/")).await?;
        let mangas = elements(doc.root_element(), "section[class*='slider' i]")
            .into_iter()
            .filter(|section| {
                elements(*section, "h2").into_iter().any(|heading| {
                    let heading = text(heading).to_ascii_lowercase();
                    heading.contains("popular") || heading.contains("trending")
                })
            })
            .flat_map(|section| elements(section, "a"))
            .map(|link| SManga {
                url: relative(&absolute(link, "href", &base)),
                title: Some(text(link)),
                thumbnail_url: first(link, "img:not([alt=badge])")
                    .map(|img| absolute(img, "data-src", &base)),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: true,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, 0, 0).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.is_empty() {
            self.browse(page, filter_index(filters, 2), filter_index(filters, 3))
                .await
        } else {
            self.query_search(query).await
        }
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Doesn't work with text search".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            select("Sort", SORTS),
            select("Genres", GENRES),
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.document(&manga_url(&manga)).await?;
        let root = doc.root_element();
        let title = first(root, "#titleSubWrapper h1.titCon")
            .map(text)
            .ok_or_else(|| error("missing comic title"))?;
        let badges: Vec<_> = elements(root, ".badgeArea span")
            .into_iter()
            .map(text)
            .collect();
        let status = if badges.iter().any(|badge| badge == "Up") {
            1
        } else if badges.iter().any(|badge| badge == "Completed") {
            2
        } else {
            0
        };
        let genres: Vec<String> = elements(root, "#modal_detail a[href*=genres]")
            .into_iter()
            .map(text)
            .collect();
        let genre = genres.join(", ");
        let manga = SManga {
            title: Some(title),
            description: first(root, "#modal_detail .cont_area p").map(text),
            genre: Some(genre),
            genres,
            thumbnail_url: first(root, "meta[property='og:image']")
                .map(|node| node.attr("content").unwrap_or_default().to_owned()),
            status,
            initialized: true,
            ..SManga::default()
        };
        Ok(MangaUpdate {
            manga,
            chapters: parse_chapters(root, &base)?,
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.document(&chapter_url(chapter)).await?;
        Ok(make_pages(
            elements(doc.root_element(), "#comicContent img")
                .into_iter()
                .map(|img| absolute(img, "src", &base)),
        ))
    }

    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(manga_url),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| error("missing image URL"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let result = self.download(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(result)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.download(url).await
    }
}

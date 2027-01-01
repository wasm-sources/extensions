#[cfg(target_arch = "wasm32")]
mod wasm;

use serde_json::Value;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
const BASE_URL: &str = "https://thrive.moe";
pub struct ThriveMoe {
    info: SourceInfo,
    net: Net,
}
impl ThriveMoe {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_393_757_347_027_318_072,
                name: "Thrive.moe".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Thrive.moe ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
            net,
        }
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
#[async_trait]
impl Source for ThriveMoe {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Genre".into(),
            values: GENRES.iter().map(|s| (*s).into()).collect(),
            default: 0,
        }])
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
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE_URL}/title/{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE_URL}/read/{}", c.url)))
                .collect(),
        ))
    }
    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        listing(&self.next("/").await?, "terpopuler")
    }
    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        listing(&self.next("/").await?, "terbaru")
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && url.host_str() == Some("thrive.moe")
            && let Some((kind, id)) = url.path().trim_start_matches('/').split_once('/')
            && matches!(kind, "title" | "read")
            && !id.contains('/')
        {
            let id = if kind == "read" {
                string(&self.next(url.path()).await?, "manga_id")?
            } else {
                id.into()
            };
            return Ok(MangasPage {
                mangas: vec![details(&self.next(&format!("/title/{id}")).await?)?],
                has_next_page: false,
            });
        }
        if !query.is_empty() {
            let mut url =
                Url::parse("https://thrive.moe/api/search").map_err(|e| error(e.to_string()))?;
            url.query_pairs_mut().append_pair("q", query);
            let response = self.net.send(Request::get(url.as_str())).await?.success()?;
            return listing(
                &serde_json::from_str(&response.text()).map_err(|e| error(e.to_string()))?,
                "res",
            );
        }
        let index = filters
            .iter()
            .rev()
            .find(|f| f.position == 0)
            .and_then(|f| f.select_state)
            .and_then(|i| usize::try_from(i).ok())
            .unwrap_or_default();
        let Some(genre) = GENRES.get(index).filter(|_| index != 0) else {
            return self.popular(page).await;
        };
        let slug = genre
            .to_ascii_lowercase()
            .replace(char::from(39), "")
            .replace(' ', "-");
        let query = if page > 1 {
            format!("?page={page}")
        } else {
            String::new()
        };
        listing(&self.next(&format!("/genre/{slug}{query}")).await?, "data")
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let data = self.next(&format!("/title/{}", manga.url)).await?;
        let chapters = array(&data, "chapterlist")?
            .iter()
            .map(chapter)
            .collect::<Result<_, _>>()?;
        Ok(MangaUpdate {
            manga: details(&data)?,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data = self.next(&format!("/read/{}", chapter.url)).await?;
        array(&data, "image")?
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let page = v.as_str().ok_or_else(|| error("invalid image"))?;
                let mut url = if let Ok(url) = Url::parse(page) {
                    url
                } else {
                    let mut url = Url::parse(CDN).map_err(|e| error(e.to_string()))?;
                    url.path_segments_mut()
                        .map_err(|()| error("invalid CDN"))?
                        .extend(["data", &string(&data, "prefix")?, page]);
                    url
                };
                if matches!(
                    url.host_str(),
                    Some("uploads.mangadex.org" | "cmdxd98sb0x3yprd.mangadex.network")
                ) {
                    url.set_host(Some("cdn.thrive.moe"))
                        .map_err(|e| error(e.to_string()))?;
                }
                Ok(Page {
                    index: i32::try_from(i).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url.into()),
                    music_key: None,
                })
            })
            .collect()
    }
    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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
const GENRES: &[&str] = &[
    "Semua",
    "Action",
    "Adventure",
    "Boys' Love",
    "Comedy",
    "Crime",
    "Drama",
    "Fantasy",
    "Girls' Love",
    "Historical",
    "Horror",
    "Isekai",
    "Mecha",
    "Medical",
    "Mystery",
    "Psychological",
    "Romance",
    "Sci-Fi",
    "Slice of Life",
    "Sports",
    "Superhero",
    "Thriller",
    "Tragedy",
];
const CDN: &str = "https://cdn.thrive.moe";
fn error(e: impl Into<String>) -> SourceError {
    SourceError::Other(e.into())
}
impl ThriveMoe {
    async fn next(&self, path: &str) -> Result<Value, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{path}")))
            .await?
            .success()?;
        let doc = scraper::Html::parse_document(&response.text());
        let selector =
            scraper::Selector::parse("script#__NEXT_DATA__").map_err(|e| error(e.to_string()))?;
        let raw = doc
            .select(&selector)
            .next()
            .ok_or_else(|| error("Missing Next.js data"))?
            .inner_html();
        let mut data: Value = serde_json::from_str(&raw).map_err(|e| error(e.to_string()))?;
        Ok(data
            .pointer_mut("/props/pageProps")
            .map_or(Value::Null, Value::take))
    }
}
fn string(v: &Value, key: &str) -> Result<String, SourceError> {
    v[key]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| error(format!("Missing {key}")))
}
fn array<'a>(v: &'a Value, key: &str) -> Result<&'a [Value], SourceError> {
    v[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| error(format!("Missing {key}")))
}
fn strings<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    v[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}
fn joined(v: &Value, key: &str) -> Option<String> {
    let s = strings(v, key).collect::<Vec<_>>().join(", ");
    (!s.is_empty()).then_some(s)
}
fn cover(s: &str) -> Result<String, SourceError> {
    Ok(format!(
        "{CDN}{}.512.jpg",
        Url::parse(s).map_err(|e| error(e.to_string()))?.path()
    ))
}
fn listing(data: &Value, key: &str) -> Result<MangasPage, SourceError> {
    let mangas = array(data, key)?
        .iter()
        .map(|v| {
            Ok(SManga {
                url: string(v, "id").or_else(|_| string(v, "manga_id"))?,
                title: Some(string(v, "title")?),
                thumbnail_url: v["cover"].as_str().map(cover).transpose()?,
                genre: joined(v, "tags"),
                ..SManga::default()
            })
        })
        .collect::<Result<_, SourceError>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: data["page"].as_i64() < data["maxPage"].as_i64(),
    })
}
fn details(v: &Value) -> Result<SManga, SourceError> {
    let id = string(v, "id")?;
    let mut desc = MarkdownDescription::default();
    if let Some(s) = v["desc_ID"].as_str().filter(|s| !s.is_empty()).or_else(|| {
        v.pointer("/desc/en")
            .unwrap_or(&serde_json::Value::Null)
            .as_str()
    }) {
        desc.description_text(s);
    }
    let alt = v["alt_title"].as_str().unwrap_or_default();
    if !alt.trim().is_empty() {
        desc.alt_titles(&[alt.to_owned()], "Judul Alternatif");
    }
    desc.links(
        &[(
            "MangaDex".into(),
            format!("https://mangadex.org/title/{id}"),
        )],
        "Tautan",
    );
    let kind = match v["language"].as_str() {
        Some("ja") => Some("Manga"),
        Some("ko") => Some("Manhwa"),
        Some("zh" | "zh-hk") => Some("Manhua"),
        _ => None,
    };
    let demographic = v["demographic"].as_str().map(|s| {
        let mut chars = s.chars();
        chars.next().map_or_else(String::new, |c| {
            format!("{}{}", c.to_uppercase(), chars.as_str())
        })
    });
    let genres = kind
        .into_iter()
        .chain(demographic.as_deref())
        .chain(strings(v, "tags"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let genre = genres.join(", ");
    Ok(SManga {
        alt_titles: vec![alt.to_owned()],
        original_language: v["language"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| if s == "zh-hk" { "zh-HK" } else { s })
            .map(str::to_owned),
        external_links: vec![ext_common::api::ExternalLink {
            label: "MangaDex".to_owned(),
            url: format!("https://mangadex.org/title/{id}"),
            language: None,
        }],
        url: id,
        title: Some(string(v, "title")?),
        thumbnail_url: Some(cover(&string(v, "image")?)?),
        author: joined(v, "author"),
        artist: joined(v, "artist"),
        description: desc.build(),
        genres,
        genre: (!genre.is_empty()).then_some(genre),
        status: match v["status"].as_str() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            Some("cancelled") => 5,
            _ => 0,
        },
        initialized: true,
        ..SManga::default()
    })
}
fn chapter(v: &Value) -> Result<SChapter, SourceError> {
    let number = v["chapter_number"].as_str().filter(|s| !s.is_empty());
    let title = v["chapter_title"].as_str().filter(|s| !s.is_empty());
    let name = match (number, title) {
        (Some(n), Some(t)) => format!("Chapter {n} - {t}"),
        (Some(n), None) => format!("Chapter {n}"),
        (None, t) => t.unwrap_or("Oneshot").into(),
    };
    Ok(SChapter {
        url: string(v, "chapter_id")?,
        name,
        number: Some(ext_common::metadata::chapter_number_string(
            number.and_then(|s| s.parse().ok()).unwrap_or(f64::NAN),
        )),
        chapter_number: number.and_then(|s| s.parse().ok()).unwrap_or(-1.0),
        scanlators: v["scanlator"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .into_iter()
            .collect(),
        scanlator: v["scanlator"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        date_upload: chrono::DateTime::parse_from_rfc3339(&string(v, "created_at")?)
            .map_or(0, |t| t.timestamp_millis()),
        ..SChapter::default()
    })
}

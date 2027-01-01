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

const BASE: &str = "https://bully-manga.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct BullyManga {
    info: SourceInfo,
    net: Net,
    rate: ext_common::RateLimit,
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

impl BullyManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            rate: ext_common::RateLimit::default(),
            info: SourceInfo {
                id: 916_548_575_565_854_572,
                name: "Bully Manga".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Bully Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }

    async fn get(&self, url: &str) -> Result<ext_common::Response, SourceError> {
        if !matches!(self.net, Net::Tape(_)) {
            self.rate.wait(3, 1);
        }
        self.net.send(Request::get(url)).await?.success()
    }
    async fn doc(&self, path: &str) -> Result<(Html, Url), SourceError> {
        let r = self.get(&format!("{BASE}{path}")).await?;
        Ok((
            Html::parse_document(&r.text()),
            Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?,
        ))
    }
    async fn list(&self, path: &str, popular: bool) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(path).await?;
        let link = css("h3.card__title a")?;
        let cover = css(".card__cover img")?;
        let mangas = doc
            .select(&css(if popular {
                "#rail-pop .card"
            } else {
                "article.card"
            })?)
            .filter_map(|row| {
                let a = row.select(&link).next()?;
                Some(SManga {
                    url: path_of(&base, a)?,
                    title: Some(text(a)),
                    thumbnail_url: row.select(&cover).next().map(|img| {
                        let lazy = abs(&base, img, "data-src");
                        if lazy.is_empty() {
                            abs(&base, img, "src")
                        } else {
                            lazy
                        }
                    }),
                    ..SManga::default()
                })
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: !popular
                && doc
                    .select(&css("nav.pager .pager__cur + a[href]")?)
                    .next()
                    .is_some(),
        })
    }
}
const GENRES: &[(&str, &str)] = &[
    ("ทั้งหมด", "all"),
    ("อ่านมังงะ", "Manga"),
    ("มังงะเกาหลี", "Manhwa"),
    ("มังงะจีน", "Manhua"),
    ("ต่อสู้", "Action"),
    ("ผจญภัย", "Adventure"),
    ("ดราม่า", "Drama"),
    ("แฟนตาซี", "Fantasy"),
    ("จิตวิทยา", "Psychological"),
    ("โชเน็น", "Shounen"),
    ("เหนือธรรมชาติ", "Supernatural"),
    ("ราชันยมทูต", "King-of-hell"),
    ("ต่างโลก", "Isekai"),
    ("ผู้ใหญ่", "Adult"),
    ("ดาร์กแฟนตาซี", "Dark-fantasy"),
    ("ระบบ", "System"),
    ("จอมยุทธ์", "Murim"),
    ("ชีวิตประจำวัน", "life-style"),
    ("ตลก", "Funny"),
    ("โรแมนซ์", "Romance"),
    ("โชโจ", "Shoujo"),
    ("โดจิน", "Dojin"),
    ("ฮาเร็ม", "Harem"),
    ("ย้อนยุค", "Retro"),
    ("สยองขวัญ", "Horror"),
    ("โจเซย์", "Josei"),
    ("เวทมนตร์", "Magician"),
    ("ลึกลับ", "Mysterious"),
    ("เกิดใหม่", "Reborn"),
    ("ล้างแค้น", "Avenge"),
    ("ไซ-ไฟ", "Sci-fi"),
    ("โศกนาฏกรรม", "Tragedy"),
];
fn path_of(base: &Url, a: ElementRef<'_>) -> Option<String> {
    let url = base.join(a.attr("href")?).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.path().to_owned())
}
fn details(doc: &Html, base: &Url, mut manga: SManga) -> Result<SManga, SourceError> {
    #[derive(serde::Deserialize)]
    struct Series {
        name: Option<String>,
        description: Option<String>,
        image: Option<String>,
    }
    let dto = doc
        .select(&css("script[type='application/ld+json']")?)
        .next()
        .map(|el| serde_json::from_str::<Series>(&el.inner_html()))
        .transpose()
        .map_err(|e| SourceError::Other(e.to_string()))?;
    if let Some(series) = dto {
        manga.title = series.name.or(manga.title);
        manga.description = series.description;
        manga.thumbnail_url = series.image;
    } else {
        manga.description = None;
        manga.thumbnail_url = None;
    }
    if let Some(img) = doc.select(&css(".d-cover img")?).next() {
        manga.thumbnail_url = Some(abs(base, img, "src"));
    }
    let dt = css("dt")?;
    let dd = css("dd")?;
    let genre = doc
        .select(&css("dl.facts div")?)
        .find(|row| row.select(&dt).any(|el| text(el).contains("แนว")))
        .and_then(|row| row.select(&dd).next());
    manga.genre = Some(
        doc.select(&css("a.d-type")?)
            .next()
            .into_iter()
            .chain(genre)
            .map(text)
            .collect::<Vec<_>>()
            .join(", "),
    );
    manga.original_language = doc
        .select(&css("a.d-type")?)
        .next()
        .and_then(|v| match text(v).as_str() {
            "มังงะ" => Some("ja"),
            "มังงะเกาหลี" => Some("ko"),
            "มังงะจีน" => Some("zh"),
            _ => None,
        })
        .map(str::to_owned);
    manga.initialized = true;
    Ok(manga)
}
fn number(name: &str) -> f64 {
    let rest = name.trim_start_matches(|c: char| !c.is_ascii_digit());
    let int = rest
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or_default();
    let fraction = rest[int.len()..]
        .strip_prefix('.')
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
        .filter(|s| !s.is_empty());
    rest[..int.len() + fraction.map_or(0, |f| f.len() + 1)]
        .parse()
        .unwrap_or(-1.)
}

fn reader_images(value: &serde_json::Value) -> Option<&serde_json::Value> {
    match value {
        serde_json::Value::Object(map)
            if map.contains_key("latestHref") && map.contains_key("images") =>
        {
            map.get("images")
        }
        serde_json::Value::Object(map) => map.values().find_map(reader_images),
        serde_json::Value::Array(items) => items.iter().find_map(reader_images),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => None,
    }
}

fn reader(doc: &Html) -> Result<Vec<String>, SourceError> {
    let mut stream = String::new();
    for script in doc.select(&css("script")?) {
        let data = script.inner_html();
        for part in data.split("self.__next_f.push(").skip(1) {
            if let Some(Ok((1, chunk))) = serde_json::Deserializer::from_str(part)
                .into_iter::<(i32, String)>()
                .next()
            {
                stream.push_str(&chunk);
            }
        }
    }
    for line in stream
        .lines()
        .filter(|line| line.contains("\"latestHref\""))
    {
        if let Some((_, tail)) = line.split_once(':')
            && let Ok(value) = serde_json::from_str(tail)
            && let Some(images) = reader_images(&value)
        {
            return serde::Deserialize::deserialize(images)
                .map_err(|e| SourceError::Other(e.to_string()));
        }
    }
    Err(SourceError::Other("Missing reader images".into()))
}
#[async_trait]
impl Source for BullyManga {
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
        Ok(vec![Filter::Select {
            name: "แนว".into(),
            values: GENRES.iter().map(|(label, _)| (*label).into()).collect(),
            default: 0,
        }])
    }
    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.list("/", true).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!("/genres/all/{page}"), false).await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "https" | "http")
        {
            let mut result = MangasPage {
                mangas: vec![],
                has_next_page: false,
            };
            if url.host_str() == Some("bully-manga.com") {
                let path = url
                    .path()
                    .rsplit_once("-ep")
                    .filter(|(slug, n)| {
                        slug.len() > 1 && !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())
                    })
                    .map_or_else(|| url.path(), |(slug, _)| slug);
                let (doc, base) = self.doc(path).await?;
                if doc.select(&css(".d-cover img")?).next().is_some() {
                    result.mangas.push(details(
                        &doc,
                        &base,
                        SManga {
                            url: path.into(),
                            ..SManga::default()
                        },
                    )?);
                }
            }
            return Ok(result);
        }
        let path = if query.is_empty() {
            let slug = filters
                .iter()
                .rev()
                .find(|f| f.position == 0)
                .and_then(|f| f.select_state)
                .and_then(|v| usize::try_from(v).ok())
                .and_then(|i| GENRES.get(i))
                .map_or("all", |g| g.1);
            format!("/genres/{slug}/{page}")
        } else {
            let q = url::form_urlencoded::byte_serialize(query.as_bytes())
                .collect::<String>()
                .replace('+', "%20");
            format!("/search?keyword={q}&page={page}")
        };
        self.list(&path, false).await
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.doc(&manga.url).await?;
        let manga = details(&doc, &base, manga)?;
        let no = css(".ch__no")?;
        let rest = doc
            .select(&css("details.ch-rest a[href]")?)
            .collect::<Vec<_>>();
        let chapters = doc
            .select(&css("#ch-list a.ch")?)
            .chain(rest.into_iter().rev())
            .filter_map(|el| {
                let name = el.select(&no).next().map_or_else(
                    || text(el),
                    |n| {
                        n.children()
                            .filter_map(|c| c.value().as_text())
                            .map(|t| &**t)
                            .collect::<String>()
                            .trim()
                            .to_owned()
                    },
                );
                Some(SChapter {
                    url: path_of(&base, el)?,
                    number: (number(&name) >= 0.).then(||ext_common::metadata::chapter_number_string(number(&name))),
                    #[expect(clippy::as_conversions,clippy::cast_possible_truncation,reason="The legacy chapter_number field requires f32 alongside the full precision number")]chapter_number: number(&name) as f32,
                    name,
                    ..SChapter::default()
                })
            })
            .collect();
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self.doc(&chapter.url).await?;
        Ok((0..)
            .zip(reader(&doc)?)
            .map(|(index, path)| Page {
                index,
                url: String::new(),
                image_url: Some(format!("{BASE}{path}")),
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
        Ok(self.get(url).await?.into_fetched())
    }
}

#[test]
fn reader_uses_images_from_the_episode_object() {
    let doc = Html::parse_document(
        r#"<script>self.__next_f.push([1,"a:[{\"images\":[]},{\"latestHref\":\"/x\",\"images\":[\"/1.jpg\"]}]"])</script>"#,
    );
    assert_eq!(reader(&doc).unwrap(), ["/1.jpg"]);
}

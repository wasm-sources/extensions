#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use ext_common::api::{
    Filter, FilterChange, MangaUpdate, MangasPage, Page, SChapter, SManga, Source, SourceError,
    SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use url::Url;
const BASE: &str = "https://mangabab.com";
const GENRES: &[&str] = &[
    "أستاذ",
    "أثداء كبيرة",
    "إذلال",
    "اغتصاب",
    "إينسست",
    "بوسي",
    "جنس بالثدي",
    "جنس جماعي",
    "جنس فموي",
    "حريم",
    "خيال",
    "خيانة",
    "دراما",
    "رومانسي",
    "طالب | طالبة",
    "قوى خارقة",
    "كايروز",
    "مؤخرة كبيرة",
    "مانجا - مانهوا",
    "مانهوا",
    "مبارلة الأجساد",
    "مدرسية",
    "معلم | معلمة",
    "مكان عام",
    "ممرضة",
    "ميلف",
    "نفسي",
    "هنتاي",
    "ياوي",
    "يوري",
];
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct MangaBab {
    info: SourceInfo,
    net: Net,
    now: Clock,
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
fn absolute(base: &Url, e: ElementRef<'_>, key: &str) -> Option<String> {
    e.attr(key).and_then(|v| base.join(v).ok()).map(Into::into)
}
fn path(base: &Url, e: ElementRef<'_>) -> Option<String> {
    e.attr("href")
        .and_then(|v| base.join(v).ok())
        .map(|v| v[url::Position::BeforePath..].to_owned())
}
fn group(name: &str, values: &[&str]) -> Filter {
    Filter::Group {
        name: name.into(),
        filters: values
            .iter()
            .map(|v| Filter::CheckBox {
                name: (*v).into(),
                default: false,
            })
            .collect(),
    }
}
fn date(s: &str, now: i64) -> i64 {
    let s = s
        .replace("منذ", "")
        .replace("ساعة", "1h")
        .replace("ساعه", "1h")
        .replace("أيام", "d")
        .replace("يوم", "d")
        .replace("أسبوع", "7d")
        .replace("اسبوع", "7d")
        .replace("شهر", "mo")
        .replace("سنة", "y")
        .replace("عام", "y");
    for (start, c) in s.char_indices() {
        if !c.is_ascii_digit() {
            continue;
        }
        let tail = &s[start..];
        let end = tail
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(tail.len());
        let Some(unit) = tail[end..].trim_start().chars().next() else {
            continue;
        };
        let hours = match unit {
            'h' | 'i' => 1,
            'd' | 'w' => 24,
            'm' | 's' | 'y' => 365 * 24,
            _ => continue,
        };
        if let Ok(n) = tail[..end].parse::<i64>() {
            return now.saturating_sub(n.saturating_mul(hours).saturating_mul(3_600_000));
        }
    }
    0
}
impl MangaBab {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let name = "مانجا باب";
        Self {
            net,
            now,
            info: SourceInfo {
                id: 6_899_943_547_168_982_381,
                name: name.into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{name} ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let r = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((Html::parse_document(&r.text()), base))
    }
    async fn list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(url).await?;
        let title = css(".font-haffer, img[alt]")?;
        let original = css("img[data-original]")?;
        let img = css("img[src]")?;
        let mangas = doc
            .select(&css("a[href*='/manga/']:not([href*='/chapter-'])")?)
            .filter_map(|e| {
                let t = e.select(&title).next()?;
                let own = t.text().collect::<String>();
                let name = if own.trim().is_empty() {
                    t.attr("alt").unwrap_or_default()
                } else {
                    own.trim()
                };
                if name.is_empty() {
                    return None;
                }
                Some(SManga {
                    url: path(&base, e)?,
                    title: Some(name.into()),
                    thumbnail_url: e
                        .select(&original)
                        .next()
                        .and_then(|i| absolute(&base, i, "data-original"))
                        .or_else(|| {
                            e.select(&img)
                                .next()
                                .and_then(|i| absolute(&base, i, "src"))
                        }),
                    ..SManga::default()
                })
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: doc
                .select(&css("a[href*='page=']")?)
                .any(|e| text(e) == "›"),
        })
    }
    fn url(
        page: i32,
        query: Option<&str>,
        sort: Option<&str>,
        filters: &[FilterChange],
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE}/search/manga"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            if let Some(v) = query {
                q.append_pair("keyword", v.trim());
            } else {
                q.append_pair("status", "-1");
                if let Some(v) = sort {
                    q.append_pair("sort", v);
                }
            }
            if page > 1 {
                q.append_pair("page", &page.to_string());
            }
            for (position, key, values) in [(0, "genre", GENRES), (1, "status", &["0", "1"][..])] {
                for (i, value) in values.iter().enumerate() {
                    let checked = filters
                        .iter()
                        .rev()
                        .filter(|f| f.position == position)
                        .filter_map(|f| f.group_change.as_deref())
                        .find(|child| usize::try_from(child.position).ok() == Some(i))
                        .and_then(|child| child.check_box_state);
                    if checked == Some(true) {
                        q.append_pair(key, value);
                    }
                }
            }
        }
        Ok(url.into())
    }
}
#[async_trait]
impl Source for MangaBab {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            group("التصنيفات", GENRES),
            group("الحالة", &["مستمر", "مكتمل"]),
        ])
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&Self::url(page, None, Some("11"), &[])?).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&Self::url(page, None, Some("-1"), &[])?).await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            if url.host_str() != Some("mangabab.com") || !url.path().starts_with("/manga/") {
                return Ok(MangasPage::default());
            }
            let manga = SManga {
                url: url[url::Position::BeforePath..url::Position::AfterQuery].into(),
                ..SManga::default()
            };
            let result = self.manga_update(manga, vec![], true, false).await?;
            return Ok(MangasPage {
                mangas: vec![result.manga],
                has_next_page: false,
            });
        }
        self.list(&Self::url(page, Some(query), None, filters)?)
            .await
    }
    async fn manga_update(
        &self,
        m: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.doc(&format!("{BASE}{}", m.url)).await?;
        let get = |s: &str| -> Result<Option<String>, SourceError> {
            Ok(doc.select(&css(s)?).next().map(text))
        };
        let title =
            get("h1.font-haffer, h1")?.ok_or_else(|| SourceError::Other("Missing title".into()))?;
        let thumbnail_url = doc
            .select(&css("img[src*='mangaonl.com'], img[src*='covers/']")?)
            .next()
            .and_then(|e| absolute(&base, e, "src"))
            .or_else(|| {
                doc.select(&css("meta[property='og:image']").ok()?)
                    .next()?
                    .attr("content")
                    .map(str::to_owned)
            });
        let status_text = doc
            .select(&css("p")?)
            .find(|e| text(*e).contains("الحالة"))
            .and_then(|e| e.select(&css("span[class]").ok()?).next())
            .map_or_default(text);
        let status = if status_text.contains("مستمر") {
            1
        } else if status_text.contains("مكتمل") || status_text.contains("النهاية") {
            2
        } else if status_text.contains("متوقف") {
            6
        } else {
            0
        };
        let author = doc
            .select(&css("p")?)
            .find(|e| text(*e).contains("المؤلف"))
            .and_then(|e| e.select(&css("span[class]").ok()?).next())
            .map(text)
            .filter(|s| !s.is_empty());
        let manga = SManga {
            title: Some(title),
            thumbnail_url,
            status,
            author,
            genre: Some(
                doc.select(&css("a[href*='genre=']")?)
                    .map(text)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            description: get(
                "article[class*='bg-background-detail'], .description, .synopsis, .about",
            )?,
            initialized: true,
            ..SManga::default()
        };
        let name = css(".font-semibold")?;
        let p = css("p")?;
        let date_selector = css(".text-lightgray")?;
        let chapters = doc
            .select(&css("a[href*='/chapter-']:not([class*='rounded-2xl'])")?)
            .filter_map(|e| {
                let url = path(&base, e)?;
                let name = e
                    .select(&name)
                    .next()
                    .or_else(|| e.select(&p).next())
                    .map_or_else(
                        || url.rsplit('/').next().unwrap_or_default().to_owned(),
                        text,
                    );
                Some(SChapter {
                    url,
                    name,
                    date_upload: e
                        .select(&date_selector)
                        .next()
                        .map_or(0, |v| date(&text(v), (self.now)())),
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
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.doc(&format!("{BASE}{}", c.url)).await?;
        Ok(doc
            .select(&css("img[alt^='Page'], img[src*='mangaonl.com']")?)
            .enumerate()
            .filter_map(|(i, e)| {
                Some(Page {
                    index: i32::try_from(i).ok()?,
                    url: String::new(),
                    image_url: Some(
                        absolute(&base, e, "src")
                            .or_else(|| absolute(&base, e, "data-original"))?,
                    ),
                    music_key: None,
                })
            })
            .collect())
    }
    async fn urls(
        &self,
        m: Option<&SManga>,
        c: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            m.map(|v| format!("{BASE}{}", v.url)),
            c.iter().map(|v| Some(format!("{BASE}{}", v.url))).collect(),
        ))
    }
    async fn set_preference(
        &self,
        _: usize,
        _: ext_common::api::PrefValue,
    ) -> Result<Vec<ext_common::api::Preference>, SourceError> {
        Ok(Vec::new())
    }
    async fn image_url(&self, p: &Page) -> Result<String, SourceError> {
        p.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<ext_common::api::Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
    async fn fetch_image(
        &self,
        p: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<ext_common::api::Fetched, SourceError> {
        let f = self.fetch_thumbnail(&self.image_url(p).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(f)
    }
}

#[test]
fn relative_dates() {
    assert_eq!(date("منذ 2 سنة", 70_000_000_000), 6_928_000_000);
    assert_eq!(date("unknown", 70_000_000_000), 0);
}

#[cfg(test)]
#[tokio::test]
async fn direct_link() {
    let tape = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/mangabab/ar/tape");
    let source = MangaBab::new("ar", Net::Tape(tape), Arc::new(|| 0));
    let result = source
        .search(
            1,
            "https://mangabab.com/manga/regressed-warriors-female-dominance",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(result.mangas.len(), 1);
    assert!(result.mangas.first().unwrap().initialized);
}

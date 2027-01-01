#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::{Arc, RwLock};
use url::Url;
const BASE: &str = "https://mimihentai.net";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct MiMiHentai {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base: RwLock<String>,
    rate: ext_common::RateLimit,
    genres: std::sync::Mutex<Option<Vec<(String, String)>>>,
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
fn absolute(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.attr(attr)
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}
fn image(base: &Url, el: ElementRef<'_>) -> String {
    let data = absolute(base, el, "data-src");
    if data.is_empty() {
        absolute(base, el, "src")
    } else {
        data
    }
}
fn path(base: &Url, el: ElementRef<'_>) -> String {
    el.attr("href")
        .and_then(|s| base.join(s).ok())
        .map_or_default(|u| u[url::Position::BeforePath..].to_owned())
}
fn select(name: &str, values: &[&str]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: values.iter().map(|s| (*s).into()).collect(),
        default: 0,
    }
}
impl MiMiHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            net,
            now,
            base: RwLock::new(BASE.into()),
            rate: ext_common::RateLimit::default(),
            genres: std::sync::Mutex::new(None),
            info: SourceInfo {
                id: 8_070_257_113_818_912_648,
                name: "MiMiHentai".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MiMiHentai ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    fn base(&self) -> String {
        self.base.read().map_or_else(|_| BASE.into(), |s| s.clone())
    }
    fn same_host(&self, url: &Url) -> bool {
        url.has_host() && Url::parse(&self.base()).is_ok_and(|base| base.host() == url.host())
    }
    async fn get(&self, url: &str) -> Result<ext_common::Response, SourceError> {
        let local = Url::parse(url).is_ok_and(|u| self.same_host(&u));
        if local && matches!(self.net, Net::Host(_)) {
            self.rate.wait(14, 60);
        }
        let r = self.net.send(Request::get(url)).await?;
        if local && r.code == 429 {
            return Err(SourceError::Other("Bạn đang request quá nhanh!".into()));
        }
        r.success()
    }
    async fn doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let r = self.get(&url).await?;
        let base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((Html::parse_document(&r.text()), base))
    }
    async fn list(&self, url: String, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(url).await?;
        let h = css("h1")?;
        let img = css("img")?;
        let mangas = doc
            .select(&css("a.group")?)
            .filter_map(|a| {
                let title = a.select(&h).next().map(text).filter(|s| !s.is_empty())?;
                Some(SManga {
                    url: path(&base, a),
                    title: Some(title),
                    thumbnail_url: a.select(&img).next().map(|e| image(&base, e)),
                    ..SManga::default()
                })
            })
            .collect();
        let has_next_page = doc
            .select(&css(&format!("a[href*='page={}']", page + 1))?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.doc(format!("{}{}", self.base(), manga.url)).await?;
        let Some(container) = doc
            .select(&css("h2")?)
            .find(|e| text(*e) == "Có thể bạn thích")
            .and_then(|e| e.parent())
            .and_then(ElementRef::wrap)
            .and_then(|e| e.next_siblings().find_map(ElementRef::wrap))
        else {
            return Ok(Vec::new());
        };
        let links = css("a.group[href*='/truyen/']")?;
        let titles = css("h1")?;
        let images = css("img")?;
        let mut result: Vec<SManga> = Vec::new();
        for card in container.select(&css("li:not(.glide__slide--clone)")?) {
            if let Some(link) = card.select(&links).next()
                && let Some(title) = link
                    .select(&titles)
                    .next()
                    .map(text)
                    .filter(|s| !s.is_empty())
            {
                let url = path(&base, link);
                if !result.iter().any(|m| m.url == url) {
                    result.push(SManga {
                        url,
                        title: Some(title),
                        thumbnail_url: link.select(&images).next().map(|e| image(&base, e)),
                        ..SManga::default()
                    });
                }
            }
        }
        Ok(result)
    }
}
fn relative_date(value: &str, now: i64) -> i64 {
    let digits: String = value
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    let Ok(n) = digits.parse::<i64>() else {
        return 0;
    };
    let scale = [
        ("giây", 1),
        ("phút", 60),
        ("giờ", 3600),
        ("ngày", 86400),
        ("tuần", 604_800),
        ("tháng", 2_592_000),
        ("năm", 31_536_000),
    ]
    .into_iter()
    .find(|(s, _)| value.contains(s))
    .map_or(0, |(_, n)| n);
    if scale == 0 {
        0
    } else {
        now - n * scale * 1000
    }
}
#[async_trait]
impl Source for MiMiHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let base = self.base();
        Ok(vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".into()),
            title: Some("Tên miền tự chọn".into()),
            summary: Some(base.clone()),
            visible: true,
            enabled: true,
            current_value: Some(base),
            default: Some(BASE.into()),
            dialog_title: Some("Tên miền tự chọn".into()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".into()),
            text: None,
        }])
    }
    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(s) = value
            && let Ok(mut base) = self.base.write()
        {
            let next = if s.trim().is_empty() {
                BASE.into()
            } else {
                s.trim().trim_end_matches('/').to_owned()
            };
            let url = Url::parse(&next).map_err(|e| SourceError::Other(e.to_string()))?;
            if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
                return Err(SourceError::Other("Invalid base URL".into()));
            }
            if *base != next {
                *base = next;
                if let Ok(mut genres) = self.genres.lock() {
                    *genres = None;
                }
            }
        }
        self.preferences().await
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.genres.lock().ok().and_then(|g| g.clone());
        let mut filters = vec![
            select("Sắp xếp", &["Mới cập nhật", "Xem nhiều", "A-Z"]),
            select("Trạng thái", &["Tất cả", "Đang tiến hành", "Đã hoàn thành"]),
        ];
        if let Some(genres) = genres {
            if !genres.is_empty() {
                filters.push(Filter::Group {
                    name: "Thể loại".into(),
                    filters: genres
                        .into_iter()
                        .map(|(name, _)| Filter::CheckBox {
                            name,
                            default: false,
                        })
                        .collect(),
                });
            }
        } else {
            if let Ok((doc, _)) = self.doc(format!("{}/tim-kiem", self.base())).await {
                let mut genres = Vec::new();
                for label in doc.select(&css("label")?) {
                    if let Some(id) = label
                        .attr("@click")
                        .and_then(|s| s.strip_prefix("toggleGenre('"))
                        .and_then(|s| s.strip_suffix("')"))
                        .filter(|id| !id.is_empty() && !id.contains('\''))
                    {
                        let name = text(label);
                        if !name.is_empty() && !genres.iter().any(|(_, existing)| existing == id) {
                            genres.push((name, id.to_owned()));
                        }
                    }
                }
                if let Ok(mut cache) = self.genres.lock() {
                    *cache = Some(genres);
                }
            }
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
        }
        Ok(filters)
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(
            format!("{}/danh-sach?sort=-views&page={page}", self.base()),
            page,
        )
        .await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{}/danh-sach?page={page}", self.base()), page)
            .await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && self.same_host(&url)
        {
            let parts: Vec<_> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
            if parts.len() >= 2 && *parts.first().ok_or(SourceError::NotFound)? == "truyen" {
                let m = SManga {
                    url: format!("/truyen/{}", *parts.get(1).ok_or(SourceError::NotFound)?),
                    ..SManga::default()
                };
                let result = self.manga_update(m, vec![], true, false).await?;
                return Ok(MangasPage {
                    mangas: vec![result.manga],
                    has_next_page: false,
                });
            }
        }
        if filters
            .iter()
            .any(|f| f.position == 2 && f.group_change.is_some())
            && self.genres.lock().is_ok_and(|cache| cache.is_none())
        {
            self.filters().await?;
        }
        let mut url = Url::parse(&format!("{}/tim-kiem", self.base()))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            if !query.trim().is_empty() {
                q.append_pair("keyword", query);
            }
            q.append_pair("page", &page.to_string());
            let selected = |position| {
                filters
                    .iter()
                    .find(|f| f.position == position)
                    .and_then(|f| f.select_state)
                    .and_then(|i| usize::try_from(i).ok())
                    .unwrap_or_default()
            };
            q.append_pair(
                "sort",
                ["-updated_at", "-views", "name"]
                    .get(selected(0))
                    .unwrap_or(&"-updated_at"),
            );
            if let Some(status) = ["", "1", "2"].get(selected(1)).filter(|s| !s.is_empty()) {
                q.append_pair("filter[status]", status);
            }
            if let Ok(cache) = self.genres.lock()
                && let Some(genres) = cache.as_ref()
            {
                let ids = genres
                    .iter()
                    .enumerate()
                    .filter_map(|(i, (_, id))| {
                        let change = filters
                            .iter()
                            .filter(|f| f.position == 2)
                            .filter_map(|f| f.group_change.as_ref())
                            .find(|c| usize::try_from(c.position) == Ok(i))?;
                        (change.check_box_state == Some(true)).then_some(id.as_str())
                    })
                    .collect::<Vec<_>>();
                if !ids.is_empty() {
                    q.append_pair("filter[accept_genres]", &ids.join(","));
                }
            }
        }
        self.list(url.to_string(), page).await
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _fetch: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.doc(format!("{}{}", self.base(), manga.url)).await?;
        let title = doc
            .select(&css("div.title p")?)
            .next()
            .map(text)
            .ok_or_else(|| SourceError::Other("title not found".into()))?;
        let body = doc.select(&css("body")?).next().map_or_default(text);
        let desc = doc.select(&css("div.mt-4")?).next().map(|el| {
            el.children()
                .filter_map(|c| c.value().as_text().map(|t| t.text.as_ref()))
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        });
        let updated = SManga {
            url: manga.url,
            title: Some(title),
            thumbnail_url: doc
                .select(&css("img.rounded.shadow-md.w-full")?)
                .next()
                .map(|e| image(&base, e)),
            author: doc.select(&css("a[href*='/tac-gia/']")?).next().map(text),
            genre: Some(
                doc.select(&css("a[href*='/the-loai/']")?)
                    .map(text)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            description: desc,
            status: if body.contains("Đã hoàn thành") {
                2
            } else {
                i32::from(body.contains("Đang tiến hành"))
            },
            initialized: true,
            ..SManga::default()
        };
        let h = css("h1")?;
        let time = css("span.timeago")?;
        let chapters = doc
            .select(&css("div.chapter-list a")?)
            .map(|a| {
                let date = a
                    .parent()
                    .and_then(ElementRef::wrap)
                    .and_then(|p| {
                        p.select(&time).next().or_else(|| {
                            p.parent()
                                .and_then(ElementRef::wrap)
                                .and_then(|g| g.select(&time).next())
                        })
                    })
                    .map_or_default(text);
                SChapter {
                    url: path(&base, a),
                    name: a
                        .select(&h)
                        .next()
                        .map(text)
                        .or_else(|| a.attr("title").filter(|s| !s.is_empty()).map(str::to_owned))
                        .unwrap_or_else(|| text(a)),
                    date_upload: relative_date(&date, (self.now)()),
                    ..SChapter::default()
                }
            })
            .collect();
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.doc(format!("{}{}", self.base(), chapter.url)).await?;
        Ok((0..)
            .zip(doc.select(&css("img.lazy")?))
            .map(|(index, e)| Page {
                index,
                url: String::new(),
                image_url: Some(image(&base, e)),
                music_key: None,
            })
            .collect())
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base();
        Ok((
            manga.map(|m| format!("{base}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{base}{}", c.url)))
                .collect(),
        ))
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let result = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(result)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }
}
#[test]
fn dates() {
    assert_eq!(relative_date("2 giờ trước", 10_000_000), 2_800_000);
    assert_eq!(relative_date("unknown", 100), 0);
}

#[cfg(test)]
#[tokio::test]
async fn reset_loads_genres() {
    let tape =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/mimihentai/vi/tape");
    let source = MiMiHentai::new("vi", Net::Tape(tape), Arc::new(|| 0));
    assert!(matches!(
        source.filters().await.unwrap().last(),
        Some(Filter::Header { .. })
    ));
    assert!(
        matches!(source.filters().await.unwrap().last(),Some(Filter::Group {filters,..}) if !filters.is_empty())
    );

    let manga = SManga {
        url: "/truyen/cau-tieu-thit".into(),
        ..SManga::default()
    };
    let related = source.related_manga(&manga).await.unwrap();
    assert!(related.iter().any(|m| m.url.starts_with("/truyen/")));
    source
        .set_preference(0, PrefValue::Text("https://example.com/".into()))
        .await
        .unwrap();
    assert!(source.same_host(&Url::parse("https://example.com/img").unwrap()));
    assert!(!source.same_host(&Url::parse(BASE).unwrap()));
    assert!(source.genres.lock().unwrap().is_none());
}

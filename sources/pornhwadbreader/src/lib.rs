mod nextjs;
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
const BASE: &str = "https://pornhwareader.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
type FilterOptions = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);
const FILTERS: &[FilterOptions] = &[
    (
        "Sort by",
        "sort",
        &[
            ("Default", ""),
            ("Latest", "latest"),
            ("Newest series", "added"),
            ("Top rated", "rating"),
            ("Trending", "trending"),
            ("Most read", "read"),
            ("Most rated", "rated"),
            ("A-Z", "title"),
            ("Most chapters", "chapters"),
        ],
    ),
    (
        "Status",
        "status",
        &[
            ("Any", ""),
            ("Ongoing", "ongoing"),
            ("Completed", "completed"),
            ("Hiatus", "hiatus"),
        ],
    ),
    (
        "Rating",
        "rating",
        &[
            ("Any", ""),
            ("3+", "3"),
            ("3.5+", "3.5"),
            ("4+", "4"),
            ("4.5+", "4.5"),
        ],
    ),
    (
        "Length",
        "len",
        &[
            ("Any", ""),
            ("Under 20 chapters", "short"),
            ("20 to 60 chapters", "medium"),
            ("60+ chapters", "long"),
        ],
    ),
    (
        "Updated",
        "updated",
        &[("Any time", ""), ("This week", "7"), ("This month", "30")],
    ),
    (
        "Orientation",
        "orientation",
        &[("Any", ""), ("Yaoi", "yaoi"), ("Yuri", "yuri")],
    ),
];
pub struct PornhwadbReader {
    info: SourceInfo,
    net: Net,
    filters: tokio::sync::OnceCell<(Vec<String>, Vec<String>)>,
}
fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}
fn text(e: ElementRef<'_>) -> String {
    e.text()
        .collect::<Vec<_>>()
        .join("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn attr(base: &Url, e: ElementRef<'_>, key: &str) -> String {
    e.attr(key)
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}
fn path(base: &Url, e: ElementRef<'_>) -> String {
    e.attr("href")
        .and_then(|s| base.join(s).ok())
        .map_or_default(|u| u[url::Position::BeforePath..].to_owned())
}
fn cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let link = css("h3.cover-title a")?;
    let img = css("img")?;
    Ok(doc
        .select(&css("article.cover-card")?)
        .filter_map(|e| {
            let a = e.select(&link).next()?;
            let u = base.join(a.attr("href")?).ok()?;
            Some(SManga {
                url: u.path_segments()?.nth(1)?.to_owned(),
                title: Some(text(a)),
                thumbnail_url: e.select(&img).next().map(|i| attr(base, i, "src")),
                ..SManga::default()
            })
        })
        .collect())
}
impl PornhwadbReader {
    #[must_use]
    pub fn new(lang: &str, net: Net, _: Clock) -> Self {
        Self {
            net,
            filters: tokio::sync::OnceCell::new(),
            info: SourceInfo {
                id: 2_192_193_647_376_309_998,
                name: "PornhwaDB Reader".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("PornhwaDB Reader ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let r = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        let mut body = r.text();
        let doc = Html::parse_document(&body);
        body = doc.root_element().html();
        for p in doc.select(&css("template[id^='P:']")?) {
            if let Some(id) = p.attr("id") {
                let sel = css(&format!("[id='S:{}']", &id[2..]))?;
                if let Some(segment) = doc.select(&sel).next() {
                    body = body
                        .replace(&p.html(), &segment.inner_html())
                        .replace(&segment.html(), "");
                }
            }
        }
        Ok((Html::parse_document(&body), base))
    }
    async fn load_filters(&self) -> Result<(Vec<String>, Vec<String>), SourceError> {
        let (doc, base) = self.doc(&format!("{BASE}/browse")).await?;
        let mut result = (Vec::new(), Vec::new());
        for (key, values) in [("g", &mut result.0), ("year", &mut result.1)] {
            for e in doc.select(&css(&format!("a[href^='/browse?{key}=']"))?) {
                if let Some(value) = e
                    .attr("href")
                    .and_then(|v| base.join(v).ok())
                    .and_then(|u| {
                        u.query_pairs()
                            .find(|(k, _)| k == key)
                            .map(|(_, v)| v.into_owned())
                    })
                    && !values.contains(&value)
                {
                    values.push(value);
                }
            }
        }
        Ok(result)
    }
    async fn browse(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        popular: bool,
    ) -> Result<MangasPage, SourceError> {
        let mut u =
            Url::parse(&format!("{BASE}/browse")).map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut q = u.query_pairs_mut();
            if popular {
                q.append_pair("sort", "read");
            } else {
                if !query.trim().is_empty() {
                    q.append_pair("q", query.trim());
                }
                if let Some((genres, _)) = self.filters.get() {
                    for change in filters.iter().filter(|f| f.position == 3) {
                        if let Some(inner) = change.group_change.as_deref()
                            && let Some(value) = usize::try_from(inner.position)
                                .ok()
                                .and_then(|i| genres.get(i))
                        {
                            match inner.tri_state {
                                Some(ext_common::api::TriState::Include) => {
                                    q.append_pair("g", value);
                                }
                                Some(ext_common::api::TriState::Exclude) => {
                                    q.append_pair("xg", value);
                                }
                                _ => (),
                            }
                        }
                    }
                }
                let shift = i32::from(self.filters.get().is_some());
                if filters
                    .iter()
                    .any(|f| f.position == 3 + shift && f.check_box_state == Some(true))
                {
                    q.append_pair("unc", "1");
                }
                for (i, (_, key, options)) in FILTERS.iter().enumerate() {
                    let loaded = self.filters.get().is_some();
                    let pos = i
                        + usize::from(i >= 3)
                        + usize::from(loaded && i >= 3)
                        + usize::from(loaded && i >= 5);
                    let index = filters
                        .iter()
                        .find(|f| f.position == i32::try_from(pos).unwrap_or_default())
                        .and_then(|f| f.select_state)
                        .and_then(|i| usize::try_from(i).ok())
                        .unwrap_or_default();
                    if let Some((_, v)) = options.get(index)
                        && !v.is_empty()
                    {
                        q.append_pair(key, v);
                    }
                }
                if let Some((_, years)) = self.filters.get() {
                    let index = filters
                        .iter()
                        .find(|f| f.position == 7)
                        .and_then(|f| f.select_state)
                        .and_then(|i| usize::try_from(i).ok())
                        .unwrap_or_default();
                    if let Some(year) = index.checked_sub(1).and_then(|i| years.get(i)) {
                        q.append_pair("year", year);
                    }
                }
            }
            q.append_pair("page", &page.to_string());
        }
        let (doc, base) = self.doc(u.as_str()).await?;
        Ok(MangasPage {
            mangas: cards(&doc, &base)?,
            has_next_page: doc
                .select(&css("nav.pagination a.pagination-step")?)
                .any(|e| text(e).contains("Next")),
        })
    }
    fn details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let get = |s: &str| -> Result<Option<String>, SourceError> {
            Ok(doc.select(&css(s)?).next().map(text))
        };
        let canonical = doc
            .select(&css("link[rel=canonical]")?)
            .next()
            .map_or_default(|e| attr(base, e, "href"));
        let url = Url::parse(&canonical)
            .ok()
            .and_then(|u| {
                u.path_segments()
                    .and_then(|mut s| s.nth(1).map(str::to_owned))
            })
            .unwrap_or_default();
        let join = |s: &str| -> Result<Option<String>, SourceError> {
            let v = doc
                .select(&css(s)?)
                .map(text)
                .collect::<Vec<_>>()
                .join(", ");
            Ok((!v.is_empty()).then_some(v))
        };
        let mut m = SManga {
            url,
            title: get("section.series-main h1#series-title")?,
            thumbnail_url: doc
                .select(&css("section.series-main .series-cover img")?)
                .next()
                .map(|e| attr(base, e, "src")),
            genre: Some(join("ul[aria-label=Genres] a")?.unwrap_or_default()),
            ..SManga::default()
        };
        for span in doc.select(&css("p.credits > span")?) {
            let label = text(span);
            let names = span
                .select(&css("a")?)
                .map(text)
                .collect::<Vec<_>>()
                .join(", ");
            if label.starts_with("Story") {
                m.author = Some(names);
            } else if label.contains("Art") {
                m.artist = Some(names);
            }
        }
        let mut desc = get(".synopsis > p")?.unwrap_or_default();
        let mut alt = Vec::new();
        for dt in doc.select(&css("dt")?) {
            let t = text(dt);
            if t == "Status"
                && let Some(dd) = dt.next_siblings().find_map(ElementRef::wrap)
            {
                let s = text(dd).to_lowercase();
                m.status = if s.contains("ongoing") {
                    1
                } else if s.contains("completed") {
                    2
                } else if s.contains("hiatus") {
                    6
                } else if s.contains("cancel") {
                    5
                } else {
                    0
                };
            }
            if t == "Also known as" {
                for dd in dt.next_siblings().filter_map(ElementRef::wrap) {
                    if dd.value().name() == "dd" {
                        let mut value = text(dd);
                        let items = dd.select(&css("li")?).map(text).collect::<Vec<_>>();
                        if !items.is_empty() {
                            value = dd.select(&css("summary")?).next().map_or_default(text);
                            value.push(' ');
                            value.push_str(&items.join(" "));
                        }
                        alt.push(value);
                    }
                }
            }
        }
        if !alt.is_empty() {
            if !desc.is_empty() {
                desc.push_str("\n\n");
            }
            desc.push_str("Alternative titles: ");
            desc.push_str(&alt.join(", "));
        }
        m.alt_titles = alt;
        m.description = (!desc.is_empty()).then_some(desc);
        m.initialized = true;
        Ok(m)
    }
    fn edition_page(
        doc: &Html,
        base: &Url,
    ) -> Result<(Vec<SChapter>, Option<String>), SourceError> {
        let mut out = Vec::new();
        for e in doc.select(&css("ol.chapter-list > li")?) {
            if let Some(a) = e.select(&css("a[data-edition]")?).next() {
                let name = a
                    .select(&css(".chapter-title")?)
                    .next()
                    .map_or_default(|v| v.text().next().unwrap_or_default().trim().to_owned());
                let date = a
                    .select(&css("time")?)
                    .next()
                    .and_then(|t| t.attr("datetime"))
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map_or(0, |d| d.timestamp_millis());
                let edition = a.attr("data-edition").unwrap_or_default();
                let mut chars = edition.chars();
                let scan = chars
                    .next()
                    .map_or_default(|c| c.to_uppercase().to_string() + chars.as_str());
                out.push(SChapter {
                    url: path(base, a),
                    name,
                    number: e
                        .attr("data-number")
                        .and_then(|v| v.parse::<f64>().ok())
                        .map(ext_common::metadata::chapter_number_string),
                    scanlators: vec![scan.clone()],
                    chapter_number: e
                        .attr("data-number")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(-1.0),
                    date_upload: date,
                    scanlator: Some(scan),
                    ..SChapter::default()
                });
            }
        }
        let next = doc
            .select(&css(".chapter-results nav.pagination a.pagination-step")?)
            .find(|e| text(*e).contains("Next"))
            .map(|e| attr(base, e, "href"));
        Ok((out, next))
    }
    async fn edition(&self, mut url: String) -> Result<Vec<SChapter>, SourceError> {
        let mut out = Vec::new();
        loop {
            let (chapters, next) = {
                let (doc, base) = self.doc(&url).await?;
                Self::edition_page(&doc, &base)?
            };
            out.extend(chapters);
            if let Some(next) = next {
                url = next;
            } else {
                break;
            }
        }
        Ok(out)
    }
}
#[async_trait]
impl Source for PornhwadbReader {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let loaded = self.filters.get();
        let mut out = Vec::new();
        for (i, (name, _, options)) in FILTERS.iter().enumerate() {
            if i == 3 {
                if let Some((genres, _)) = loaded {
                    out.push(Filter::Group {
                        name: "Genres".into(),
                        filters: genres
                            .iter()
                            .map(|name| Filter::TriState {
                                name: name.clone(),
                                default: ext_common::api::TriState::Ignore,
                            })
                            .collect(),
                    });
                }
                out.push(Filter::CheckBox {
                    name: "Has uncensored edition".into(),
                    default: false,
                });
            }
            if i == 5
                && let Some((_, years)) = loaded
            {
                let mut values = vec!["Any".into()];
                values.extend(years.iter().cloned());
                out.push(Filter::Select {
                    name: "Released".into(),
                    values,
                    default: 0,
                });
            }
            out.push(Filter::Select {
                name: (*name).into(),
                values: options.iter().map(|v| v.0.into()).collect(),
                default: 0,
            });
        }
        if loaded.is_none() {
            let _preload = self.filters.get_or_try_init(|| self.load_filters()).await;
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
        }
        Ok(out)
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "", &[], true).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "", &[], false).await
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
            let parts: Vec<_> = url.path_segments().into_iter().flatten().collect();
            let mangas = if url.host_str() == Some("pornhwareader.com")
                && parts.len() >= 2
                && *parts.first().ok_or(SourceError::NotFound)? == "series"
                && parts
                    .get(1)
                    .ok_or(SourceError::NotFound)?
                    .parse::<i32>()
                    .is_ok()
            {
                let (doc, base) = self
                    .doc(&format!(
                        "{BASE}/series/{}",
                        *parts.get(1).ok_or(SourceError::NotFound)?
                    ))
                    .await?;
                vec![Self::details(&doc, &base)?]
            } else {
                Vec::new()
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if filters.iter().any(|f| {
            f.group_change.is_some()
                || f.position >= 7
                || (f.position == 4 && f.check_box_state.is_some())
        }) {
            self.filters.get_or_try_init(|| self.load_filters()).await?;
        }
        self.browse(page, query, filters, false).await
    }
    async fn manga_update(
        &self,
        m: SManga,
        old: Vec<SChapter>,
        _: bool,
        fetch: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE}/series/{}", m.url);
        let (manga, others) = {
            let (doc, base) = self.doc(&url).await?;
            let manga = Self::details(&doc, &base)?;
            let others: Vec<_> = doc
                .select(&css(".edition-switch a:not([aria-current])")?)
                .map(|e| attr(&base, e, "href"))
                .collect();
            (manga, others)
        };
        if !fetch {
            return Ok(MangaUpdate {
                manga,
                chapters: old,
                related: None,
            });
        }
        let mut editions = vec![self.edition(url).await?];
        for url in others {
            editions.push(self.edition(url).await?);
        }
        let mut all = Vec::new();
        for edition in editions {
            let mut position = f32::MAX;
            for c in edition {
                if c.chapter_number >= 0.0 {
                    position = c.chapter_number;
                }
                all.push((position, c));
            }
        }
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
        Ok(MangaUpdate {
            manga,
            chapters: all.into_iter().map(|v| v.1).collect(),
            related: None,
        })
    }
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let r = self
            .net
            .send(Request::get(format!("{BASE}{}", c.url)))
            .await?
            .success()?;
        let data: serde_json::Value = nextjs::extract("text/html", &r.body, |v| {
            v.get("edition").is_some() && v.get("pages").is_some_and(serde_json::Value::is_array)
        })?;
        let mut pages = data
            .pointer("/pages")
            .unwrap_or(&serde_json::Value::Null)
            .as_array()
            .cloned()
            .unwrap_or_default();
        pages.sort_by_key(|v| v["ordinal"].as_i64().unwrap_or_default());
        Ok(pages
            .iter()
            .enumerate()
            .map(|(i, v)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: v["url"].as_str().map(str::to_owned),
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
            m.map(|m| format!("{BASE}/series/{}", m.url)),
            c.iter().map(|c| Some(format!("{BASE}{}", c.url))).collect(),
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

#[cfg(test)]
#[tokio::test]
async fn reset_loads_options() {
    let tape =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/pornhwadbreader/en/tape");
    let source = PornhwadbReader::new("en", Net::Tape(tape), Arc::new(|| 0));
    assert!(matches!(
        source.filters().await.unwrap().last(),
        Some(Filter::Header { .. })
    ));
    assert!(
        source
            .filters()
            .await
            .unwrap()
            .iter()
            .any(|f| matches!(f,Filter::Group { filters, .. } if !filters.is_empty()))
    );
}

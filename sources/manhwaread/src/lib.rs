mod data;
#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{Datelike, NaiveDate};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use tokio::sync::mpsc::Sender;
use url::Url;
const BASE: &str = "https://manhwaread.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct ManhwaRead {
    info: SourceInfo,
    net: Net,
    now: Clock,
    mirror: std::sync::Mutex<usize>,
}
const SORT: &[(&str, &str)] = &[
    ("Release", "release"),
    ("New", "new"),
    ("A-Z", "alphabet"),
    ("Rating", "rating"),
    ("Bookmarks", "bookmarks"),
    ("Chapters", "chapters"),
    ("Comments", "comments"),
    ("Daily Views", "daily_top"),
    ("Weekly Views", "weekly_top"),
    ("Monthly Views", "monthly_top"),
    ("Yearly Views", "yearly_top"),
    ("All Time Views", "all_top"),
];
const KEYWORD: &[(&str, &str)] = &[
    ("Contain", "contain"),
    ("Start With", "start-with"),
    ("End With", "end-with"),
];
const MODE: &[(&str, &str)] = &[("AND", "AND"), ("OR", "OR")];
const STATUS: &[(&str, &str)] = &[
    ("All Statuses", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Cancelled", "canceled"),
    ("Hiatus", "on-hold"),
    ("Incomplete", "incomplete"),
];
fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}
fn txt(e: ElementRef<'_>) -> String {
    e.text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn abs(base: &Url, e: ElementRef<'_>, key: &str) -> String {
    e.attr(key)
        .filter(|s| !s.is_empty())
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}
fn path(base: &Url, e: ElementRef<'_>) -> String {
    e.attr("href")
        .and_then(|s| base.join(s).ok())
        .map_or_default(|u| u[url::Position::BeforePath..].to_owned())
}
fn select(name: &str, opts: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: opts.iter().map(|x| x.0.into()).collect(),
        default: 0,
    }
}
fn group(name: &str, opts: &[(&str, &str)], tri: bool) -> Filter {
    Filter::Group {
        name: name.into(),
        filters: opts
            .iter()
            .map(|x| {
                if tri {
                    Filter::TriState {
                        name: x.0.into(),
                        default: TriState::Ignore,
                    }
                } else {
                    Filter::CheckBox {
                        name: x.0.into(),
                        default: false,
                    }
                }
            })
            .collect(),
    }
}
fn parse_date(s: &str) -> i64 {
    NaiveDate::parse_from_str(s, "%d/%m/%Y")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map_or(0, |d| d.and_utc().timestamp_millis() - 25_200_000)
}
impl ManhwaRead {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            net,
            now,
            mirror: std::sync::Mutex::new(0),
            info: SourceInfo {
                id: 492_596_911_850_505_683,
                name: "ManhwaRead".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("ManhwaRead ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    fn base(&self) -> &'static str {
        if self.mirror.lock().is_ok_and(|v| *v == 1) {
            "https://manhwaread.org"
        } else {
            BASE
        }
    }
    async fn doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let r = self
            .net
            .send(Request::get(url.replacen(BASE, self.base(), 1)))
            .await?
            .success()?;
        let b = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((Html::parse_document(&r.text()), b))
    }
    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(url).await?;
        let a = css("a.manga-item__link")?;
        let img = css(".manga-item__img img")?;
        let mangas = doc
            .select(&css(".main-container .manga-item")?)
            .filter_map(|e| {
                let link = e.select(&a).next()?;
                Some(SManga {
                    url: path(&base, link),
                    title: Some(txt(link)),
                    thumbnail_url: e.select(&img).next().map(|i| abs(&base, i, "src")),
                    ..SManga::default()
                })
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&css(".wp-pagenavi a.last")?).next().is_some(),
        })
    }
    async fn sorted(&self, page: i32, index: usize) -> Result<MangasPage, SourceError> {
        self.list(search_url(page, "", &[], Some(index), 2026)?)
            .await
    }
}
fn manga_path(url: &Url) -> Option<String> {
    let mut segments = url.path_segments()?;
    if segments.next()? != "manhwa" {
        return None;
    }
    let slug = segments.next().filter(|s| !s.is_empty())?;
    Some(format!("/manhwa/{slug}/"))
}

fn search_url(
    page: i32,
    query: &str,
    changes: &[FilterChange],
    sorted: Option<usize>,
    year: i32,
) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE).map_err(|e| SourceError::Other(e.to_string()))?;
    if page > 1 {
        url.set_path(&format!("/page/{page}/"));
    }
    let mut q = url.query_pairs_mut();
    q.append_pair("s", query);
    if let Some(i) = sorted {
        q.append_pair("sortby", SORT.get(i).map_or("release", |v| v.1));
        q.append_pair("order", "desc");
    } else {
        let sort = changes
            .iter()
            .rev()
            .find(|c| c.position == 0)
            .and_then(|c| c.sort_state)
            .unwrap_or(SortSelection {
                index: 7,
                ascending: false,
            });
        q.append_pair(
            "sortby",
            SORT.get(usize::try_from(sort.index).unwrap_or(7))
                .map_or("daily_top", |v| v.1),
        );
        q.append_pair("order", if sort.ascending { "asc" } else { "desc" });
        for (pos, key, opts) in [
            (1, "keyword_mode", KEYWORD),
            (2, "s_mode", MODE),
            (3, "status", STATUS),
        ] {
            let i = changes
                .iter()
                .rev()
                .find(|c| c.position == pos)
                .and_then(|c| c.select_state)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0);
            q.append_pair(key, opts.get(i).map_or("", |v| v.1));
        }
        for (pos, key, opts) in [
            (4, "artists[]", data::ARTISTS),
            (5, "authors[]", data::AUTHORS),
            (6, "publishers[]", data::PUBLISHERS),
            (7, "genres[]", data::GENRES),
            (8, "", data::TAGS),
        ] {
            for (i, (_, value)) in opts.iter().enumerate() {
                let state = changes
                    .iter()
                    .rev()
                    .filter(|c| c.position == pos)
                    .filter_map(|c| c.group_change.as_deref())
                    .find(|c| usize::try_from(c.position).ok() == Some(i));
                if let Some(c) = state {
                    if pos == 8 {
                        match c.tri_state {
                            Some(TriState::Include) => {
                                q.append_pair("including[]", value);
                            }
                            Some(TriState::Exclude) => {
                                q.append_pair("excluding[]", value);
                            }
                            _ => {}
                        }
                    } else if c.check_box_state == Some(true) {
                        q.append_pair(key, value);
                    }
                }
            }
        }
        for (pos, key, default) in [
            (9, "year_range", format!("2006-{year}")),
            (10, "chapter_range", "1-345".into()),
        ] {
            let v = changes
                .iter()
                .rev()
                .find(|c| c.position == pos)
                .and_then(|c| c.text_state.as_deref())
                .unwrap_or(&default);
            q.append_pair(key, v);
        }
    }
    drop(q);
    Ok(url
        .to_string()
        .replace('+', "%20")
        .replace("%5B", "[")
        .replace("%5D", "]"))
}
fn parse_count(text: &str) -> Option<i64> {
    let cleaned = text.trim().replace(',', "");
    if cleaned.is_empty() {
        return None;
    }
    let (num_part, multiplier) = match cleaned.chars().last()? {
        'k' | 'K' => (&cleaned[..cleaned.len() - 1], 1_000.0),
        'm' | 'M' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
        'b' | 'B' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
        _ => (cleaned.as_str(), 1.0),
    };
    let parsed = num_part.trim().parse::<f64>().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "counts fit in i64"
    )]
    Some((parsed * multiplier).round() as i64)
}

fn metrics(doc: &Html) -> Result<Vec<String>, SourceError> {
    let mut desc = Vec::new();
    if let Some(metrics) = doc
        .select(&css("#mangaRating")?)
        .next()
        .and_then(|e| e.parent())
        .and_then(ElementRef::wrap)
    {
        let get = |s: &str| -> Option<String> {
            css(s)
                .ok()
                .and_then(|sel| metrics.select(&sel).next().map(txt))
        };
        if let (Some(rate), Some(count)) = (
            get("#mangaRating .rating__current"),
            get("#mangaRating .rating__count"),
        ) {
            let value = rate.parse::<f64>().unwrap_or(0.);
            if value > 0. {
                let stars = (0..5)
                    .map(|i| {
                        if value >= f64::from(i) + 0.75 {
                            '★'
                        } else if value >= f64::from(i) + 0.25 {
                            '✬'
                        } else {
                            '☆'
                        }
                    })
                    .collect::<String>();
                let count = count.parse::<i32>().unwrap_or(0);
                desc.push(format!(
                    "Rating: {stars} {rate}{}",
                    if count > 0 {
                        format!(" ({count})")
                    } else {
                        String::new()
                    }
                ));
            }
        }
        for (label, sel) in [
            ("Views", ".fa-eye + span"),
            ("Comments", ".fa-comments + span"),
            ("Bookmarks", ".w-5.h-5 + span"),
        ] {
            if let Some(v) = get(sel) {
                desc.push(format!("{label}: {v}"));
            }
        }
    }
    Ok(desc)
}
#[expect(clippy::too_many_lines, reason = "extracts all manga detail fields")]
fn details(doc: &Html, base: &Url, mut manga: SManga) -> Result<SManga, SourceError> {
    let first = |s: &str| -> Result<Option<String>, SourceError> {
        Ok(doc.select(&css(s)?).next().map(txt))
    };
    manga.title = Some(
        first("#mangaSummary .manga-titles h1")?
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".into()))?,
    );
    let field = |label: &str| -> Result<Vec<String>, SourceError> {
        let labels = css("#mangaSummary .text-primary")?;
        let spans = css("a span:first-child")?;
        Ok(doc
            .select(&labels)
            .filter(|e| txt(*e).contains(label))
            .filter_map(|e| e.next_siblings().find_map(ElementRef::wrap))
            .flat_map(|e| e.select(&spans).map(txt).collect::<Vec<_>>())
            .collect())
    };
    manga.artist = Some(field("Artist:")?.join(", "));
    manga.author = Some(field("Author:")?.join(", "));
    let mut desc = metrics(doc)?;
    if let Some(metrics_el) = doc
        .select(&css("#mangaRating")?)
        .next()
        .and_then(|e| e.parent())
        .and_then(ElementRef::wrap)
    {
        let get = |s: &str| -> Option<String> {
            css(s)
                .ok()
                .and_then(|sel| metrics_el.select(&sel).next().map(txt))
        };
        manga.rating = get("#mangaRating .rating__current")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| *value > 0.0)
            .and_then(|score| {
                let votes = get("#mangaRating .rating__count")
                    .and_then(|value| value.parse::<i32>().ok())
                    .filter(|count| *count > 0);
                ext_common::metadata::rating_from_scale(score, 5.0, votes)
            });
        manga.stats = ext_common::api::MangaStats {
            views: get(".fa-eye + span").as_deref().and_then(parse_count),
            followers: get(".w-5.h-5 + span").as_deref().and_then(parse_count),
            ..Default::default()
        };
    }
    let publishers = field("Publisher:")?;
    if !publishers.is_empty() {
        let label = if publishers.len() > 1 {
            "Publishers"
        } else {
            "Publisher"
        };
        let joined = publishers.join(", ");
        desc.push(format!("{label}: {joined}"));
        manga.extra_info = vec![ext_common::api::ExtraInfo {
            label: label.to_owned(),
            value: joined,
        }];
    }
    let mut description = desc.join("\n");
    if let Some(v) = first("#mangaDesc > .manga-desc__content")? {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str(&v);
    }
    if let Some(v) = first("#mangaSummary .manga-titles h2")?.filter(|v| !v.is_empty()) {
        manga.alt_titles = v
            .split('|')
            .map(|x| x.trim().to_owned())
            .filter(|x| !x.is_empty())
            .collect();
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Alternative titles:\n");
        description.push_str(
            &v.split('|')
                .map(|x| format!("- {}", x.trim()))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    manga.description = Some(description);
    let mut genres = doc
        .select(&css("#mangaSummary .manga-genres a")?)
        .map(txt)
        .collect::<Vec<_>>();
    genres.extend(field("Tags:")?);
    manga.genre = Some(genres.join(", "));
    manga.status = match doc
        .select(&css("#mangaSummary .manga-status")?)
        .next()
        .and_then(|e| e.attr("data-status"))
    {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("canceled") => 4,
        Some("on-hold") => 3,
        Some("incomplete") => 5,
        _ => 0,
    };
    manga.thumbnail_url = doc
        .select(&css("head meta[property=\"og:image\"]")?)
        .next()
        .map(|e| abs(base, e, "content"));
    manga.initialized = true;
    Ok(manga)
}
#[async_trait]
impl Source for ManhwaRead {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::ListPreference {
            key: Some("preferred_mirror".into()),
            title: Some("Preferred Mirror".into()),
            summary: Some("%s".into()),
            visible: true,
            enabled: true,
            current_value: Some(self.mirror.lock().map_or(0, |v| *v).to_string()),
            default: Some("0".into()),
            entries: vec!["manhwaread.com".into(), "manhwaread.org".into()],
            entry_values: vec!["0".into(), "1".into()],
        }])
    }
    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Text(v)) = (position, value)
            && let Ok(mut m) = self.mirror.lock()
        {
            *m = v.parse::<usize>().unwrap_or(0).min(1);
        }
        self.preferences().await
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let year = chrono::DateTime::from_timestamp_millis((self.now)()).map_or(2026, |d| d.year());
        Ok(vec![
            Filter::Sort {
                name: "Sort By".into(),
                values: SORT.iter().map(|x| x.0.into()).collect(),
                default: Some(SortSelection {
                    index: 7,
                    ascending: false,
                }),
            },
            select("Keyword Mode", KEYWORD),
            select("Tags Search Mode", MODE),
            select("Status", STATUS),
            group("Artists", data::ARTISTS, false),
            group("Authors", data::AUTHORS, false),
            group("Publishers", data::PUBLISHERS, false),
            group("Genres", data::GENRES, false),
            group("Tags", data::TAGS, true),
            Filter::Text {
                name: "Publish Year".into(),
                default: format!("2006-{year}"),
            },
            Filter::Text {
                name: "Numbers of Chapter".into(),
                default: "1-345".into(),
            },
        ])
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.sorted(page, 8).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.sorted(page, 0).await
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
            let Some(url) = manga_path(&url) else {
                return Ok(MangasPage::default());
            };
            let manga = SManga {
                url,
                ..SManga::default()
            };
            let update = self.manga_update(manga, vec![], true, false).await?;
            return Ok(MangasPage {
                mangas: vec![update.manga],
                has_next_page: false,
            });
        }
        self.list(search_url(
            page,
            query,
            filters,
            None,
            chrono::DateTime::from_timestamp_millis((self.now)()).map_or(2026, |d| d.year()),
        )?)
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
        let manga = details(&doc, &base, manga)?;
        let name = css("span.chapter-item__name")?;
        let date = css("span.chapter-item__date")?;
        let mut chapters: Vec<_> = doc
            .select(&css("#chaptersList > a.chapter-item")?)
            .filter_map(|e| {
                Some(SChapter {
                    url: path(&base, e),
                    name: txt(e.select(&name).next()?),
                    date_upload: e.select(&date).next().map_or(0, |d| parse_date(&txt(d))),
                    chapter_number: -1.,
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
        let r = self
            .net
            .send(
                Request::get(format!("{}{}", self.base(), chapter.url))
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let body = r.text();
        let data = body
            .split("chapterData")
            .nth(1)
            .and_then(|s| s.split_once('=').map(|x| x.1.trim_start()))
            .and_then(|s| s.lines().next())
            .ok_or_else(|| SourceError::Other("Chapter data not found".into()))?;
        let data = data.trim_end_matches(';');
        let obj: serde_json::Value =
            serde_json::from_str(data).map_err(|e| SourceError::Other(e.to_string()))?;
        let encoded = obj
            .pointer("/data")
            .unwrap_or(&serde_json::Value::Null)
            .as_str()
            .unwrap_or_default();
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|e| SourceError::Other(e.to_string()))?;
        let pages: Vec<serde_json::Value> =
            serde_json::from_slice(&bytes).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok(pages
            .iter()
            .enumerate()
            .map(|(i, p)| Page {
                index: i32::try_from(i).unwrap_or_default(),
                url: String::new(),
                image_url: Some(format!(
                    "{}/{}",
                    obj.pointer("/base")
                        .unwrap_or(&serde_json::Value::Null)
                        .as_str()
                        .unwrap_or_default(),
                    p["src"].as_str().unwrap_or_default()
                )),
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
            manga.map(|m| format!("{}{}", self.base(), m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{}{}", self.base(), c.url)))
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
fn dates() {
    assert_eq!(parse_date("1/1/1970"), -25_200_000);
    assert_eq!(parse_date("2/1/1970"), 61_200_000);
    assert_eq!(parse_date("invalid"), 0);
}

#[test]
fn search_urls() {
    let url = search_url(2, "a b", &[], None, 2028).unwrap();
    assert!(url.starts_with("https://manhwaread.com/page/2/?s=a%20b&sortby=daily_top"));
    assert!(url.contains("year_range=2006-2028"));
}

#[test]
fn lookup_strips_chapter_suffix() {
    let url = Url::parse("https://manhwaread.org/manhwa/title/chapter-3/?q=1").unwrap();
    assert_eq!(manga_path(&url).as_deref(), Some("/manhwa/title/"));
    assert_eq!(
        manga_path(&Url::parse("https://manhwaread.com/manhwa/").unwrap()),
        None
    );
}

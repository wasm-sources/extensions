#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::dto::FilterGroup;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const MIRRORS: &[(&str, &str); 17] = &[
    ("cn.baozimh.com", "https://cn.baozimh.com"),
    ("tw.baozimh.com", "https://tw.baozimh.com"),
    ("www.baozimh.com", "https://www.baozimh.com"),
    ("cn.webmota.com", "https://cn.webmota.com"),
    ("tw.webmota.com", "https://tw.webmota.com"),
    ("www.webmota.com", "https://www.webmota.com"),
    ("cn.kukuc.co", "https://cn.kukuc.co"),
    ("tw.kukuc.co", "https://tw.kukuc.co"),
    ("www.kukuc.co", "https://www.kukuc.co"),
    ("cn.twmanga.com", "https://cn.twmanga.com"),
    ("tw.twmanga.com", "https://tw.twmanga.com"),
    ("www.twmanga.com", "https://www.twmanga.com"),
    ("cn.dinnerku.com", "https://cn.dinnerku.com"),
    ("tw.dinnerku.com", "https://tw.dinnerku.com"),
    ("www.dinnerku.com", "https://www.dinnerku.com"),
    ("appcn.baozimh.com", "https://appcn.baozimh.com"),
    ("appgb.baozimh.com", "https://appgb.baozimh.com"),
];
const APP_BASE_URL: &str = "https://appcn.baozimh.com";
const IMAGE_RESOURCE_STATIC_TW: &str = "static-tw.baozimh.com";
const PREF_MIRROR: &str = "preferred_mirror";
const PREF_BANNER: &str = "BAOZI_BANNER";
const PREF_CHAPTER_ORDER: &str = "CHAPTER_ORDER";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const BANNER_TITLE: &str = "移除包子漫画横幅 (v2.2)";
const BANNER_SUMMARY: &str = "已选择：%s\n普通模式只能移除上端或下端的一处横幅，强力模式可以移除多个层叠的横幅。修改后，已加载的图片需要清除缓存才能生效。";
const CHAPTER_ORDER_TITLE: &str = "修复章节顺序错误导致的错标已读";
const CHAPTER_ORDER_SUMMARY: &str = "已选择：%s\n部分作品的章节顺序错误，最新章节总是显示为一个旧章节，导致检查更新时新章节被错标为已读。开启后，将会正确判断新章节和已读情况，但是错误的章节顺序不会改变。警告：修改此设置后第一次刷新可能会导致已读状态出现错乱，请谨慎使用。";

static COMIC_ONCLICK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\[?'comic',\s*'([^']+)'").ok());
static CHAPTER_ONCLICK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"send_app_msg\('call_page',\s*\['chapter',\s*'([^']+)',\s*(\d+),\s*(\d+)\]\)").ok()
});
static NESTED_COVER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/cover/(https?://[^?]+)").ok());
static RELATIVE_DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\d+)(分钟|分鐘|小时|小時|天)前$").ok());

pub struct Baozimanhua {
    info: SourceInfo,
    net: Net,
    now: Clock,
    preferences: Mutex<Preferences>,
}

#[derive(Default)]
struct Preferences {
    mirror: usize,
    banner: String,
    chapter_order: String,
}

impl Baozimanhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 5_724_751_873_601_868_259,
                name: "包子漫画".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("包子漫画 ({})", lang.to_uppercase()),
                base_url: Some(MIRRORS[0].1.to_owned()),
                home_url: Some(MIRRORS[0].1.to_owned()),
            },
            net,
            now,
            preferences: Mutex::new(Preferences {
                mirror: 0,
                banner: "1".to_owned(),
                chapter_order: "0".to_owned(),
            }),
        }
    }

    fn prefs(&self) -> (usize, String, String) {
        self.preferences.lock().map_or_else(
            |_| (0, "1".to_owned(), "0".to_owned()),
            |guard| {
                (
                    guard.mirror,
                    guard.banner.clone(),
                    guard.chapter_order.clone(),
                )
            },
        )
    }

    fn base_url(&self) -> String {
        let (index, _, _) = self.prefs();
        MIRRORS
            .get(index)
            .map_or_else(|| MIRRORS[0].1.to_owned(), |(_, url)| (*url).to_owned())
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.base_url())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn is_app_mirror(&self) -> bool {
        self.base()
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .is_some_and(|host| host.starts_with("app"))
    }

    fn site_base_url(&self) -> String {
        if self.is_app_mirror() {
            format!("{}/baozimhapp", self.base_url())
        } else {
            self.base_url()
        }
    }

    fn app_base_url(&self) -> String {
        if self.is_app_mirror() {
            self.base_url()
        } else {
            APP_BASE_URL.to_owned()
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((doc, base))
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        let url = self.base()?.join(&chapter.url).map_err(|error| {
            SourceError::Other(format!("invalid chapter url {}: {error}", chapter.url))
        })?;
        let (id, slot) = if let Some(comic_id) = query_parameter(&url, "comic_id") {
            let section = query_parameter(&url, "section_slot").unwrap_or_default();
            let chapter_slot = query_parameter(&url, "chapter_slot").unwrap_or_default();
            (comic_id, format!("{section}_{chapter_slot}.html"))
        } else {
            let segments: Vec<String> = url
                .path_segments()
                .map_or_else(Vec::new, |segments| segments.map(str::to_owned).collect());
            let Some(index) = segments.iter().position(|segment| segment == "chapter") else {
                return Err(SourceError::Other("invalid chapter url".to_owned()));
            };
            (
                segments.get(index + 1).cloned().unwrap_or_default(),
                segments.get(index + 2).cloned().unwrap_or_default(),
            )
        };
        Ok(format!(
            "{}/baozimhapp/comic/chapter/{id}/{slot}",
            self.app_base_url()
        ))
    }

    async fn cards(&self, url: &str) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.get_document(url).await?;
        let card_sel = parse_selector("div.comics-card")?;
        Ok(doc
            .select(&card_sel)
            .filter_map(|element| manga_from_element(element, &base))
            .collect())
    }

    fn manga_details(doc: &Html) -> Result<SManga, SourceError> {
        let title_sel = parse_selector("h1.comics-detail__title")?;
        let title = doc
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
        let cover_sel = parse_selector("meta[name=\"og:image\"]")?;
        let thumbnail_url = doc
            .select(&cover_sel)
            .next()
            .and_then(|meta| attr_or_null(meta, "content"))
            .map(|content| cover_url(&content));
        let author_sel = parse_selector("h2.comics-detail__author")?;
        let author = text_or_null(doc.select(&author_sel).next())
            .map(|author| author.split(',').collect::<Vec<_>>().join(", "));
        let description_sel = parse_selector("p.comics-detail__desc")?;
        let description = text_or_null(doc.select(&description_sel).next());
        let tag_sel = parse_selector("div.tag-list > span.tag")?;
        let tags: Vec<String> = doc.select(&tag_sel).map(jsoup_text).collect();
        let status = match tags.first().map(String::as_str) {
            Some("连载中" | "連載中") => 1,
            Some("已完结" | "已完結") => 2,
            _ => 0,
        };
        let genre = if tags.len() > 1 {
            Some(
                tags.get(1..)
                    .ok_or_else(|| SourceError::Other("invalid tags index".to_owned()))?
                    .join(", "),
            )
        } else {
            None
        };
        Ok(SManga {
            url: String::new(),
            title: Some(title),
            thumbnail_url,
            artist: None,
            author,
            description,
            genre,
            status,
            update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: serde_json::Map::new(),
            ..Default::default()
        })
    }

    fn chapter_list(&self, doc: &Html) -> Result<Vec<SChapter>, SourceError> {
        let primary_sel = parse_selector(
            "#chapter-items .comics-chapters, #chapters_other_list .comics-chapters",
        )?;
        let fallback_sel = parse_selector(".comics-chapters")?;
        let mut elements: Vec<ElementRef<'_>> = doc.select(&primary_sel).collect();
        if elements.is_empty() {
            elements = doc.select(&fallback_sel).collect();
        }
        elements.reverse();
        let base_url = self.base_url();
        let mut chapters: Vec<SChapter> = elements
            .into_iter()
            .filter_map(|element| chapter_from_element(element, &base_url))
            .collect();
        let (_, _, chapter_order) = self.prefs();
        if chapter_order != "0" {
            let aggressive = chapter_order == "2";
            for chapter in &mut chapters {
                if aggressive || chapter.name.chars().any(|ch| ch.is_ascii_digit()) {
                    chapter.url = format!("{}#{}", chapter.url, chapter.name);
                }
            }
        }
        let date_sel = parse_selector(".comics-detail em")?;
        let date = doc
            .select(&date_sel)
            .next()
            .map(jsoup_text)
            .map(|text| text.trim_start_matches('(').to_owned())
            .map(|text| text.trim_end_matches(" 更新)").to_owned());
        if let Some(date) = date
            && let Some(first) = chapters.first_mut()
        {
            first.date_upload = parse_update_date(&date, (self.now)());
        }
        Ok(chapters)
    }
}

fn query_parameter(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn rewrite_image_resource_url(url: &Url) -> Result<Url, SourceError> {
    let mut rewritten = url.clone();
    rewritten
        .set_host(Some(IMAGE_RESOURCE_STATIC_TW))
        .map_err(|error| SourceError::Other(format!("invalid image host: {error}")))?;
    if let Some(segments) = url.path_segments() {
        let mut removed = false;
        let kept: Vec<&str> = segments
            .filter(|segment| {
                if !removed && *segment == "w640" {
                    removed = true;
                    false
                } else {
                    true
                }
            })
            .collect();
        if removed && let Ok(mut path_segments) = rewritten.path_segments_mut() {
            path_segments.clear();
            path_segments.extend(kept);
        }
    }
    Ok(rewritten)
}

fn normalize_against(base_url: &str, raw: &str) -> String {
    let Ok(base) = Url::parse(base_url) else {
        return raw.to_owned();
    };
    let Ok(resolved) = base.join(raw) else {
        return raw.to_owned();
    };
    let mut out = resolved.path().trim_start_matches("/baozimhapp").to_owned();
    if let Some(query) = resolved.query() {
        out.push('?');
        out.push_str(query);
    }
    out
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let title_sel = Selector::parse(".comics-card__title").ok()?;
    let title = element
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .filter(|title| !title.is_empty() && !title.contains("{{"))?;
    let poster_sel = Selector::parse(".comics-card__poster").ok()?;
    let poster = element.select(&poster_sel).next()?;
    let href = poster
        .attr("href")
        .filter(|href| !href.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            COMIC_ONCLICK
                .as_ref()
                .and_then(|re| re.captures(poster.attr("onclick").unwrap_or("")))
                .and_then(|captures| {
                    captures
                        .get(1)
                        .map(|matched| format!("/comic/{}", matched.as_str()))
                })
        })?;
    let url = base.join(&href).ok().map_or_else(
        || href.clone(),
        |resolved| {
            let mut out = resolved.path().trim_start_matches("/baozimhapp").to_owned();
            if let Some(query) = resolved.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    );
    let image_sel = Selector::parse("amp-img, img").ok()?;
    let thumbnail_url = element
        .select(&image_sel)
        .next()
        .and_then(|img| {
            ["data-src", "src"].iter().find_map(|attr| {
                attr_or_null(img, attr).map(|_| {
                    base.join(img.attr(attr).unwrap_or(""))
                        .map_or_default(Into::into)
                })
            })
        })
        .map(|url: String| cover_url(&url));
    Some(SManga {
        url,
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn chapter_from_element(element: ElementRef<'_>, base_url: &str) -> Option<SChapter> {
    let link_sel = Selector::parse("a[href]").ok()?;
    let href = element
        .select(&link_sel)
        .next()
        .and_then(|link| link.attr("href"));
    let url = if let Some(href) = href {
        normalize_against(base_url, href)
    } else {
        let onclick_sel = Selector::parse("[onclick]").ok()?;
        let onclick = element.select(&onclick_sel).next()?.attr("onclick")?;
        let captures = CHAPTER_ONCLICK.as_ref()?.captures(onclick)?;
        let slug = captures.get(1).map_or("", |m| m.as_str());
        let section = captures.get(2).map_or("", |m| m.as_str());
        let chapter = captures.get(3).map_or("", |m| m.as_str());
        normalize_against(
            base_url,
            &format!("/comic/chapter/{slug}/{section}_{chapter}.html"),
        )
    };
    Some(SChapter {
        url,
        name: jsoup_text(element),
        ..SChapter::default()
    })
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_or_null(el: Option<ElementRef<'_>>) -> Option<String> {
    el.map(jsoup_text).filter(|text| !text.is_empty())
}

fn attr_or_null(el: ElementRef<'_>, key: &str) -> Option<String> {
    el.attr(key)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn cover_url(url: &str) -> String {
    NESTED_COVER.as_ref().map_or_else(
        || url.to_owned(),
        |re| {
            re.captures(url)
                .and_then(|captures| captures.get(1))
                .map_or_else(|| url.to_owned(), |matched| matched.as_str().to_owned())
        },
    )
}

fn parse_update_date(date: &str, now: i64) -> i64 {
    if let Some(re) = RELATIVE_DATE.as_ref()
        && let Some(captures) = re.captures(date)
    {
        let amount = captures
            .get(1)
            .and_then(|m| m.as_str().parse::<i64>().ok())
            .unwrap_or(0);
        let unit = captures.get(2).map_or("", |m| m.as_str());
        let ms = match unit {
            "分钟" | "分鐘" => amount.saturating_mul(60_000),
            "小时" | "小時" => amount.saturating_mul(3_600_000),
            _ => amount.saturating_mul(86_400_000),
        };
        return now.saturating_sub(ms);
    }
    let Ok(naive) = NaiveDate::parse_from_str(date, "%Y年%m月%d日") else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(8 * 3600) else {
        return 0;
    };
    zone.from_local_datetime(&naive.and_hms_opt(0, 0, 0).unwrap_or_default())
        .earliest()
        .map_or(0, |start| start.timestamp_millis())
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        let ch = char::from(byte);
        if ch.is_ascii_alphanumeric() || "-._~".contains(ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[must_use]
pub fn filter_list(groups: Option<&[FilterGroup]>) -> Vec<Filter> {
    let filters: Vec<Filter> = groups
        .unwrap_or_default()
        .iter()
        .filter_map(|group| {
            let title = match group.param.as_str() {
                "region" => "地区",
                "state" => "进度",
                "type" => "标签",
                "filter" => "标题开头",
                _ => return None,
            };
            Some(Filter::Select {
                name: title.to_owned(),
                values: group
                    .options
                    .iter()
                    .map(|option| option.name.clone())
                    .collect(),
                default: 0,
            })
        })
        .collect();
    if filters.is_empty() {
        return Vec::new();
    }
    std::iter::once(Filter::Header {
        name: "注意：不影響按標題搜索".to_owned(),
    })
    .chain(filters)
    .collect()
}

#[async_trait]
impl Source for Baozimanhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let (mirror, banner, chapter_order) = self.prefs();
        Ok(vec![
            Preference::ListPreference {
                key: Some(PREF_MIRROR.to_owned()),
                title: Some("镜像站点".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(mirror.to_string()),
                default: Some("0".to_owned()),
                entries: MIRRORS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: (0..MIRRORS.len()).map(|value| value.to_string()).collect(),
            },
            Preference::ListPreference {
                key: Some(PREF_BANNER.to_owned()),
                title: Some(BANNER_TITLE.to_owned()),
                summary: Some(BANNER_SUMMARY.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(banner),
                default: Some("1".to_owned()),
                entries: ["禁用", "普通模式", "强力模式"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                entry_values: ["0", "1", "2"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
            },
            Preference::ListPreference {
                key: Some(PREF_CHAPTER_ORDER.to_owned()),
                title: Some(CHAPTER_ORDER_TITLE.to_owned()),
                summary: Some(CHAPTER_ORDER_SUMMARY.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(chapter_order),
                default: Some("0".to_owned()),
                entries: [
                    "关闭",
                    "开启 (对有标号的章节有效)",
                    "强力模式 (对所有章节有效)",
                ]
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
                entry_values: ["0", "1", "2"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
            },
        ])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut guard) = self.preferences.lock() {
            match (position, value) {
                (0, PrefValue::Text(value)) => {
                    guard.mirror = value
                        .parse::<usize>()
                        .unwrap_or(0)
                        .min(MIRRORS.len().saturating_sub(1));
                }
                (1, PrefValue::Text(value)) => guard.banner = value,
                (2, PrefValue::Text(value)) => guard.chapter_order = value,
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/classify?page={page}", self.site_base_url());
        let mangas = self.cards(&url).await?;
        Ok(MangasPage {
            has_next_page: mangas.len() >= 36,
            mangas,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.is_app_mirror() {
            return self.popular(page).await;
        }
        let url = format!("{}/list/new", self.base_url());
        let mangas = self.cards(&url).await?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.is_empty() {
            format!("{}/classify?page={page}", self.site_base_url())
        } else {
            format!("{}/search?q={}", self.site_base_url(), encode(query))
        };
        let mangas = self.cards(&url).await?;
        Ok(MangasPage {
            has_next_page: query.is_empty() && mangas.len() >= 36,
            mangas,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.site_base_url(), manga.url);
        let (doc, _base) = self.get_document(&url).await?;
        let mut updated = Self::manga_details(&doc)?;
        updated.url.clone_from(&manga.url);
        let chapters = self.chapter_list(&doc)?;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{}{}", self.site_base_url(), manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| self.chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = self.chapter_url(chapter)?;
        let (doc, base) = self.get_document(&url).await?;
        let image_sel = parse_selector(".comic-contain img[data-src]")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(
                    base.join(img.attr("data-src").unwrap_or(""))
                        .map_or_default(Into::into),
                ),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let raw = self.image_url(page).await?;
        let original = Url::parse(&raw)
            .map_err(|error| SourceError::Other(format!("invalid image url: {error}")))?;
        let rewritten = rewrite_image_resource_url(&original)?;
        let response = match self.net.send(Request::get(rewritten.clone())).await {
            Ok(resp) if (200..300).contains(&resp.code) || rewritten == original => {
                resp.success()?
            }
            _ => self.net.send(Request::get(original)).await?.success()?,
        };
        let fetched = response.into_fetched();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_dates_subtract_from_now() {
        assert_eq!(
            parse_update_date("2天前", 1_000_000_000),
            1_000_000_000 - 172_800_000
        );
        assert_eq!(
            parse_update_date("3小时前", 1_000_000_000),
            1_000_000_000 - 10_800_000
        );
        assert_eq!(
            parse_update_date("5分鐘前", 1_000_000_000),
            1_000_000_000 - 300_000
        );
    }

    #[test]
    fn absolute_dates_start_at_shanghai_midnight() {
        assert_eq!(parse_update_date("2026年12月02日", 0), 1_796_140_800_000);
        assert_eq!(parse_update_date("nope", 0), 0);
    }

    #[test]
    fn nested_cover_urls_are_unwrapped() {
        assert_eq!(
            cover_url("https://static-tw.baozimh.com/cover/https://other.example/a.jpg?x=1"),
            "https://other.example/a.jpg"
        );
        assert_eq!(
            cover_url("https://static-tw.baozimh.com/cover/a.jpg?w=1"),
            "https://static-tw.baozimh.com/cover/a.jpg?w=1"
        );
    }

    #[test]
    fn rewrites_image_resource_urls_to_static_tw_without_w640() {
        let url = Url::parse("https://s1.baozicdn.com/scomic/foo/0/w640/1.jpg").unwrap();
        assert_eq!(
            rewrite_image_resource_url(&url).unwrap().as_str(),
            "https://static-tw.baozimh.com/scomic/foo/0/1.jpg"
        );
    }

    #[test]
    fn relative_urls_drop_the_app_prefix() {
        assert_eq!(
            normalize_against("https://cn.baozimh.com", "/comic/a"),
            "/comic/a"
        );
        assert_eq!(
            normalize_against("https://cn.baozimh.com", "/baozimhapp/comic/a?x=1"),
            "/comic/a?x=1"
        );
    }

    #[test]
    fn empty_filter_groups_return_no_filters() {
        assert_eq!(filter_list(None).len(), 0);
        let groups = vec![
            FilterGroup {
                param: "region".to_owned(),
                options: vec![crate::dto::FilterOption {
                    name: "全部".to_owned(),
                    value: "0".to_owned(),
                }],
            },
            FilterGroup {
                param: "other".to_owned(),
                options: Vec::new(),
            },
        ];
        let filters = filter_list(Some(&groups));
        assert_eq!(filters.len(), 2);
        assert!(matches!(filters.first().unwrap(), Filter::Header { .. }));
    }
}

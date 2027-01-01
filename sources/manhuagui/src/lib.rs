#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod lz;
mod parse;
mod unpack;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{FILTERS, RANK_PREFIX, SORT, uri_part};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const MIRRORS: &[(&str, &str); 4] = &[
    ("www.manhuagui.com", "https://www.manhuagui.com"),
    ("tw.manhuagui.com", "https://tw.manhuagui.com"),
    ("www.mhgui.com", "https://www.mhgui.com"),
    ("tw.mhgui.com", "https://tw.mhgui.com"),
];
const IMAGE_SERVER: &str = "https://i.hamreus.com";
const SHOW_R18_PREF: &str = "showR18Default";
const MAIN_RATE_PREF: &str = "mainSiteRatelimitPreference";
const IMAGE_RATE_PREF: &str = "imgCDNRatelimitPreference";
const ENTRY_VALUES: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"];

struct Prefs {
    mirror: usize,
    main_rate: String,
    image_rate: String,
    show_r18: bool,
}

pub struct Manhuagui {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
}

fn path_or_empty(value: &str) -> String {
    if value.is_empty() {
        String::new()
    } else {
        format!("/{value}")
    }
}

fn path_with(value: &str, prefix: &str, suffix: &str) -> String {
    if value.is_empty() {
        String::new()
    } else {
        format!("{prefix}{value}{suffix}")
    }
}

fn selected(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

impl Manhuagui {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_057_750_772_596_492_765,
                name: "漫画柜".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("漫画柜 ({})", lang.to_uppercase()),
                base_url: Some(MIRRORS[0].1.to_owned()),
                home_url: Some(MIRRORS[0].1.to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs {
                mirror: 0,
                main_rate: "10".to_owned(),
                image_rate: "4".to_owned(),
                show_r18: false,
            }),
        }
    }

    fn base(&self) -> &'static str {
        let mirror = self
            .prefs
            .lock()
            .map_or(0, |prefs| prefs.mirror.min(MIRRORS.len() - 1));
        MIRRORS.get(mirror).unwrap_or(&MIRRORS[0]).1
    }

    fn show_r18(&self) -> bool {
        self.prefs.lock().is_ok_and(|prefs| prefs.show_r18)
    }

    fn preferences_list(&self) -> Vec<Preference> {
        let (mirror, main_rate, image_rate, show_r18) = self.prefs.lock().map_or_else(
            |_| (0, "10".to_owned(), "4".to_owned(), false),
            |prefs| {
                (
                    prefs.mirror,
                    prefs.main_rate.clone(),
                    prefs.image_rate.clone(),
                    prefs.show_r18,
                )
            },
        );
        vec![
            Preference::ListPreference {
                key: Some("preferred_mirror".to_owned()),
                title: Some("镜像站点".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(mirror.to_string()),
                default: Some("0".to_owned()),
                entries: MIRRORS.iter().map(|(host, _)| (*host).to_owned()).collect(),
                entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
            },
            Preference::ListPreference {
                key: Some(MAIN_RATE_PREF.to_owned()),
                title: Some("主站每十秒连接数限制".to_owned()),
                summary: Some(
                    "此值影响更新书架时发起连接请求的数量。调低此值可能减小IP被屏蔽的几率，但加载速度也会变慢。需要重启软件以生效。\n当前值：%s"
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(main_rate),
                default: Some("10".to_owned()),
                entries: ENTRY_VALUES.iter().map(|value| (*value).to_owned()).collect(),
                entry_values: ENTRY_VALUES.iter().map(|value| (*value).to_owned()).collect(),
            },
            Preference::ListPreference {
                key: Some(IMAGE_RATE_PREF.to_owned()),
                title: Some("图片CDN每秒连接数限制".to_owned()),
                summary: Some(
                    "此值影响加载图片时发起连接请求的数量。调低此值可能减小IP被屏蔽的几率，但加载速度也会变慢。需要重启软件以生效。\n当前值：%s"
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(image_rate),
                default: Some("4".to_owned()),
                entries: ENTRY_VALUES.iter().map(|value| (*value).to_owned()).collect(),
                entry_values: ENTRY_VALUES.iter().map(|value| (*value).to_owned()).collect(),
            },
            Preference::CheckBoxPreference {
                key: Some(SHOW_R18_PREF.to_owned()),
                title: Some("显示R18作品".to_owned()),
                summary: Some(
                    "请确认您的IP不在漫画柜的屏蔽列表内，例如中国大陆IP。需要重启软件以生效。\n开启后如需关闭，需要到Tachiyomi高级设置内清除Cookies后才能生效。"
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(show_r18),
                default: false,
            },
        ]
    }

    fn filter_list() -> Vec<Filter> {
        std::iter::once(&SORT)
            .chain(FILTERS.iter().copied())
            .map(|filter| Filter::Select {
                name: filter.name.to_owned(),
                values: filter
                    .pairs
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            })
            .collect()
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((doc, base))
    }

    fn search_url(&self, page: i32, query: &str, filters: &[FilterChange]) -> String {
        let base = self.base();
        if !query.is_empty() {
            return format!("{base}/s/{query}_p{page}.html");
        }
        let mut parts = Vec::new();
        for (offset, filter) in FILTERS.iter().enumerate() {
            let position = i32::try_from(offset + 1).unwrap_or(i32::MAX);
            let part = uri_part(filter, selected(filters, position));
            if !part.is_empty() {
                parts.push(part);
            }
        }
        let params = path_or_empty(&parts.join("_"));
        let sort = uri_part(&SORT, selected(filters, 0));
        if sort.is_empty() {
            return format!("{base}/list{params}/index_p{page}.html");
        }
        if let Some(suffix) = sort.strip_prefix(RANK_PREFIX) {
            let rank = format!("{base}/rank{params}");
            if rank.ends_with("rank") {
                return format!("{rank}/{}", path_with(suffix, "", ".html"));
            }
            return format!("{rank}{}.html", path_with(suffix, "_", ""));
        }
        format!("{base}/list{params}/{sort}_p{page}.html")
    }

    async fn manga_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let path = base.path().to_owned();
        let (mangas, has_next_page) = if path.starts_with("/s/") {
            parse::parse_search(&doc, &base)?
        } else if path.starts_with("/rank/") {
            (parse::parse_rank(&doc)?, false)
        } else {
            parse::parse_manga_list(&doc, &base)?
        };
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn mobile_base(&self) -> String {
        self.base().replace("www.", "m.").replace("tw.", "m.")
    }
}

#[async_trait]
impl Source for Manhuagui {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Self::filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            match (position, value) {
                (0, PrefValue::Text(mirror)) => {
                    prefs.mirror = mirror.parse::<usize>().unwrap_or(0).min(MIRRORS.len() - 1);
                }
                (1, PrefValue::Text(rate)) => prefs.main_rate = rate,
                (2, PrefValue::Text(rate)) => prefs.image_rate = rate,
                (3, PrefValue::Bool(show)) => prefs.show_r18 = show,
                _ => {}
            }
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_page(format!("{}/list/view_p{page}.html", self.base()))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_page(format!("{}/list/update_p{page}.html", self.base()))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.search_url(page, query, filters);
        self.manga_page(url).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let gallery_id = parse::bid(&manga.url);
        if fetch_details && let Some(gallery_id) = &gallery_id {
            let ajax = |request: Request| {
                request
                    .header("Referer", manga.url.clone())
                    .header("X-Requested-With", "XMLHttpRequest")
            };
            let _response = self
                .net
                .send(ajax(Request::post(
                    format!(
                        "{}/tools/submit_ajax.ashx?action=user_check_login",
                        self.base()
                    ),
                    Vec::new(),
                )))
                .await;
            let _response = self
                .net
                .send(ajax(Request::get(format!(
                    "{}/tools/vote.ashx?act=get&bid={gallery_id}",
                    self.base()
                ))))
                .await;
        }
        let (doc, base) = self
            .get_doc(format!("{}{}", self.base(), manga.url))
            .await?;
        parse::apply_details(&doc, &base, &mut manga)?;
        let chapters = parse::parse_chapters(&doc)?;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{}{}", self.mobile_base(), manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{}{}", self.base(), chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self
            .get_doc(format!("{}{}", self.base(), chapter.url))
            .await?;
        let error_sel = parse::parse_selector("#erroraudit_show")?;
        if doc.select(&error_sel).next().is_some() && !self.show_r18() {
            return Err(SourceError::Other(
                "R18作品显示开关未开启或未生效".to_owned(),
            ));
        }
        parse::parse_pages(&doc.html(), IMAGE_SERVER)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Manhuagui {
        Manhuagui::new("zh", Net::Tape(String::new().into()), Arc::new(|| 0))
    }

    fn change(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn builds_the_list_search_url() {
        let source = source();
        assert_eq!(
            source.search_url(1, "", &[]),
            "https://www.manhuagui.com/list/view_p1.html"
        );
        assert_eq!(
            source.search_url(1, "", &[change(0, 1)]),
            "https://www.manhuagui.com/list/index_p1.html"
        );
        assert_eq!(
            source.search_url(1, "", &[change(0, 2)]),
            "https://www.manhuagui.com/list/update_p1.html"
        );
        assert_eq!(
            source.search_url(2, "love", &[]),
            "https://www.manhuagui.com/s/love_p2.html"
        );
    }

    #[test]
    fn builds_the_rank_search_url() {
        let source = source();
        assert_eq!(
            source.search_url(1, "", &[change(0, 4)]),
            "https://www.manhuagui.com/rank/"
        );
        assert_eq!(
            source.search_url(1, "", &[change(0, 6)]),
            "https://www.manhuagui.com/rank/month.html"
        );
        assert_eq!(
            source.search_url(1, "", &[change(0, 2), change(1, 1)]),
            "https://www.manhuagui.com/list/japan/update_p1.html"
        );
    }

    #[test]
    fn mirror_setting_changes_the_base_url() {
        let source = source();
        assert_eq!(source.base(), "https://www.manhuagui.com");
        assert_eq!(source.mobile_base(), "https://m.manhuagui.com");
    }
}

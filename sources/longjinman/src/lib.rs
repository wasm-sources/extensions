#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod markdown;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, jsoup_text, own_text, parse_selector, strip_domain, unescape_html_entities,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 1_967_300_925_218_548_785;
const PREF_MIRROR: &str = "preferred_mirror";

const MIRRORS: &[&str; 15] = &[
    "https://long52.com",
    "https://long92.org",
    "https://long91.xyz",
    "https://long91.org",
    "https://long91.com",
    "https://long7.org",
    "https://long5.org",
    "https://longjm.org",
    "https://52longjm.com",
    "https://long9.xyz",
    "https://long6.xyz",
    "https://long82.com",
    "https://long81.com",
    "https://long7.xyz",
    "https://longjm.com",
];

const CATEGORIES: &[(&str, &str)] = &[
    ("全部", "all"),
    ("韩漫", "韩漫"),
    ("日漫", "日漫"),
    ("3D漫画", "3D漫画"),
    ("美女", "美女"),
    ("单本", "单本"),
];

const STATUSES: &[(&str, &str)] = &[
    ("全部", "all"),
    ("已完结", "completed"),
    ("更新中", "serialized"),
];

const SORTS: &[(&str, &str)] = &[("按阅读", "hits"), ("按时间", "time")];

static MIRROR_HOST_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:[0-9]*longjm|long[0-9]+)\.[a-z]+$").ok());

pub struct Longjinman {
    info: SourceInfo,
    net: Net,
    mirror_idx: Mutex<usize>,
}

impl Longjinman {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "龙禁漫".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("龙禁漫 ({})", lang.to_uppercase()),
                base_url: Some(MIRRORS[0].to_owned()),
                home_url: Some(MIRRORS[0].to_owned()),
            },
            net,
            mirror_idx: Mutex::new(0),
        }
    }

    fn base_url(&self) -> String {
        let index = self
            .mirror_idx
            .lock()
            .map_or(0, |guard| *guard)
            .min(MIRRORS.len() - 1);
        (*MIRRORS.get(index).unwrap_or(&MIRRORS[0])).to_owned()
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    fn list_url(&self, path: &str, key: &str, sort: &str, status: &str, page: i32) -> String {
        let Ok(mut url) = Url::parse(&format!("{}/", self.base_url())) else {
            return String::new();
        };
        if let Ok(mut segments) = url.path_segments_mut() {
            segments.push(path);
            segments.push(key);
            for segment in ["ob", sort, "st", status] {
                segments.push(segment);
            }
            segments.push("page");
            let page = page.to_string();
            segments.push(&page);
        }
        url.to_string()
    }

    async fn get_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let item_sel = parse_selector("a.module-poster-item")?;
        let title_sel = parse_selector(".module-poster-item-title")?;
        let img_sel = parse_selector("img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_sel) {
            let title = item
                .select(&title_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing poster title".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, item, "href")),
                title: Some(jsoup_text(title)),
                thumbnail_url: item
                    .select(&img_sel)
                    .next()
                    .map(|img| abs_url(&base, img, "data-original"))
                    .filter(|url| !url.is_empty()),
                ..SManga::default()
            });
        }
        let next_sel = parse_selector("#page a[title=下一页]")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(&self.base_url())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let mirror = MIRROR_HOST_RE
            .as_ref()
            .is_some_and(|re| url.host_str().is_some_and(|host| re.is_match(host)));
        if url.host_str() != base.host_str() && !mirror {
            return Ok(None);
        }
        let mut segments = url.path_segments().into_iter().flatten();
        if segments.next() != Some("manhua") {
            return Ok(None);
        }
        let Some(id) = segments
            .next()
            .and_then(|segment| segment.strip_suffix(".html"))
            .and_then(|id| id.parse::<i64>().ok())
        else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/manhua/{id}.html"),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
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

fn mirror_preference(index: usize) -> Preference {
    Preference::ListPreference {
        key: Some(PREF_MIRROR.to_owned()),
        title: Some("镜像站点".to_owned()),
        summary: Some("%s".to_owned()),
        visible: true,
        enabled: true,
        current_value: Some(index.to_string()),
        default: Some("0".to_owned()),
        entries: MIRRORS
            .iter()
            .map(|mirror| {
                Url::parse(mirror)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_owned))
                    .unwrap_or_else(|| (*mirror).to_owned())
            })
            .collect(),
        entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
    }
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info_sel = parse_selector(".module-info-main")?;
    let info = doc
        .select(&info_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing module-info-main".to_owned()))?;
    let item_sel = parse_selector(".module-info-item")?;
    let item_title_sel = parse_selector(".module-info-item-title")?;
    let content_sel = parse_selector(".module-info-item-content")?;
    let items: Vec<ElementRef<'_>> = info.select(&item_sel).collect();
    let item = |label: &str| -> Option<ElementRef<'_>> {
        items
            .iter()
            .find(|item| {
                item.select(&item_title_sel)
                    .next()
                    .is_some_and(|title| jsoup_text(title) == label)
            })
            .and_then(|item| item.select(&content_sel).next())
    };

    let heading_sel = parse_selector(".module-info-heading h1")?;
    let title = info
        .select(&heading_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing module-info-heading".to_owned()))?;
    let title = jsoup_text(title)
        .trim_start_matches('《')
        .trim_end_matches('》')
        .to_owned();

    let poster_sel = parse_selector(".module-info-poster img")?;
    let thumbnail_url = doc
        .select(&poster_sel)
        .next()
        .map(|img| abs_url(base, img, "data-original"))
        .filter(|url| !url.is_empty());

    let anchor_sel = parse_selector("a")?;
    let author = item("作者：").and_then(|content| {
        let authors: Vec<String> = content
            .select(&anchor_sel)
            .map(jsoup_text)
            .filter(|name| name != "不知名作者")
            .collect();
        (!authors.is_empty()).then(|| authors.join(", "))
    });

    let tag_sel = parse_selector(".module-info-tag-link a")?;
    let genre = info
        .select(&tag_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let genre = (!genre.is_empty()).then_some(genre);

    let intro_sel = parse_selector(".module-info-introduction-content")?;
    let description = markdown::description(info.select(&intro_sel).next(), base);

    let status = item("更新：").map_or(0, |content| {
        let own = own_text(content);
        match own.split(' ').next().unwrap_or_default() {
            "连载中" => 1,
            "已完结" => 2,
            _ => 0,
        }
    });
    let update_strategy = if status == 2 {
        UpdateStrategy::OnlyFetchOnce
    } else {
        UpdateStrategy::AlwaysUpdate
    };

    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author,
        genre,
        description,
        status,
        update_strategy,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = parse_selector("a.module-play-list-link")?;
    let chapters: Vec<SChapter> = doc
        .select(&link_sel)
        .rev()
        .map(|link| SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: unescape_html_entities(&jsoup_text(link)),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: serde_json::Map::new(),
            ..Default::default()
        })
        .collect();
    Ok(chapters)
}

#[async_trait]
impl Source for Longjinman {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "搜索关键词时分类无效".to_owned(),
            },
            Filter::Select {
                name: "分类".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "进度".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "排序".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let index = self.mirror_idx.lock().map_or(0, |guard| *guard);
        Ok(vec![mirror_preference(index)])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(val) = value
            && let Ok(parsed) = val.parse::<usize>()
            && let Ok(mut guard) = self.mirror_idx.lock()
        {
            *guard = parsed.min(MIRRORS.len() - 1);
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.list_url("bookcata", "all", "hits", "all", page);
        self.get_manga_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.list_url("bookcata", "all", "time", "all", page);
        self.get_manga_list(&url).await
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
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let sort = SORTS
            .get(select_state(filters, 3))
            .map_or("hits", |(_, value)| *value);
        let status = STATUSES
            .get(select_state(filters, 2))
            .map_or("all", |(_, value)| *value);
        let url = if query.trim().is_empty() {
            let category = CATEGORIES
                .get(select_state(filters, 1))
                .map_or("all", |(_, value)| *value);
            self.list_url("bookcata", category, sort, status, page)
        } else {
            self.list_url("search", query.trim(), sort, status, page)
        };
        self.get_manga_list(&url).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.base_url(), manga.url);
        let (doc, base) = self.get_doc(&url).await?;
        let details = parse_details(&doc, &base)?;
        let chapters = parse_chapters(&doc, &base)?;
        manga.title = details.title;
        manga.thumbnail_url = details.thumbnail_url;
        manga.author = details.author;
        manga.genre = details.genre;
        manga.description = details.description;
        manga.status = details.status;
        manga.update_strategy = details.update_strategy;
        manga.initialized = true;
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
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{}{}", self.base_url(), chapter.url))
            .await?;
        let sel = parse_selector("#m_r_imgbox_0 img[data-src]")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "data-src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

    fn change(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn list_urls_follow_the_site_path_layout() {
        let source = Longjinman::new("zh", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.list_url("bookcata", "all", "hits", "all", 1),
            "https://long52.com/bookcata/all/ob/hits/st/all/page/1"
        );
        assert_eq!(
            source.list_url("bookcata", "韩漫", "hits", "all", 1),
            "https://long52.com/bookcata/%E9%9F%A9%E6%BC%AB/ob/hits/st/all/page/1"
        );
        assert_eq!(
            source.list_url("search", "love", "time", "completed", 2),
            "https://long52.com/search/love/ob/time/st/completed/page/2"
        );
    }

    #[test]
    fn select_states_default_to_zero() {
        assert_eq!(select_state(&[], 3), 0);
        assert_eq!(select_state(&[change(3, 1)], 3), 1);
        assert_eq!(select_state(&[change(1, 2)], 3), 0);
    }

    #[test]
    fn mirrors_are_listed_as_hosts() {
        let preference = mirror_preference(0);
        let Preference::ListPreference {
            entries,
            current_value,
            ..
        } = preference
        else {
            panic!("expected a list preference");
        };
        assert_eq!(entries.len(), 15);
        assert_eq!(*entries.first().unwrap(), "long52.com");
        assert_eq!(current_value.as_deref(), Some("0"));
    }

    #[test]
    fn details_are_read_from_the_info_module() {
        let html = Html::parse_document(
            r#"<div class="module-info-poster"><img data-original="https://img/p.webp"></div>
               <div class="module-info-main">
                 <div class="module-info-heading"><h1>《秘密教学》</h1>
                   <div class="module-info-tag-link"><a>韩漫</a><a>后宫</a></div>
                 </div>
                 <div class="module-info-item">
                   <span class="module-info-item-title">作者：</span>
                   <div class="module-info-item-content"><a>美娜讚</a><a>不知名作者</a></div>
                 </div>
                 <div class="module-info-item">
                   <span class="module-info-item-title">更新：</span>
                   <div class="module-info-item-content">已完结 3天前</div>
                 </div>
                 <div class="module-info-item"><div class="module-info-introduction-content"><p>剧情</p></div></div>
               </div>"#,
        );
        let base = Url::parse("https://long52.com/manhua/9168.html").unwrap();
        let manga = parse_details(&html, &base).unwrap();
        assert_eq!(manga.title.as_deref(), Some("秘密教学"));
        assert_eq!(manga.author.as_deref(), Some("美娜讚"));
        assert_eq!(manga.genre.as_deref(), Some("韩漫, 后宫"));
        assert_eq!(manga.description.as_deref(), Some("剧情"));
        assert_eq!(manga.status, 2);
        assert_eq!(manga.update_strategy, UpdateStrategy::OnlyFetchOnce);
        assert_eq!(manga.thumbnail_url.as_deref(), Some("https://img/p.webp"));
    }
}

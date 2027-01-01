mod date;
mod html;
mod unpacker;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_date;
use crate::html::{element_children, jsoup_text, own_text, parse_selector};
use crate::unpacker::{SubstringExtractor, unpack};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 5_234_610_795_363_016_972;
const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:143.0) Gecko/20100101 Firefox/143.0";
const MIRROR_PREF: &str = "preferred_mirror";
const ZH_HANT_PREF: &str = "showZhHantWebsite";
const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const UNKNOWN: i32 = 0;
const CANONICAL_SUFFIX: &str = "bz/";

const MIRRORS: &[(&str, &str); 4] = &[
    ("mangabz.com", "https://mangabz.com"),
    ("xmanhua.com", "https://xmanhua.com"),
    ("yymanhua.com", "https://yymanhua.com"),
    ("yymanhua.com (HTTP, 中国大陆)", "http://yymanhua.com"),
];

const MIRROR_SUFFIXES: &[&str] = &["bz/", "xm/", "yy/", "yy/"];
const MIRROR_COOKIES: &[&str; 4] = &[
    "mangabz_lang",
    "xmanhua_lang",
    "yymanhua_lang",
    "yymanhua_lang",
];

#[derive(Default)]
struct Prefs {
    mirror_index: usize,
    zh_hant: bool,
}

struct ImageCache {
    entries: Vec<(i64, Vec<Option<String>>)>,
}

impl ImageCache {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    fn entry(&mut self, chapter_id: i64, page_count: usize) -> Option<&mut Vec<Option<String>>> {
        if let Some(index) = self.entries.iter().position(|(id, _)| *id == chapter_id) {
            return Some(&mut self.entries.get_mut(index)?.1);
        }
        self.entries.push((chapter_id, vec![None; page_count + 1]));
        if self.entries.len() > 10 {
            self.entries.remove(0);
        }
        Some(&mut self.entries.last_mut()?.1)
    }
}

pub struct MangabzTheme {
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
    image_cache: Mutex<ImageCache>,
}

impl MangabzTheme {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mangabz".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Mangabz ({})", lang.to_uppercase()),
                base_url: Some(MIRRORS[0].1.to_owned()),
                home_url: Some(MIRRORS[0].1.to_owned()),
            },
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
            image_cache: Mutex::new(ImageCache::new()),
        }
    }

    fn mirror_index(&self) -> usize {
        self.prefs
            .lock()
            .map_or(0, |prefs| prefs.mirror_index.min(MIRRORS.len() - 1))
    }

    fn base_url(&self) -> &'static str {
        let index = self.mirror_index();
        MIRRORS.get(index).map_or(MIRRORS[0].1, |(_, url)| *url)
    }

    fn url_suffix(&self) -> &'static str {
        let index = self.mirror_index();
        MIRROR_SUFFIXES
            .get(index)
            .copied()
            .unwrap_or(CANONICAL_SUFFIX)
    }

    fn is_zh_hant(&self) -> bool {
        self.prefs.lock().is_ok_and(|prefs| prefs.zh_hant)
    }

    fn request(&self, url: impl Into<String>) -> Request {
        let cookie = MIRROR_COOKIES
            .get(self.mirror_index())
            .copied()
            .unwrap_or(MIRROR_COOKIES[0]);
        let lang = if self.is_zh_hant() { "1" } else { "2" };
        Request::get(url)
            .header("User-Agent", USER_AGENT)
            .header("Cookie", format!("{cookie}={lang}"))
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(self.request(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let doc = self.get_doc(url).await?;
        parse_manga_list(&doc)
    }

    fn details_url(&self, manga: &SManga) -> String {
        format!(
            "{}{}",
            self.base_url(),
            to_mirror(&manga.url, self.url_suffix())
        )
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current_index = self.mirror_index().to_string();
        vec![
            Preference::ListPreference {
                key: Some(MIRROR_PREF.to_owned()),
                title: Some("镜像站点".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(current_index),
                default: Some("0".to_owned()),
                entries: MIRRORS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
            },
            Preference::SwitchPreference {
                key: Some(ZH_HANT_PREF.to_owned()),
                title: Some("使用繁体中文".to_owned()),
                summary: Some("重启生效，已添加的漫画需要迁移才能更新标题".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.is_zh_hant()),
                default: false,
            },
        ]
    }

    fn cached_path(&self, chapter_id: i64, page_count: usize, index: usize) -> Option<String> {
        let mut cache = self.image_cache.lock().ok()?;
        let entry = cache.entry(chapter_id, page_count)?;
        let prefix = entry.first()?.clone()?;
        let path = entry.get(index)?.clone()?;
        drop(cache);
        Some(format!("{prefix}{path}"))
    }

    fn store_paths(
        &self,
        chapter_id: i64,
        page_count: usize,
        prefix: &str,
        paths: &[String],
        page_number: usize,
    ) {
        let Ok(mut cache) = self.image_cache.lock() else {
            return;
        };
        let Some(entry) = cache.entry(chapter_id, page_count) else {
            return;
        };
        if let Some(slot) = entry.first_mut() {
            *slot = Some(prefix.to_owned());
        }
        for (offset, path) in paths.iter().enumerate() {
            if let Some(slot) = entry.get_mut(page_number + offset) {
                *slot = Some(path.clone());
            }
        }
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(self.request(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn to_mirror(url: &str, suffix: &str) -> String {
    let keep = url.len().saturating_sub(3);
    format!("{}{suffix}", url.get(..keep).unwrap_or(url))
}

fn strip_mirror(url: &str) -> String {
    to_mirror(url, CANONICAL_SUFFIX)
}

fn make_manga(title: String, url: &str, thumbnail_url: String) -> SManga {
    SManga {
        url: strip_mirror(url),
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: UNKNOWN,
        thumbnail_url: Some(thumbnail_url),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn parse_manga_list(doc: &Html) -> Result<MangasPage, SourceError> {
    let list_sel = parse_selector(".mh-list")?;
    let title_sel = parse_selector("h2")?;
    let link_sel = parse_selector("a")?;
    let img_sel = parse_selector("img")?;
    let pagination_sel = parse_selector(".page-pagination")?;
    let mut mangas = Vec::new();
    if let Some(list) = doc.select(&list_sel).next() {
        for element in element_children(list) {
            let title = element
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
            let url = element
                .select(&link_sel)
                .next()
                .map(|anchor| anchor.attr("href").unwrap_or_default().to_owned())
                .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
            let thumbnail_url = element
                .select(&img_sel)
                .next()
                .map(|image| image.attr("src").unwrap_or_default().to_owned())
                .ok_or_else(|| SourceError::Other("missing manga cover".to_owned()))?;
            mangas.push(make_manga(title, &url, thumbnail_url));
        }
    }
    let anchor_sel = parse_selector("a")?;
    let has_next_page = doc
        .select(&pagination_sel)
        .next()
        .and_then(|pagination| pagination.select(&anchor_sel).last())
        .is_some_and(|anchor| jsoup_text(anchor) == ">");
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn join_own_text(children: &[ElementRef<'_>]) -> String {
    children
        .iter()
        .map(|child| own_text(*child))
        .collect::<Vec<_>>()
        .join(", ")
}

fn status_of(child: Option<ElementRef<'_>>) -> i32 {
    let Some(child) = child else {
        return UNKNOWN;
    };
    match own_text(child).as_str() {
        "连载中" | "連載中" => ONGOING,
        "已完结" | "已完結" => COMPLETED,
        _ => UNKNOWN,
    }
}

fn parse_details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
    let tip_sel = parse_selector(".detail-info-tip")?;
    let tip = doc
        .select(&tip_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing .detail-info-tip".to_owned()))?;
    let details = element_children(tip);
    let title_sel = parse_selector(".detail-info-title")?;
    let cover_sel = parse_selector(".detail-info-cover")?;
    let content_sel = parse_selector(".detail-info-content")?;
    let mut updated = manga.clone();
    updated.title = doc.select(&title_sel).next().map(own_text);
    updated.thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|cover| cover.attr("src").unwrap_or_default().to_owned());
    updated.status = status_of(
        details
            .get(1)
            .and_then(|detail| element_children(*detail).first().copied()),
    );
    if let Some(authors) = details.first() {
        updated.author = Some(join_own_text(&element_children(*authors)));
    }
    if let Some(genres) = details.get(2) {
        updated.genre = Some(join_own_text(&element_children(*genres)));
    }
    let content = doc
        .select(&content_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing .detail-info-content".to_owned()))?;
    updated.description = Some(parse_description(
        content,
        updated.title.as_deref().unwrap_or_default(),
    ));
    updated.initialized = true;
    Ok(updated)
}

fn parse_description(element: ElementRef<'_>, title: &str) -> String {
    let text = own_text(element);
    let traditional = format!("{title}漫畫 ，");
    let simplified = format!("{title}漫画 ，");
    let start = text
        .strip_prefix(&simplified)
        .or_else(|| text.strip_prefix(&traditional))
        .unwrap_or(&text);
    let span_sel = parse_selector("span").ok();
    let collapsed = span_sel
        .as_ref()
        .and_then(|sel| element.select(sel).next())
        .map(own_text);
    match collapsed {
        Some(collapsed) => format!("{start}{collapsed}"),
        None => start.to_owned(),
    }
}

fn parse_chapters(doc: &Html, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let list_sel = parse_selector("#chapterlistload")?;
    let title_sel = parse_selector(".detail-list-form-title")?;
    let Some(list) = doc.select(&list_sel).next() else {
        return Ok(Vec::new());
    };
    let mut chapters = Vec::new();
    for element in element_children(list) {
        let chapter_name = own_text(element);
        let name = match element_children(element).first() {
            Some(child) => format!("{chapter_name}{}", own_text(*child)),
            None => chapter_name.clone(),
        };
        let chapter_number = float_regex()
            .and_then(|re| re.find(&chapter_name))
            .and_then(|found| found.as_str().parse::<f32>().ok())
            .unwrap_or(-2.0);
        chapters.push(SChapter {
            url: element.attr("href").unwrap_or_default().to_owned(),
            name,
            date_upload: 0,
            chapter_number,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    if chapters.is_empty() {
        return Ok(chapters);
    }
    let list_title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing .detail-list-form-title".to_owned()))?;
    let text = own_text(list_title);
    let source = text
        .rsplit_once(", ")
        .map_or(text.as_str(), |(_, tail)| tail);
    if let Some(first) = chapters.first_mut() {
        first.date_upload = parse_date(source, now_ms);
    }
    Ok(chapters)
}

static FLOAT_RE: std::sync::LazyLock<Option<regex::Regex>> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"[0-9]+(?:\.[0-9]+)?").ok());

fn float_regex() -> Option<&'static regex::Regex> {
    FLOAT_RE.as_ref()
}

#[async_trait]
impl Source for MangabzTheme {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            match (position, value) {
                (0, PrefValue::Text(value)) => {
                    prefs.mirror_index = value.parse::<usize>().unwrap_or(0).min(MIRRORS.len() - 1);
                }
                (1, PrefValue::Bool(value)) => prefs.zh_hant = value,
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(format!("{}/manga-list-p{page}/", self.base_url()))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(format!("{}/manga-list-0-0-2-p{page}/", self.base_url()))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.is_empty() {
            return self.popular(page).await;
        }
        let mut url = Url::parse(&format!("{}/search", self.base_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("title", query)
            .append_pair("page", &page.to_string());
        self.manga_list(url.to_string()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let doc = self.get_doc(self.details_url(&manga)).await?;
        let details = parse_details(&doc, &manga)?;
        let chapters = parse_chapters(&doc, (self.now)())?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.details_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter
            .url
            .strip_prefix("/m")
            .unwrap_or(&chapter.url)
            .trim_end_matches('/');
        let page_count = chapter
            .name
            .rsplit_once('（')
            .map(|(_, tail)| tail.trim_end_matches("P）"))
            .and_then(|count| count.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("invalid page count".to_owned()))?;
        let prefix = format!(
            "{}{}chapterimage.ashx?cid={chapter_id}&page=",
            self.base_url(),
            chapter.url
        );
        Ok((0..page_count)
            .map(|index| Page {
                index,
                url: format!("{prefix}{}#{page_count}", index + 1),
                image_url: None,
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let url = Url::parse(&page.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let cache_key = match url.fragment() {
            Some(fragment) => Some(cache_key(&url, fragment)?),
            None => None,
        };
        let position = usize::try_from(page.index).unwrap_or(0) + 1;
        if let Some((chapter_id, page_count)) = cache_key
            && let Some(cached) = self.cached_path(chapter_id, page_count, position)
        {
            return Ok(cached);
        }
        let response = self.net.send(self.request(&page.url)).await?.success()?;
        let script = unpack(&response.text());
        let mut parser = SubstringExtractor::new(&script);
        let prefix = parser.substring_between("pix=\"", "\"");
        let paths: Vec<String> = parser
            .substring_between("[\"", "\"]")
            .split("\",\"")
            .map(str::to_owned)
            .collect();
        if let Some((chapter_id, page_count)) = cache_key {
            self.store_paths(chapter_id, page_count, &prefix, &paths, position);
        }
        Ok(format!(
            "{prefix}{}",
            *paths
                .first()
                .ok_or_else(|| SourceError::Other("invalid paths index".to_owned()))?
        ))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

fn cache_key(url: &Url, fragment: &str) -> Result<(i64, usize), SourceError> {
    let page_count = fragment
        .parse::<usize>()
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let chapter_id = url
        .query_pairs()
        .find(|(key, _)| key == "cid")
        .and_then(|(_, value)| value.parse::<i64>().ok())
        .ok_or_else(|| SourceError::Other("missing cid".to_owned()))?;
    Ok((chapter_id, page_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_suffixes_swap_the_canonical_suffix() {
        assert_eq!(to_mirror("/73bz/", "bz/"), "/73bz/");
        assert_eq!(to_mirror("/73bz/", "xm/"), "/73xm/");
        assert_eq!(strip_mirror("/73xm/"), "/73bz/");
        assert_eq!(to_mirror("/zzzz-missing/", "bz/"), "/zzzz-missibz/");
    }

    #[test]
    fn list_urls_match_the_original_layout() {
        assert_eq!(
            format!("{}/manga-list-p{}/", MIRRORS.first().unwrap().1, 2),
            "https://mangabz.com/manga-list-p2/"
        );
        assert_eq!(
            format!("{}/manga-list-0-0-2-p{}/", MIRRORS.first().unwrap().1, 1),
            "https://mangabz.com/manga-list-0-0-2-p1/"
        );
    }

    #[test]
    fn page_urls_carry_the_page_count_as_fragment() {
        let chapter = SChapter {
            url: "/m271588/".to_owned(),
            name: "第2卷（190P）".to_owned(),
            date_upload: 0,
            chapter_number: 2.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        };
        let chapter_id = chapter
            .url
            .strip_prefix("/m")
            .unwrap_or(&chapter.url)
            .trim_end_matches('/');
        assert_eq!(chapter_id, "271588");
        let page_count = chapter
            .name
            .rsplit_once('（')
            .map(|(_, tail)| tail.trim_end_matches("P）"))
            .and_then(|count| count.parse::<i32>().ok())
            .unwrap();
        assert_eq!(page_count, 190);
        assert_eq!(
            format!(
                "{}{}chapterimage.ashx?cid={chapter_id}&page={}#{page_count}",
                MIRRORS.first().unwrap().1,
                chapter.url,
                1
            ),
            "https://mangabz.com/m271588/chapterimage.ashx?cid=271588&page=1#190"
        );
    }

    #[test]
    fn chapter_numbers_take_the_first_float_of_the_name() {
        let number = |name: &str| {
            float_regex()
                .and_then(|re| re.find(name))
                .and_then(|found| found.as_str().parse::<f32>().ok())
                .unwrap_or(-2.0)
        };
        assert_eq!(number("第2卷"), 2.0);
        assert_eq!(number("第23卷"), 23.0);
        assert_eq!(number("第1.5话"), 1.5);
        assert_eq!(number("番外"), -2.0);
    }
}

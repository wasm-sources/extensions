mod filters;
mod html;
mod i18n;
mod markdown;
mod query;
mod settings;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{build_filters, category_of, sort_of};
use crate::html::{
    abs_url, attr_or_null, child_with_class, doc_base_url, has_class, is_tag, jsoup_text, own_text,
    parse_selector, query_parameter, strip_domain,
};
use crate::i18n::Intl;
use crate::markdown::MarkdownDescription;
use crate::query::encode_query_component;
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_LANG_BASE: &str = "https://en.xchina.co";
const PHOTO_SELECTOR: &str = "a[href^=\"/photo/\"], a[href^=\"/amateur/\"]";

static DATE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d{4}-\d{2}-\d{2}").ok());
static MEDIA_COUNT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+P( \+ \d+V)?").ok());

pub struct Yellownote {
    info: SourceInfo,
    net: Net,
    intl: Intl,
    settings: Settings,
}

impl Yellownote {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let (id, base_url) = match lang {
            "zh-Hans" => (170_542_391_855_030_753, "https://xchina.co"),
            "zh-Hant" => (4_899_554_363_948_814_001, "https://tw.xchina.co"),
            "es" => (385_228_898_502_560_286, "https://es.xchina.co"),
            "ko" => (7_263_133_157_381_353_850, "https://kr.xchina.co"),
            _ => (6_844_007_153_169_388_830, DEFAULT_LANG_BASE),
        };
        Self {
            info: SourceInfo {
                id,
                name: "小黄书".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("小黄书 ({})", lang.to_uppercase()),
                base_url: Some(base_url.to_owned()),
                home_url: Some(base_url.to_owned()),
            },
            net,
            intl: Intl::new(lang),
            settings: Settings::new(base_url, custom_url_strings(lang)),
        }
    }

    fn list_url(&self, path: &str, page: i32, sort: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(&self.settings.base_url())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
            for part in path.split('/') {
                segments.push(part);
            }
            if page > 1 {
                segments.push(&page.to_string());
            }
        }
        if !sort.is_empty() {
            url.query_pairs_mut().append_pair("sort", sort);
        }
        Ok(url)
    }

    fn search_url(&self, query: &str, page: i32) -> String {
        let mut url = format!(
            "{}/search?q={}&type=photo",
            self.settings.base_url(),
            encode_query_component(query)
        );
        if page > 1 {
            let _formatted = write!(url, "&page={page}");
        }
        url
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.settings.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.settings.base_url(), chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url, Response), SourceError> {
        let response = self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base, response))
    }

    async fn parse_manga_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (document, base, _) = self.get_doc(url.as_str()).await?;
        let main_selector = parse_selector("main")?;
        let mut mangas = Vec::new();
        for main in document.select(&main_selector) {
            mangas.extend(manga_cards(main, &base)?);
        }
        let has_next_page = document
            .select(&parse_selector("a[rel=next]")?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        let mut request = Request::get(url.to_owned());
        let is_site = Url::parse(url)
            .ok()
            .zip(Url::parse(&self.settings.base_url()).ok())
            .is_some_and(|(image, site)| image.host_str() == site.host_str());
        if !is_site {
            request = request.header("Accept", "image/avif,image/webp,image/png,image/jpeg,*/*");
        }
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }
}

fn custom_url_strings(lang: &str) -> (&'static str, &'static str) {
    match lang {
        "es" => (
            "URL base personalizada",
            "Dejar en blanco para usar la predeterminada",
        ),
        "zh-Hans" => ("自定义基础 URL", "留空则使用默认 URL"),
        "zh-Hant" => ("自訂基本 URL", "留空則使用預設 URL"),
        _ => ("Custom Base URL", "Leave blank to use the default URL."),
    }
}

fn manga_cards(root: ElementRef<'_>, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let selector = parse_selector(PHOTO_SELECTOR)?;
    let mut mangas = Vec::new();
    for card in root.select(&selector) {
        if child_with_class(card, "span", "ph").is_none() {
            continue;
        }
        mangas.push(manga_from_card(card, base)?);
    }
    Ok(mangas)
}

fn manga_from_card(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let href = abs_url(base, card, "href");
    let title =
        card_title(card).ok_or_else(|| SourceError::Other("missing photo title".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&href),
        title: Some(title),
        thumbnail_url: card_thumbnail(card, base),
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

fn card_title(card: ElementRef<'_>) -> Option<String> {
    let mut after_placeholder = false;
    for child in card.child_elements() {
        if after_placeholder && is_tag(child, "span") {
            return Some(jsoup_text(child));
        }
        after_placeholder = is_tag(child, "span") && has_class(child, "ph");
    }
    None
}

fn card_thumbnail(card: ElementRef<'_>, base: &Url) -> Option<String> {
    let placeholder = child_with_class(card, "span", "ph")?;
    let image = placeholder
        .child_elements()
        .find(|child| is_tag(*child, "img"))?;
    Some(abs_url(base, image, "src"))
}

fn details(document: &Html, base: &Url, mut manga: SManga) -> Result<SManga, SourceError> {
    let header = document
        .select(&parse_selector("main header")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing photo header".to_owned()))?;
    manga.title = Some(
        header
            .select(&parse_selector("h1")?)
            .next()
            .map_or_else(String::new, jsoup_text),
    );
    let author = joined_text(header.select(&parse_selector(
        "a[href^=\"/model/\"], a[href^=\"/user-amateurs/\"]",
    )?));
    manga.author = (!author.is_empty()).then_some(author);
    let mut genres: Vec<String> = Vec::new();
    let genre_selector = parse_selector(
        "a[href^=\"/photo-series/\"]:not([href*=\"?\"]), a[href*=\"?filter=\"], a[href^=\"/photos/tag/\"]",
    )?;
    for link in header.select(&genre_selector) {
        let text = jsoup_text(link);
        let name = text.strip_prefix('#').unwrap_or(&text).to_owned();
        if !genres.contains(&name) {
            genres.push(name);
        }
    }
    let genre = genres.join(", ");
    manga.genre = (!genre.is_empty()).then_some(genre);
    let facts: Vec<String> = header
        .select(&parse_selector("span")?)
        .map(own_text)
        .collect();
    let media = facts
        .into_iter()
        .find(|fact| MEDIA_COUNT.as_ref().is_some_and(|re| full_match(re, fact)));
    let mut description = MarkdownDescription::default();
    description.info(&[media]);
    manga.description = description.build();
    manga.thumbnail_url = document
        .select(&parse_selector("meta[property=\"og:image\"]")?)
        .next()
        .and_then(|meta| attr_or_null(base, meta, "content"));
    manga.status = 2;
    manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
    manga.initialized = true;
    Ok(manga)
}

fn full_match(re: &Regex, text: &str) -> bool {
    re.find(text)
        .is_some_and(|found| found.start() == 0 && found.end() == text.len())
}

fn joined_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(jsoup_text).collect::<Vec<_>>().join(", ")
}

fn chapters(document: &Html, path: &str) -> Result<Vec<SChapter>, SourceError> {
    let header = document
        .select(&parse_selector("main header")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing photo header".to_owned()))?;
    let date_text = header
        .select(&parse_selector("details li")?)
        .next()
        .map_or_else(|| jsoup_text(header), jsoup_text);
    let date_upload = DATE
        .as_ref()
        .and_then(|re| re.find(&date_text))
        .map_or(0, |date| parse_date(date.as_str()));
    let page_count: i32 = document
        .select(&parse_selector("form[data-page-jump]")?)
        .next()
        .and_then(|form| form.attr("data-total"))
        .and_then(|total| total.trim().parse().ok())
        .unwrap_or(1);
    Ok((1..=page_count)
        .rev()
        .map(|page| SChapter {
            url: if page == 1 {
                path.to_owned()
            } else {
                format!("{path}/{page}")
            },
            name: format!("Page {page}"),
            chapter_number: -1.0,
            scanlator: None,
            date_upload,
            memo: serde_json::Map::new(),
            ..Default::default()
        })
        .collect())
}

fn parse_date(date: &str) -> i64 {
    use chrono::{Local, NaiveDate, TimeZone};
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .and_then(|parsed| parsed.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[async_trait]
impl Source for Yellownote {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(&self.intl))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences(&self.intl))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences(&self.intl))
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = self.list_url("photos", 1, "")?;
        let (document, base, _) = self.get_doc(url.as_str()).await?;
        let mut mangas = Vec::new();
        for section in document.select(&parse_selector("main section:first-of-type")?) {
            mangas.extend(manga_cards(section, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_manga_list(&self.list_url("photos/new", page, "")?)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let url = Url::parse(&self.search_url(query, page))
                .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
            return self.parse_manga_list(&url).await;
        }
        let category = category_of(filters)?;
        let sort = sort_of(filters)?;
        let sort = if sort == "hot" && category == "amateurs" {
            "featured"
        } else {
            &sort
        };
        let url = self.list_url(&category, page, sort)?;
        self.parse_manga_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base, response) = self.get_doc(&self.manga_url(&manga)).await?;
        let path =
            Url::parse(&response.url).map_or_else(|_| String::new(), |url| url.path().to_owned());
        let details = details(&document, &base, manga)?;
        let chapters = chapters(&document, &path)?;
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
        Ok((
            manga.map(|manga| self.manga_url(manga)),
            chapters
                .iter()
                .map(|chapter| Some(self.chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut response = self
            .net
            .send(Request::get(self.chapter_url(chapter)))
            .await?
            .success()?;
        if let Ok(landing) = Url::parse(&response.url)
            && let Some(go) = query_parameter(&landing, "go")
        {
            let target = landing
                .join(&go)
                .map_err(|error| SourceError::Other(format!("invalid page url: {error}")))?;
            response = self
                .net
                .send(Request::get(target.to_string()))
                .await?
                .success()?;
            if Url::parse(&response.url).is_ok_and(|url| query_parameter(&url, "go").is_some()) {
                return Err(SourceError::Other(
                    "Page not available, open it in WebView".to_owned(),
                ));
            }
        }
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        let quality = self.settings.quality();
        Ok(document
            .select(&parse_selector("div[data-cols-grid] > a > img")?)
            .enumerate()
            .map(|(index, image)| {
                let url = abs_url(&base, image, "src");
                let final_url = if quality == "original" && url.contains("_600x0.webp") {
                    url.replace("_600x0.webp", ".jpg")
                } else {
                    url
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(final_url),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

    #[test]
    fn a_page_with_more_than_one_page_lists_them_newest_first() {
        let html = "<html><body><main><header><details><li>[2026-12-06] First published</li></details></header>\
                    <form data-page-jump data-total=\"3\"></form></main></body></html>";
        let document = Html::parse_document(html);
        let chapters = chapters(&document, "/photo/abc").unwrap();
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters.first().unwrap().url, "/photo/abc/3");
        assert_eq!(chapters.get(2).unwrap().url, "/photo/abc");
        assert_eq!(chapters.first().unwrap().name, "Page 3");
        assert_eq!(
            chapters.first().unwrap().date_upload,
            parse_date("2026-12-06")
        );
    }

    #[test]
    fn a_photo_without_a_page_form_has_one_page() {
        let html = "<html><body><main><header></header></main></body></html>";
        let document = Html::parse_document(html);
        let chapters = chapters(&document, "/photo/abc").unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().date_upload, 0);
    }

    #[test]
    fn the_card_title_is_the_span_after_the_placeholder() {
        let html = "<html><body><a href=\"/photo/abc\"><span class=\"ph\"><img src=\"x.jpg\"></span><span>Qingyan</span></a></body></html>";
        let document = Html::parse_document(html);
        let card = document
            .select(&parse_selector(PHOTO_SELECTOR).unwrap())
            .next()
            .unwrap();
        assert_eq!(card_title(card), Some("Qingyan".to_owned()));
    }

    #[test]
    fn the_listing_urls_keep_the_page_and_sort() {
        let clock: Clock = Arc::new(|| 0);
        let source = Yellownote::new("en", Net::Tape("unused".into()), clock);
        assert_eq!(
            source
                .list_url("photos/new", 2, "")
                .map(|url| url.to_string()),
            Ok("https://en.xchina.co/photos/new/2".to_owned())
        );
        assert_eq!(
            source
                .list_url("photo-album/1", 1, "hot")
                .map(|url| url.to_string()),
            Ok("https://en.xchina.co/photo-album/1?sort=hot".to_owned())
        );
        assert_eq!(
            source.search_url("love", 2),
            "https://en.xchina.co/search?q=love&type=photo&page=2"
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;

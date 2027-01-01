mod markdown;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownBuilder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://saymanhwa.net";
const SOURCE_ID_AR: i64 = 7_915_151_531_599_641_879;
const SOURCE_ID_ZHS: i64 = 6_326_978_194_357_900_073;
const ALT_TITLE_SEPARATORS: &[&str] = &[" • ", " / "];

fn source_id(lang: &str) -> i64 {
    match lang {
        "ar" => SOURCE_ID_AR,
        "de" => 718_198_470_352_266_702,
        "en" => 160_957_764_321_519_511,
        "es" => 4_746_791_862_486_594_870,
        "fil" => 8_842_126_332_542_772_866,
        "fr" => 1_085_765_242_853_690_038,
        "id" => 2_860_030_111_448_556_554,
        "ja" => 3_346_867_097_478_116_902,
        "pt" => 6_718_937_619_873_538_111,
        "th" => 3_836_842_608_420_894_997,
        "vi" => 8_278_038_049_426_902_994,
        "zh-Hans" => SOURCE_ID_ZHS,
        _ => 9_161_706_686_520_081_002,
    }
}

fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "ar" => "اضغط على 'إعادة تعيين' لتحميل الفلاتر",
        "de" => "Tippe auf „Zurücksetzen“, um die Filter zu laden",
        "es" => "Pulse 'Restablecer' para cargar los filtros",
        "ja" => "「リセット」をタップしてフィルターを読み込む",
        _ => "Tap 'Reset' to load filters",
    }
}

fn custom_url_title(lang: &str) -> &'static str {
    match lang {
        "ar" => "عنوان أساسي مخصص",
        "es" => "URL base personalizada",
        "vi" => "Tên miền tự chọn",
        "zh-Hans" => "自定义基础 URL",
        "zh-Hant" => "自訂基本 URL",
        _ => "Custom Base URL",
    }
}

fn custom_url_dialog_message(lang: &str) -> &'static str {
    match lang {
        "ar" => "اترك الحقل فارغًا لاستخدام العنوان الافتراضي",
        "es" => "Dejar en blanco para usar la predeterminada",
        "vi" => "Bỏ trống để sử dụng giá trị mặc định",
        "zh-Hans" => "留空则使用默认 URL",
        "zh-Hant" => "留空則使用預設 URL",
        _ => "Leave blank to use the default URL.",
    }
}

fn lang_path(lang: &str) -> &str {
    match lang {
        "pt" => "pt-br",
        "zh" | "zh-Hans" => "zh-cn",
        "zh-Hant" => "zh-tw",
        _ => lang,
    }
}

pub struct SayManhwa {
    info: SourceInfo,
    net: Net,
    lang: String,
    base_url: Mutex<String>,
}

impl SayManhwa {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "SayManhwa".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("SayManhwa ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            lang: lang.to_owned(),
            base_url: Mutex::new(BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| BASE_URL.to_owned(), |url| url.clone())
    }

    fn lang_path(&self) -> &str {
        lang_path(&self.lang)
    }

    fn preferences_list(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".to_owned()),
            title: Some(custom_url_title(&self.lang).to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some(custom_url_title(&self.lang).to_owned()),
            dialog_message: Some(custom_url_dialog_message(&self.lang).to_owned()),
            text: None,
        }]
    }

    fn set_base_url(&self, position: usize, value: PrefValue) {
        let (0, PrefValue::Text(text)) = (position, value) else {
            return;
        };
        let sanitized = if text.trim().is_empty() {
            Some(BASE_URL.to_owned())
        } else {
            http_origin(&text)
        };
        if let (Some(next), Ok(mut guard)) = (sanitized, self.base_url.lock()) {
            *guard = next;
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn parse_manga_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let mut mangas = Vec::new();
        for card in doc.select(&selector("article.series-card")?) {
            mangas.push(manga_from_element(&base, card)?);
        }
        let has_next_page = doc
            .select(&selector("nav.pagination > span + a")?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(&self.base_url())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let host = url.host_str().unwrap_or_default();
        if host.strip_prefix("www.").unwrap_or(host) != base.host_str().unwrap_or_default() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        let Some(index) = segments.iter().position(|segment| *segment == "series") else {
            return Ok(None);
        };
        let Some(slug) = segments
            .get(index + 1)
            .filter(|segment| !segment.is_empty())
        else {
            return Ok(None);
        };
        let manga_url = format!("{}/{}/series/{slug}", self.base_url(), self.lang_path());
        let (doc, base) = self.get_doc(&manga_url).await?;
        let mut manga = manga_details(&doc, &base, &manga_url, self.lang_path())?;
        manga.initialized = true;
        Ok(Some(manga))
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for SayManhwa {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: filter_hint(&self.lang).to_owned(),
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.set_base_url(position, value);
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = format!("{}/{}/popular", self.base_url(), self.lang_path());
        if page != 1 {
            url.push_str("?page=");
            url.push_str(&page.to_string());
        }
        self.parse_manga_page(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = format!("{}/{}/latest", self.base_url(), self.lang_path());
        if page != 1 {
            url.push_str("?page=");
            url.push_str(&page.to_string());
        }
        self.parse_manga_page(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let mut url = Url::parse(&format!("{}/{}/series", self.base_url(), self.lang_path()))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            if !query.trim().is_empty() {
                pairs.append_pair("q", query.trim());
            }
            if page != 1 {
                pairs.append_pair("page", &page.to_string());
            }
        }
        self.parse_manga_page(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = format!("{}{}", self.base_url(), manga.url);
        let (doc, base) = self.get_doc(&manga_url).await?;
        let updated = manga_details(&doc, &base, &manga_url, self.lang_path())?;
        let chapters = parse_chapters(&doc, &base)?;
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..updated
            },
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
        Ok(doc
            .select(&selector(".reader-pages > img")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::NotFound)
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
        let fetched = self.fetch_bytes(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_bytes(url).await
    }
}

fn manga_from_element(base: &Url, element: ElementRef<'_>) -> Result<SManga, SourceError> {
    let link = element
        .select(&selector(".series-card-body h2 a")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing series link".to_owned()))?;
    let thumbnail = element
        .select(&selector(".series-card-cover img, a img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(link)),
        thumbnail_url: thumbnail,
        ..SManga::default()
    })
}

fn manga_details(
    doc: &Html,
    base: &Url,
    manga_url: &str,
    lang_path: &str,
) -> Result<SManga, SourceError> {
    let heading = doc
        .select(&selector("h1")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let title = own_text(heading);

    let creator_rows: Vec<ElementRef<'_>> = doc
        .select(&selector(
            ".series-v72-meta-row strong.series-creator-links",
        )?)
        .collect();
    let author = creator_rows.first().and_then(|row| creators(*row));
    let artist = creator_rows.get(1).and_then(|row| creators(*row));

    let status = doc
        .select(&selector(".series-v72-meta-pair > div:first-child strong")?)
        .next()
        .map(own_text)
        .as_deref()
        .map_or(0, |text| to_status(text, lang_path));

    let kind = doc
        .select(&selector(
            ".series-v72-meta-pair > div:nth-child(2) strong",
        )?)
        .next()
        .map(own_text);
    let genres: Vec<String> = doc
        .select(&selector(".series-v72-genres a")?)
        .map(jsoup_text)
        .collect();
    let mut all_genres: Vec<String> = kind.iter().cloned().collect();
    all_genres.extend(genres);
    let genre = distinct(&all_genres).join(", ");
    let genre = (!genre.is_empty()).then_some(genre);

    let alt_titles = doc
        .select(&selector(".series-v72-alt")?)
        .next()
        .map(jsoup_text)
        .map_or_else(Vec::new, |alt_text| alt_title_list(&alt_text, &title));

    let mut builder = MarkdownBuilder::new();
    builder.description_html(
        doc.select(&selector(".series-v72-description")?).next(),
        base,
    );
    builder.alt_titles(alt_titles.clone(), "Alternative Names");

    Ok(SManga {
        url: strip_domain(manga_url),
        title: Some(title),
        thumbnail_url: doc
            .select(&selector(".series-v72-cover img")?)
            .next()
            .map(|image| abs_url(base, image, "src")),
        author,
        artist,
        original_language: kind
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        alt_titles,
        description: builder.build(),
        genre,
        status,
        ..SManga::default()
    })
}

fn creators(element: ElementRef<'_>) -> Option<String> {
    let creators: Vec<String> = element
        .select(&selector("a").ok()?)
        .map(jsoup_text)
        .filter(|name| !is_placeholder(name))
        .collect();
    let joined = creators.join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn alt_title_list(alt_text: &str, title: &str) -> Vec<String> {
    let separator = ALT_TITLE_SEPARATORS
        .iter()
        .find(|separator| alt_text.contains(*separator))
        .copied()
        .unwrap_or(", ");
    alt_text
        .split(separator)
        .filter(|alt| !is_placeholder(alt) && *alt != title)
        .map(str::to_owned)
        .collect()
}

fn is_placeholder(text: &str) -> bool {
    text.eq_ignore_ascii_case("updating")
}

fn to_status(text: &str, lang_path: &str) -> i32 {
    let (ongoing, completed): (&[&str], &[&str]) = match lang_path {
        "ar" => (&["مستمر"], &["مكتمل"]),
        "de" => (&["laufend"], &["abgeschlossen"]),
        "es" => (&["en curso"], &["completado"]),
        "fil" => (&["tuloy-tuloy", "tuloy tuloy"], &["tapos"]),
        "fr" => (&["en cours"], &["terminé", "termine"]),
        "id" => (&["berjalan"], &["selesai"]),
        "ja" => (&["連載中"], &["完結"]),
        "pt-br" => (&["em andamento"], &["concluído", "concluido"]),
        "th" => (&["กำลังดำเนิน"], &["จบแล้ว"]),
        "vi" => (&["đang tiến hành", "đang"], &["hoàn thành"]),
        "zh-cn" | "zh-tw" => (&["连载中", "連載中"], &["已完结", "已完結", "完结", "完結"]),
        _ => (&["ongoing"], &["completed"]),
    };
    let lower = text.to_lowercase();
    if ongoing
        .iter()
        .any(|word| lower.contains(&word.to_lowercase()))
    {
        1
    } else if completed
        .iter()
        .any(|word| lower.contains(&word.to_lowercase()))
    {
        2
    } else {
        0
    }
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let rows = selector(".series-v72-chapter-list > a.series-v72-chapter-row")?;
    let name_sel = selector(".series-chapter-number-text")?;
    let lock_sel = selector(".chapter-mini-lock")?;
    let time_sel = selector("time")?;
    let mut chapters = Vec::new();
    for row in doc.select(&rows) {
        let chapter_name = row
            .select(&name_sel)
            .next()
            .map(own_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let is_vip = row.select(&lock_sel).next().is_some();
        let date_upload = row
            .select(&time_sel)
            .next()
            .and_then(|time| time.attr("datetime").map(str::to_owned))
            .map_or(0, |date| parse_instant(&date));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, row, "href")),
            content_access: if is_vip {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            name: chapter_name,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_instant(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

fn http_origin(value: &str) -> Option<String> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn distinct(items: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    out
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Element(tag) if tag.name() == "br" => Some(" "),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_language_paths_and_ids() {
        assert_eq!(lang_path("pt"), "pt-br");
        assert_eq!(lang_path("zh-Hans"), "zh-cn");
        assert_eq!(lang_path("zh-Hant"), "zh-tw");
        assert_eq!(lang_path("en"), "en");
        assert_eq!(source_id("zh-Hans"), 6_326_978_194_357_900_073);
        assert_ne!(source_id("en"), source_id("de"));
    }

    #[test]
    fn parses_iso_instants() {
        assert_eq!(
            parse_instant("2026-12-05T18:44:12+07:00"),
            1_796_471_052_000
        );
        assert_eq!(parse_instant("yesterday"), 0);
    }

    #[test]
    fn maps_localized_statuses() {
        assert_eq!(to_status("Ongoing", "en"), 1);
        assert_eq!(to_status("COMPLETED", "en"), 2);
        assert_eq!(to_status("En cours", "fr"), 1);
        assert_eq!(to_status("已完结", "zh-cn"), 2);
        assert_eq!(to_status("连载中", "zh-tw"), 1);
        assert_eq!(to_status("mystery", "en"), 0);
    }

    #[test]
    fn splits_alternative_titles() {
        assert_eq!(
            alt_title_list("소은 / So-Eun", "Soeun"),
            vec!["소은".to_owned(), "So-Eun".to_owned()]
        );
        assert_eq!(
            alt_title_list("Updating • Soeun", "Soeun"),
            Vec::<String>::new()
        );
        assert_eq!(
            alt_title_list("One, Two", "Main"),
            vec!["One".to_owned(), "Two".to_owned()]
        );
    }

    #[test]
    fn sanitizes_the_custom_base_url() {
        let source = SayManhwa::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.base_url(), "https://saymanhwa.net");
        source.set_base_url(0, PrefValue::Text("https://mirror.example/foo".to_owned()));
        assert_eq!(source.base_url(), "https://mirror.example");
        source.set_base_url(0, PrefValue::Text("not a url".to_owned()));
        assert_eq!(source.base_url(), "https://mirror.example");
        source.set_base_url(0, PrefValue::Text("   ".to_owned()));
        assert_eq!(source.base_url(), "https://saymanhwa.net");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;

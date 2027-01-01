mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::dto::{ChapterListResponse, FilterData, FilterOption};
use crate::filters::{build_filters, selected_path};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lxmanga.org";
const PREF_BASE_URL: &str = "overrideBaseUrl";
const PREF_TITLE: &str = "Tên miền tự chọn";
const PREF_DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";
const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";
const FALLBACK_PATH: &str = "/moi-cap-nhat";
const DETAIL_LABELS: [&str; 3] = ["Danh mục", "Thể loại", "Quốc gia"];

pub struct LxMangaOrg {
    info: SourceInfo,
    net: Net,
    base: Mutex<Option<String>>,
    filter_data: Mutex<Option<FilterData>>,
}

impl LxMangaOrg {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 2_252_098_186_268_656_747,
                name: "LxManga.org (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("LxManga.org (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            base: Mutex::new(None),
            filter_data: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.base
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_else(|| BASE_URL.to_owned())
    }

    fn home_url(&self) -> String {
        Url::parse(&self.base_url()).map_or_else(|_| self.base_url(), |url| url.to_string())
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn cached_filter_data(&self) -> Option<FilterData> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    async fn filter_data(&self) -> Result<FilterData, SourceError> {
        if let Some(cached) = self.cached_filter_data() {
            return Ok(cached);
        }
        let data = FilterData {
            classifications: self.fetch_classifications().await?,
            genres: self
                .fetch_sitemap_options("/genre-sitemap.xml", "/genre/")
                .await?,
            doujinshi: self
                .fetch_sitemap_options("/doujinshi-sitemap.xml", "/doujinshi/")
                .await?,
            authors: self.fetch_directory_page("/tac-gia", "/artist/").await?,
        };
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(data)
    }

    async fn fetch_classifications(&self) -> Result<Vec<FilterOption>, SourceError> {
        let (doc, base) = self.get_doc(self.home_url()).await?;
        let mut options: Vec<FilterOption> = Vec::new();
        for element in doc.select(&parse_selector("a[href]")?) {
            let href = element.attr("href").unwrap_or_default();
            let Ok(url) = base.join(href.trim()) else {
                continue;
            };
            let mut path = url.path().to_owned();
            if let Some(query) = url.query() {
                path.push('?');
                path.push_str(query);
            }
            let classification = matches!(
                path.as_str(),
                "/moi-cap-nhat" | "/truyen-tranh-hot" | "/da-hoan-thanh"
            ) || path.starts_with("/moi-cap-nhat?sort=")
                || path.starts_with("/category/");
            let name = jsoup_text(element);
            if classification
                && !name.is_empty()
                && !options.iter().any(|option| option.path == path)
            {
                options.push(FilterOption { name, path });
            }
        }
        Ok(options)
    }

    async fn fetch_sitemap_options(
        &self,
        sitemap_path: &str,
        option_path: &str,
    ) -> Result<Vec<FilterOption>, SourceError> {
        let (doc, _) = self
            .get_doc(format!("{}{sitemap_path}", self.base_url()))
            .await?;
        let mut options: Vec<FilterOption> = Vec::new();
        for element in doc.select(&parse_selector("loc")?) {
            let text = element.text().collect::<String>();
            let Ok(url) = Url::parse(text.trim()) else {
                continue;
            };
            if !url.path().starts_with(option_path) {
                continue;
            }
            let Some(last) = url.path_segments().and_then(|segments| {
                let segments: Vec<&str> = segments.filter(|segment| !segment.is_empty()).collect();
                segments.last().copied()
            }) else {
                continue;
            };
            let name = titlecase(&last.replace('-', " "));
            if options.iter().any(|option| option.path == url.path()) {
                continue;
            }
            options.push(FilterOption {
                name,
                path: url.path().to_owned(),
            });
        }
        Ok(options)
    }

    async fn fetch_directory_page(
        &self,
        directory_path: &str,
        option_path: &str,
    ) -> Result<Vec<FilterOption>, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{}{directory_path}", self.base_url()))
            .await?;
        parse_directory_options(&doc, &base, option_path)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn paged_url(url: &str, page: i32) -> Result<String, SourceError> {
        let parsed = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        if page <= 1 {
            return Ok(parsed.to_string());
        }
        let mut parsed = parsed;
        let trimmed = parsed.path().trim_end_matches('/').to_owned();
        parsed.set_path(&format!("{trimmed}/page/{page}"));
        Ok(parsed.to_string())
    }

    fn search_url(&self, query: &str) -> Result<String, SourceError> {
        let mut url =
            Url::parse(&self.base_url()).map_err(|error| SourceError::Other(error.to_string()))?;
        url.set_query(Some(&format!("s={}", encode_query_value(query))));
        Ok(url.to_string())
    }

    async fn manga_page(&self, url: String, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(Self::paged_url(&url, page)?).await?;
        parse_manga_page(&doc, &base, page)
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base =
            Url::parse(&self.base_url()).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        let manga_path = match segments.as_slice() {
            [only] if is_manga_page(only) => url.path().to_owned(),
            [dir, file] if is_manga_page(file) => format!("/{dir}.html"),
            _ => return Ok(None),
        };
        let manga = SManga {
            url: manga_path,
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }

    async fn chapter_list(&self, request: Request) -> Result<Vec<SChapter>, SourceError> {
        let response = self.net.send(request).await?.success()?;
        let parsed: ChapterListResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid chapter list JSON: {error}")))?;
        let pattern =
            Regex::new(r"(?i)(?:^|\s)(?:c|chap(?:ter)?|chương|chuong)\s*([0-9]+(?:\.[0-9]+)?)\b")
                .map_err(|e| SourceError::Other(e.to_string()))?;
        Ok(parsed
            .data
            .chapters
            .iter()
            .map(|chapter| {
                let parsed_num = pattern
                    .captures(&chapter.title)
                    .and_then(|c| c.get(1)?.as_str().parse::<f64>().ok());
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter.chapter_number is f32"
                )]
                let chapter_number = parsed_num.map_or(-1.0, |v| v as f32);
                SChapter {
                    chapter_number,
                    number: parsed_num.map(ext_common::metadata::chapter_number_string),
                    name: chapter.title.clone(),
                    url: strip_domain(&chapter.link),
                    ..SChapter::default()
                }
            })
            .collect())
    }
}

fn chapter_request(
    doc: &Html,
    base: &str,
    manga_url: &str,
) -> Result<Option<Request>, SourceError> {
    let post_id = doc
        .select(&parse_selector("meta[name=post-id]")?)
        .next()
        .map(|element| element.attr("content").unwrap_or_default().to_owned())
        .or_else(|| post_id_from_script(doc));
    let Some(manga_id) = post_id else {
        return Ok(None);
    };
    let Some(nonce) = doc
        .select(&parse_selector("#chapters_list_nonce")?)
        .next()
        .and_then(|element| element.attr("value"))
    else {
        return Ok(None);
    };
    let body = form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("action", "baka_ajax"),
            ("type", "get_chapters_list"),
            ("id", &manga_id),
            ("chap", "0"),
            ("chapters_list_nonce", nonce),
        ])
        .finish();
    Ok(Some(
        Request::post(format!("{base}/wp-admin/admin-ajax.php"), body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Referer", format!("{base}{manga_url}"))
            .header("X-Requested-With", "XMLHttpRequest"),
    ))
}

fn post_id_from_script(doc: &Html) -> Option<String> {
    let regex = Regex::new(r#"post_id["']?\s*:\s*["'](\d+)["']"#).ok()?;
    let scripts = parse_selector("script").ok()?;
    doc.select(&scripts)
        .map(|script| script.text().collect::<String>())
        .find_map(|data| {
            regex
                .captures(&data)
                .and_then(|captures| captures.get(1))
                .map(|id| id.as_str().to_owned())
        })
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn titlecase(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn strip_domain(raw: &str) -> String {
    let path = Url::parse(BASE_URL).map_or_else(
        |_| raw.to_owned(),
        |base| {
            base.host_str()
                .and_then(|host| raw.split_once(host).map(|(_, rest)| rest.to_owned()))
                .unwrap_or_else(|| raw.to_owned())
        },
    );
    percent_decode(&path)
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && let Some(hex) = bytes.get(index + 1..index + 3)
            && let Ok(text) = std::str::from_utf8(hex)
            && let Ok(byte) = u8::from_str_radix(text, 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_directory_options(
    doc: &Html,
    base: &Url,
    option_path: &str,
) -> Result<Vec<FilterOption>, SourceError> {
    let selector = parse_selector(&format!(
        "div.channel-item__name_details a[href*=\"{option_path}\"]"
    ))?;
    let mut options: Vec<FilterOption> = Vec::new();
    for element in doc.select(&selector) {
        let name = jsoup_text(element);
        if name.is_empty() {
            continue;
        }
        let Ok(url) = element
            .attr("href")
            .and_then(|href| base.join(href.trim()).ok())
            .ok_or_else(|| SourceError::Other("invalid directory link".to_owned()))
        else {
            continue;
        };
        let path = url.path().to_owned();
        if options.iter().any(|option| option.path == path) {
            continue;
        }
        options.push(FilterOption { name, path });
    }
    Ok(options)
}

fn manga_from_element(title_element: ElementRef<'_>, base: &Url) -> SManga {
    let card = title_element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find(|element| element.value().classes().any(|class| class == "card"));
    let thumbnail = card.and_then(|card| {
        parse_selector("a.comic-tmb img.card-img-top")
            .ok()
            .and_then(|selector| card.select(&selector).next())
    });
    let thumbnail_url = thumbnail.and_then(|image| {
        let data_src = abs_url(base, image, "data-src");
        if !data_src.is_empty() {
            return Some(data_src);
        }
        let src = abs_url(base, image, "src");
        (!src.is_empty()).then_some(src)
    });
    SManga {
        title: Some(jsoup_text(title_element)),
        url: strip_domain(&abs_url(base, title_element, "href")),
        thumbnail_url,
        ..SManga::default()
    }
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve(base, value),
        _ => String::new(),
    }
}

fn resolve(base: &Url, relative: &str) -> String {
    if let Ok(url) = Url::parse(relative)
        && matches!(url.scheme(), "http" | "https")
    {
        return relative.to_owned();
    }
    let origin = format!(
        "{}://{}{}",
        base.scheme(),
        base.host_str().unwrap_or_default(),
        base.port()
            .map_or_else(String::new, |port| format!(":{port}"))
    );
    if let Some(rest) = relative.strip_prefix("//") {
        return format!("{}://{rest}", base.scheme());
    }
    if relative.starts_with('#') || relative.starts_with('?') {
        return format!(
            "{}{relative}",
            base.as_str().split(['#', '?']).next().unwrap_or_default()
        );
    }
    if relative.starts_with('/') {
        return format!("{origin}{relative}");
    }
    let path = base.path();
    let directory = path.rfind('/').map_or("/", |index| &path[..=index]);
    format!("{origin}{directory}{relative}")
}

fn parse_manga_page(doc: &Html, base: &Url, page: i32) -> Result<MangasPage, SourceError> {
    let links = parse_selector("a.comic-link[href$=\".html\"]")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for element in doc.select(&links) {
        let manga = manga_from_element(element, base);
        if mangas.iter().any(|known| known.url == manga.url) {
            continue;
        }
        mangas.push(manga);
    }
    let next = parse_selector(&format!("a.page-link[data-page=\"{}\"]", page + 1))?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn detail_links<'a>(doc: &'a Html, label: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let items = parse_selector("div.comic-details__item")?;
    let Some(item) = doc.select(&items).find(|item| {
        item.children()
            .filter_map(ElementRef::wrap)
            .find(|child| {
                child
                    .value()
                    .classes()
                    .any(|class| class == "comic-details__label")
            })
            .is_some_and(|child| jsoup_text(child) == label)
    }) else {
        return Ok(Vec::new());
    };
    let Some(links) = item.children().filter_map(ElementRef::wrap).find(|child| {
        child
            .value()
            .classes()
            .any(|class| class == "comic-details__item_links")
    }) else {
        return Ok(Vec::new());
    };
    Ok(links.select(&parse_selector("a")?).collect())
}

fn rating(doc: &Html) -> Result<Option<ext_common::api::MangaRating>, SourceError> {
    let legend = doc
        .select(&parse_selector(".kksr-legend")?)
        .next()
        .map_or_default(jsoup_text);
    let pattern =
        Regex::new(r"([0-9]+(?:[.,][0-9]+)?)\s*/\s*5\s*-\s*\(\s*([0-9.,]+)\s*bình chọn\)")
            .map_err(|e| SourceError::Other(e.to_string()))?;
    Ok(pattern.captures(&legend).and_then(|c| {
        let score = c.get(1)?.as_str().replace(',', ".").parse::<f64>().ok()?;
        let votes = i32::try_from(parse_count(c.get(2)?.as_str())?).ok()?;
        if score > 0.0 && votes > 0 {
            ext_common::metadata::rating_from_scale(score, 5.0, Some(votes))
        } else {
            None
        }
    }))
}
fn follow_count(doc: &Html, label: &str) -> Result<Option<i64>, SourceError> {
    let count = parse_selector("p.h5")?;
    Ok(doc
        .select(&parse_selector("p.small.text-muted.mb-0")?)
        .find(|e| jsoup_text(*e) == label)
        .and_then(|e| e.parent())
        .and_then(ElementRef::wrap)
        .and_then(|e| e.select(&count).next())
        .and_then(|e| jsoup_text(e).parse().ok()))
}
fn alternative_titles(doc: &Html, title: &str) -> Result<Vec<String>, SourceError> {
    let raw = doc
        .select(&parse_selector(".comic-title-container p.text-muted")?)
        .next()
        .map_or_default(jsoup_text);
    let mut alt_titles = Vec::new();
    for t in raw.split(',').map(str::trim) {
        if !t.is_empty()
            && t.to_lowercase() != title.to_lowercase()
            && !alt_titles.iter().any(|s| s == t)
        {
            alt_titles.push(t.to_owned());
        }
    }
    Ok(alt_titles)
}

fn parse_description(doc: &Html) -> Result<Option<String>, SourceError> {
    let p_sel = parse_selector("p")?;
    let paragraphs: Vec<String> = doc
        .select(&parse_selector("h2.fs-4")?)
        .find(|h| jsoup_text(*h).contains("Nội Dung Chính"))
        .and_then(|h| h.parent().and_then(scraper::ElementRef::wrap))
        .map_or_else(Vec::new, |parent| {
            parent
                .select(&p_sel)
                .map(jsoup_text)
                .filter(|t| !t.is_empty())
                .collect()
        });
    if paragraphs.is_empty() {
        Ok(None)
    } else {
        let mut builder = ext_common::markdown::MarkdownDescription::default();
        builder.description_text(&paragraphs.join("\n\n"));
        Ok(builder.build())
    }
}

fn parse_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let mut metadata: Vec<String> = Vec::new();
    for label in DETAIL_LABELS {
        for link in detail_links(doc, label)? {
            let text = jsoup_text(link);
            if !metadata.contains(&text) {
                metadata.push(text);
            }
        }
    }
    let status_text = doc
        .select(&parse_selector("h5")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let title = doc
        .select(&parse_selector("h1.comic-title")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("Missing title".to_owned()))?;
    let author: String = detail_links(doc, "Tác giả")?
        .into_iter()
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let country = detail_links(doc, "Quốc gia")?
        .into_iter()
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let alt_titles = alternative_titles(doc, &title)?;
    let thumbnail_url = doc
        .select(&parse_selector("img.img-thumbnail[alt]")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let status = if status_text.contains("đã hoàn thành") {
        2
    } else {
        i32::from(status_text.contains("đang tiến hành"))
    };
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        alt_titles,
        genres: metadata,
        original_language: match country.as_str() {
            "Nhật Bản" => Some("ja"),
            "Hàn Quốc" => Some("ko"),
            "Trung Quốc" => Some("zh"),
            "Việt Nam" => Some("vi"),
            _ => None,
        }
        .map(str::to_owned),
        content_rating: Some(ext_common::api::ContentRating::Adults),
        rating: rating(doc)?,
        stats: ext_common::api::MangaStats {
            views: doc
                .select(&parse_selector(
                    "div.fw-semibold.d-flex.align-items-center",
                )?)
                .map(jsoup_text)
                .find(|s| s.contains("lượt xem"))
                .and_then(|s| parse_count(&s)),
            followers: follow_count(doc, "Theo dõi")?,
            likes: None,
        },
        extra_info: [
            ("Quốc gia", Some(country)),
            (
                "Số chương",
                follow_count(doc, "Chương")?.map(|n| n.to_string()),
            ),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.to_owned(),
                value: value.filter(|v| !v.is_empty())?,
            })
        })
        .collect(),
        author: (!author.is_empty()).then_some(author),
        genre: None,
        description: parse_description(doc)?,
        thumbnail_url,
        status,
        ..SManga::default()
    })
}

#[async_trait]
impl Source for LxMangaOrg {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.cached_filter_data().map_or_else(
            || {
                vec![Filter::Header {
                    name: FILTER_FETCH_HINT.to_owned(),
                }]
            },
            |data| build_filters(&data),
        ))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let current = self.base_url();
        Ok(vec![Preference::EditTextPreference {
            key: Some(PREF_BASE_URL.to_owned()),
            title: Some(PREF_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some(PREF_TITLE.to_owned()),
            dialog_message: Some(PREF_DIALOG_MESSAGE.to_owned()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base.lock()
        {
            *guard = Some(custom_base_url(&text));
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_page(format!("{}/truyen-tranh-hot", self.base_url()), page)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_page(format!("{}/moi-cap-nhat", self.base_url()), page)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            return self.manga_page(self.search_url(query)?, page).await;
        }
        let data = self.filter_data().await?;
        let path = selected_path(&data, filters).unwrap_or_else(|| FALLBACK_PATH.to_owned());
        self.manga_page(format!("{}{path}", self.base_url()), page)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut updated, request) = {
            let (doc, base) = self
                .get_doc(format!("{}{}", self.base_url(), manga.url))
                .await?;
            let updated = parse_details(&doc, &base, &manga)?;
            let request = if fetch_chapters {
                chapter_request(&doc, &self.base_url(), &manga.url)?
            } else {
                None
            };
            (updated, request)
        };
        let chapters = match request {
            Some(request) => self.chapter_list(request).await?,
            None => chapters,
        };
        updated.initialized = true;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{}{}", self.base_url(), chapter.url))
            .await?;
        let images = parse_selector("img[alt^=\"Trang truyện\"]")?;
        Ok(doc
            .select(&images)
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
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

fn is_manga_page(segment: &str) -> bool {
    segment.to_lowercase().ends_with(".html")
}

fn custom_base_url(text: &str) -> String {
    let value = text.trim();
    if value.is_empty() {
        return BASE_URL.to_owned();
    }
    let Ok(url) = Url::parse(value) else {
        return BASE_URL.to_owned();
    };
    if !matches!(url.scheme(), "http" | "https") {
        return BASE_URL.to_owned();
    }
    let default_port = if url.scheme() == "https" { 443 } else { 80 };
    match (url.host_str(), url.port()) {
        (Some(host), Some(port)) if port != default_port => {
            format!("{}://{host}:{port}", url.scheme())
        }
        (Some(host), _) => format!("{}://{host}", url.scheme()),
        _ => BASE_URL.to_owned(),
    }
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paged_urls_append_the_page_after_the_path() {
        assert_eq!(
            LxMangaOrg::paged_url("https://lxmanga.org/truyen-tranh-hot", 1).unwrap(),
            "https://lxmanga.org/truyen-tranh-hot"
        );
        assert_eq!(
            LxMangaOrg::paged_url("https://lxmanga.org/truyen-tranh-hot/", 2).unwrap(),
            "https://lxmanga.org/truyen-tranh-hot/page/2"
        );
        assert_eq!(
            LxMangaOrg::paged_url("https://lxmanga.org/?s=love", 2).unwrap(),
            "https://lxmanga.org/page/2?s=love"
        );
    }

    #[test]
    fn search_urls_put_the_query_at_the_root() {
        let source = LxMangaOrg::new("vi", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.search_url("love").unwrap(),
            "https://lxmanga.org/?s=love"
        );
        assert_eq!(
            source.search_url("two words").unwrap(),
            "https://lxmanga.org/?s=two%20words"
        );
    }

    #[test]
    fn domains_are_stripped_from_absolute_links() {
        assert_eq!(
            strip_domain("https://lxmanga.org/some-manga.html"),
            "/some-manga.html"
        );
        assert_eq!(strip_domain("/already/relative"), "/already/relative");
    }

    #[test]
    fn escaped_paths_are_decoded_like_java_uris() {
        assert_eq!(
            strip_domain("https://lxmanga.org/%e4%b8%ad.html"),
            "/中.html"
        );
        assert_eq!(percent_decode("plain%20text"), "plain text");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[test]
    fn post_ids_are_read_from_inline_config_scripts() {
        let doc = Html::parse_document(
            r#"<script>var ezar_config = {"nonce":"a","post_id":"98506","x":1};</script>"#,
        );
        assert_eq!(post_id_from_script(&doc).as_deref(), Some("98506"));
        let plain = Html::parse_document("<script>var x = 1;</script>");
        assert_eq!(post_id_from_script(&plain), None);
    }

    #[test]
    fn titles_are_capitalized_like_kotlin_titlecase() {
        assert_eq!(titlecase("khong ro"), "Khong ro");
        assert_eq!(titlecase(""), "");
    }
}

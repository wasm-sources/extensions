#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hangtruyen.online";
const SITE_HOST: &str = "hangtruyen.online";
const SOURCE_ID: i64 = 2_658_264_403_201_402_304;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORTS: [(&str, &str); 6] = [
    ("Lượt xem giảm dần", "view_desc"),
    ("Lượt xem tăng dần", "view_asc"),
    ("Ngày cập nhật giảm dần", "udpated_at_date_desc"),
    ("Ngày cập nhật tăng dần", "udpated_at_date_asc"),
    ("Ngày đăng giảm dần", "created_at_date_desc"),
    ("Ngày đăng tăng dần", "created_at_date_asc"),
];

static RELATIVE_DATE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+").ok());
static WATERMARK_IMAGE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)/[^/]*truyen[^/]*\.webp?$").ok());

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaDetailDto {
    title: String,
    overview: Option<String>,
    poster_path: Option<String>,
    author: Option<String>,
    #[serde(default)]
    genres: Vec<MangaGenre>,
}

#[derive(Deserialize)]
struct MangaGenre {
    name: String,
}

#[derive(Deserialize)]
struct ChapterDetailDto {
    #[serde(default)]
    pages: Vec<ChapterPage>,
}

#[derive(Deserialize)]
struct ChapterPage {
    #[serde(rename = "page")]
    index: i32,
    url: String,
}

struct FilterOptions {
    categories: Vec<String>,
    genres: Vec<String>,
}

pub struct HangTruyenOnline {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn el_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn attr_non_empty<'a>(element: ElementRef<'a>, name: &str) -> Option<&'a str> {
    element
        .attr(name)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    let raw = attr_non_empty(element, attr)?;
    base.join(raw).ok().map(String::from)
}

fn path_without_domain(raw: &str) -> String {
    Url::parse(raw).map_or_else(
        |_| raw.to_owned(),
        |url| {
            let mut out = url.path().to_owned();
            if let Some(query) = url.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = url.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn without_domain(base: &Url, element: ElementRef<'_>) -> String {
    abs_url(base, element, "href")
        .map_or_else(String::new, |resolved| path_without_domain(&resolved))
}

fn image_url(element: ElementRef<'_>) -> Option<String> {
    attr_non_empty(element, "data-src")
        .or_else(|| attr_non_empty(element, "data-original"))
        .or_else(|| {
            attr_non_empty(element, "src")
                .filter(|value| !value.contains("pre-load") && !value.starts_with("data:"))
        })
        .map(str::to_owned)
}

fn is_watermark(url: &str) -> bool {
    WATERMARK_IMAGE.as_ref().is_some_and(|re| re.is_match(url))
}

fn extract_json<T: DeserializeOwned>(doc: &Html, variable: &str) -> Option<T> {
    let script_sel = selector("script:not([src])").ok()?;
    let marker = format!("{variable} = {{");
    let script = doc
        .select(&script_sel)
        .map(|el| el.text().collect::<String>())
        .find(|text| text.contains(&marker))?;
    let start = script.find('{')?;
    let json = match script[start..].find("};") {
        Some(offset) => &script[start..=start + offset],
        None => script[start..].trim().trim_end_matches(';'),
    };
    serde_json::from_str(json).ok()
}

fn parse_card(card: ElementRef<'_>, base: &Url) -> Result<Option<SManga>, SourceError> {
    let primary_sel = selector(r#".m-name a[href*="/truyen-tranh/"]"#)?;
    let fallback_sel = selector(r#"a[href*="/truyen-tranh/"]"#)?;
    let img_sel = selector("img")?;
    let Some(link) = card
        .select(&primary_sel)
        .next()
        .or_else(|| card.select(&fallback_sel).next())
    else {
        return Ok(None);
    };
    Ok(Some(SManga {
        url: without_domain(base, link),
        title: Some(el_text(link)),
        thumbnail_url: card.select(&img_sel).next().and_then(image_url),
        ..SManga::default()
    }))
}

fn parse_status(raw: Option<&str>) -> i32 {
    let Some(text) = raw.map(str::to_lowercase) else {
        return 0;
    };
    if text.contains("đang tiến hành") {
        1
    } else if text.contains("hoàn thành") {
        2
    } else if text.contains("tạm ngưng") || text.contains("ngừng") {
        6
    } else {
        0
    }
}

fn parse_manga_details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
    let h1_sel = selector("h1.title-detail")?;
    let author_sel = selector(".info-group .author p")?;
    let tag_sel = selector(".m-tags a")?;
    let desc_sel = selector(".sort-des .line-clamp")?;
    let cover_sel = selector(".col-image img")?;
    let status_sel = selector(".info-group .status p")?;

    let detail = extract_json::<MangaDetailDto>(doc, "window.mangaDetail");
    let title = detail
        .as_ref()
        .map(|d| d.title.clone())
        .or_else(|| doc.select(&h1_sel).next().map(el_text))
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let author = detail
        .as_ref()
        .and_then(|d| d.author.as_deref())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            doc.select(&author_sel)
                .next()
                .map(el_text)
                .filter(|value| !value.is_empty())
        });
    let genre = detail
        .as_ref()
        .map(|d| {
            d.genres
                .iter()
                .map(|g| g.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|value| !value.is_empty())
        .or_else(|| {
            let joined = doc
                .select(&tag_sel)
                .map(el_text)
                .collect::<Vec<_>>()
                .join(", ");
            (!joined.is_empty()).then_some(joined)
        });
    let description = detail
        .as_ref()
        .and_then(|d| d.overview.as_deref())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            doc.select(&desc_sel)
                .next()
                .map(el_text)
                .filter(|value| !value.is_empty())
        });
    let thumbnail_url = detail
        .and_then(|d| d.poster_path)
        .or_else(|| doc.select(&cover_sel).next().and_then(image_url));
    let status_text = doc.select(&status_sel).next().map(el_text);

    Ok(SManga {
        url: path_without_domain(&manga.url),
        title: Some(title),
        author,
        genre,
        description,
        thumbnail_url,
        status: parse_status(status_text.as_deref()),
        initialized: true,
        ..SManga::default()
    })
}

fn parse_relative_date(value: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = value.filter(|text| !text.trim().is_empty()) else {
        return 0;
    };
    let Some(amount) = RELATIVE_DATE
        .as_ref()
        .and_then(|re| re.find(text))
        .and_then(|matched| matched.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let duration_ms = if text.contains("giây") {
        amount * 1_000
    } else if text.contains("phút") {
        amount * 60_000
    } else if text.contains("giờ") {
        amount * 3_600_000
    } else if text.contains("ngày") {
        amount * 86_400_000
    } else if text.contains("tuần") {
        amount * 7 * 86_400_000
    } else if text.contains("tháng") {
        amount * 30 * 86_400_000
    } else if text.contains("năm") {
        amount * 365 * 86_400_000
    } else {
        return 0;
    };
    now_ms - duration_ms
}

fn parse_chapter_list(doc: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = selector(".l-chapter")?;
    let link_sel = selector("a.ll-chap[href]")?;
    let update_sel = selector(".ll-update")?;
    let mut chapters = Vec::new();
    for element in doc.select(&row_sel) {
        let Some(link) = element.select(&link_sel).next() else {
            continue;
        };
        let name = attr_non_empty(link, "title").map_or_else(|| el_text(link), str::to_owned);
        let updated = element.select(&update_sel).next().map(el_text);
        chapters.push(SChapter {
            url: without_domain(base, link),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_relative_date(updated.as_deref(), now_ms),
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn parse_filter_options(doc: &Html) -> Result<FilterOptions, SourceError> {
    let cat_sel = selector(".list-cats .form-check input[value]")?;
    let genre_sel = selector(".list-genres .tag-item[data-value]")?;
    let mut categories = Vec::new();
    for input in doc.select(&cat_sel) {
        let Some(id) = attr_non_empty(input, "value") else {
            continue;
        };
        let Some(input_id) = attr_non_empty(input, "id") else {
            continue;
        };
        let label_sel = selector(&format!("label[for={input_id}]"))?;
        let has_label = doc
            .select(&label_sel)
            .next()
            .is_some_and(|label| !el_text(label).is_empty());
        if has_label {
            categories.push(id.to_owned());
        }
    }
    let mut genres = Vec::new();
    let mut seen = HashSet::new();
    for element in doc.select(&genre_sel) {
        let Some(id) = attr_non_empty(element, "data-value") else {
            continue;
        };
        let name = el_text(element);
        if !name.trim_start_matches('#').trim().is_empty() && seen.insert(id.to_owned()) {
            genres.push(id.to_owned());
        }
    }
    Ok(FilterOptions { categories, genres })
}

fn selected_group_ids(filters: &[FilterChange], position: i32, options: &[String]) -> String {
    let mut selected = Vec::new();
    for change in filters {
        if change.position != position {
            continue;
        }
        let Some(group) = &change.group_change else {
            continue;
        };
        if group.check_box_state == Some(true)
            && let Ok(index) = usize::try_from(group.position)
            && let Some(id) = options.get(index)
        {
            selected.push(id.as_str());
        }
    }
    selected.join(",")
}

impl HangTruyenOnline {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HangTruyenOnline".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HangTruyenOnline ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let effective = if response.url.is_empty() {
            url
        } else {
            response.url.as_str()
        };
        let base = Url::parse(effective)
            .or_else(|_| Url::parse(BASE_URL))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn search_request(
        &self,
        page: i32,
        params: &[(&str, &str)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/tim-kiem"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            for (key, value) in params {
                pairs.append_pair(key, value);
            }
        }
        let (doc, base) = self.get_doc(url.as_str()).await?;
        let post_sel = selector(".m-post")?;
        let mut mangas = Vec::new();
        for card in doc.select(&post_sel) {
            if let Some(manga) = parse_card(card, &base)? {
                mangas.push(manga);
            }
        }
        let pag_sel = selector(".pagination")?;
        let count_page = doc
            .select(&pag_sel)
            .next()
            .and_then(|el| attr_non_empty(el, "data-count-page"))
            .and_then(|value| value.parse::<i32>().ok());
        let has_next_page = if let Some(total) = count_page {
            page < total
        } else {
            let next_sel = selector(&format!(r#".pagination a[href*="page={}"]"#, page + 1))?;
            doc.select(&next_sel).next().is_some()
        };
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(SITE_HOST) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("truyen-tranh") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let manga_url = if segments
            .get(2)
            .is_some_and(|segment| segment.starts_with("chapter-"))
        {
            format!("{BASE_URL}/truyen-tranh/{slug}")
        } else {
            url.as_str().to_owned()
        };
        let (doc, _) = self.get_doc(&manga_url).await?;
        let stub = SManga {
            url: format!("/truyen-tranh/{slug}"),
            ..SManga::default()
        };
        parse_manga_details(&doc, &stub).map(Some)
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

#[async_trait]
impl Source for HangTruyenOnline {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sắp xếp".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_request(page, &[("orderBy", "view_desc"), ("sort", "view_desc")])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_request(
            page,
            &[
                ("orderBy", "udpated_at_date_desc"),
                ("sort", "udpated_at_date_desc"),
            ],
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
            && let Some(manga) = self.manga_by_url(&parsed).await?
        {
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }

        let mut sort = SORTS[0].1;
        let mut needs_groups = false;
        for change in filters {
            match change.position {
                0 | 1 => {
                    if change.group_change.is_none() {
                        return Err(SourceError::Other(format!(
                            "Expected group change at position {}",
                            change.position
                        )));
                    }
                    needs_groups = true;
                }
                2 => {
                    if let Some((_, value)) = change
                        .select_state
                        .and_then(|idx| usize::try_from(idx).ok())
                        .and_then(|idx| SORTS.get(idx))
                    {
                        sort = value;
                    }
                }
                _ => {}
            }
        }

        let (category_ids, genre_ids) = if needs_groups {
            let (doc, _) = self.get_doc(&format!("{BASE_URL}/tim-kiem")).await?;
            let options = parse_filter_options(&doc)?;
            (
                selected_group_ids(filters, 0, &options.categories),
                selected_group_ids(filters, 1, &options.genres),
            )
        } else {
            (String::new(), String::new())
        };

        let mut params: Vec<(&str, &str)> = Vec::new();
        if !query.trim().is_empty() {
            params.push(("keyword", query));
        }
        if !category_ids.is_empty() {
            params.push(("categoryIds", &category_ids));
        }
        if !genre_ids.is_empty() {
            params.push(("genreIds", &genre_ids));
        }
        params.push(("orderBy", sort));
        params.push(("sort", sort));
        self.search_request(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let page_url = Self::manga_url(&manga);
        let (doc, base) = self.get_doc(&page_url).await?;
        let manga = if fetch_details {
            parse_manga_details(&doc, &manga)?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            parse_chapter_list(&doc, &base, (self.now)())?
        } else {
            chapters
        };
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let (doc, _) = self.get_doc(&chapter_url).await?;
        if let Some(mut detail) = extract_json::<ChapterDetailDto>(&doc, "window.chapterDetail")
            && !detail.pages.is_empty()
        {
            detail.pages.sort_by_key(|page| page.index);
            return Ok(detail
                .pages
                .into_iter()
                .filter(|page| !is_watermark(&page.url))
                .enumerate()
                .map(|(index, page)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(page.url),
                    music_key: None,
                })
                .collect());
        }
        let img_sel = selector("img.reading-img")?;
        Ok(doc
            .select(&img_sel)
            .filter_map(image_url)
            .filter(|url| !is_watermark(url))
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

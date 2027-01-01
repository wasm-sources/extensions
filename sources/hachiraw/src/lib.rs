#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hachiraw.net";
const SOURCE_ID: i64 = 8_574_043_921_162_024_664;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("最新", "lastest"),
    ("A-Z", "name"),
    ("最も多くのビュー", "views"),
];

const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("すべて", ""),
    ("アクション", "action"),
    ("メカ", "mecha"),
    ("オルタナティブワールド", "alternative-world"),
    ("神秘", "mystery"),
    ("アダルト", "adult"),
    ("ワンショット", "one-shot"),
    ("アニメ", "anime"),
    ("心理的", "psychological"),
    ("コメディ", "comedy"),
    ("ロマンス", "romance"),
    ("漫画", "comic"),
    ("学校生活", "school-life"),
    ("同人誌", "doujinshi"),
    ("SF", "sci-fi"),
    ("ドラマ", "drama"),
    ("青年", "seinen"),
    ("エッチ", "Ecchi"),
    ("少女", "Shoujo"),
    ("ファンタジー", "Fantasy"),
    ("少女愛", "shojou-ai"),
    ("ジェンダーベンダー", "Gender-Bender"),
    ("少年", "Shounen"),
    ("ハーレム", "Harem"),
    ("少年愛", "shounen-ai"),
    ("歴史的", "historical"),
    ("人生のひとこま", "slice-of-life"),
    ("ホラー", "Horror"),
    ("汚い", "Smut"),
    ("じょうせい", "Josei"),
    ("スポーツ", "Sports"),
    ("ライブアクション", "live-action"),
    ("超自然的な", "supernatural"),
    ("マンファ", "Manhua"),
    ("悲劇", "Tragedy"),
    ("医学", "Medical"),
    ("冒険", "Adventure"),
    ("武道", "Martial-art"),
    ("やおい", "Yaoi"),
    ("成熟した", "Mature"),
    ("異世界", "Isekai"),
    ("魔法", "Magic"),
    ("ロリコン", "Lolicon"),
    ("ワンショット", "Oneshot"),
    ("該当なし", "N-A"),
    ("食べ物", "Food"),
    ("ゲーム", "Game"),
    ("戦争", "War"),
    ("エルフ", "Elves"),
    ("武道", "martial-arts"),
    ("少女愛", "shoujo-ai"),
    ("更新中", "updating"),
    ("百合", "yuri"),
    ("ショタコン", "shotacon"),
    ("SMARTOON", "SMARTOON"),
];

pub struct Hachiraw {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn collapse_ws(text: &str) -> String {
    text.split([' ', '\t', '\n', '\r', '\x0c'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn el_text(element: ElementRef<'_>) -> String {
    collapse_ws(&element.text().collect::<String>())
}

fn own_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in element.children() {
        if let Node::Text(text) = child.value() {
            raw.push_str(text);
        }
    }
    collapse_ws(&raw)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    let raw = element.attr(attr)?.trim();
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok().map(String::from)
}

fn without_domain(raw: &str) -> String {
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

fn fix_cover_url(url: &str) -> String {
    url.replace(
        "https://i0.wp.com/cdn.kumaraw.com/",
        "https://cdn.hachiraw.net/",
    )
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%-d-%-m-%Y") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn parse_search_page(html: &str, base: &Url) -> Result<MangasPage, SourceError> {
    let document = Html::parse_document(html);
    let card_sel = selector("div.ng-scope > div.top-15")?;
    let link_sel = selector("a.ng-binding.SeriesName")?;
    let img_sel = selector("img.img-fluid")?;
    let page_sel = selector("ul.pagination li")?;

    let mut mangas = Vec::new();
    for card in document.select(&card_sel) {
        let link = card
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let url = without_domain(link.attr("href").unwrap_or_default());
        let title = el_text(link);
        let thumbnail_url = card
            .select(&img_sel)
            .next()
            .and_then(|img| abs_url(base, img, "src"))
            .map(|url| fix_cover_url(&url));
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }

    let has_next_page = document
        .select(&page_sel)
        .any(|li| el_text(li).contains('→'));

    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let row_sel = selector("div.BoxBody > div.row")?;
    let h1_sel = selector("h1")?;
    let li_sel = selector("li.list-group-item")?;
    let a_sel = selector("a")?;
    let img_sel = selector("img.img-fluid")?;
    let mlabel_sel = selector("span.mlabel")?;
    let span_sel = selector("span")?;
    let content_sel = selector("div.Content")?;

    let row = document
        .select(&row_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga details row".to_owned()))?;
    let title = row
        .select(&h1_sel)
        .next()
        .map(el_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;

    let author = row
        .select(&li_sel)
        .find(|li| el_text(*li).contains("著者"))
        .map(own_text);

    let genre = row
        .select(&li_sel)
        .filter(|li| el_text(*li).contains("ジャンル"))
        .flat_map(|li| li.select(&a_sel))
        .map(el_text)
        .collect::<Vec<_>>()
        .join(", ");

    let thumbnail_url = row
        .select(&img_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src"))
        .map(|url| fix_cover_url(&url));

    let mut description = String::new();
    for li in row.select(&li_sel) {
        if li.select(&mlabel_sel).next().is_none() {
            continue;
        }
        let key_el = li
            .select(&span_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing label span".to_owned()))?;
        let key_full = el_text(key_el);
        let key = key_full.strip_suffix(':').unwrap_or(&key_full);
        let value = own_text(li);
        if key == "著者" || key == "ジャンル" || value.is_empty() || value == "-" {
            continue;
        }
        let _formatted = writeln!(description, "{key}: {value}");
    }

    let desc = row
        .select(&content_sel)
        .map(el_text)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !desc.is_empty() {
        description.push('\n');
        description.push_str(&desc);
    }

    Ok(SManga {
        url: String::new(),
        title: Some(title),
        thumbnail_url,
        author,
        description: Some(description.trim().to_owned()),
        genre: Some(genre),
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector("a.ChapterLink")?;
    let span_sel = selector("span")?;
    let date_sel = selector("span.float-right")?;

    let mut chapters = Vec::new();
    for element in document.select(&link_sel) {
        let name = element
            .select(&span_sel)
            .next()
            .map(el_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let date_upload = element
            .select(&date_sel)
            .next()
            .map_or(0, |el| parse_date(&el_text(el)));
        chapters.push(SChapter {
            url: without_domain(element.attr("href").unwrap_or_default()),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn build_search_url(
    page: i32,
    query: &str,
    sort_idx: usize,
    genre_idx: usize,
) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("cannot modify path segments".to_owned()))?;
        if query.is_empty() && genre_idx != 0 {
            segments.push("manga-list");
            if let Some((_, id)) = GENRE_OPTIONS.get(genre_idx) {
                segments.push(id);
            }
        } else {
            segments.push("list-manga");
        }
        if page > 1 {
            segments.push(&page.to_string());
        }
    }
    {
        let mut pairs = url.query_pairs_mut();
        if !query.is_empty() {
            pairs.append_pair("search", query);
        }
        if let Some((_, id)) = SORT_OPTIONS.get(sort_idx) {
            pairs.append_pair("order_by", id);
        }
    }
    Ok(url.into())
}

impl Hachiraw {
    #[must_use]
    pub fn new(lang: &str, net: Net, _clock: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hachiraw".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hachiraw ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url_for(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url_for(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn fetch_html(&self, url: &str) -> Result<(String, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        let final_url = Url::parse(&response.url)
            .or_else(|_| Url::parse(url))
            .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))?;
        let body = String::from_utf8_lossy(&response.body).into_owned();
        Ok((body, final_url))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn search_with_indices(
        &self,
        page: i32,
        query: &str,
        sort_idx: usize,
        genre_idx: usize,
    ) -> Result<MangasPage, SourceError> {
        let url = build_search_url(page, query, sort_idx, genre_idx)?;
        let (html, final_url) = self.fetch_html(&url).await?;
        parse_search_page(&html, &final_url)
    }
}

#[async_trait]
impl Source for Hachiraw {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "タイトルで検索する場合、ジャンルフィルターは無視されます".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Sort By".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 2,
            },
            Filter::Select {
                name: "Genres".to_owned(),
                values: GENRE_OPTIONS
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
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
        self.search_with_indices(page, "", 2, 0).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_with_indices(page, "", 0, 0).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut sort_idx = 2_usize;
        let mut genre_idx = 0_usize;
        for change in filters {
            if let Some(state) = change.select_state
                && let Ok(idx) = usize::try_from(state)
            {
                match change.position {
                    2 => sort_idx = idx,
                    3 => genre_idx = idx,
                    _ => {}
                }
            }
        }
        self.search_with_indices(page, query, sort_idx, genre_idx)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Self::manga_url_for(&manga);
        let (html, final_url) = self.fetch_html(&url).await?;
        let document = Html::parse_document(&html);
        let details = parse_details(&document, &final_url)?;
        let chapters = parse_chapters(&document)?;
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
        let manga_url = manga.map(Self::manga_url_for);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url_for(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::chapter_url_for(chapter);
        let (html, final_url) = self.fetch_html(&url).await?;
        let document = Html::parse_document(&html);
        let img_sel = selector("#TopPage img")?;
        let pages = document
            .select(&img_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: abs_url(&final_url, img, "src"),
                music_key: None,
            })
            .collect();
        Ok(pages)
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

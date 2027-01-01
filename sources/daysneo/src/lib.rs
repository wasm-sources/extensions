#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://daysneo.com";
const SOURCE_ID: i64 = 4_655_533_104_466_661_727;

const RANKING_OPTIONS: &[(&str, &str)] = &[
    ("累計", "all"),
    ("年間", "yearly"),
    ("月間", "monthly"),
    ("週間", "weekly"),
    ("新着", "new"),
    ("オススメ", "fuatured"),
];
const STATUS_OPTIONS: &[(&str, &str)] = &[("すべて", ""), ("連載中", "0"), ("完結済み", "1")];
const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("すべて", ""),
    ("ファンタジー", "1"),
    ("恋愛・ラブコメ", "2"),
    ("アクション", "3"),
    ("スポーツ", "4"),
    ("ヤンキー／喧嘩", "5"),
    ("ホラー", "6"),
    ("ミステリー／サスペンス", "7"),
    ("歴史", "8"),
    ("SF", "9"),
    ("ギャグ", "10"),
    ("エッセイコミック", "11"),
    ("ノンフィクション", "12"),
    ("職業もの", "13"),
    ("BL", "14"),
    ("百合", "16"),
    ("日常系", "17"),
    ("その他", "19"),
];
const THEME_OPTIONS: &[(&str, &str)] = &[
    ("HIKE UP", "46"),
    ("青年誌志望", "1"),
    ("女性誌志望", "2"),
    ("少年誌志望", "13"),
    ("少女漫画志望", "15"),
    ("漫画歴浅め", "3"),
    ("デビュー済み", "4"),
    ("平成生まれ", "5"),
    ("未成年", "14"),
    ("プロ志望!!", "6"),
    ("アドバイス希望", "7"),
    ("アシスタント希望", "8"),
    ("原作者志望", "9"),
    ("作画志望", "10"),
    ("NEO初投稿", "12"),
    ("GL・百合", "17"),
    ("BL", "18"),
    ("タテ読み", "19"),
    ("４コマ", "21"),
];

static WORK_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/works/([0-9a-f]{32})").ok());
static EPISODE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/works/([0-9a-f]{32})/episode/([0-9a-f]{32})").ok());
static PAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"#page_' \+ (\d+)\)\.attr\("src", "([^"]+)"\)"#).ok());

pub struct DaysNeo {
    info: SourceInfo,
    net: Net,
}

impl DaysNeo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "DAYS NEO".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("DAYS NEO ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    fn work_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let tile_sel = selector("ul.tile > li")?;
        let link_sel = selector("strong a[href*='/works/']")?;
        let author_sel = selector("p.author a")?;
        let image_sel = selector("div.img img")?;
        let status_sel = selector("p.icon:not(.ml0) span")?;
        let mut mangas = Vec::new();
        for card in document.select(&tile_sel) {
            let link = card
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing work link".to_owned()))?;
            let href = link.attr("href").unwrap_or_default();
            let id = WORK_RE
                .as_ref()
                .and_then(|re| re.captures(href))
                .and_then(|captures| captures.get(1))
                .map(|found| found.as_str().to_owned())
                .ok_or_else(|| SourceError::Other(format!("no work id in {href}")))?;
            mangas.push(SManga {
                url: id,
                title: Some(jsoup_text(link)),
                author: card.select(&author_sel).next().map(jsoup_text),
                thumbnail_url: card
                    .select(&image_sel)
                    .next()
                    .map(|image| abs_url(base, image, "src")),
                status: match card.select(&status_sel).next().map(jsoup_text).as_deref() {
                    Some("連載中") => 1,
                    Some("完結済み") => 2,
                    _ => 0,
                },
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&selector("li.last a")?).next().is_some(),
        })
    }

    async fn get_work_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        Self::work_list(&document, &base)
    }

    fn ranking_url(kind: &str, page: i32) -> String {
        format!("{BASE_URL}/sp/ranking/{kind}/?page_num={page}")
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_sel) = Selector::parse("base[href]")
        && let Some(base) = document.select(&base_sel).next()
        && let Some(href) = base.attr("href").map(str::trim)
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

fn option_value(options: &[(&str, &str)], state: usize) -> String {
    options
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn select_state(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .filter(|change| change.position == position)
        .find_map(|change| {
            change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
        })
}

fn theme_ids(changes: &[FilterChange]) -> Vec<String> {
    let mut selected = vec![false; THEME_OPTIONS.len()];
    for change in changes.iter().filter(|change| change.position == 5) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(on) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = selected.get_mut(index)
        {
            *slot = on;
        }
    }
    THEME_OPTIONS
        .iter()
        .zip(selected)
        .filter(|(_, on)| *on)
        .map(|((_, id), _)| (*id).to_owned())
        .collect()
}

fn parse_date_upload(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    let text = value.split_once('：').map_or(value, |(_, after)| after);
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y年%m月%d日") else {
        return 0;
    };
    let Some(jst) = FixedOffset::east_opt(9 * 3600) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|midnight| jst.from_local_datetime(&midnight).single())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn manga_details(document: &Html, manga: &SManga, base: &Url) -> Result<SManga, SourceError> {
    let info = document
        .select(&selector("div.inner.top")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing div.inner.top".to_owned()))?;
    let title = info
        .select(&selector("p.f150")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing p.f150".to_owned()))?;
    let genre: Vec<String> = info
        .select(&selector("ul.dspFbx li a span")?)
        .map(jsoup_text)
        .collect();
    let description = markdown::description(
        info.select(&selector("div.p10:not(#favorite) > div:not([class])")?)
            .next(),
        base,
        true,
    );
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        artist: None,
        author: info.select(&selector("p.author a")?).next().map(jsoup_text),
        thumbnail_url: info
            .select(&selector("div.img img")?)
            .next()
            .map(|image| abs_url(base, image, "src")),
        genre: (!genre.is_empty()).then(|| genre.join(", ")),
        description,
        status: manga.status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn chapter_list(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let heading = document
        .select(&selector("h3")?)
        .find(|heading| jsoup_text(*heading).contains("もくじ"))
        .ok_or_else(|| SourceError::Other("missing もくじ heading".to_owned()))?;
    let contents = heading
        .next_siblings()
        .find_map(ElementRef::wrap)
        .ok_or_else(|| SourceError::Other("missing chapter list".to_owned()))?;
    let link_sel = selector("strong a[href*='/episode/']")?;
    let date_sel = selector("p.date")?;
    let mut chapters = Vec::new();
    for item in contents.select(&selector("li")?) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let href = link.attr("href").unwrap_or_default();
        let Some((work, episode)) = EPISODE_RE
            .as_ref()
            .and_then(|re| re.captures(href))
            .and_then(|captures| {
                Some((
                    captures.get(1)?.as_str().to_owned(),
                    captures.get(2)?.as_str().to_owned(),
                ))
            })
        else {
            return Err(SourceError::Other(format!("no episode id in {href}")));
        };
        chapters.push(SChapter {
            url: format!("{work}/{episode}"),
            name: jsoup_text(link),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_date_upload(
                item.select(&date_sel).next().map(jsoup_text).as_deref(),
            ),
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn build_search_url(
    page: i32,
    query: &str,
    status: &str,
    genre: &str,
    themes: &[String],
) -> String {
    let mut pairs: Vec<(String, String)> = Vec::new();
    if !query.trim().is_empty() {
        pairs.push(("free_word".to_owned(), query.trim().to_owned()));
    }
    if !status.is_empty() {
        pairs.push(("status".to_owned(), status.to_owned()));
    }
    if !genre.is_empty() {
        pairs.push(("genre_id".to_owned(), genre.to_owned()));
    }
    for theme in themes {
        pairs.push(("theme_id[]".to_owned(), theme.clone()));
    }
    pairs.push(("search".to_owned(), String::new()));
    pairs.push(("page_num".to_owned(), page.to_string()));
    let query_string = pairs
        .iter()
        .map(|(key, value)| format!("{key}={}", encode_query(value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{BASE_URL}/sp/search/?{query_string}")
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
                    | b'/'
                    | b'?'
            );
        if keep {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for DaysNeo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "ランキングは検索語と他の条件が空のときに使われます".to_owned(),
            },
            Filter::Select {
                name: "ランキング".to_owned(),
                values: RANKING_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "状態".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "カテゴリー".to_owned(),
                values: GENRE_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "タグ（すべてを含む）".to_owned(),
                filters: THEME_OPTIONS
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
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
        self.get_work_list(Self::ranking_url("all", page)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_work_list(Self::ranking_url("new", page)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let status = select_state(filters, 3)
            .map_or_else(String::new, |state| option_value(STATUS_OPTIONS, state));
        let genre = select_state(filters, 4)
            .map_or_else(String::new, |state| option_value(GENRE_OPTIONS, state));
        let themes = theme_ids(filters);
        if query.trim().is_empty() && status.is_empty() && genre.is_empty() && themes.is_empty() {
            let ranking = select_state(filters, 1).map_or_else(
                || "all".to_owned(),
                |state| option_value(RANKING_OPTIONS, state),
            );
            return self.get_work_list(Self::ranking_url(&ranking, page)).await;
        }
        self.get_work_list(build_search_url(page, query, &status, &genre, &themes))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self
            .get_document(format!("{BASE_URL}/sp/works/{}.html", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: manga_details(&document, &manga, &base)?,
            chapters: chapter_list(&document)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/works/{}.html", manga.url)),
            chapters
                .iter()
                .map(|chapter| {
                    Some(format!(
                        "{BASE_URL}/works/{}.html",
                        chapter.url.replace('/', "/episode/")
                    ))
                })
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self
            .get_document(format!(
                "{BASE_URL}/sp/works/{}.html",
                chapter.url.replace('/', "/episode/")
            ))
            .await?;
        let mut slides: Vec<(i64, String)> = Vec::new();
        for script in document.select(&selector("script")?) {
            let data: String = script.text().collect();
            if !data.contains("#page_") {
                continue;
            }
            if let Some(re) = PAGE_RE.as_ref() {
                for captures in re.captures_iter(&data) {
                    let (Some(number), Some(url)) = (captures.get(1), captures.get(2)) else {
                        continue;
                    };
                    let Ok(number) = number.as_str().parse::<i64>() else {
                        continue;
                    };
                    let url = url.as_str().to_owned();
                    if !slides
                        .iter()
                        .any(|(seen, text)| *seen == number && *text == url)
                    {
                        slides.push((number, url));
                    }
                }
            }
        }
        slides.sort_by_key(|(number, _)| *number);
        let mut images: Vec<String> = slides.into_iter().map(|(_, url)| url).collect();
        if images.is_empty() {
            images = document
                .select(&selector("img.lazy[src*='/work/p_']")?)
                .map(|image| abs_url(&base, image, "src"))
                .collect();
        }
        Ok(images
            .into_iter()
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
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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
    fn dates_use_the_tokyo_start_of_day() {
        assert_eq!(
            parse_date_upload(Some("公開日：2025年03月17日")),
            1_742_137_200_000
        );
        assert_eq!(parse_date_upload(Some("2025年03月17日")), 1_742_137_200_000);
        assert_eq!(parse_date_upload(Some("not a date")), 0);
        assert_eq!(parse_date_upload(None), 0);
    }

    #[test]
    fn ranking_and_search_urls_follow_the_filters() {
        assert_eq!(
            DaysNeo::ranking_url("all", 2),
            "https://daysneo.com/sp/ranking/all/?page_num=2"
        );
        assert_eq!(option_value(RANKING_OPTIONS, 1), "yearly");
        assert_eq!(option_value(STATUS_OPTIONS, 0), "");
        assert_eq!(
            build_search_url(1, "love", "", "", &[]),
            "https://daysneo.com/sp/search/?free_word=love&search=&page_num=1"
        );
        assert_eq!(
            build_search_url(2, "", "0", "1", &["7".to_owned()]),
            "https://daysneo.com/sp/search/?status=0&genre_id=1&theme_id[]=7&search=&page_num=2"
        );
    }

    #[test]
    fn theme_ids_come_from_the_checked_boxes() {
        let changes = vec![FilterChange {
            position: 5,
            select_state: None,
            check_box_state: None,
            text_state: None,
            tri_state: None,
            sort_state: None,
            group_change: Some(Box::new(FilterChange {
                position: 1,
                select_state: None,
                check_box_state: Some(true),
                text_state: None,
                tri_state: None,
                sort_state: None,
                group_change: None,
            })),
        }];
        assert_eq!(theme_ids(&changes), vec!["1".to_owned()]);
        assert_eq!(theme_ids(&[]), Vec::<String>::new());
    }
}

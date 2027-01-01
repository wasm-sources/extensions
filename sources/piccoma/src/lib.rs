#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    PDataDto, SearchResponseDto, chapter_slug, chapter_with_memo, is_playable, strip_title,
    to_cover_url,
};
use crate::filters::{filters, selected_ranking};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://piccoma.com";
const SOURCE_ID: i64 = 7_159_690_625_157_327_655;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";

const QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

const TITLE_PATTERN: &str = r#"['"]?title['"]?\s*:\s*['"].*?['"],?"#;
const UNQUOTED_KEY_PATTERN: &str = r"([{,]\s*)([a-zA-Z0-9_]+)\s*:";
const TRAILING_COMMA_PATTERN: &str = r",\s*([}\]])";

static TITLE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(TITLE_PATTERN).ok());
static UNQUOTED_KEY_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(UNQUOTED_KEY_PATTERN).ok());
static TRAILING_COMMA_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(TRAILING_COMMA_PATTERN).ok());

pub struct Piccoma {
    info: SourceInfo,
    net: Net,
    hide_locked: std::sync::Mutex<bool>,
}

impl Piccoma {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Piccoma".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Piccoma ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: std::sync::Mutex::new(false),
        }
    }

    fn hides_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn preference_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.hides_locked()),
            default: false,
        }]
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        Ok((doc, base))
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn ranking(&self, path: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/web/ranking/{path}"))
            .await?;
        let link_sel = selector("section.PCM-productRanking li > a")?;
        let title_sel = selector(".PCM-rankingProduct_title p")?;
        let img_sel = selector("img.js_lazy")?;
        let mut mangas = Vec::new();
        for link in doc.select(&link_sel) {
            let Some(url) = last_segment(&base, link) else {
                continue;
            };
            let Some(title) = link.select(&title_sel).next().map(jsoup_text) else {
                return Err(SourceError::Other("missing ranking title".to_owned()));
            };
            let thumbnail_url = link
                .select(&img_sel)
                .next()
                .map(|img| to_cover_url(&abs_url(&base, img, "data-original")));
            mangas.push(SManga {
                url,
                title: Some(title),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn volumes(&self, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
        let (doc, _base) = self
            .get_doc(&format!("{manga_url}/episodes?etype=V"))
            .await?;
        let manga_title = head_title(&doc)?;
        let hide_locked = self.hides_locked();
        let list_sel = selector("ul#js_volumeList")?;
        let free_sel = selector(".PCM-prdVol_freeBtn")?;
        let buy_sel = selector(".PCM-prdVol_buyBtn")?;
        let trial_sel = selector(".PCM-prdVol_trialBtn")?;
        let title_sel = selector("div.PCM-prdVol_title h2")?;
        let episode_sel = selector("[data-episode_id]")?;
        let item_sel = selector("li")?;
        let mut chapters = Vec::new();
        let Some(list) = doc.select(&list_sel).next() else {
            return Ok(chapters);
        };
        for item in list.select(&item_sel) {
            let free = item.select(&free_sel).next();
            let buy = item.select(&buy_sel).next();
            let trial = item.select(&trial_sel).next();
            if hide_locked && free.is_none() && (buy.is_some() || trial.is_some()) {
                continue;
            }
            let button = free
                .or(trial)
                .or(buy)
                .or_else(|| item.select(&episode_sel).next());
            let Some(button) = button else {
                continue;
            };
            let icon = if free.is_some() {
                ""
            } else if trial.is_some() {
                "🔒 (Preview) "
            } else if buy.is_some() {
                "🔒 "
            } else {
                ""
            };
            let Some(title) = item.select(&title_sel).next().map(jsoup_text) else {
                return Err(SourceError::Other("missing volume title".to_owned()));
            };
            chapters.push(chapter_with_memo(
                attr(button, "data-episode_id"),
                format!("{icon}{}", strip_title(&title, manga_title.as_deref())),
                attr(button, "data-product_id"),
            ));
        }
        Ok(chapters)
    }

    async fn episodes(&self, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
        let (doc, _base) = self
            .get_doc(&format!("{manga_url}/episodes?etype=E"))
            .await?;
        let manga_title = head_title(&doc)?;
        let hide_locked = self.hides_locked();
        let list_sel = selector("ul#js_episodeList")?;
        let point_sel = selector(".PCM-epList_status_point")?;
        let wait_sel = selector(".PCM-epList_status_waitfree")?;
        let zero_sel = selector(".PCM-epList_status_zeroPlus")?;
        let status_sel = selector("div.PCM-epList_status")?;
        let title_sel = selector("div.PCM-epList_title h2")?;
        let link_sel = selector("a")?;
        let item_sel = selector("li")?;
        let mut chapters = Vec::new();
        let Some(list) = doc.select(&list_sel).next() else {
            return Ok(chapters);
        };
        for item in list.select(&item_sel) {
            let Some(link) = item.select(&link_sel).next() else {
                continue;
            };
            let status = item.select(&status_sel).next();
            let is_point = status.is_some_and(|status| status.select(&point_sel).next().is_some());
            let is_wait_free =
                status.is_some_and(|status| status.select(&wait_sel).next().is_some());
            let is_zero_plus =
                status.is_some_and(|status| status.select(&zero_sel).next().is_some());
            if hide_locked && (is_point || is_wait_free || is_zero_plus) {
                continue;
            }
            let icon = if is_point {
                "🔒 "
            } else if is_wait_free || is_zero_plus {
                "➡️ "
            } else {
                ""
            };
            let Some(title) = item.select(&title_sel).next().map(jsoup_text) else {
                return Err(SourceError::Other("missing episode title".to_owned()));
            };
            chapters.push(chapter_with_memo(
                attr(link, "data-episode_id"),
                format!("{icon}{}", strip_title(&title, manga_title.as_deref())),
                attr(link, "data-product_id"),
            ));
        }
        Ok(chapters)
    }

    async fn chapters(&self, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
        let volumes = self.volumes(manga_url).await?;
        let episodes = self.episodes(manga_url).await?;
        let mut chapters = volumes;
        chapters.extend(episodes);
        chapters.reverse();
        Ok(chapters)
    }
}

fn head_title(doc: &Html) -> Result<Option<String>, SourceError> {
    let sel = selector(".PCM-headTitle_name")?;
    Ok(doc.select(&sel).next().map(jsoup_text))
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}/web/product/{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
    let product_id = chapter_slug(chapter).map_err(SourceError::Other)?;
    Ok(format!(
        "{BASE_URL}/web/viewer/{product_id}/{}",
        chapter.url
    ))
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    out
}

fn attr(el: ElementRef<'_>, name: &str) -> String {
    el.attr(name).unwrap_or("").to_owned()
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr_name: &str) -> String {
    match el.attr(attr_name).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn last_segment(base: &Url, link: ElementRef<'_>) -> Option<String> {
    let href = abs_url(base, link, "href");
    let url = Url::parse(&href).ok()?;
    url.path_segments()?.next_back().map(str::to_owned)
}

fn pdata_script(doc: &Html) -> Result<Option<String>, SourceError> {
    let sel = selector("script")?;
    Ok(doc
        .select(&sel)
        .find(|script| script.text().collect::<String>().contains("var _pdata_"))
        .map(|script| script.text().collect::<String>()))
}

fn parse_pdata(script: &str) -> Result<PDataDto, SourceError> {
    let after = script
        .split_once("var _pdata_ =")
        .map_or(script, |(_, rest)| rest);
    let before = after
        .split_once("var _rcm_")
        .map_or(after, |(head, _)| head);
    let trimmed = before.trim();
    let without_semicolon = trimmed.strip_suffix(';').unwrap_or(trimmed);
    let no_titles = TITLE_RE.as_ref().map_or_else(
        || without_semicolon.to_owned(),
        |regex| regex.replace_all(without_semicolon, "").into_owned(),
    );
    let quoted_keys = UNQUOTED_KEY_RE.as_ref().map_or_else(
        || no_titles.clone(),
        |regex| regex.replace_all(&no_titles, "$1\"$2\":").into_owned(),
    );
    let single_quotes = quoted_keys.replace('\'', "\"");
    let json = TRAILING_COMMA_RE.as_ref().map_or_else(
        || single_quotes.clone(),
        |regex| regex.replace_all(&single_quotes, "$1").into_owned(),
    );
    serde_json::from_str(&json).map_err(|error| SourceError::Other(format!("pdata json: {error}")))
}

#[async_trait]
impl Source for Piccoma {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preference_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = enabled;
        }
        Ok(self.preference_list())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.ranking("K/P/0").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/web/weekday/product/list?page={page}");
        let (doc, base) = self.get_doc(&url).await?;
        let link_sel = selector("li a")?;
        let info_sel = selector("div.PCOM-prdList_info")?;
        let title_sel = selector(".PCOM-prdList_title span")?;
        let img_sel = selector("img")?;
        let mut mangas = Vec::new();
        for link in doc.select(&link_sel) {
            if link.select(&info_sel).next().is_none() {
                continue;
            }
            let Some(manga_url) = last_segment(&base, link) else {
                continue;
            };
            let Some(title) = link.select(&title_sel).next().map(jsoup_text) else {
                return Err(SourceError::Other("missing list title".to_owned()));
            };
            let thumbnail_url = link
                .select(&img_sel)
                .next()
                .map(|img| to_cover_url(&abs_url(&base, img, "src")));
            mangas.push(SManga {
                url: manga_url,
                title: Some(title),
                thumbnail_url,
                ..SManga::default()
            });
        }
        let next_sel = selector("#js_nextPage")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.ranking(selected_ranking(changes)).await;
        }
        let mut url = Url::parse(&format!("{BASE_URL}/web/search/result_ajax/list"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.set_query(Some(
            &[
                ("word", query.to_owned()),
                ("page", page.to_string()),
                ("tab_type", "T".to_owned()),
            ]
            .iter()
            .map(|(key, value)| format!("{key}={}", utf8_percent_encode(value, QUERY_ENCODE_SET)))
            .collect::<Vec<_>>()
            .join("&"),
        ));
        let response: SearchResponseDto = self.read(url.as_str()).await?;
        Ok(MangasPage {
            mangas: response
                .data
                .products
                .iter()
                .filter_map(|product| is_playable(product).then_some(product.to_smanga()))
                .collect(),
            has_next_page: page < response.data.total_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = manga_url(&manga);
        let details = if fetch_details {
            let (doc, base) = self.get_doc(&manga_url).await?;
            parse_details(&doc, &base)?
        } else {
            manga
        };
        let chapter_list = if fetch_chapters {
            self.chapters(&manga_url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _base) = self.get_doc(&chapter_url(chapter)?).await?;
        let Some(script) = pdata_script(&doc)? else {
            return Err(SourceError::Other(
                "Log in via Webview and purchase this product to read.".to_owned(),
            ));
        };
        let pdata = parse_pdata(&script)?;
        Ok(pdata
            .image_urls()
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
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
        let target = url.split('#').next().unwrap_or(&url).to_owned();
        let fetched = self.fetch_to_file(&target).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = selector("h1.PCM-productTitle")?;
    let Some(title) = doc.select(&title_sel).next().map(jsoup_text) else {
        return Err(SourceError::Other("missing product title".to_owned()));
    };
    let author_sel = selector("ul.PCM-productAuthor li a")?;
    let author = doc
        .select(&author_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let genre_sel = selector("ul.PCM-productGenre li a, .PCM-productDesc_tagList li a")?;
    let genre = doc
        .select(&genre_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let desc_sel = selector("div.PCM-productDesc > p")?;
    let description = doc.select(&desc_sel).next().map(jsoup_text);
    let thumb_sel = selector("img.PCM-productThum_img")?;
    let thumbnail_url = doc
        .select(&thumb_sel)
        .next()
        .map(|img| to_cover_url(&abs_url(base, img, "src")));
    let status_sel = selector("ul.PCM-productStatus")?;
    let status_text = doc.select(&status_sel).next().map(jsoup_text);
    let status = if status_text
        .as_deref()
        .is_some_and(|text| text.contains("連載中"))
    {
        1
    } else if status_text
        .as_deref()
        .is_some_and(|text| text.contains("完結"))
    {
        2
    } else {
        0
    };
    Ok(SManga {
        title: Some(title),
        author: Some(author),
        genre: Some(genre),
        description,
        thumbnail_url,
        status,
        ..SManga::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdata_scripts_are_rewritten_into_json() {
        let script = "var _pdata_ = {img:[{path:'//cdn/a.jpg',title:'cover'}],\
             isScrambled:true}; var _rcm_ = {};";
        let pdata = parse_pdata(script).unwrap();
        assert_eq!(pdata.image_urls(), vec!["https://cdn/a.jpg#scrambled"]);
        let script = "var _pdata_ = {contents:[{path:'//cdn/b.jpg'}],isScrambled:false,};";
        assert_eq!(
            parse_pdata(script).unwrap().image_urls(),
            vec!["https://cdn/b.jpg"]
        );
    }

    #[test]
    fn chapter_urls_come_from_the_memo_product_id() {
        let chapter = SChapter {
            url: "12345".to_owned(),
            memo: serde_json::json!({"productId": "94214"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter).unwrap(),
            "https://piccoma.com/web/viewer/94214/12345"
        );
        let bare = SChapter {
            url: "12345".to_owned(),
            ..SChapter::default()
        };
        assert!(chapter_url(&bare).is_err());
    }

    #[test]
    fn product_urls_keep_the_manga_url_verbatim() {
        let manga = SManga {
            url: "/zzzz-missing".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            manga_url(&manga),
            "https://piccoma.com/web/product//zzzz-missing"
        );
    }

    #[test]
    fn details_require_the_product_title() {
        let doc = Html::parse_document("<html><body><h1>piccoma</h1></body></html>");
        let base = Url::parse(BASE_URL).unwrap();
        assert!(parse_details(&doc, &base).is_err());
        let html = concat!(
            "<h1 class=\"PCM-productTitle\">Title</h1>",
            "<ul class=\"PCM-productAuthor\"><li><a>Author</a></li></ul>",
            "<ul class=\"PCM-productStatus\">連載中</ul>"
        );
        let doc = Html::parse_document(html);
        let manga = parse_details(&doc, &base).unwrap();
        assert_eq!(manga.title.as_deref(), Some("Title"));
        assert_eq!(manga.author.as_deref(), Some("Author"));
        assert_eq!(manga.status, 1);
        assert_eq!(manga.genre.as_deref(), Some(""));
    }
}

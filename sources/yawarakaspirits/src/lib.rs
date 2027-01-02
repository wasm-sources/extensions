mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::parse::{abs_url, parse_chapters, parse_details, parse_manga_list, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 364_591_070_313_314_838;
const BASE_URL: &str = "https://yawaspi.com";
const ONGOING: &str = "series/";
const ONE_SHOTS: &str = "shortstory/";

const LIST_OPTIONS: &[(&str, &[&str])] = &[
    ("すべて", &[ONGOING, "completion/", ONE_SHOTS]),
    ("連載中の作品", &[ONGOING]),
    ("過去の作品", &["completion/"]),
    ("1話読み切り漫画", &[ONE_SHOTS]),
];

pub struct YawarakaSpirits {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl YawarakaSpirits {
    #[must_use]
    pub fn new(net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "やわらかスピリッツ".to_owned(),
                lang: "ja".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "やわらかスピリッツ (JA)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_html(&self, url: &str) -> Result<(String, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let html = String::from_utf8_lossy(&response.body).into_owned();
        let base = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((html, base))
    }

    async fn get_manga_list(&self, path: &str, section: &str) -> Result<Vec<SManga>, SourceError> {
        let url = format!("{BASE_URL}/{path}");
        let (html, base) = self.get_html(&url).await?;
        let document = Html::parse_document(&html);
        parse_manga_list(&document, &base, section)
    }

    async fn fetch_details(
        &self,
        url: &str,
        html: &str,
        base: &Url,
    ) -> Result<SManga, SourceError> {
        let has_banner = {
            let document = Html::parse_document(html);
            let header_img_sel = parse_selector("header.header img")?;
            document.select(&header_img_sel).next().is_some()
        };
        let list_path = if has_banner { ONGOING } else { ONE_SHOTS };
        let list_url = format!("{BASE_URL}/{list_path}");
        let (list_html, list_base) = self.get_html(&list_url).await?;
        let (card_html, card_img_src) = extract_card(&list_html, &list_base, url)?;
        let document = Html::parse_document(html);
        parse_details(url, &document, base, card_html.as_deref(), card_img_src)
    }
}

fn extract_card(
    list_html: &str,
    list_base: &Url,
    url: &str,
) -> Result<(Option<String>, Option<String>), SourceError> {
    let list_doc = Html::parse_document(list_html);
    let card_sel = parse_selector("article a")?;
    let dd_sel = parse_selector("dd")?;
    let img_sel = parse_selector("img")?;
    if let Some(card) = list_doc
        .select(&card_sel)
        .find(|el| el.attr("href") == Some(url))
    {
        let card_html = card.select(&dd_sel).next().map(|dd| dd.html());
        let card_img_src = card
            .select(&img_sel)
            .next()
            .and_then(|img| img.attr("src"))
            .and_then(|src| abs_url(list_base, src));
        return Ok((card_html, card_img_src));
    }
    Ok((None, None))
}

#[async_trait]
impl Source for YawarakaSpirits {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "作品".to_owned(),
            values: LIST_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mangas = self.get_manga_list("", "article.newrelease").await?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut list_index = 0usize;
        for change in filters {
            if change.position == 0
                && let Some(selected) = change.select_state
                && let Ok(idx) = usize::try_from(selected)
                && idx < LIST_OPTIONS.len()
            {
                list_index = idx;
            }
        }
        let paths = LIST_OPTIONS
            .get(list_index)
            .map_or(&[][..], |(_, list)| *list);
        let trimmed = query.trim();
        if trimmed.is_empty() {
            let page_idx = usize::try_from(page.saturating_sub(1)).unwrap_or(0);
            let Some(path) = paths.get(page_idx) else {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            };
            let mangas = self.get_manga_list(path, "article").await?;
            return Ok(MangasPage {
                mangas,
                has_next_page: page_idx + 1 < paths.len(),
            });
        }

        let needle = trimmed.to_lowercase();
        let mut all_mangas = Vec::new();
        for path in paths {
            let list = self.get_manga_list(path, "article").await?;
            all_mangas.extend(list);
        }
        let mangas = all_mangas
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let (html, base) = self.get_html(&url).await?;
        let updated_manga = if fetch_details {
            self.fetch_details(&manga.url, &html, &base).await?
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            let document = Html::parse_document(&html);
            parse_chapters(&manga.url, &document, &base)?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|item| format!("{BASE_URL}{}", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}{}", chapter.url);
        let (html, base) = self.get_html(&url).await?;
        let document = Html::parse_document(&html);
        let img_sel = parse_selector("div.page__detail__vertical img")?;
        let mut pages = Vec::new();
        for img in document.select(&img_sel) {
            let Some(src) = img.attr("src") else {
                continue;
            };
            if !src.contains("//cdn.") {
                continue;
            }
            let Some(image_url) = abs_url(&base, src) else {
                continue;
            };
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        Ok(pages)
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("yawaspi.com") {
            return Ok(false);
        }
        Ok(parsed
            .path_segments()
            .and_then(|mut segments| segments.next())
            .is_some_and(|seg| !seg.is_empty()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Err(SourceError::NotFound);
        };
        if parsed.host_str() != Some("yawaspi.com") {
            return Err(SourceError::NotFound);
        }
        let segments: Vec<&str> = parsed.path_segments().into_iter().flatten().collect();
        let Some(first) = segments.first().filter(|seg| !seg.is_empty()) else {
            return Err(SourceError::NotFound);
        };
        let file = segments
            .get(1)
            .copied()
            .filter(|seg| seg.starts_with("index"))
            .unwrap_or("index.html");
        let manga_url = format!("/{first}/{file}");
        let full_url = format!("{BASE_URL}{manga_url}");
        let (html, base) = self.get_html(&full_url).await?;
        let has_h2 = {
            let document = Html::parse_document(&html);
            let h2_sel = parse_selector("header.header h2")?;
            document.select(&h2_sel).next().is_some()
        };
        if !has_h2 {
            return Err(SourceError::NotFound);
        }
        let manga = self.fetch_details(&manga_url, &html, &base).await?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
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
}

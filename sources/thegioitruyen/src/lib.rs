#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://thegioitruyen.vn";
const SITE_HOST: &str = "thegioitruyen.vn";
const SOURCE_ID: i64 = 8_289_200_729_363_633_299;

pub struct TheGioiTruyen {
    info: SourceInfo,
    net: Net,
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    let raw = element.attr(attr)?.trim();
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok().map(String::from)
}

fn without_domain(base: &Url, element: ElementRef<'_>) -> String {
    let Some(resolved) = abs_url(base, element, "href") else {
        return String::new();
    };
    Url::parse(&resolved).map_or(resolved, |url| {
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
    })
}

fn parse_card(
    card: ElementRef<'_>,
    base: &Url,
    link_sel: &Selector,
    thumb_sel: &Selector,
) -> Option<SManga> {
    let link = card.select(link_sel).next()?;
    let thumbnail_url = card
        .select(thumb_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src").or_else(|| abs_url(base, img, "data-src")))
        .filter(|url| !url.trim().is_empty());
    Some(SManga {
        url: without_domain(base, link),
        title: Some(el_text(link)),
        thumbnail_url,
        ..SManga::default()
    })
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = selector(".tgt-card")?;
    let link_sel = selector("a.tgt-card-title")?;
    let thumb_sel = selector(".tgt-card-thumb img")?;
    let next_sel = selector("a.next.page-numbers")?;
    let mangas = doc
        .select(&card_sel)
        .filter_map(|card| parse_card(card, base, &link_sel, &thumb_sel))
        .collect();
    let has_next_page = doc.select(&next_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_status(text: &str) -> i32 {
    match text.to_lowercase().as_str() {
        "đang phát hành" => 1,
        "hoàn thành" => 2,
        _ => 0,
    }
}

fn parse_manga_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let h1_sel = selector("h1.tgt-info-title")?;
    let sidebar_sel = selector("p.tgt-sidebar-title")?;
    let thumb_sel = selector(".tgt-info-thumb img")?;
    let desc_sel = selector(".tgt-desc")?;
    let row_sel = selector(".tgt-meta-table tr")?;
    let header_sel = selector("th")?;
    let cell_sel = selector("td")?;
    let a_sel = selector("a")?;

    let title = doc
        .select(&h1_sel)
        .next()
        .or_else(|| doc.select(&sidebar_sel).next())
        .map(el_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = doc
        .select(&thumb_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src"));
    let description = doc
        .select(&desc_sel)
        .next()
        .map(|el| el.text().collect::<String>().trim().to_owned());

    let mut alt_titles = Vec::new();
    if let Some(origin) = doc.select(&selector(".tgt-info-origin")?).next() {
        for name in el_text(origin).split(',').map(str::trim) {
            if !name.is_empty()
                && name.to_lowercase() != title.trim().to_lowercase()
                && !alt_titles.iter().any(|v| v == name)
            {
                alt_titles.push(name.to_owned());
            }
        }
    }
    let mut author = None;
    let mut status = 0;
    let mut genres = Vec::new();
    let mut extra_info = Vec::new();

    for row in doc.select(&row_sel) {
        let Some(label) = row
            .select(&header_sel)
            .next()
            .map(|el| el_text(el).to_lowercase())
        else {
            continue;
        };
        let Some(value) = row.select(&cell_sel).next() else {
            continue;
        };
        if label.contains("tác giả") {
            let text = el_text(value);
            if !text.trim().is_empty() {
                author = Some(text);
            }
        } else if label.contains("tình trạng") {
            status = parse_status(&el_text(value));
        } else if label.contains("thể loại") {
            genres = value
                .select(&a_sel)
                .map(el_text)
                .filter(|v| !v.is_empty())
                .collect();
        } else if label.contains("số chapter") || label.contains("cập nhật") {
            let value = el_text(value);
            if !value.is_empty() {
                extra_info.push(ext_common::api::ExtraInfo {
                    label: if label.contains("số chapter") {
                        "Số chương"
                    } else {
                        "Cập nhật"
                    }
                    .into(),
                    value,
                });
            }
        }
    }

    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url,
        author,
        description,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        original_language: genres
            .iter()
            .find_map(|v| ext_common::metadata::comic_type_language(v))
            .map(str::to_owned),
        genres,
        extra_info,
        alt_titles,
        status,
        initialized: true,
        memo: manga.memo.clone(),
        ..SManga::default()
    })
}

fn parse_chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = selector("a.tgt-chapter-item")?;
    let name_sel = selector(".tgt-chap-name")?;
    doc.select(&item_sel)
        .map(|item| {
            let name = item
                .select(&name_sel)
                .next()
                .map(el_text)
                .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
            Ok(SChapter {
                url: without_domain(base, item),
                name,
                chapter_number: -1.0,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect()
}

impl TheGioiTruyen {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "TheGioiTruyen".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("TheGioiTruyen ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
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

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(SITE_HOST) {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|iter| iter.filter(|seg| !seg.is_empty()).collect());
        if segments.len() < 2 || *segments.first().ok_or(SourceError::NotFound)? != "truyen" {
            return Ok(None);
        }
        let manga_path = format!(
            "/truyen/{}/",
            *segments.get(1).ok_or(SourceError::NotFound)?
        );
        let manga_url = format!("{BASE_URL}{manga_path}");
        let (doc, base) = self.get_doc(&manga_url).await?;
        let stub = SManga {
            url: manga_path,
            ..SManga::default()
        };
        Ok(Some(parse_manga_details(&doc, &base, &stub)?))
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
impl Source for TheGioiTruyen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        }])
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
        let url = if page == 1 {
            format!("{BASE_URL}/truyen/")
        } else {
            format!("{BASE_URL}/truyen/page/{page}/")
        };
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other(
            "latest updates not supported".to_owned(),
        ))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if let Ok(parsed) = Url::parse(trimmed)
            && matches!(parsed.scheme(), "http" | "https")
            && let Some(manga) = self.manga_by_url(&parsed).await?
        {
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        if !trimmed.is_empty() {
            let base_str = if page > 1 {
                format!("{BASE_URL}/page/{page}")
            } else {
                BASE_URL.to_owned()
            };
            let mut url =
                Url::parse(&base_str).map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut()
                .append_pair("s", query)
                .append_pair("post_type", "truyen");
            let (doc, base) = self.get_doc(url.as_str()).await?;
            return parse_manga_list(&doc, &base);
        }
        self.popular(page).await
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
            parse_manga_details(&doc, &base, &manga)?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            parse_chapter_list(&doc, &base)?
        } else {
            chapters
        };
        let links = selector("a.tgt-card-title")?;
        let thumbs = selector(".tgt-card-thumb img")?;
        let related = doc
            .select(&selector(".tgt-similar-grid .tgt-card")?)
            .filter_map(|card| parse_card(card, &base, &links, &thumbs))
            .collect();
        Ok(MangaUpdate {
            manga,
            chapters,
            related: Some(related),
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
        let (doc, base) = self.get_doc(&chapter_url).await?;
        let img_sel = selector(".tgt-reader-pages img.tgt-reader-page")?;
        Ok(doc
            .select(&img_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: abs_url(&base, img, "src"),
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

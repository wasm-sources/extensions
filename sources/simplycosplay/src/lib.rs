#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    ContentRating, ExtraInfo, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page,
    PrefValue, Preference, ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
    UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use url::Url;

const BASE_URL: &str = "https://www.simply-cosplay.com";
const SOURCE_ID: i64 = 5_522_274_089_781_089_670;
const STATUS_COMPLETED: i32 = 2;

const SORT_LABELS: &[&str] = &["Latest", "Hot", "Most viewed", "Top"];
const SORT_VALUES: &[&str] = &["", "hot", "most_viewed", "top"];
const ORIGIN_LABELS: &[&str] = &["All", "Personas", "Archive"];
const ORIGIN_VALUES: &[&str] = &["", "persona", "legacy"];

#[derive(Deserialize)]
struct ImageGallery {
    description: Option<String>,
    image: Vec<String>,
    author: Option<Author>,
}

#[derive(Deserialize)]
struct Author {
    name: Option<String>,
}

pub struct SimplyCosplay {
    info: SourceInfo,
    net: Net,
}

impl SimplyCosplay {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Simply Cosplay".to_owned(),
                lang: "all".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Simply Cosplay (ALL)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = String::from_utf8(response.body)
            .map_err(|error| SourceError::Other(format!("invalid utf-8: {error}")))?;
        Ok(Html::parse_document(&body))
    }

    async fn get_set_list(&self, url: Url) -> Result<MangasPage, SourceError> {
        let doc = self.get_document(url.into()).await?;
        let card_sel = selector(r#"a.th[href*="/sets/"]"#)?;
        let next_sel = selector("a[rel=next]")?;
        let mut mangas = Vec::new();
        for element in doc.select(&card_sel) {
            mangas.push(set_from_element(element)?);
        }
        let has_next_page = doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn largest_srcset(element: ElementRef<'_>) -> Option<String> {
    let srcset = element.attr("srcset")?;
    let last = srcset.rsplit(',').next().unwrap_or(srcset).trim();
    let url = last.split_whitespace().next().unwrap_or_default();
    Some(url.to_owned())
}

fn set_from_element(element: ElementRef<'_>) -> Result<SManga, SourceError> {
    let h3_sel = selector("h3")?;
    let nm_sel = selector(".nm")?;
    let img_sel = selector("img")?;
    let title = element
        .select(&h3_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing set title".to_owned()))?;
    let author = element.select(&nm_sel).next().map(jsoup_text);
    let thumbnail_url = element.select(&img_sel).next().and_then(largest_srcset);
    Ok(SManga {
        url: element.attr("href").unwrap_or_default().to_owned(),
        title: Some(title),
        author,
        thumbnail_url,
        content_rating: Some(ContentRating::Adults),
        ..SManga::default()
    })
}

fn sets_url(page: i32, sort: Option<&str>, origin: Option<&str>) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/sets"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        if let Some(value) = sort
            && !value.is_empty()
        {
            pairs.append_pair("sort", value);
        }
        if let Some(value) = origin
            && !value.is_empty()
        {
            pairs.append_pair("origin", value);
        }
        if page > 1 {
            pairs.append_pair("page", &page.to_string());
        }
    }
    if url.query() == Some("") {
        url.set_query(None);
    }
    Ok(url)
}

fn extract_gallery(doc: &Html) -> Result<ImageGallery, SourceError> {
    let script_sel = selector(r#"script[type="application/ld+json"]"#)?;
    for script in doc.select(&script_sel) {
        let data: String = script.text().collect();
        if data.contains("\"ImageGallery\"") {
            return serde_json::from_str(&data)
                .map_err(|error| SourceError::Other(format!("invalid gallery json: {error}")));
        }
    }
    Err(SourceError::Other(
        "missing ImageGallery json-ld".to_owned(),
    ))
}

fn parse_details(
    manga_url: &str,
    doc: &Html,
    gallery: &ImageGallery,
) -> Result<SManga, SourceError> {
    let h1_sel = selector("h1")?;
    let tags_sel = selector("[data-testid=set-tags] a")?;
    let series_sel = selector(r#"a[href^="/series/"]"#)?;
    let chars_sel = selector(r#"a[href^="/characters/"]"#)?;

    let raw_title = doc
        .select(&h1_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing h1 title".to_owned()))?;
    let title = raw_title.replacen(" \u{00B7} ", ": ", 1);

    let mut desc = MarkdownDescription::default();
    if let Some(text) = gallery.description.as_deref() {
        desc.description_text(text);
    }
    desc.info(&format!("{} photos", gallery.image.len()));

    let genres: Vec<String> = doc.select(&tags_sel).map(jsoup_text).collect();

    let mut extra_info = Vec::new();
    if let Some(series) = doc.select(&series_sel).next().map(jsoup_text) {
        extra_info.push(ExtraInfo {
            label: "Series".to_owned(),
            value: series,
        });
    }
    let characters: Vec<String> = doc
        .select(&chars_sel)
        .map(jsoup_text)
        .filter(|value| !value.is_empty())
        .collect();
    if !characters.is_empty() {
        extra_info.push(ExtraInfo {
            label: "Characters".to_owned(),
            value: characters.join(", "),
        });
    }

    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        author: gallery
            .author
            .as_ref()
            .and_then(|author| author.name.clone()),
        description: desc.build(),
        thumbnail_url: gallery.image.first().cloned(),
        genres,
        extra_info,
        status: STATUS_COMPLETED,
        content_rating: Some(ContentRating::Adults),
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    })
}

fn select_value(
    filters: &[FilterChange],
    position: i32,
    values: &[&'static str],
) -> Option<&'static str> {
    let index = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    values.get(index).copied()
}

#[async_trait]
impl Source for SimplyCosplay {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = sets_url(page, Some("most_viewed"), None)?;
        self.get_set_list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = sets_url(page, None, None)?;
        self.get_set_list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            let sort = select_value(filters, 1, SORT_VALUES);
            let origin = select_value(filters, 2, ORIGIN_VALUES);
            let url = sets_url(page, sort, origin)?;
            return self.get_set_list(url).await;
        }
        let mut url = Url::parse(&format!("{BASE_URL}/search"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("q", query);
            if page > 1 {
                pairs.append_pair("page", &page.to_string());
            }
        }
        self.get_set_list(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Ignored when searching by text".to_owned(),
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORT_LABELS.iter().map(|s| (*s).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Show".to_owned(),
                values: ORIGIN_LABELS.iter().map(|s| (*s).to_owned()).collect(),
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let doc = self.get_document(url).await?;
        let gallery = extract_gallery(&doc)?;
        let updated = parse_details(&manga.url, &doc, &gallery)?;
        let chapters = vec![SChapter {
            url: manga.url,
            name: "Gallery".to_owned(),
            number: Some("nan".to_owned()),
            ..SChapter::default()
        }];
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
        let manga_url = manga.map(|item| format!("{BASE_URL}{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}{}", chapter.url);
        let doc = self.get_document(url).await?;
        let gallery = extract_gallery(&doc)?;
        gallery
            .image
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| {
                let index =
                    i32::try_from(index).map_err(|error| SourceError::Other(error.to_string()))?;
                Ok(Page {
                    index,
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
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

    async fn set_preference(
        &self,
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kappabeast.com";
const CDN_URL: &str = "https://strapi.kappabeast.com";
const SOURCE_ID: i64 = 2_598_579_144_085_032_375;
const PAGE_SIZE: i32 = 20;

const GENRES: [(&str, &str); 9] = [
    ("All", ""),
    ("Fantasy", "Fantasy"),
    ("Romance", "Romance"),
    ("Comedy", "Comedy"),
    ("Drama", "Drama"),
    ("Thriller", "Thriller"),
    ("Action", "Action"),
    ("Psychological", "Psychological"),
    ("Isekai", "Isekai"),
];

const STATUSES: [(&str, &str); 4] = [
    ("All", ""),
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
    ("Hiatus", "Hiatus"),
];

const TYPES: [(&str, &str); 4] = [
    ("All", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
];

const SORTS: [(&str, &str); 4] = [
    ("Popularity", ""),
    ("Latest Updates", "updatedAt:desc"),
    ("Newest", "createdAt:desc"),
    ("A-Z Name", "title:asc"),
];

#[derive(Deserialize)]
struct SearchResponse {
    data: Vec<MangaData>,
    meta: Meta,
}

#[derive(Deserialize)]
struct Meta {
    pagination: Pagination,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    page: i32,
    page_count: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaData {
    document_id: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default, rename = "manga_status")]
    manga_status: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    slug: String,
    #[serde(default)]
    media: Option<Vec<Media>>,
    #[serde(default)]
    category: Option<Vec<Category>>,
    #[serde(default)]
    chapters: Option<Vec<ChapterData>>,
}

impl MangaData {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("{}#{}", self.slug, self.document_id),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .media
                .as_deref()
                .unwrap_or_default()
                .first()
                .and_then(|media| media.cover_image.as_ref())
                .and_then(|cover| cover.url.as_deref())
                .map(|url| format!("{CDN_URL}{url}")),
            description: self.description.clone(),
            author: self.author.clone(),
            artist: self.artist.clone(),
            genre: self.category.as_ref().map(|categories| {
                categories
                    .iter()
                    .map(|category| category.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            status: match self.manga_status.as_deref() {
                Some("Ongoing") => 1,
                Some("Completed") => 2,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    fn to_chapters(&self) -> Vec<SChapter> {
        self.chapters
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|chapter| chapter.to_chapter(&self.slug, &self.document_id))
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Media {
    #[serde(default)]
    cover_image: Option<CoverImage>,
}

#[derive(Deserialize)]
struct CoverImage {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct Category {
    name: String,
}

#[derive(Deserialize)]
struct ChapterPageResponse {
    data: Vec<ChapterPage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterPage {
    #[serde(default)]
    html_content: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterData {
    number: f32,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
}

impl ChapterData {
    fn to_chapter(&self, slug: &str, document_id: &str) -> SChapter {
        let label = if self.number.fract() == 0.0 {
            format!("{}", self.number.trunc())
        } else {
            float_text(self.number)
        };
        let name = format!("Chapter {label}");
        let name = match self.title.as_deref() {
            Some(title) if !title.trim().is_empty() && title != name => {
                format!("{name} - {title}")
            }
            _ => name,
        };
        SChapter {
            url: format!("{slug}/{}#{document_id}", float_text(self.number)),
            name,
            chapter_number: self.number,
            date_upload: self
                .created_at
                .as_deref()
                .and_then(parse_instant)
                .unwrap_or(0),
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

pub struct KappaBeast {
    info: SourceInfo,
    net: Net,
}

impl KappaBeast {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Kappa Beast".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Kappa Beast ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn list(&self, pairs: &[(&str, String)]) -> Result<SearchResponse, SourceError> {
        let mut url = Url::parse(&format!("{CDN_URL}/api/mangas"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut query = url.query_pairs_mut();
            for (key, value) in pairs {
                query.append_pair(key, value);
            }
        }
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn browse_pairs(
        page: i32,
        query: &str,
        selected: &[(&str, &str); 4],
    ) -> Vec<(&'static str, String)> {
        let mut pairs: Vec<(&'static str, String)> = Vec::new();
        if !query.trim().is_empty() {
            pairs.push(("filters[title][$containsi]", query.to_owned()));
        }
        pairs.push(("pagination[page]", page.to_string()));
        pairs.push(("pagination[pageSize]", PAGE_SIZE.to_string()));
        pairs.push(("populate[media][populate]", "*".to_owned()));
        pairs.push(("populate[category][fields][0]", "name".to_owned()));
        for (param, value) in [
            ("filters[category][name][$eq]", selected[0].1),
            ("filters[manga_status][$eq]", selected[1].1),
            ("filters[type][$eq]", selected[2].1),
            ("sort[0]", selected[3].1),
        ] {
            if !value.is_empty() {
                pairs.push((param, value.to_owned()));
            }
        }
        pairs
    }

    fn selected(
        filters: &[FilterChange],
        position: i32,
        options: &[(&'static str, &'static str)],
    ) -> (&'static str, &'static str) {
        let state = filters
            .iter()
            .find(|change| change.position == position)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        options
            .get(state)
            .or_else(|| options.first())
            .copied()
            .unwrap_or_default()
    }

    fn details_pairs(slug: &str) -> Vec<(&'static str, String)> {
        vec![
            ("filters[slug][$eq]", slug.to_owned()),
            ("populate[media][populate]", "*".to_owned()),
            ("populate[category][fields][0]", "name".to_owned()),
            ("populate[chapters][fields][0]", "number".to_owned()),
            ("populate[chapters][fields][1]", "title".to_owned()),
            ("populate[chapters][fields][2]", "createdAt".to_owned()),
            ("populate[chapters][sort][0]", "number:desc".to_owned()),
            ("pagination[pageSize]", "1".to_owned()),
        ]
    }

    fn slug_of(manga: &SManga) -> String {
        Url::parse(&format!("{BASE_URL}/{}", manga.url))
            .ok()
            .and_then(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.next().map(str::to_owned))
            })
            .unwrap_or_default()
    }

    fn sorting(filters: &[FilterChange]) -> [(&'static str, &'static str); 4] {
        [
            Self::selected(filters, 1, &GENRES),
            Self::selected(filters, 2, &STATUSES),
            Self::selected(filters, 3, &TYPES),
            Self::selected(filters, 4, &SORTS),
        ]
    }
}

fn float_text(number: f32) -> String {
    if number.fract() == 0.0 {
        format!("{number:.1}")
    } else {
        format!("{number}")
    }
}

fn parse_instant(date: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(date)
        .ok()
        .map(|date| date.timestamp_millis())
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

#[async_trait]
impl Source for KappaBeast {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select = |name: &str, options: &[(&str, &str)]| Filter::Select {
            name: name.to_owned(),
            values: options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        };
        Ok(vec![
            Filter::Header {
                name: "Note: Search and active filters are applied together".to_owned(),
            },
            select("Genre", &GENRES),
            select("Status", &STATUSES),
            select("Type", &TYPES),
            select("Sort By", &SORTS),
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
        let pairs = Self::browse_pairs(
            page,
            "",
            &[("All", ""), ("All", ""), ("All", ""), ("Popularity", "")],
        );
        let result = self.list(&pairs).await?;
        Ok(MangasPage {
            mangas: result.data.iter().map(MangaData::to_smanga).collect(),
            has_next_page: result.meta.pagination.page < result.meta.pagination.page_count,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let pairs = Self::browse_pairs(
            page,
            "",
            &[
                ("All", ""),
                ("All", ""),
                ("All", ""),
                ("Latest Updates", "updatedAt:desc"),
            ],
        );
        let result = self.list(&pairs).await?;
        Ok(MangasPage {
            mangas: result.data.iter().map(MangaData::to_smanga).collect(),
            has_next_page: result.meta.pagination.page < result.meta.pagination.page_count,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let pairs = Self::browse_pairs(page, query, &Self::sorting(filters));
        let result = self.list(&pairs).await?;
        Ok(MangasPage {
            mangas: result.data.iter().map(MangaData::to_smanga).collect(),
            has_next_page: result.meta.pagination.page < result.meta.pagination.page_count,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = Self::slug_of(&manga);
        let result = self.list(&Self::details_pairs(&slug)).await?;
        let data = result
            .data
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("List is empty.".to_owned()))?;
        let mut manga = data.to_smanga();
        manga.initialized = true;
        Ok(MangaUpdate {
            chapters: data.to_chapters(),
            manga,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/reader/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some(url) = Url::parse(&format!("{BASE_URL}/{}", chapter.url)).ok() else {
            return Ok(Vec::new());
        };
        let document_id = url.fragment().unwrap_or_default().to_owned();
        let segments: Vec<String> = url
            .path_segments()
            .map_or_default(|segments| segments.map(str::to_owned).collect());
        let chapter_num = segments.get(1).cloned().unwrap_or_default();
        let mut api = Url::parse(&format!("{CDN_URL}/api/chapters"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = api.query_pairs_mut();
            pairs.append_pair("filters[manga][documentId][$eq]", &document_id);
            pairs.append_pair("filters[number][$eq]", &chapter_num);
            pairs.append_pair("pagination[pageSize]", "1");
        }
        let response = self.net.send(Request::get(api.as_str())).await?.success()?;
        let result: ChapterPageResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let Some(html) = result
            .data
            .first()
            .and_then(|page| page.html_content.as_deref())
        else {
            return Ok(Vec::new());
        };
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let document = Html::parse_fragment(html);
        let link_sel = parse_selector("div.separator > a")?;
        let mut pages = Vec::new();
        for link in document.select(&link_sel) {
            let href = link.attr("href").unwrap_or_default().trim();
            let Ok(image) = base.join(href) else {
                continue;
            };
            let mut image = image;
            let mut segments: Vec<String> = image
                .path_segments()
                .map_or_default(|segments| segments.map(str::to_owned).collect());
            if let Some(segment) = segments.get_mut(4) {
                "s0".clone_into(segment);
                image.set_path(&format!("/{}", segments.join("/")));
            }
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.into()),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

impl KappaBeast {
    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
        if segments.first() != Some(&"series") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let mut result = self
            .list(&[
                ("filters[slug][$eq]", (*slug).to_owned()),
                ("populate[media][populate]", "*".to_owned()),
                ("populate[category][fields][0]", "name".to_owned()),
                ("pagination[pageSize]", "1".to_owned()),
            ])
            .await?;
        Ok(result.data.drain(..).next().map(|data| data.to_smanga()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_keep_the_kotlin_float_text() {
        assert_eq!(float_text(70.0), "70.0");
        assert_eq!(float_text(69.5), "69.5");
    }

    #[test]
    fn browse_pairs_follow_the_strapi_order() {
        let pairs = KappaBeast::browse_pairs(
            1,
            "love",
            &[
                ("All", ""),
                ("All", ""),
                ("All", ""),
                ("Latest Updates", "updatedAt:desc"),
            ],
        );
        let mut url = Url::parse(&format!("{CDN_URL}/api/mangas")).expect("url");
        {
            let mut query = url.query_pairs_mut();
            for (key, value) in &pairs {
                query.append_pair(key, value);
            }
        }
        assert_eq!(
            url.as_str(),
            "https://strapi.kappabeast.com/api/mangas?filters%5Btitle%5D%5B%24containsi%5D=love&pagination%5Bpage%5D=1&pagination%5BpageSize%5D=20&populate%5Bmedia%5D%5Bpopulate%5D=*&populate%5Bcategory%5D%5Bfields%5D%5B0%5D=name&sort%5B0%5D=updatedAt%3Adesc"
        );
    }

    #[test]
    fn chapters_keep_the_document_id_in_the_url() {
        let chapter = ChapterData {
            number: 70.0,
            title: Some("I hate scary stuff".to_owned()),
            created_at: Some("2026-11-16T12:30:20.400Z".to_owned()),
        };
        let chapter = chapter.to_chapter("a-slug", "doc");
        assert_eq!(chapter.url, "a-slug/70.0#doc");
        assert_eq!(chapter.name, "Chapter 70 - I hate scary stuff");
        assert_eq!(chapter.chapter_number, 70.0);
        assert!(chapter.date_upload > 0);
    }

    #[test]
    fn the_slug_keeps_the_empty_first_segment() {
        let manga = SManga {
            url: "/zzzz-missing".to_owned(),
            ..SManga::default()
        };
        assert_eq!(KappaBeast::slug_of(&manga), "");
        let normal = SManga {
            url: "a-slug#doc".to_owned(),
            ..SManga::default()
        };
        assert_eq!(KappaBeast::slug_of(&normal), "a-slug");
    }
}

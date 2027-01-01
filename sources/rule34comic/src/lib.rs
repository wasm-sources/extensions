mod html;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, attr_or_null, doc_base_url, jsoup_text, own_text, parse_selector, strip_domain,
};
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rule34comic.party";
const SOURCE_ID: i64 = 5_276_184_613_570_933_378;

const HOME_BLOCK: &str = "list_albums_most_recent_albums";
const LIST_BLOCK: &str = "list_albums_common_albums_list";
const SEARCH_BLOCK: &str = "list_albums_albums_list_search_result";
const LIST_TYPES: &[&str] = &["tags", "categories", "models"];

const SORTS: &[(&str, &str)] = &[
    ("Most Viewed", "album_viewed"),
    ("Newest", "post_date"),
    ("Top Rated", "rating"),
];

static RELATIVE_DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+) (second|minute|hour|day|week|month|year)s? ago").ok());

pub struct Rule34Comic {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Rule34Comic {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Rule34Comic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Rule34Comic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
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

    fn site_url(segments: &[&str]) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("base url cannot hold paths".to_owned()))?;
            for segment in segments {
                path.push(segment);
            }
            path.push("");
        }
        Ok(url)
    }

    fn album_url(page_url: Url, block: &str, sort: &str, page: i32, query: Option<&str>) -> String {
        let mut url = page_url;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("mode", "async");
            pairs.append_pair("function", "get_block");
            pairs.append_pair("block_id", block);
            pairs.append_pair("sort_by", sort);
            if let Some(query) = query {
                pairs.append_pair("q", query);
                pairs.append_pair("from_albums", &page.to_string());
            } else {
                pairs.append_pair("from", &page.to_string());
            }
        }
        url.into()
    }

    async fn album_list(
        &self,
        page_url: Url,
        block: &str,
        sort: &str,
        page: i32,
        query: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(Self::album_url(page_url, block, sort, page, query))
            .await?;
        let link_sel = parse_selector("div.item.thumb:not(.adv-card) > a.th")?;
        let title_sel = parse_selector(".thumb_title")?;
        let img_sel = parse_selector("img")?;
        let next_sel = parse_selector(".pagination .item.next")?;
        let mut mangas = Vec::new();
        for link in doc.select(&link_sel) {
            let title = link
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing album title".to_owned()))?;
            let thumbnail_url = link.select(&img_sel).next().map(|img| {
                attr_or_null(&base, img, "data-original")
                    .unwrap_or_else(|| abs_url(&base, img, "src"))
            });
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(title),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        let has_next_page = doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn by_url(&self, url: &Url, page: i32) -> Result<Option<MangasPage>, SourceError> {
        let Some(host) = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned))
        else {
            return Ok(None);
        };
        if url.host_str().map(|host| host.trim_start_matches("www.")) != Some(host.as_str()) {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .into_iter()
            .flatten()
            .filter(|segment| !segment.is_empty())
            .collect();
        let list_page = segments.get(1).and_then(|page| page.parse::<i32>().ok());
        if segments == ["comic"]
            || (segments.len() == 2
                && *segments.first().ok_or(SourceError::NotFound)? == "comic"
                && list_page.is_some())
        {
            let from = list_page.unwrap_or(1) + page - 1;
            return Ok(Some(
                self.album_list(Self::site_url(&[])?, HOME_BLOCK, "post_date", from, None)
                    .await?,
            ));
        }
        if segments.len() == 2 && *segments.first().ok_or(SourceError::NotFound)? == "search" {
            return Ok(Some(
                self.album_list(
                    Self::site_url(&["search"])?,
                    SEARCH_BLOCK,
                    "post_date",
                    page,
                    Some(*segments.get(1).ok_or(SourceError::NotFound)?),
                )
                .await?,
            ));
        }
        if segments.len() == 2
            && LIST_TYPES.contains(segments.first().ok_or(SourceError::NotFound)?)
        {
            return Ok(Some(
                self.album_list(
                    Self::site_url(&[
                        *segments.first().ok_or(SourceError::NotFound)?,
                        *segments.get(1).ok_or(SourceError::NotFound)?,
                    ])?,
                    LIST_BLOCK,
                    "post_date",
                    page,
                    None,
                )
                .await?,
            ));
        }
        if segments.len() == 3 && *segments.first().ok_or(SourceError::NotFound)? == "comic" {
            let path = format!(
                "/comic/{}/{}/",
                *segments.get(1).ok_or(SourceError::NotFound)?,
                *segments.get(2).ok_or(SourceError::NotFound)?
            );
            let manga = Self::empty_manga(&path);
            let update = self.manga_update(manga, Vec::new(), true, false).await?;
            return Ok(Some(MangasPage {
                mangas: vec![update.manga],
                has_next_page: false,
            }));
        }
        Ok(None)
    }

    fn empty_manga(url: &str) -> SManga {
        SManga {
            url: url.to_owned(),
            title: None,
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: None,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn parse_relative_date(&self, text: &str) -> i64 {
        let Some(captures) = RELATIVE_DATE.as_ref().and_then(|re| re.captures(text)) else {
            return 0;
        };
        let Some(amount) = captures
            .get(1)
            .and_then(|value| value.as_str().parse::<i64>().ok())
        else {
            return 0;
        };
        let unit_ms: i64 = match captures.get(2).map(|unit| unit.as_str()) {
            Some("second") => 1_000,
            Some("minute") => 60_000,
            Some("hour") => 3_600_000,
            Some("day") => 86_400_000,
            Some("week") => 7 * 86_400_000,
            Some("month") => 30 * 86_400_000,
            Some("year") => 365 * 86_400_000,
            _ => return 0,
        };
        (self.now)().saturating_sub(amount.saturating_mul(unit_ms))
    }

    fn row<'a>(rows: &[(String, ElementRef<'a>)], label: &str) -> Option<ElementRef<'a>> {
        rows.iter()
            .rev()
            .find(|(key, _)| key == label)
            .map(|(_, value)| *value)
    }
}

#[async_trait]
impl Source for Rule34Comic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Sort".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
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
        self.album_list(Self::site_url(&[])?, HOME_BLOCK, "album_viewed", page, None)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.album_list(Self::site_url(&[])?, HOME_BLOCK, "post_date", page, None)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
            && let Some(result) = self.by_url(&url, page).await?
        {
            return Ok(result);
        }
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| SORTS.get(state))
            .map_or("album_viewed", |(_, value)| *value);
        if query.trim().is_empty() {
            return self
                .album_list(Self::site_url(&[])?, HOME_BLOCK, sort, page, None)
                .await;
        }
        self.album_list(
            Self::site_url(&["search"])?,
            SEARCH_BLOCK,
            sort,
            page,
            Some(query.trim()),
        )
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let row_sel = parse_selector(".album-meta-row")?;
        let label_sel = parse_selector(".album-meta-row__label")?;
        let values_sel = parse_selector(".album-meta-row__values")?;
        let mut rows: Vec<(String, ElementRef<'_>)> = Vec::new();
        for row in doc.select(&row_sel) {
            let (Some(label), Some(values)) = (
                row.select(&label_sel).next(),
                row.select(&values_sel).next(),
            ) else {
                return Err(SourceError::Other("incomplete album row".to_owned()));
            };
            rows.push((jsoup_text(label).trim_end_matches(':').to_owned(), values));
        }
        let hero_sel = parse_selector("h1.album-hero__title")?;
        let title = doc
            .select(&hero_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing album title".to_owned()))?;
        let artist_sel = parse_selector(r#"a:not([href$="/unknown-artist/"])"#)?;
        let artist = Self::row(&rows, "Artists").map(|values| {
            values
                .select(&artist_sel)
                .map(own_text)
                .collect::<Vec<_>>()
                .join(", ")
        });
        let artist = artist.filter(|artist| !artist.is_empty());
        let tag_sel = parse_selector("a.tag_item")?;
        let genre = Self::row(&rows, "Tags").map(|values| {
            values
                .select(&tag_sel)
                .map(own_text)
                .collect::<Vec<_>>()
                .join(", ")
        });
        let genre = genre.filter(|genre| !genre.is_empty());
        let mut description = MarkdownDescription::default();
        let pages = Self::row(&rows, "Pages").map(|values| format!("{} pages", jsoup_text(values)));
        description.info(&[pages]);
        let link_sel = parse_selector("a")?;
        let categories: Vec<String> = Self::row(&rows, "Categories")
            .map_or_else(Vec::new, |values| {
                values.select(&link_sel).map(own_text).collect()
            });
        description.field("Categories", &categories);
        let thumb_sel = parse_selector("img.thumb:not(.lazy-load)")?;
        let thumbnail_url = doc
            .select(&thumb_sel)
            .next()
            .map(|img| abs_url(&base, img, "src"))
            .or_else(|| manga.thumbnail_url.clone());
        let plain_sel = parse_selector(".meta_plain")?;
        let date_upload = Self::row(&rows, "Uploaded")
            .and_then(|values| values.select(&plain_sel).next())
            .map(jsoup_text)
            .map_or(0, |text| self.parse_relative_date(&text));
        let details = SManga {
            url: manga.url.clone(),
            title: Some(title),
            artist: artist.clone(),
            author: artist,
            description: description.build(),
            extra_info: [("Categories", Some(categories.join(", ")))]
                .into_iter()
                .filter_map(|(label, value)| {
                    value
                        .filter(|s| !s.trim().is_empty())
                        .map(|value| ext_common::api::ExtraInfo {
                            label: label.into(),
                            value,
                        })
                })
                .collect(),
            genres: genre
                .as_deref()
                .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect()),
            genre,
            status: 2,
            thumbnail_url,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        };
        let chapter = SChapter {
            url: manga.url,
            name: "Chapter".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let link_sel = parse_selector(r#"a.item[href*="/get_image/"]"#)?;
        Ok(doc
            .select(&link_sel)
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, link, "href")),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_matches_the_extension() {
        let source = Rule34Comic::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "Rule34Comic (EN)");
        assert!(source.info().supports_latest);
    }

    #[test]
    fn relative_dates_use_the_site_units() {
        let now = 1_796_556_000_000;
        let source = Rule34Comic::new("en", Net::Tape("unused".into()), Arc::new(move || now));
        assert_eq!(
            source.parse_relative_date("4 years ago"),
            now - 4 * 365 * 86_400_000
        );
        assert_eq!(
            source.parse_relative_date("2 weeks ago"),
            now - 14 * 86_400_000
        );
        assert_eq!(source.parse_relative_date("4 hours ago"), now - 14_400_000);
        assert_eq!(source.parse_relative_date("yesterday"), 0);
    }

    #[test]
    fn album_urls_carry_the_block_parameters() {
        assert_eq!(
            Rule34Comic::album_url(
                Rule34Comic::site_url(&[]).unwrap(),
                HOME_BLOCK,
                "album_viewed",
                2,
                None
            ),
            "https://rule34comic.party/?mode=async&function=get_block&block_id=list_albums_most_recent_albums&sort_by=album_viewed&from=2"
        );
        assert_eq!(
            Rule34Comic::album_url(
                Rule34Comic::site_url(&["search"]).unwrap(),
                SEARCH_BLOCK,
                "album_viewed",
                1,
                Some("love")
            ),
            "https://rule34comic.party/search/?mode=async&function=get_block&block_id=list_albums_albums_list_search_result&sort_by=album_viewed&q=love&from_albums=1"
        );
    }
}

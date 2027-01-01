mod html;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, own_text, parse_selector, strip_domain};
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://teamsany.com";
const SOURCE_ID: i64 = 5_675_386_432_395_414_474;
const VIETNAM_OFFSET_SECS: i32 = 7 * 3600;

const SORTS: &[(&str, &str)] = &[
    ("Mới cập nhật", "modified"),
    ("Truyện mới", "date"),
    ("Bình luận", "comment_count"),
    ("Tên truyện", "title"),
];

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\d+(\.\d+)?").ok());

pub struct SanyTeam {
    info: SourceInfo,
    net: Net,
}

impl SanyTeam {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Sany Team".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Sany Team ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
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

    fn list_url(path: &str, page: i32, pairs: &[(&str, &str)]) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("base url cannot hold paths".to_owned()))?;
            for segment in path.split('/') {
                segments.push(segment);
            }
            if page > 1 {
                segments.push("page").push(&page.to_string());
            }
            segments.push("");
        }
        if !pairs.is_empty() {
            let mut query = url.query_pairs_mut();
            for (name, value) in pairs {
                query.append_pair(name, value);
            }
        }
        Ok(url.into())
    }

    async fn manga_list(
        &self,
        path: &str,
        page: i32,
        pairs: &[(&str, &str)],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(Self::list_url(path, page, pairs)?).await?;
        let link_sel = parse_selector("div.animposx > a")?;
        let title_sel = parse_selector(".title")?;
        let img_sel = parse_selector("img")?;
        let pager_sel = parse_selector(".pagination a")?;
        let arrow_sel = parse_selector(".fa-caret-right")?;
        let mut mangas = Vec::new();
        for link in doc.select(&link_sel) {
            let title = link
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(title),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                thumbnail_url: link
                    .select(&img_sel)
                    .next()
                    .map(|img| abs_url(&base, img, "src")),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        let has_next_page = doc
            .select(&pager_sel)
            .any(|link| link.select(&arrow_sel).next().is_some());
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
        let span_sel = parse_selector(".spe span")?;
        let bold_sel = parse_selector("b")?;
        let found = doc.select(&span_sel).find(|span| {
            span.select(&bold_sel)
                .next()
                .is_some_and(|bold| jsoup_text(bold) == label)
        });
        Ok(found.map(own_text).filter(|text| !text.is_empty()))
    }

    fn parse_details(doc: &Html, base: &Url, path: &str) -> Result<SManga, SourceError> {
        let title_sel = parse_selector(".infox h1.entry-title")?;
        let title = doc
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumb_sel = parse_selector(".infoanime .thumb img")?;
        let genre_sel = parse_selector(".infox .genre-info a")?;
        let description_sel = parse_selector(".infox .desc .entry-content")?;
        let manga_type = Self::info_value(doc, "Type")?;
        let mut genres: Vec<String> = manga_type.into_iter().collect();
        for link in doc.select(&genre_sel) {
            let name = jsoup_text(link);
            if !genres.contains(&name) {
                genres.push(name);
            }
        }
        let genre = if genres.is_empty() {
            None
        } else {
            Some(genres.join(", "))
        };
        let status = match Self::info_value(doc, "Tình Trạng")?
            .map(|value| value.to_lowercase())
            .as_deref()
        {
            Some("đang làm") => 1,
            Some("đã hoàn") => 2,
            _ => 0,
        };
        let alt_titles: Vec<String> = Self::info_value(doc, "Tên Khác")?
            .map_or_else(Vec::new, |value| {
                value.split(", ").map(str::to_owned).collect()
            });
        let alt_refs: Vec<&str> = alt_titles.iter().map(String::as_str).collect();
        let mut description = MarkdownDescription::new();
        description.description(doc.select(&description_sel).next(), base);
        description.alt_titles(&alt_refs);
        Ok(SManga {
            url: path.to_owned(),
            title: Some(jsoup_text(title)),
            artist: None,
            author: Self::info_value(doc, "Tác Giả")?,
            description: description.build(),
            genre,
            status,
            thumbnail_url: doc
                .select(&thumb_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            alt_titles,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        })
    }

    fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let item_sel = parse_selector("#chapter_list li")?;
        let link_sel = parse_selector(".lchx a")?;
        let eps_sel = parse_selector(".eps chapter")?;
        let date_sel = parse_selector(".date")?;
        let group = Self::info_value(doc, "Nhóm Dịch")?;
        let mut chapters = Vec::new();
        for item in doc.select(&item_sel) {
            let link = item
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
            let number_str = item
                .select(&eps_sel)
                .next()
                .map(jsoup_text)
                .and_then(|text| {
                    NUMBER_RE
                        .as_ref()
                        .and_then(|re| re.find(&text))
                        .map(|found| found.as_str().to_owned())
                });
            let chapter_number = number_str
                .as_deref()
                .and_then(|value| value.parse::<f32>().ok())
                .unwrap_or(-1.0);
            let number = number_str
                .as_deref()
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .map(ext_common::metadata::chapter_number_string);
            let date_upload = item
                .select(&date_sel)
                .next()
                .map(jsoup_text)
                .map_or(0, |date| parse_date(&date));
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: jsoup_text(link),
                chapter_number,
                number,
                scanlator: group.clone(),
                date_upload,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }
}

#[must_use]
pub fn parse_date(text: &str) -> i64 {
    let Ok(naive) = NaiveDate::parse_from_str(text, "%d/%m/%Y") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(VIETNAM_OFFSET_SECS) else {
        return 0;
    };
    naive
        .and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).earliest())
        .map_or(0, |stamp| stamp.timestamp_millis())
}

fn sort_parameters(filters: &[FilterChange], pairs: &mut Vec<(String, String)>) {
    let Some(selection) = filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state)
    else {
        return;
    };
    let index = usize::try_from(selection.index).unwrap_or(0);
    let Some((_, value)) = SORTS.get(index) else {
        return;
    };
    pairs.push(("orderby".to_owned(), (*value).to_owned()));
    pairs.push((
        "order".to_owned(),
        if selection.ascending { "asc" } else { "desc" }.to_owned(),
    ));
}

#[async_trait]
impl Source for SanyTeam {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Sort {
            name: "Sắp xếp".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: None,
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
        self.manga_list("manga", page, &[("orderby", "comment_count")])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("manga", page, &[("orderby", "modified")])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = site_url(query) {
            return self.by_url(url, page).await;
        }
        let mut pairs: Vec<(String, String)> = Vec::new();
        if !query.trim().is_empty() {
            pairs.push(("s".to_owned(), query.trim().to_owned()));
        }
        sort_parameters(filters, &mut pairs);
        let refs: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        self.manga_list("manga", page, &refs).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let details = Self::parse_details(&doc, &base, &manga.url)?;
        let chapters = Self::parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let image_sel = parse_selector("div.reader-area img")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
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

impl SanyTeam {
    fn site_path(url: &Url) -> Option<Vec<String>> {
        let host = Url::parse(BASE_URL).ok()?.host_str()?.to_owned();
        if url.host_str()?.trim_start_matches("www.") != host {
            return None;
        }
        Some(
            url.path_segments()
                .into_iter()
                .flatten()
                .filter(|segment| !segment.is_empty())
                .map(str::to_owned)
                .collect(),
        )
    }

    async fn by_url(&self, url: Url, page: i32) -> Result<MangasPage, SourceError> {
        let Some(path) = Self::site_path(&url) else {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        };
        if path.len() == 2 && *path.first().ok_or(SourceError::NotFound)? == "genre" {
            return self
                .manga_list(
                    &format!("genre/{}", *path.get(1).ok_or(SourceError::NotFound)?),
                    page,
                    &[],
                )
                .await;
        }
        let series_path =
            if path.len() == 2 && *path.first().ok_or(SourceError::NotFound)? == "manga" {
                Some(format!(
                    "/manga/{}/",
                    *path.get(1).ok_or(SourceError::NotFound)?
                ))
            } else if path.len() == 1 {
                let (doc, base) = self
                    .get_doc(format!(
                        "{BASE_URL}/{}/",
                        *path.first().ok_or(SourceError::NotFound)?
                    ))
                    .await?;
                let link_sel = parse_selector(".sbdbti a[href*=/manga/]")?;
                doc.select(&link_sel)
                    .next()
                    .map(|link| strip_domain(&abs_url(&base, link, "href")))
            } else {
                None
            };
        let Some(series_path) = series_path else {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        };
        let (doc, base) = self.get_doc(format!("{BASE_URL}{series_path}")).await?;
        let manga = Self::parse_details(&doc, &base, &series_path)?;
        Ok(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        })
    }
}

fn site_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ext_common::api::SortSelection;

    #[test]
    fn info_matches_the_extension() {
        let source = SanyTeam::new("vi", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "Sany Team (VI)");
    }

    #[test]
    fn dates_are_the_start_of_the_day_in_vietnam() {
        assert_eq!(parse_date("22/03/2026"), 1_774_112_400_000);
        assert_eq!(parse_date("2026-03-22"), 0);
    }

    #[test]
    fn list_urls_put_the_page_before_the_query() {
        assert_eq!(
            SanyTeam::list_url("manga", 1, &[("orderby", "comment_count")]).unwrap(),
            "https://teamsany.com/manga/?orderby=comment_count"
        );
        assert_eq!(
            SanyTeam::list_url("manga", 2, &[("s", "love")]).unwrap(),
            "https://teamsany.com/manga/page/2/?s=love"
        );
        assert_eq!(
            SanyTeam::list_url("genre/action", 1, &[]).unwrap(),
            "https://teamsany.com/genre/action/"
        );
    }

    #[test]
    fn the_sort_filter_turns_into_query_parameters() {
        let changes = vec![FilterChange {
            position: 0,
            select_state: None,
            check_box_state: None,
            text_state: None,
            tri_state: None,
            group_change: None,
            sort_state: Some(SortSelection {
                index: 1,
                ascending: false,
            }),
        }];
        let mut pairs = Vec::new();
        sort_parameters(&changes, &mut pairs);
        assert_eq!(
            pairs,
            vec![
                ("orderby".to_owned(), "date".to_owned()),
                ("order".to_owned(), "desc".to_owned())
            ]
        );
    }
}

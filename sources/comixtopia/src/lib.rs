#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comixtopia.in.ua";
const API_BASE: &str = "https://supa.comixtopia.in.ua/rest/v1";
const IMG_HOST: &str = "https://comicbookstorage.fra1.cdn.digitaloceanspaces.com";
const SOURCE_ID: i64 = 7_425_856_965_491_574_725;
const NAME: &str = "ComixTopia";
const API_KEY: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiJ9.eyJpc3MiOiJzdXBhYmFzZSIsImlhdCI6MTc2Mzk4NTk2MCwiZXhwIjo0OTE5NjU5NTYwLCJyb2xlIjoiYW5vbiJ9.mYabtnjgn71ekivrvtG86uRTUBgcUOorS9sHlT--Ats";
const PAGINATION: i32 = 10;
const FILTER_HINT: &str = "Натисніть «Скинути», щоб завантажити фільтри";
const LIST_SELECT: &str = "slug,ukrainian_name,cover,authors:authors!inner(id),genres:genres!inner(id),publishers:publishers!inner(id),metadata:comics_metadata!inner(state,views)";
const DETAILS_SELECT: &str = "slug,original_name,ukrainian_name,release_year,comic_status,age_limit,description,cover,authors:authors(name),publishers:publishers(name),genres:genres(name),votes:votes(rating),issues:issues(id,issue_no,translator,created_at,image_list,metadata:issues_metadata!inner(state))";

const ORDER_BY: &[(&str, &str); 4] = &[
    ("Датою", "updated_at"),
    ("Популярністю", "metadata(views)"),
    ("Кількістю перекладених випусків", "issue_count"),
    ("Рік випуску", "release_year"),
];

const AGE_LIMITS: &[(&str, &str)] = &[
    ("0+", "0"),
    ("6+", "6"),
    ("13+", "13"),
    ("16+", "16"),
    ("18+", "18"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Будь-який статус", ""),
    ("Триває", "ongoing"),
    ("Закінчено", "finished"),
];

#[derive(Deserialize)]
struct TitlesList {
    slug: String,
    ukrainian_name: String,
    cover: String,
}

impl TitlesList {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.ukrainian_name.clone()),
            thumbnail_url: Some(format!("{IMG_HOST}/{}", self.cover)),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct NameDto {
    name: String,
}

#[derive(Deserialize)]
struct RatingDto {
    rating: i32,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: i32,
    issue_no: i32,
    translator: String,
    created_at: String,
    image_list: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct MangaFull {
    slug: String,
    original_name: Option<String>,
    ukrainian_name: String,
    release_year: Option<String>,
    comic_status: String,
    age_limit: Option<i32>,
    description: Option<String>,
    cover: String,
    authors: Option<Vec<NameDto>>,
    publishers: Option<Vec<NameDto>>,
    genres: Option<Vec<NameDto>>,
    votes: Option<Vec<RatingDto>>,
    issues: Option<Vec<ChapterDto>>,
}

impl MangaFull {
    fn to_smanga(&self) -> SManga {
        let mut description = String::new();
        if let Some(original_name) = &self.original_name {
            let _formatted = writeln!(description, "**Оригінальна назва**: {original_name}");
        }
        let mut rating = None;
        if let Some(ratings) = self.votes.as_ref().filter(|votes| !votes.is_empty()) {
            let count = ratings.len();
            let total: i64 = ratings.iter().map(|vote| i64::from(vote.rating)).sum();
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "the rating average is printed with two decimals"
            )]
            let average = total as f64 / count as f64;
            rating =
                ext_common::metadata::rating_from_scale(average, 5.0, i32::try_from(count).ok());
            let _formatted = writeln!(
                description,
                "**Рейтинг**: {average:.2}/5 (Голосів: {count})"
            );
        }

        if let Some(release_year) = &self.release_year {
            let _formatted = writeln!(description, "**Рік випуску**: {release_year}");
        }
        if let Some(source) = &self.description {
            description.push_str(source);
        }
        let mut genre = Vec::new();
        if let Some(age_limit) = self.age_limit {
            genre.push(format!("{age_limit}+"));
        }
        genre.extend(
            self.genres
                .as_ref()
                .into_iter()
                .flatten()
                .map(|genre| genre.name.clone()),
        );
        SManga {
            url: self.slug.clone(),
            title: Some(self.ukrainian_name.clone()),
            thumbnail_url: Some(format!("{IMG_HOST}/{}", self.cover)),
            description: Some(description),
            author: self.authors.as_ref().map(|authors| names(authors)),
            artist: self.publishers.as_ref().map(|publishers| names(publishers)),
            genre: Some(genre.join(", ")),
            genres: genre,
            alt_titles: self.original_name.iter().cloned().collect(),
            rating,
            extra_info: [("Рік випуску", self.release_year.clone())]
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
            status: match self.comic_status.as_str() {
                "ongoing" => 1,
                "finished" => 2,
                _ => 0,
            },
            ..SManga::default()
        }
    }

    fn to_schapters(&self, manga_url: &str) -> Vec<SChapter> {
        self.issues.as_ref().map_or_else(Vec::new, |issues| {
            issues
                .iter()
                .map(|chapter| chapter.to_schapter(manga_url))
                .collect()
        })
    }
}

impl ChapterDto {
    fn to_schapter(&self, manga_url: &str) -> SChapter {
        let pages: Vec<Value> = self.image_list.as_ref().map_or_else(Vec::new, |images| {
            images
                .iter()
                .map(|image| Value::String(format!("{IMG_HOST}/{image}")))
                .collect()
        });
        let mut memo = Map::new();
        memo.insert("pages".to_owned(), Value::Array(pages));
        memo.insert("mangaId".to_owned(), Value::String(manga_url.to_owned()));
        SChapter {
            url: self.id.to_string(),
            name: format!("Розділ #{}", self.issue_no),
            number: Some(ext_common::metadata::chapter_number_string(f64::from(
                self.issue_no,
            ))),
            scanlators: Some(self.translator.clone())
                .filter(|s| !s.trim().is_empty())
                .into_iter()
                .collect(),
            chapter_number: chapter_number_f32(self.issue_no),
            date_upload: DateTime::parse_from_rfc3339(&self.created_at)
                .map_or(0, |date| date.timestamp_millis()),
            scanlator: Some(self.translator.clone()).filter(|value| !value.trim().is_empty()),
            memo,
            ..Default::default()
        }
    }
}

fn names(items: &[NameDto]) -> String {
    items
        .iter()
        .map(|item| item.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn chapter_number_f32(number: i32) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let value = number as f32;
    value
}

fn api_url() -> Result<Url, SourceError> {
    Url::parse(API_BASE).map_err(|error| SourceError::Other(format!("invalid url: {error}")))
}

fn api_request(request: Request) -> Request {
    request
        .header("apikey", API_KEY)
        .header("authorization", format!("Bearer {API_KEY}"))
        .header("x-client-info", "supabase-ssr/0.12.5 createBrowserClient")
}

fn count_request(request: Request) -> Request {
    api_request(request).header("Prefer", "count=exact")
}

fn json<T: serde::de::DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_str(&response.text()).map_err(|error| SourceError::Other(error.to_string()))
}

fn has_next_page(response: &Response, page: i32) -> i32 {
    let total = response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-range"))
        .and_then(|(_, value)| value.split_once('/').map(|(_, total)| total))
        .and_then(|total| total.trim().parse::<i32>().ok())
        .unwrap_or(0);
    i32::from(page * 10 < total)
}

fn selected_values(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> Option<Vec<String>> {
    let mut values = Vec::new();
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && inner.check_box_state == Some(true)
            && let Ok(index) = usize::try_from(inner.position)
            && let Some((_, value)) = options.get(index)
        {
            values.push((*value).to_owned());
        }
    }
    if values.is_empty() {
        None
    } else {
        Some(values)
    }
}

fn select_value(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> Option<String> {
    let index = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    options
        .get(index)
        .map(|(_, value)| (*value).to_owned())
        .filter(|value| !value.is_empty())
}

fn sort_value(changes: &[FilterChange]) -> (String, bool) {
    let selection = changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 1,
            ascending: false,
        });
    let index = usize::try_from(selection.index).unwrap_or(1);
    let value = ORDER_BY
        .get(index)
        .map_or(ORDER_BY[1].1, |(_, value)| *value);
    (value.to_owned(), selection.ascending)
}

pub struct ComixTopia {
    info: SourceInfo,
    net: Net,
}

impl ComixTopia {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/titles/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let manga_id = chapter
            .memo
            .get("mangaId")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("missing mangaId".to_owned()))?;
        Ok(format!("{BASE_URL}/titles/{manga_id}/{}", chapter.url))
    }

    fn list_url(
        page: i32,
        sort_by: Option<&str>,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let mut url = api_url()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot append path".to_owned()))?
            .push("comics");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("select", LIST_SELECT);
            pairs.append_pair("metadata.state", "eq.approved");
            if !query.trim().is_empty() {
                pairs.append_pair(
                    "or",
                    &format!("(ukrainian_name.ilike.*{query}*,original_name.ilike.*{query}*)"),
                );
            }
            if let Some(sort_by) = sort_by {
                pairs.append_pair("order", sort_by);
            } else {
                let (sort, ascending) = sort_value(changes);
                pairs.append_pair(
                    "order",
                    &format!("{sort}.{}", if ascending { "asc" } else { "desc" }),
                );
                if sort == "issue_count" {
                    pairs.append_pair("issue_count", "gt.0");
                }
                if let Some(limits) = selected_values(changes, 1, AGE_LIMITS) {
                    pairs.append_pair("age_limit", &format!("in.({})", limits.join(",")));
                }
                if let Some(status) = select_value(changes, 2, STATUSES) {
                    pairs.append_pair("comic_status", &format!("eq.{status}"));
                }
            }
            pairs.append_pair("limit", &PAGINATION.to_string());
            pairs.append_pair("offset", &((page - 1) * PAGINATION).to_string());
        }
        Ok(url)
    }

    async fn list(&self, url: Url) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(count_request(Request::get(url.to_string())))
            .await?
            .success()?;
        let page = url
            .query_pairs()
            .find(|(name, _)| name == "offset")
            .and_then(|(_, value)| value.parse::<i32>().ok())
            .map_or(1, |offset| offset / PAGINATION + 1);
        let mangas: Vec<TitlesList> = json(&response)?;
        Ok(MangasPage {
            mangas: mangas.iter().map(TitlesList::to_smanga).collect(),
            has_next_page: has_next_page(&response, page) == 1,
        })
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

fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Сортувати за".to_owned(),
            values: ORDER_BY
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: 1,
                ascending: false,
            }),
        },
        Filter::Group {
            name: "Вікове обмеження".to_owned(),
            filters: AGE_LIMITS
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        },
        Filter::Select {
            name: "Статус виходу".to_owned(),
            values: STATUSES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

#[async_trait]
impl Source for ComixTopia {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        let url = Self::list_url(page, Some("metadata(views).desc"), "", &[])?;
        self.list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url(page, Some("updated_at.desc"), "", &[])?;
        self.list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::list_url(page, None, query, filters)?;
        self.list(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut url = api_url()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot append path".to_owned()))?
            .push("comics");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("select", DETAILS_SELECT);
            pairs.append_pair("slug", &format!("eq.{}", manga.url));
            pairs.append_pair("issues.metadata.state", "eq.approved");
        }
        let response = self
            .net
            .send(api_request(Request::get(url.to_string())))
            .await?
            .success()?;
        let rows: Vec<MangaFull> = json(&response)?;
        let data = rows
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("List is empty.".to_owned()))?;
        let mut details = data.to_smanga();
        details.initialized = true;
        let mut chapters = data.to_schapters(&manga.url);
        let number = |chapter: &SChapter| {
            chapter
                .number
                .as_deref()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .unwrap_or(f64::NEG_INFINITY)
        };
        chapters.sort_by(|left, right| {
            number(right)
                .total_cmp(&number(left))
                .then_with(|| right.date_upload.cmp(&left.date_upload))
        });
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Self::chapter_url(chapter).ok())
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some(pages) = chapter.memo.get("pages").and_then(Value::as_array) else {
            return Err(SourceError::Other(
                "Не вдалося знайти зображення. Перевірте розділ у WebView.".to_owned(),
            ));
        };
        if pages.is_empty() {
            return Err(SourceError::Other(
                "Не вдалося знайти зображення. Перевірте розділ у WebView.".to_owned(),
            ));
        }
        Ok(pages
            .iter()
            .filter_map(Value::as_str)
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.to_owned()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_selection_maps_to_an_order_clause() {
        let changes = [FilterChange {
            position: 0,
            sort_state: Some(SortSelection {
                index: 2,
                ascending: true,
            }),
            ..FilterChange::default()
        }];
        assert_eq!(sort_value(&changes), ("issue_count".to_owned(), true));
        assert_eq!(sort_value(&[]), ("metadata(views)".to_owned(), false));
    }

    #[test]
    fn descriptions_combine_the_metadata_lines() {
        let manga = MangaFull {
            slug: "hlopaki".to_owned(),
            original_name: Some("The Boys".to_owned()),
            ukrainian_name: "Хлопаки".to_owned(),
            release_year: Some("2006".to_owned()),
            comic_status: "finished".to_owned(),
            age_limit: Some(18),
            description: Some("Опис".to_owned()),
            cover: "cover.jpg".to_owned(),
            authors: Some(vec![NameDto {
                name: "Автор".to_owned(),
            }]),
            publishers: Some(vec![NameDto {
                name: "Видавець".to_owned(),
            }]),
            genres: Some(vec![NameDto {
                name: "Бойовик".to_owned(),
            }]),
            votes: Some(vec![RatingDto { rating: 5 }, RatingDto { rating: 4 }]),
            issues: None,
        };
        let smanga = manga.to_smanga();
        assert_eq!(
            smanga.description.as_deref(),
            Some(
                "**Оригінальна назва**: The Boys\n**Рейтинг**: 4.50/5 (Голосів: 2)\n**Рік випуску**: 2006\nОпис"
            )
        );
        assert_eq!(smanga.genre.as_deref(), Some("18+, Бойовик"));
        assert_eq!(smanga.author.as_deref(), Some("Автор"));
        assert_eq!(smanga.artist.as_deref(), Some("Видавець"));
        assert_eq!(smanga.status, 2);
    }

    #[test]
    fn empty_lists_have_no_next_page() {
        let document = Response {
            code: 200,
            url: String::new(),
            headers: vec![("content-range".to_owned(), "*/0".to_owned())],
            body: Vec::new(),
        };
        assert_eq!(has_next_page(&document, 1), 0);
        let document = Response {
            code: 206,
            url: String::new(),
            headers: vec![("content-range".to_owned(), "10-19/320".to_owned())],
            body: Vec::new(),
        };
        assert_eq!(has_next_page(&document, 1), 1);
    }
}

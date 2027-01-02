#[cfg(target_arch = "wasm32")]
mod wasm;

use ext_common::api::SortSelection;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
const BASE_URL: &str = "https://webfandom.ru";
pub struct Webfandom {
    info: SourceInfo,
    net: Net,
    groups: tokio::sync::Mutex<Vec<Group>>,
}
impl Webfandom {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 2_360_364_354_461_725_574,
                name: "Web Fandom".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Web Fandom ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
            net,
            groups: tokio::sync::Mutex::default(),
        }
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
impl Source for Webfandom {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE_URL}/publications/{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE_URL}/reader/manga/{}", c.url)))
                .collect(),
        ))
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, "-views", "", &[]).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, "-date_publication", "", &[]).await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && url.host_str() == Some("webfandom.ru")
            && let Some(slug) = url
                .path()
                .strip_prefix("/publications/")
                .and_then(|p| p.split('/').next())
                .filter(|s| s.len() > 1)
        {
            return Ok(MangasPage {
                mangas: vec![self.details(slug).await?],
                has_next_page: false,
            });
        }
        self.catalog(page, "-views", query, filters).await
    }
    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        if fetch_details {
            manga = self.details(&slug).await?;
        }
        if fetch_chapters {
            let data: Wrapper<Chapter> = self
                .get(&format!(
                    "publications/{slug}/chapters/?ordering=desc&limit=100000"
                ))
                .await?;
            chapters = data
                .results
                .into_iter()
                .map(|c| SChapter {
                    url: c.slug,
                    name: format!("Том {} Глава {}", c.volume, c.number),
                    number: Some(ext_common::metadata::chapter_number_string(c.number)),
                    #[expect(
                        clippy::as_conversions,
                        clippy::cast_possible_truncation,
                        reason = "Only the legacy chapter_number field requires f32"
                    )]
                    chapter_number: c.number as f32,
                    date_upload: chrono::DateTime::parse_from_rfc3339(&c.date_create)
                        .map_or(0, |d| d.timestamp_millis()),
                    ..SChapter::default()
                })
                .collect();
        }
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data: Pages = self
            .get(&format!("publication_chapters/{}/", chapter.url))
            .await?;
        data.content
            .into_iter()
            .map(|p| {
                Ok(Page {
                    index: p.number,
                    url: String::new(),
                    image_url: Some(
                        resolve(&p.image)
                            .ok_or_else(|| SourceError::Other("Invalid page image".into()))?,
                    ),
                    music_key: None,
                })
            })
            .collect()
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut cache = self.groups.lock().await;
        let mut out = vec![
            Filter::Header {
                name: "Фильтры не работают при поиске по названию".into(),
            },
            Filter::Sort {
                name: "Сортировка".into(),
                values: ["По популярности", "По дате", "По количеству глав"]
                    .map(String::from)
                    .to_vec(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
        ];
        if cache.is_empty() {
            out.push(status_group().filter());
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: "Нажмите «Сбросить», чтобы загрузить фильтры".into(),
            });
            if let Ok(groups) = self.fetch_groups().await {
                *cache = groups;
            }
        } else {
            out.extend(cache.iter().map(Group::filter));
            drop(cache);
        }
        Ok(out)
    }
    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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
#[derive(Deserialize)]
struct Wrapper<T> {
    count: i64,
    results: Vec<T>,
}
#[derive(Deserialize)]
struct Entry {
    slug: String,
    image: String,
    name: String,
}
#[derive(Deserialize)]
struct Details {
    #[serde(flatten)]
    entry: Entry,
    description: String,
    publication_status: String,
    authors: Vec<OptionItem>,
    genres: Vec<OptionItem>,
}
#[derive(Deserialize)]
struct OptionItem {
    name: String,
    slug: String,
}
#[derive(Deserialize)]
struct Chapter {
    slug: String,
    volume: i32,
    #[serde(rename = "chapter")]
    number: f64,
    date_create: String,
}
#[derive(Deserialize)]
struct Pages {
    content: Vec<Image>,
}
#[derive(Deserialize)]
struct Image {
    number: i32,
    image: String,
}
fn resolve(path: &str) -> Option<String> {
    Url::parse(BASE_URL).ok()?.join(path).ok().map(String::from)
}
impl Entry {
    fn manga(self) -> SManga {
        SManga {
            url: self.slug,
            title: Some(self.name),
            thumbnail_url: resolve(&self.image),
            ..SManga::default()
        }
    }
}
fn names(items: Vec<OptionItem>) -> Option<String> {
    let text = items
        .into_iter()
        .map(|v| v.name)
        .collect::<Vec<_>>()
        .join(", ");
    (!text.is_empty()).then_some(text)
}
struct Group {
    title: &'static str,
    key: &'static str,
    items: Vec<OptionItem>,
}
fn status_group() -> Group {
    Group {
        title: "Категории",
        key: "publication_status",
        items: [
            ("Закончен", "FINISHED"),
            ("Продолжается", "CONTINUES"),
            ("Заморожен", "FROZEN"),
            ("Нет переводчика", "NOT_TRANSLATOR"),
            ("Анонс", "ANNOUNCE"),
            ("Лицензировано", "LICENSED"),
        ]
        .into_iter()
        .map(|(name, slug)| OptionItem {
            name: name.into(),
            slug: slug.into(),
        })
        .collect(),
    }
}
impl Group {
    fn filter(&self) -> Filter {
        Filter::Group {
            name: self.title.into(),
            filters: self
                .items
                .iter()
                .map(|item| Filter::CheckBox {
                    name: item.name.clone(),
                    default: false,
                })
                .collect(),
        }
    }
    fn selected(&self, pos: usize, changes: &[FilterChange]) -> String {
        self.items
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                changes
                    .iter()
                    .rev()
                    .filter(|f| usize::try_from(f.position) == Ok(pos))
                    .filter_map(|f| f.group_change.as_deref())
                    .find(|f| usize::try_from(f.position) == Ok(*i))
                    .and_then(|f| f.check_box_state)
                    == Some(true)
            })
            .map(|(_, v)| v.slug.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }
}
impl Webfandom {
    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/api/v1/catalog/{path}")))
            .await?
            .success()?;
        serde_json::from_str(&response.text()).map_err(|e| SourceError::Other(e.to_string()))
    }
    async fn details(&self, slug: &str) -> Result<SManga, SourceError> {
        let dto: Details = self.get(&format!("publications/{slug}/")).await?;
        Ok(SManga {
            description: Some(dto.description),
            author: names(dto.authors),
            genres: dto.genres.into_iter().map(|g| g.name).collect(),
            initialized: true,
            status: match dto.publication_status.as_str() {
                "FINISHED" => 2,
                "CONTINUES" => 1,
                "FROZEN" => 6,
                "NOT_TRANSLATOR" => 5,
                "LICENSED" => 4,
                _ => 0,
            },
            ..dto.entry.manga()
        })
    }
    async fn fetch_groups(&self) -> Result<Vec<Group>, SourceError> {
        let mut groups = Vec::new();
        for (key, title) in [
            ("genres", "Жанры"),
            ("tags", "Тэги"),
            ("categories_manga", "Категории"),
        ] {
            let mut data: Wrapper<OptionItem> =
                self.get(&format!("{key}/list/?limit=100000")).await?;
            if key != "categories_manga" {
                data.results.sort_by(|a, b| a.name.cmp(&b.name));
            }
            if !data.results.is_empty() {
                groups.push(Group {
                    title,
                    key,
                    items: data.results,
                });
            }
        }
        groups.push(status_group());
        Ok(groups)
    }
    async fn catalog(
        &self,
        page: i32,
        order: &str,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut sort = order.to_owned();
        let params = {
            let groups = self.groups.lock().await;
            let mut query_string = url::form_urlencoded::Serializer::new(String::new());
            if !query.is_empty() {
                query_string.append_pair("search", query);
            } else if !filters.is_empty() {
                if let Some(state) = filters
                    .iter()
                    .rev()
                    .find(|f| f.position == 1)
                    .and_then(|f| f.sort_state)
                    && let Ok(index) = usize::try_from(state.index)
                    && let Some(key) = ["views", "date_publication", "chapters_count"].get(index)
                {
                    sort = format!("{}{key}", if state.ascending { "" } else { "-" });
                }
                let fallback = [status_group()];
                let active = if groups.is_empty() {
                    &fallback[..]
                } else {
                    groups.as_slice()
                };
                for (i, g) in active.iter().enumerate() {
                    let values = g.selected(i + 2, filters);
                    if !values.is_empty() {
                        query_string.append_pair(g.key, &values);
                    }
                }
            }
            query_string.append_pair("limit", "40");
            if page > 1 {
                query_string.append_pair("offset", &((i64::from(page) - 1) * 40).to_string());
            }
            query_string
                .append_pair("type", "MANGA")
                .append_pair("sort", &sort);
            query_string.finish().replace('+', "%20")
        };
        let data: Wrapper<Entry> = self.get(&format!("publications/?{params}")).await?;
        Ok(MangasPage {
            mangas: data.results.into_iter().map(Entry::manga).collect(),
            has_next_page: i64::from(page) * 40 < data.count,
        })
    }
}

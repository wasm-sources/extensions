#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use url::Url;

type ProgressTx = tokio::sync::mpsc::Sender<i32>;

const BASE_URL: &str = "https://x-manga.org";
const READER: &str = "https://reader.hentai.gifts";
const SORT: &[(&str, &str)] = &[
    ("Dernières sorties", "latest"),
    ("Date d'ajout", "date"),
    ("Plus vues", "views"),
    ("Mieux notées", "rating"),
    ("Titre (A-Z)", "title"),
];
const FORMAT: &[(&str, &str)] = &[
    ("Tous", ""),
    ("Manga", "MANGA"),
    ("Manhwa", "MANHWA"),
    ("Doujinshi", "DOUJINSHI"),
    ("One Shot", "ONE_SHOT"),
    ("Pornwha", "PORNHWA"),
];
const STATUS: &[(&str, &str)] = &[
    ("Tous", ""),
    ("En cours", "ONGOING"),
    ("Terminé", "COMPLETED"),
    ("En pause", "HIATUS"),
];
const GENRES: &[&str] = &[
    "Tous",
    "Action",
    "Adultère",
    "Adventure",
    "Comedy",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Harem",
    "Isekai",
    "Mature",
    "Milf",
    "Romance",
    "Slice of Life",
    "Yuri",
];

#[derive(Deserialize)]
struct Listing {
    #[serde(default)]
    mangas: Vec<Manga>,
    pagination: Option<Pagination>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    current: i32,
    total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manga {
    slug: String,
    title: String,
    cover_path: Option<String>,
}

impl Manga {
    fn into_manga(self) -> SManga {
        SManga {
            url: self.slug,
            title: Some(self.title.trim().into()),
            thumbnail_url: self
                .cover_path
                .filter(|path| !path.trim().is_empty())
                .map(|path| {
                    let origin = if path.starts_with("/covers/") {
                        BASE_URL
                    } else {
                        READER
                    };
                    asset_url(origin, &path)
                }),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct DetailResponse {
    manga: Option<Detail>,
}

#[derive(Deserialize)]
struct Detail {
    #[serde(flatten)]
    manga: Manga,
    description: Option<String>,
    status: Option<String>,
    #[serde(default)]
    genres: Vec<Named>,
    #[serde(default)]
    tags: Vec<Named>,
    #[serde(default)]
    authors: Vec<Named>,
    #[serde(default)]
    artists: Vec<Named>,
    #[serde(default)]
    chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    id: String,
    #[serde(rename = "chapterNumber")]
    number: Option<f64>,
    title: Option<String>,
    published_at: Option<String>,
}

impl Chapter {
    fn into_chapter(self) -> SChapter {
        let number = self.number.map(|n| n.to_string());
        let label = number
            .as_ref()
            .map_or_else(|| "Chapitre".into(), |n| format!("Chapitre {n}"));
        let name = match self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            None => label,
            Some(title)
                if number.is_some_and(|n| !title.contains(&n))
                    && !title.to_lowercase().starts_with("chapitre") =>
            {
                format!("{label}: {title}")
            }
            Some(title) => title.into(),
        };
        SChapter {
            url: self.id,
            name,
            chapter_number: self
                .number
                .and_then(|n| n.to_string().parse().ok())
                .unwrap_or(-1.0),
            date_upload: self
                .published_at
                .as_deref()
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct ReaderResponse {
    chapter: Option<Reader>,
}

#[derive(Deserialize)]
struct Reader {
    #[serde(default)]
    pages: Vec<ReaderPage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReaderPage {
    file_path: String,
}

fn asset_url(origin: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        path.into()
    } else {
        format!("{origin}/{}", path.strip_prefix('/').unwrap_or(path))
    }
}

fn nonblank(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.into())
}

fn names(items: &[Named]) -> Option<String> {
    nonblank(
        &items
            .iter()
            .map(|item| item.name.trim())
            .collect::<Vec<_>>()
            .join(", "),
    )
}

fn select(name: &str, labels: impl Iterator<Item = &'static str>) -> Filter {
    Filter::Select {
        name: name.into(),
        values: labels.map(str::to_owned).collect(),
        default: 0,
    }
}

fn selected(change: &FilterChange, options: &[(&str, &str)]) -> Option<String> {
    let index = usize::try_from(change.select_state?).ok()?;
    nonblank(options.get(index)?.1)
}

pub struct XManga {
    info: SourceInfo,
    net: Net,
}

impl XManga {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            net,
            info: SourceInfo {
                id: 8_214_773_311_087_111_646,
                name: "X-Manga".into(),
                lang: "fr".into(),
                supports_latest: true,
                is_configurable: false,
                display_name: "X-Manga (FR)".into(),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
        }
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(
                Request::get(url)
                    .header("Accept", "application/json")
                    .header("Referer", format!("{BASE_URL}/")),
            )
            .await?
            .success()?;
        serde_json::from_slice(&response.body).map_err(|err| SourceError::Other(err.to_string()))
    }

    async fn list(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/mangas"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        {
            let mut params = url.query_pairs_mut();
            params.append_pair("page", &page.to_string());
            if !query.is_empty() {
                params.append_pair("search", query);
            }
            params.append_pair("sort", sort);
            for change in filters {
                let (key, value) = match change.position {
                    1 => ("format", selected(change, FORMAT)),
                    2 => ("status", selected(change, STATUS)),
                    3 => (
                        "genre",
                        change
                            .select_state
                            .and_then(|index| usize::try_from(index).ok())
                            .filter(|&index| index > 0)
                            .and_then(|index| GENRES.get(index))
                            .map(|&genre| genre.to_owned()),
                    ),
                    4 => ("genre", change.text_state.as_deref().and_then(nonblank)),
                    5 => ("tag", change.text_state.as_deref().and_then(nonblank)),
                    _ => continue,
                };
                if let Some(value) = value {
                    params.append_pair(key, &value);
                }
            }
        }
        let listing: Listing = self.json(&url.as_str().replace('+', "%20")).await?;
        Ok(MangasPage {
            mangas: listing.mangas.into_iter().map(Manga::into_manga).collect(),
            has_next_page: listing
                .pagination
                .is_some_and(|p| p.current < p.total_pages),
        })
    }
}

#[async_trait]
impl Source for XManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", "views", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", "latest", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && url.host_str() == Some("x-manga.org")
            && let Some(mut segments) = url.path_segments()
            && let Some(first) = segments.next()
            && let Some(slug) = if first == "manga" {
                segments.next()
            } else {
                segments.next().is_none().then_some(first)
            }
            && !slug.is_empty()
        {
            let manga = SManga {
                url: slug.into(),
                ..SManga::default()
            };
            let update = self.manga_update(manga, Vec::new(), true, false).await?;
            return Ok(MangasPage {
                mangas: vec![update.manga],
                has_next_page: false,
            });
        }
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| selected(change, SORT));
        self.list(
            page,
            query.trim(),
            sort.as_deref().unwrap_or("latest"),
            filters,
        )
        .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select("Trier par", SORT.iter().map(|&(label, _)| label)),
            select("Format", FORMAT.iter().map(|&(label, _)| label)),
            select("Statut", STATUS.iter().map(|&(label, _)| label)),
            select("Genre", GENRES.iter().copied()),
            Filter::Text {
                name: "Genre personnalisé (ex. Romance)".into(),
                default: String::new(),
            },
            Filter::Text {
                name: "Tag (ex. Au bureau, Hardcore, NTR)".into(),
                default: String::new(),
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response: DetailResponse = self
            .json(&format!("{BASE_URL}/api/mangas/{}", manga.url))
            .await?;
        let details = response
            .manga
            .ok_or_else(|| SourceError::Other(format!("Manga introuvable ({})", manga.url)))?;
        let mut manga = details.manga.into_manga();
        manga.initialized = true;
        manga.author = names(&details.authors);
        manga.artist = names(&details.artists);
        manga.description = details.description.as_deref().and_then(nonblank);
        let mut seen = HashSet::new();
        manga.genre = nonblank(
            &details
                .genres
                .iter()
                .chain(&details.tags)
                .map(|item| item.name.trim())
                .filter(|name| !name.is_empty() && seen.insert(*name))
                .collect::<Vec<_>>()
                .join(", "),
        );
        manga.status = match details
            .status
            .unwrap_or_default()
            .to_ascii_uppercase()
            .as_str()
        {
            "ONGOING" => 1,
            "COMPLETED" => 2,
            "HIATUS" => 6,
            _ => 0,
        };
        Ok(MangaUpdate {
            manga,
            chapters: details
                .chapters
                .into_iter()
                .map(Chapter::into_chapter)
                .collect(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|item| format!("{BASE_URL}/manga/{}", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/read/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response: ReaderResponse = self
            .json(&format!("{BASE_URL}/api/mangas/read/{}", chapter.url))
            .await?;
        let reader = response
            .chapter
            .ok_or_else(|| SourceError::Other(format!("Chapitre introuvable ({})", chapter.url)))?;
        Ok(reader
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                image_url: Some(asset_url(READER, &page.file_path)),
                ..Page::default()
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".into()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", format!("{BASE_URL}/")))
            .await?
            .success()?
            .into_fetched())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

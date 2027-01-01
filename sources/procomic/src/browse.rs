use crate::{BASE, ProComic, dto::Listing, error};
use chrono::{DateTime, Datelike};
use ext_common::{
    Request,
    api::{Filter, FilterChange, MangasPage, SourceError, TriState},
    webview::{TurnstileOptions, turnstile_token},
};
use serde::Deserialize;
use tokio::sync::Mutex;
use url::Url;

const SERIES: &str = "https://procomic.pro/ar/series";
const SORT: [&str; 7] = [
    "popular",
    "latest",
    "latest_chapter",
    "total_popularity",
    "oldest",
    "az",
    "za",
];
const TYPES: [&str; 4] = ["", "manga", "manhua", "manhwa"];
const STATUS: [&str; 5] = ["الكل", "مستمر", "مكتمل", "متوقف", "متوقف من الراو"];

#[derive(Deserialize)]
pub(crate) struct Genre {
    en: String,
    ar: Option<String>,
}

fn select(name: &str, labels: &[&str]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: labels.iter().copied().map(String::from).collect(),
        default: 0,
    }
}

impl ProComic {
    fn year(&self) -> i32 {
        DateTime::from_timestamp_millis((self.now)())
            .unwrap_or_default()
            .year()
    }
    async fn genres(&self) -> Result<&Vec<Genre>, SourceError> {
        self.genres
            .get_or_try_init(|| {
                self.api(Request::get(format!("{BASE}/api/categories/series/genres")))
            })
            .await
    }
    pub async fn filter_list(&self) -> Vec<Filter> {
        let mut result = vec![
            select(
                "النوع",
                &["الكل", "مانجا", "مانها (صينية)", "مانهوا (كورية)"],
            ),
            select("الحالة", &STATUS),
            Filter::Select {
                name: "السنة".into(),
                values: std::iter::once("الكل".into())
                    .chain((1970..=self.year()).rev().map(|y| y.to_string()))
                    .collect(),
                default: 0,
            },
            select(
                "الترتيب",
                &[
                    "الأكثر شهرة",
                    "أحدث السلاسل",
                    "أحدث الفصول",
                    "الشعبية الإجمالية",
                    "الأقدم",
                    "أبجدي (أ-ي)",
                    "أبجدي (ي-أ)",
                ],
            ),
        ];
        if let Some(genres) = self.genres.get() {
            if !genres.is_empty() {
                result.push(Filter::Group {
                    name: "التصنيفات".into(),
                    filters: genres
                        .iter()
                        .map(|g| Filter::TriState {
                            name: g.ar.as_ref().unwrap_or(&g.en).clone(),
                            default: TriState::Ignore,
                        })
                        .collect(),
                });
            }
        } else {
            result.extend([
                Filter::Separator {
                    name: String::new(),
                },
                Filter::Header {
                    name: "اضغط على 'إعادة تعيين' لتحميل الفلاتر".into(),
                },
            ]);
            let _preload = self.genres().await;
        }
        result
    }

    async fn listing_page(&self, url: &str) -> Result<Listing, SourceError> {
        let request = |token: Option<&str>| {
            let req = Request::get(url).header("Referer", SERIES);
            if let Some(t) = token {
                req.header("x-turnstile-token", t)
            } else {
                req
            }
        };
        let stale = self.token.lock().await.clone();
        match self.api(request(stale.as_deref())).await {
            Err(SourceError::Http { code: 403 }) => {
                let mut token = self.token.lock().await;
                if *token == stale {
                    *token = Some(
                        turnstile_token(
                            self.view.as_ref(),
                            SERIES,
                            "0x4AAAAAACk1d7qWJi_of2qU",
                            TurnstileOptions::default(),
                        )
                        .await?,
                    );
                }
                let retry = request(token.as_deref());
                drop(token);
                self.api(retry).await
            }
            other => other,
        }
    }

    pub async fn listing(
        &self,
        page: i32,
        cursor: &Mutex<i32>,
        query: &str,
        sort: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = if changes
            .iter()
            .any(|c| c.position == 4 && c.group_change.is_some())
        {
            self.genres().await?.as_slice()
        } else {
            &[]
        };
        let selected = genres
            .iter()
            .enumerate()
            .filter_map(|(i, g)| {
                let state = changes
                    .iter()
                    .rev()
                    .filter(|c| c.position == 4)
                    .filter_map(|c| c.group_change.as_ref())
                    .find(|c| usize::try_from(c.position) == Ok(i))?
                    .tri_state?;
                (state != TriState::Ignore).then_some((&g.en, state == TriState::Include))
            })
            .collect::<Vec<_>>();
        let mut cursor = cursor.lock().await;
        if page == 1 || *cursor == 0 {
            *cursor = page;
        }
        loop {
            let url = self.query(query, sort, changes, !selected.is_empty(), *cursor)?;
            let data = self.listing_page(url.as_str()).await?;
            *cursor = cursor.saturating_add(1);
            let has_next_page = data.meta.page < data.meta.pages;
            let mangas: Vec<_> = data
                .data
                .into_iter()
                .filter(|m| {
                    m.readable()
                        && selected
                            .iter()
                            .all(|(name, include)| m.has_genre(name) == *include)
                })
                .map(super::dto::Content::details)
                .collect();
            if !mangas.is_empty() || !has_next_page {
                drop(cursor);
                return Ok(MangasPage {
                    mangas,
                    has_next_page,
                });
            }
        }
    }

    pub(super) fn query(
        &self,
        query: &str,
        sort: &str,
        changes: &[FilterChange],
        genres: bool,
        page: i32,
    ) -> Result<Url, SourceError> {
        let index = |pos| {
            changes
                .iter()
                .rev()
                .find(|c| c.position == pos)
                .and_then(|c| c.select_state)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or_default()
        };
        let mut url =
            Url::parse(&format!("{BASE}/api/public/content")).map_err(|e| error(e.to_string()))?;
        {
            let mut params = url.query_pairs_mut();
            if !query.trim().is_empty() {
                params.append_pair("search", query);
            }
            params.append_pair(
                "sort",
                if sort.is_empty() {
                    SORT.get(index(3)).unwrap_or(&"popular")
                } else {
                    sort
                },
            );
            for (key, values, pos) in [
                ("type", TYPES.as_slice(), 0),
                ("progress", STATUS.as_slice(), 1),
            ] {
                if let Some(v) = values.get(index(pos)).filter(|_| index(pos) > 0) {
                    params.append_pair(key, v);
                }
            }
            if let Ok(n) = i32::try_from(index(2))
                && n > 0
                && n <= self.year() - 1969
            {
                params.append_pair("year", &(self.year() + 1 - n).to_string());
            }
            params
                .append_pair("limit", if genres { "50" } else { "12" })
                .append_pair("page", &page.to_string());
        }
        Ok(url)
    }
}

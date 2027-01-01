use crate::{
    API, BASE, HIDE, WebtoonLib,
    dto::{Listing, Series},
    error, segment,
};
use ext_common::{
    Request,
    api::{Filter, FilterChange, MangasPage, SourceError},
    webview::with_session,
};
use serde::Deserialize;

const SORT: &[(&str, &str); 6] = &[
    ("Popularity", "popularityAll"),
    ("Popular this week", "popularityWeekly"),
    ("Popular this month", "popularityMonthly"),
    ("Recently updated", "latestChapter"),
    ("Rating", "rating"),
    ("Name (A-Z)", "alphabetical"),
];
const LANGUAGE: &[(&str, &str)] = &[("All", ""), ("HardSub", "HARDSUB"), ("SoftSub", "SOFTSUB")];
const EXCLUDE: &str = "&excludeAdult=true";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Access {
    challenge_required: bool,
    site_key: String,
}

pub(crate) struct Options {
    name: &'static str,
    param: &'static str,
    items: Vec<(String, String)>,
}

fn selection(filters: &[FilterChange], index: usize) -> usize {
    filters
        .iter()
        .rev()
        .find(|f| usize::try_from(f.position) == Ok(index))
        .and_then(|f| usize::try_from(f.select_state?).ok())
        .unwrap_or_default()
}

fn parameters(changes: &[FilterChange], options: &[Options], hide: bool) -> String {
    let sort = SORT.get(selection(changes, 0)).unwrap_or(&SORT[0]).1;
    let mut params = format!("sort={sort}");
    if let Some((_, lang)) = LANGUAGE
        .get(selection(changes, 1))
        .filter(|(_, v)| !v.is_empty())
    {
        params.push_str("&contentType=");
        params.push_str(lang);
    }
    for (i, option) in options.iter().enumerate() {
        if let Some((_, value)) = selection(changes, i + 2)
            .checked_sub(1)
            .and_then(|index| option.items.get(index))
        {
            params.push('&');
            params.push_str(option.param);
            params.push('=');
            params.push_str(&segment(value));
        }
    }
    if changes
        .iter()
        .rev()
        .find_map(|c| c.check_box_state)
        .unwrap_or(hide)
    {
        params.push_str(EXCLUDE);
    }
    params
}

pub(crate) fn filter_script(html: String) -> String {
    format!(
        r#"(() => {{
            const doc = new DOMParser().parseFromString({}, "text/html");
            return [["type","type"],["status","status"],["genres","genre"]].map(([section,param]) =>
                Array.from(doc.querySelectorAll(`section[aria-labelledby$="-${{section}}"] a[href*="?${{param}}="]`),
                a => [a.textContent.trim().replace(/\s+/g," "), new URL(a.getAttribute("href"),location.href).searchParams.get(param)]));
        }})()"#,
        serde_json::Value::String(html)
    )
}

impl WebtoonLib {
    async fn fetch_filters(&self) -> Result<Vec<Options>, SourceError> {
        let html = self
            .send(
                Request::get(format!("{BASE}/series"))
                    .header("Accept", "text/html,application/xhtml+xml")
                    .header("Sec-Fetch-Dest", "document")
                    .header("Sec-Fetch-Mode", "navigate"),
            )
            .await?
            .text();
        let script = filter_script(html);
        let raw = with_session(
            self.view.as_ref(),
            ext_common::api::OpenOptions::default(),
            |s| async move {
                s.load_html(BASE, r#"<link rel="icon" href="data:,">"#)
                    .await?;
                s.eval_js(&script).await
            },
        )
        .await?;
        let groups: [Vec<(String, String)>; 3] = serde_json::from_str(&raw).map_err(error)?;
        Ok([
            ("Type", "type"),
            ("Status", "status"),
            ("Category", "genre"),
        ]
        .into_iter()
        .zip(groups)
        .filter(|(_, items)| !items.is_empty())
        .map(|((name, param), items)| Options { name, param, items })
        .collect())
    }

    pub async fn filter_list(&self) -> Result<Vec<Filter>, SourceError> {
        let mut cache = self.filters.lock().await;
        let first = cache.is_none();
        if first {
            *cache = Some(vec![]);
        } else if cache.as_ref().is_some_and(Vec::is_empty) {
            *cache = Some(self.fetch_filters().await?);
        }
        let mut result = vec![];
        for (name, options) in [("Sort by", SORT.as_slice()), ("Language", LANGUAGE)] {
            result.push(Filter::Select {
                name: name.into(),
                values: options.iter().map(|o| o.0.into()).collect(),
                default: 0,
            });
        }
        for group in cache.iter().flatten() {
            result.push(Filter::Select {
                name: group.name.into(),
                values: std::iter::once("All".to_owned())
                    .chain(group.items.iter().map(|o| o.0.clone()))
                    .collect(),
                default: 0,
            });
        }
        drop(cache);
        result.push(Filter::CheckBox {
            name: HIDE.into(),
            default: self.hide_adult(),
        });
        if first {
            result.push(Filter::Separator {
                name: String::new(),
            });
            result.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
        }
        Ok(result)
    }

    pub async fn browse(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let exclude = if self.hide_adult() { EXCLUDE } else { "" };
        self.list(page, &format!("sort={sort}{exclude}")).await
    }

    async fn list(&self, page: i32, params: &str) -> Result<MangasPage, SourceError> {
        let list: Listing = self
            .json(&format!("{API}/webtoons?page={page}&pageSize=40&{params}"))
            .await?;
        Ok(MangasPage {
            mangas: list.items.into_iter().map(Series::manga).collect(),
            has_next_page: i64::from(page) * 40 < list.total,
        })
    }

    async fn open_search(&self) -> Result<(), SourceError> {
        let access: Access = self.json(&format!("{API}/search/access")).await?;
        if access.challenge_required {
            self.verify(&access.site_key, "reader-search", "search/access/verify")
                .await?;
        }
        Ok(())
    }

    pub async fn search_series(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let params = {
            let mut cache = self.filters.lock().await;
            if changes
                .iter()
                .any(|c| c.position >= 2 && c.select_state.is_some())
                && cache.as_ref().is_none_or(Vec::is_empty)
            {
                *cache = Some(self.fetch_filters().await?);
            }
            parameters(
                changes,
                cache.as_deref().unwrap_or_default(),
                self.hide_adult(),
            )
        };
        if query.is_empty() {
            return self.list(page, &params).await;
        }
        let search = format!("{params}&q={}", segment(query));
        let result = match self.list(page, &search).await {
            Err(SourceError::Http { code: 403 }) => match self.open_search().await {
                Ok(()) => self.list(page, &search).await,
                Err(e) => Err(e),
            },
            result => result,
        };
        match result {
            Err(SourceError::Http { code: 429 | 503 }) => {
                self.catalogue(page, &params, query).await
            }
            result => result,
        }
    }

    async fn catalogue(
        &self,
        page: i32,
        params: &str,
        query: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut mangas = vec![];
        if page == 1 {
            let needle = query.to_lowercase();
            for n in 1_i64.. {
                let batch: Listing = self
                    .json(&format!("{API}/webtoons?{params}&page={n}&pageSize=100"))
                    .await?;
                mangas.extend(batch.items.into_iter().map(Series::manga).filter(|m| {
                    m.title
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(&needle))
                }));
                if n * 100 >= batch.total {
                    break;
                }
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }
}

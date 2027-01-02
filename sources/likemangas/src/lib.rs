#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, SChapter, SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::rating_from_scale;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{SORT, STATUS};

const SOURCE_ID: i64 = 4_293_927_860_953_736_460;
const BASE: &str = "https://likemangas.org";
const REFERER: &str = "https://likemangas.org/";
const CHAPTERS_PER_PAGE: usize = 50;

#[derive(Deserialize)]
struct ChaptersDto {
    #[serde(default)]
    list_chap: String,
}

pub struct LikeMangas {
    info: SourceInfo,
    net: Net,
}

impl LikeMangas {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LikeMangas (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("LikeMangas (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            net,
        }
    }

    async fn document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let url = Url::parse(&url).map(String::from).unwrap_or(url);
        let response = self
            .net
            .send(Request::get(url).header("Referer", REFERER).header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            ))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let url = Url::parse(&response.url).map_err(|err| SourceError::Other(err.to_string()))?;
        let base = doc
            .select(&selector("base[href]")?)
            .find_map(|el| absolute_url(&url, el, "href"))
            .unwrap_or(url);
        Ok((doc, base))
    }

    async fn listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.document(url).await?;
        parse_listing(&doc, &base)
    }

    async fn fetch_ajax_chapters(
        &self,
        manga_id: &str,
        base: &Url,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page_num = 1_i32;
        loop {
            let mut url = Url::parse(&format!("{BASE}/ajax/load_list_chapter"))
                .map_err(|err| SourceError::Other(err.to_string()))?;
            url.query_pairs_mut()
                .append_pair("manga_id", manga_id)
                .append_pair("page_num", &page_num.to_string());
            let response = self
                .net
                .send(Request::get(url.as_str()).header("Referer", REFERER))
                .await?
                .success()?;
            let dto: ChaptersDto = serde_json::from_slice(&response.body)
                .map_err(|err| SourceError::Other(err.to_string()))?;
            let row_selector = selector("li.wp-manga-chapter")?;
            let fragment = Html::parse_fragment(&dto.list_chap);
            let rows: Vec<ElementRef<'_>> = fragment.select(&row_selector).collect();
            if rows.is_empty() {
                break;
            }
            for row in &rows {
                chapters.push(chapter_from_element(*row, base)?);
            }
            if rows.len() < CHAPTERS_PER_PAGE {
                break;
            }
            page_num = page_num.saturating_add(1);
        }
        Ok(chapters)
    }

    fn manga_page_url(manga: &SManga) -> String {
        format!("{BASE}/comic/{}", manga.url)
    }

    fn chapter_page_url(chapter: &SChapter) -> Result<String, SourceError> {
        let series = chapter
            .memo
            .get("series")
            .and_then(Value::as_str)
            .ok_or_else(|| missing("chapter series memo"))?;
        Ok(format!("{BASE}/comic/{series}/{}", chapter.url))
    }
}

#[async_trait]
impl Source for LikeMangas {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("Status", STATUS),
            select_filter("Sort By", SORT),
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
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(list_url(page, "top-manga", None, None)?).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(list_url(page, "lastest-chap", None, None)?)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let keyword = (!query.trim().is_empty()).then_some(query);
        let status_idx = selected_index(filters, 0);
        let status = STATUS
            .get(status_idx)
            .map(|(_, value)| *value)
            .filter(|&value| value != "all");
        let sort_idx = selected_index(filters, 1);
        let sort = SORT
            .get(sort_idx)
            .map_or("lastest-chap", |(_, value)| *value);
        self.listing(list_url(page, sort, keyword, status)?).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (updated, base, manga_id, fallback_chapters) = {
            let (doc, base) = self.document(Self::manga_page_url(&manga)).await?;
            let updated = parse_details(&doc, &base, &manga.url)?;
            let (manga_id, fallback_chapters) = if fetch_chapters {
                let manga_id = doc
                    .select(&selector("#title-detail-manga")?)
                    .next()
                    .and_then(|el| el.attr("data-manga"))
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_owned);
                let fallback = parse_chapters(&doc, &base)?;
                (manga_id, fallback)
            } else {
                (None, Vec::new())
            };
            (updated, base, manga_id, fallback_chapters)
        };
        let chapters = if fetch_chapters {
            if let Some(manga_id) = manga_id {
                let ajax = self.fetch_ajax_chapters(&manga_id, &base).await?;
                if ajax.is_empty() {
                    fallback_chapters
                } else {
                    ajax
                }
            } else {
                fallback_chapters
            }
        } else {
            chapters
        };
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
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Ok(Some(Self::chapter_page_url(chapter)?)))
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga.map(Self::manga_page_url), chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.document(Self::chapter_page_url(chapter)?).await?;
        Ok(doc
            .select(&selector(".page-chapter img")?)
            .enumerate()
            .map(|(index, img)| {
                let image_url = absolute_url(&base, img, "data-src")
                    .or_else(|| absolute_url(&base, img, "src"));
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url.map_or_else(String::new, Into::into)),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::Unsupported)?;
        let result = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(result)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", REFERER))
            .await?
            .success()?
            .into_fetched())
    }
}

fn select_filter(name: &str, choices: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: choices
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn selected_index(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .rev()
        .filter(|change| change.position == position)
        .find_map(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

fn list_url(
    page: i32,
    sort: &str,
    keyword: Option<&str>,
    status: Option<&str>,
) -> Result<String, SourceError> {
    let base_path = if keyword.is_none() && status.is_none() {
        format!("{BASE}/hot")
    } else {
        format!("{BASE}/search")
    };
    let mut url = Url::parse(&base_path).map_err(|err| SourceError::Other(err.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        if let Some(keyword) = keyword {
            pairs.append_pair("keyword", keyword);
        }
        if let Some(status) = status {
            pairs.append_pair("status", status);
        }
        pairs.append_pair("sortby", sort);
        pairs.append_pair("page", &page.to_string());
    }
    Ok(url.into())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|err| SourceError::Other(format!("{err:?}")))
}

fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

fn text(el: ElementRef<'_>) -> String {
    el.text()
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
}

fn absolute_url(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<Url> {
    let raw = el.attr(attr)?.trim();
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok()
}

fn manga_url(url: &Url) -> Option<String> {
    let mut segments = url.path_segments()?;
    if segments.next() != Some("comic") {
        return None;
    }
    let slug = segments.next()?;
    (!slug.is_empty()).then(|| slug.to_owned())
}

fn parse_listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = selector("div.card")?;
    let jtip_sel = selector(".jtip")?;
    let title_sel = selector(".title-manga a")?;
    let img_sel = selector("img.card-img-top")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        if card.select(&jtip_sel).next().is_none() {
            continue;
        }
        let anchor = card
            .select(&title_sel)
            .next()
            .ok_or_else(|| missing("manga link"))?;
        let href = absolute_url(base, anchor, "href").ok_or_else(|| missing("manga href"))?;
        let url = manga_url(&href).ok_or_else(|| missing("manga url"))?;
        let thumbnail_url = card
            .select(&img_sel)
            .next()
            .map(|img| absolute_url(base, img, "src").map_or_else(String::new, Into::into));
        mangas.push(SManga {
            url,
            title: Some(text(anchor)),
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    let has_next_page = doc
        .select(&selector("ul.pagination li.page-item a.page-link")?)
        .any(|el| text(el).contains('»'));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1.title-detail")?)
        .next()
        .ok_or_else(|| missing("title"))?;
    let mut manga = SManga {
        url: url.to_owned(),
        title: Some(text(title)),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    };
    manga.author = doc
        .select(&selector(".author p.col-8")?)
        .next()
        .map(text)
        .filter(|value| !value.to_lowercase().contains("updating"));
    let status = doc
        .select(&selector(".status p.col-8")?)
        .next()
        .map(|el| text(el).to_lowercase());
    manga.status = match status.as_deref() {
        Some("complete" | "completed") => 2,
        Some("in process" | "ongoing") => 1,
        Some("pause" | "on hiatus") => 6,
        _ => 0,
    };
    manga.genres = doc
        .select(&selector(".kind p.col-8 a")?)
        .map(text)
        .filter(|g| !g.is_empty())
        .collect();
    let mut desc = MarkdownDescription::default();
    if let Some(summary) = doc.select(&selector("#summary_shortened")?).next() {
        desc.description_html(&summary.inner_html(), base.as_str(), false);
    }
    manga.description = desc.build();
    manga.thumbnail_url = doc
        .select(&selector(".col-image img")?)
        .next()
        .map(|img| absolute_url(base, img, "src").map_or_else(String::new, Into::into));
    manga.alt_titles = doc
        .select(&selector(".other-name")?)
        .next()
        .map_or_default(|el| {
            text(el)
                .split('|')
                .map(|part| part.trim().to_owned())
                .filter(|part| !part.is_empty() && !part.to_lowercase().contains("updating"))
                .collect()
        });
    let rating_val = doc
        .select(&selector("[itemprop=ratingValue]")?)
        .next()
        .and_then(|el| text(el).parse::<f64>().ok())
        .filter(|&v| v > 0.0);
    let best_rating = doc
        .select(&selector("[itemprop=bestRating]")?)
        .next()
        .and_then(|el| text(el).parse::<f64>().ok())
        .unwrap_or(5.0);
    let rating_count = doc
        .select(&selector("[itemprop=ratingCount]")?)
        .next()
        .and_then(|el| text(el).parse::<i32>().ok());
    manga.rating = rating_val.and_then(|v| rating_from_scale(v, best_rating, rating_count));
    let li_sel = selector("li")?;
    let eye_sel = selector("p.name i.fa-eye")?;
    let col_sel = selector("p.col-8")?;
    let views = doc
        .select(&li_sel)
        .find(|li| li.select(&eye_sel).next().is_some())
        .and_then(|li| li.select(&col_sel).next())
        .and_then(|el| text(el).replace(',', "").parse::<i64>().ok())
        .filter(|&v| v > 0);
    manga.stats = MangaStats {
        views,
        likes: None,
        followers: None,
    };
    manga.initialized = true;
    Ok(manga)
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let chapter = selector(
        "ul#list_chapter_id_detail li.wp-manga-chapter, ul.version-chap li.wp-manga-chapter",
    )?;
    doc.select(&chapter)
        .map(|element| chapter_from_element(element, base))
        .collect()
}

fn chapter_from_element(element: ElementRef<'_>, base: &Url) -> Result<SChapter, SourceError> {
    let anchor = selector("a")?;
    let date = selector(".chapter-release-date i")?;
    let link = element
        .select(&anchor)
        .next()
        .ok_or_else(|| missing("chapter link"))?;
    let href = absolute_url(base, link, "href").ok_or_else(|| missing("chapter href"))?;
    let segments: Vec<&str> = href
        .path_segments()
        .map_or_else(Vec::new, Iterator::collect);
    let series = segments
        .get(1)
        .copied()
        .ok_or_else(|| missing("chapter series"))?;
    let slug = segments
        .get(2)
        .copied()
        .ok_or_else(|| missing("chapter slug"))?;
    let mut memo = Map::new();
    memo.insert("series".to_owned(), Value::String(series.to_owned()));
    Ok(SChapter {
        url: slug.to_owned(),
        name: text(link),
        chapter_number: -1.0,
        scanlator: None,
        date_upload: element
            .select(&date)
            .next()
            .and_then(|el| parse_date(&text(el)))
            .unwrap_or_default(),
        memo,
        ..Default::default()
    })
}

fn parse_date(date: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let (month, rest) = date.trim().split_once(' ')?;
    let (day, year) = rest.split_once(", ")?;
    let month = u32::try_from(MONTHS.iter().position(|&value| value == month)?).ok()? + 1;
    let day = day.parse::<u32>().ok()?;
    let year_num = year.parse::<i32>().ok()?;
    if !(1..=31).contains(&day) || year_num <= 0 || year.len() < 4 {
        return None;
    }
    (1..=day)
        .rev()
        .find_map(|day| NaiveDate::from_ymd_opt(year_num, month, day))?
        .and_hms_opt(0, 0, 0)
        .map(|date| date.and_utc().timestamp_millis())
}

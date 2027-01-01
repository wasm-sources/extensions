use std::collections::HashSet;

use ext_common::api::{MangaStats, MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use url::Url;

use crate::date::{parse_api_date, parse_date};
use crate::html::{abs_url, image_or_null, jsoup_text, parse_selector, strip_domain, whole_text};
use crate::i18n;
use crate::sites::{Quirk, Site};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

const ONGOING_WORDS: &[&str] = &[
    "Ongoing",
    "Updating",
    "Đang tiến hành",
    "Đang cập nhật",
    "Đang thực hiện",
    "Đang ra",
    "連載中",
];
const COMPLETED_WORDS: &[&str] = &[
    "Complete",
    "Completed",
    "Hoàn thành",
    "Đã hoàn thành",
    "Full",
    "Truyện Full",
    "完結済み",
];
const HIATUS_WORDS: &[&str] = &["Tạm Ngưng", "Tạm Hoãn"];
const BLKOMIK_PLACEHOLDER: &str = "Sedang diperbarui";

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    #[serde(default)]
    pub data: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(default)]
    pub chapter_id: i32,
    pub chapter_name: String,
    pub chapter_slug: String,
    pub updated_at: String,
    #[serde(default)]
    pub chapter_num: Option<f64>,
}

fn contains_any_ci(haystack: &str, needles: &[&str]) -> bool {
    let lower = haystack.to_lowercase();
    needles
        .iter()
        .any(|needle| lower.contains(&needle.to_lowercase()))
}

#[must_use]
pub(crate) fn parse_status(raw: &str) -> i32 {
    if raw.is_empty() {
        return STATUS_UNKNOWN;
    }
    if contains_any_ci(raw, ONGOING_WORDS) {
        STATUS_ONGOING
    } else if contains_any_ci(raw, COMPLETED_WORDS) {
        STATUS_COMPLETED
    } else if contains_any_ci(raw, HIATUS_WORDS) {
        STATUS_ON_HIATUS
    } else {
        STATUS_UNKNOWN
    }
}

pub(crate) fn parse_manga_page(
    doc: &Html,
    base: &Url,
    site: &Site,
    is_search: bool,
) -> Result<MangasPage, SourceError> {
    let item_css = if site.has_quirk(Quirk::DocTruyen3QStyle) {
        "div.item-manga div.item"
    } else if site.has_quirk(Quirk::QueryParamGenre) {
        "div.items .item"
    } else {
        "div.items div.item"
    };
    let next_css = if site.has_quirk(Quirk::QueryParamGenre) {
        "ul.pagination li.active + li a.page-link"
    } else {
        "a.next-page, a[rel=next]"
    };
    let item_sel = parse_selector(item_css)?;
    let link_sel = parse_selector("h3 a")?;
    let img_css = if site.has_quirk(Quirk::DocTruyen3QStyle) {
        "img"
    } else if is_search {
        "div.image a img"
    } else {
        "div.image:first-of-type img"
    };
    let img_sel = parse_selector(img_css)?;
    let next_sel = parse_selector(next_css)?;

    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let href = abs_url(base, link, "href");
        if href.is_empty() {
            continue;
        }
        mangas.push(SManga {
            url: strip_domain(&href),
            title: Some(jsoup_text(link)),
            thumbnail_url: item
                .select(&img_sel)
                .next()
                .and_then(|img| image_or_null(base, img)),
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&next_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_doctruyen3q_details(
    doc: &Html,
    base: &Url,
    manga_url: &str,
) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1.title-manga")?;
    let author_sel = parse_selector("li.author p.col-sm-8")?;
    let desc_sel = parse_selector("p.detail-summary")?;
    let status_sel = parse_selector("li.status p.detail-info span")?;
    let genre_sel = parse_selector("li.category p.detail-info a")?;
    let img_sel = parse_selector("img.image-comic")?;

    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title-manga".to_owned()))?;
    let author = doc
        .select(&author_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let description = doc
        .select(&desc_sel)
        .map(|el| whole_text(el).trim().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    let status = doc
        .select(&status_sel)
        .next()
        .map_or(STATUS_UNKNOWN, |el| parse_status(&jsoup_text(el)));
    let genre = doc
        .select(&genre_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let thumbnail_url = doc
        .select(&img_sel)
        .next()
        .and_then(|img| image_or_null(base, img));
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        author: Some(author),
        description: Some(description),
        status,
        genre: Some(genre),
        thumbnail_url,
        ..SManga::default()
    })
}

fn build_description(
    info: ElementRef<'_>,
    base: &Url,
    other_name_label: &str,
    other_name_css: &str,
    placeholder: Option<&str>,
) -> Result<Option<String>, SourceError> {
    let shortened_sel = parse_selector("div.detail-content div.shortened > *")?;
    let para_sel = parse_selector("div.detail-content p")?;
    let other_sel = parse_selector(other_name_css)?;

    let mut parts: Vec<String> = info
        .select(&shortened_sel)
        .map(|el| crate::markdown::to_markdown(el, base, false))
        .filter(|s| !s.trim().is_empty())
        .collect();
    if parts.is_empty() {
        parts = info
            .select(&para_sel)
            .map(|el| crate::markdown::to_markdown(el, base, false))
            .filter(|s| !s.trim().is_empty())
            .collect();
    }
    let other_name = info
        .select(&other_sel)
        .next()
        .map(jsoup_text)
        .filter(|s| !s.is_empty() && placeholder.is_none_or(|p| s != p));
    if let Some(other) = other_name {
        parts.push(format!("**{other_name_label}:** {other}"));
    }
    if parts.is_empty() {
        Ok(None)
    } else {
        Ok(Some(parts.join("\n\n")))
    }
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &Url,
    manga_url: &str,
    site: &Site,
) -> Result<SManga, SourceError> {
    if site.has_quirk(Quirk::DocTruyen3QStyle) {
        return parse_doctruyen3q_details(doc, base, manga_url);
    }
    let title_sel = parse_selector("h1.title-detail")?;
    let info_sel = parse_selector("article#item-detail")?;
    let author_sel = parse_selector("li.author p.col-xs-8")?;
    let status_sel = parse_selector("li.status p.col-xs-8")?;
    let genre_sel = parse_selector("li.kind p.col-xs-8 a")?;
    let img_sel = parse_selector("div.col-image img")?;

    let mut manga = SManga {
        url: manga_url.to_owned(),
        title: doc.select(&title_sel).next().map(jsoup_text),
        ..SManga::default()
    };
    if let Some(info) = doc.select(&info_sel).next() {
        let author_text = info
            .select(&author_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(" ");
        manga.author =
            if site.has_quirk(Quirk::BlKomikStatusAndSort) && author_text == BLKOMIK_PLACEHOLDER {
                None
            } else {
                Some(author_text)
            };
        let status_text = info
            .select(&status_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(" ");
        manga.status = parse_status(&status_text);
        manga.genre = Some(
            info.select(&genre_sel)
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .join(", "),
        );
        manga.thumbnail_url = info
            .select(&img_sel)
            .next()
            .and_then(|img| image_or_null(base, img));
        let strings = i18n::for_lang(&site.lang);
        if site.has_quirk(Quirk::Raw18DetailsAndStatus) {
            apply_raw18_details(doc, &mut manga)?;
        } else if site.has_quirk(Quirk::BlKomikStatusAndSort) {
            manga.description = build_description(
                info,
                base,
                strings.other_name,
                "li.othername p.col-xs-8",
                Some(BLKOMIK_PLACEHOLDER),
            )?;
        } else {
            let other_sel = parse_selector("h2.other-name")?;
            if let Some(alt) = info
                .select(&other_sel)
                .next()
                .map(jsoup_text)
                .filter(|s| !s.trim().is_empty())
            {
                manga.alt_titles = vec![alt];
            }
            manga.description =
                build_description(info, base, strings.other_name, "h2.other-name", None)?;
        }
    }
    Ok(manga)
}

fn apply_raw18_details(doc: &Html, manga: &mut SManga) -> Result<(), SourceError> {
    if manga.author.as_deref() == Some("更新中") {
        manga.author = None;
    }
    let alt_sel = parse_selector("li.othername p:not(.name)")?;
    if let Some(alt) = doc
        .select(&alt_sel)
        .next()
        .map(jsoup_text)
        .filter(|s| !s.trim().is_empty())
    {
        manga.alt_titles = vec![alt];
    }
    let rating_val_sel = parse_selector("[itemprop=ratingValue]")?;
    let rating_cnt_sel = parse_selector("[itemprop=ratingCount]")?;
    let votes = doc
        .select(&rating_cnt_sel)
        .next()
        .and_then(|el| jsoup_text(el).parse::<i32>().ok());
    if let Some(score) = doc
        .select(&rating_val_sel)
        .next()
        .and_then(|el| jsoup_text(el).parse::<f64>().ok())
    {
        manga.rating = rating_from_scale(score, 5.0, votes);
    }
    let li_sel = parse_selector("ul.list-info li")?;
    let eye_sel = parse_selector(".fa-eye")?;
    let val_sel = parse_selector("p:not(.name)")?;
    let views = doc
        .select(&li_sel)
        .find(|li| li.select(&eye_sel).next().is_some())
        .and_then(|li| li.select(&val_sel).next())
        .and_then(|el| parse_count(&jsoup_text(el)));
    let follow_sel = parse_selector(".follow b")?;
    let followers = doc
        .select(&follow_sel)
        .next()
        .and_then(|el| parse_count(&jsoup_text(el)));
    manga.stats = MangaStats {
        views,
        likes: None,
        followers,
    };
    let desc_sel = parse_selector("div.detail-content p")?;
    let desc_text = doc
        .select(&desc_sel)
        .map(jsoup_text)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    manga.description = (!desc_text.is_empty()).then_some(desc_text);
    Ok(())
}

fn parse_count(raw: &str) -> Option<i64> {
    let trimmed = raw.trim().replace(',', "");
    let token = trimmed.split_whitespace().next()?;
    let (digits, mult) =
        if let Some(n) = token.strip_suffix('K').or_else(|| token.strip_suffix('k')) {
            (n, 1_000.0)
        } else if let Some(n) = token.strip_suffix('M').or_else(|| token.strip_suffix('m')) {
            (n, 1_000_000.0)
        } else if let Some(n) = token.strip_suffix('B').or_else(|| token.strip_suffix('b')) {
            (n, 1_000_000_000.0)
        } else {
            (token, 1.0)
        };
    let value = digits.parse::<f64>().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "parsed count fits in i64"
    )]
    Some((value * mult).round() as i64)
}

pub(crate) fn parse_chapters(
    doc: &Html,
    site: &Site,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let list_css = if site.has_quirk(Quirk::DocTruyen3QStyle) {
        "div.list-chapter li.row:not(.heading):not([style])"
    } else {
        "div.list-chapter li.row:not(.heading)"
    };
    let date_css = if site.has_quirk(Quirk::DocTruyen3QStyle) {
        ".chapters + div"
    } else {
        "div.col-xs-4"
    };
    let list_sel = parse_selector(list_css)?;
    let link_sel = parse_selector("a")?;
    let date_sel = parse_selector(date_css)?;

    let mut chapters = Vec::new();
    for row in doc.select(&list_sel) {
        let Some(link) = row.select(&link_sel).next() else {
            continue;
        };
        let href = link.attr("href").unwrap_or_default().trim();
        let date_text = row.select(&date_sel).next().map_or_default(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(href),
            name: jsoup_text(link),
            date_upload: parse_date(&date_text, now_ms, site),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn chapters_from_api(
    dto: ChapterListDto,
    manga_url: &str,
    site: &Site,
) -> Vec<SChapter> {
    let last_seg = manga_url.rsplit('/').next().unwrap_or_default();
    dto.data
        .into_iter()
        .map(|item| {
            let url = if site.has_quirk(Quirk::NetTruyenCoApi) {
                let slug = last_seg.rsplit_once('-').map_or(last_seg, |(s, _)| s);
                format!(
                    "/truyen-tranh/{slug}/{}/{}",
                    item.chapter_slug, item.chapter_id
                )
            } else {
                format!("/truyen-tranh/{last_seg}/{}", item.chapter_slug)
            };
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "SChapter.chapter_number is f32 (ADR-010)"
            )]
            let chapter_number = item.chapter_num.map_or(-1.0, |n| n as f32);
            SChapter {
                url,
                name: item.chapter_name,
                date_upload: parse_api_date(&item.updated_at, site),
                chapter_number,
                number: item.chapter_num.map(chapter_number_string),
                ..SChapter::default()
            }
        })
        .collect()
}

pub(crate) fn parse_pages(doc: &Html, base: &Url, site: &Site) -> Result<Vec<Page>, SourceError> {
    if site.has_quirk(Quirk::DocTruyen3QPageList) {
        let sel = parse_selector("div.page-chapter[id] img")?;
        let mut seen = HashSet::new();
        let mut pages = Vec::new();
        for img in doc.select(&sel) {
            let src = abs_url(base, img, "src");
            let url = if src.is_empty() {
                abs_url(base, img, "data-src")
            } else {
                src
            };
            if seen.insert(url.clone()) {
                let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
                pages.push(Page {
                    index,
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                });
            }
        }
        return Ok(pages);
    }
    if site.has_quirk(Quirk::TopTruyenPageList) {
        let sel = parse_selector("div[id^=page_].page-chapter img")?;
        let mut seen = HashSet::new();
        let mut pages = Vec::new();
        for img in doc.select(&sel) {
            let url = abs_url(base, img, "src");
            if seen.insert(url.clone()) {
                let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
                pages.push(Page {
                    index,
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                });
            }
        }
        return Ok(pages);
    }
    let css = site
        .page_list_selector
        .as_deref()
        .unwrap_or("div.page-chapter > img, li.blocks-gallery-item img");
    let sel = parse_selector(css)?;
    let mut seen = HashSet::new();
    let mut pages = Vec::new();
    for img in doc.select(&sel) {
        let Some(url) = image_or_null(base, img) else {
            continue;
        };
        if site.has_quirk(Quirk::NetTruyenViet) && url.contains("/assets/images/") {
            continue;
        }
        if seen.insert(url.clone()) {
            let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            });
        }
    }
    Ok(pages)
}

#[expect(
    dead_code,
    reason = "The genre parser is reserved for sites with genre filters"
)]
pub(crate) fn parse_genres(
    doc: &Html,
    site: &Site,
) -> Result<Vec<(Option<String>, String)>, SourceError> {
    let css = site
        .genres_selector
        .as_deref()
        .unwrap_or(".genres ul.nav li:not(.active) a");
    let delimiter = site.genres_url_delimiter.as_deref().unwrap_or("/");
    let sel = parse_selector(css)?;
    let strings = i18n::for_lang(&site.lang);
    let mut genres = Vec::new();
    genres.push((None, strings.status_all.to_owned()));
    for el in doc.select(&sel) {
        let href = el.attr("href").unwrap_or_default().trim_end_matches('/');
        let value = href
            .rsplit_once(delimiter)
            .map_or(href, |(_, tail)| tail)
            .to_owned();
        genres.push((Some(value), jsoup_text(el)));
    }
    Ok(genres)
}

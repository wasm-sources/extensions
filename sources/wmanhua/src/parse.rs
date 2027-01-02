use std::collections::HashSet;
use std::sync::LazyLock;

use ext_common::api::{
    MangasPage, Page, SManga, STATUS_COMPLETED, STATUS_ONGOING, STATUS_UNKNOWN, SourceError,
    UpdateStrategy,
};
use ext_common::markdown::html_to_markdown;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::dto::TagDto;

const BASE_URL: &str = "https://www.wmanhua.com";

static PAGE_COUNT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"totalPages = parseInt\('(\d+)'\)").ok());
static FOLDER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"imgBaseUrl = '(.+?)' \+ \('(.*?)' \|\| '(.*)'\)").ok());

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn normalized_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|node| node.value().as_text().map(|text| text.text.as_ref()))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn cover_url(element: ElementRef<'_>) -> Option<String> {
    let style = element
        .value()
        .attr("style")
        .filter(|s| s.contains("background-image"))
        .or_else(|| {
            let sel = Selector::parse("[style*=background-image]").ok()?;
            element.select(&sel).next()?.value().attr("style")
        })?;
    let after = style.split_once('\'')?.1;
    let url = after.split_once('\'')?.0;
    Some(url.to_owned())
}

fn element_to_smanga(element: ElementRef<'_>) -> Option<SManga> {
    let a_sel = Selector::parse("a").ok()?;
    let anchor = if element.value().name() == "a" {
        element
    } else {
        element.select(&a_sel).next()?
    };
    let href = anchor.value().attr("href")?;
    let id = href
        .rsplit('/')
        .next()?
        .strip_suffix(".html")
        .unwrap_or(href.rsplit('/').next()?);
    let title_sel = Selector::parse("h1, h3, strong").ok()?;
    let title = normalized_text(element.select(&title_sel).next()?);
    let thumb = cover_url(element)?;
    Some(SManga {
        url: id.to_owned(),
        title: Some(title),
        thumbnail_url: Some(thumb),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

pub(crate) fn parse_popular(html: &str) -> Result<MangasPage, SourceError> {
    let document = Html::parse_document(html);
    let sel = parse_selector(".rank-winner, .rank-row[href], .rising-list a")?;
    let mut seen = HashSet::new();
    let mangas = document
        .select(&sel)
        .filter_map(element_to_smanga)
        .filter(|manga| seen.insert(manga.url.clone()))
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_search(html: &str) -> Result<MangasPage, SourceError> {
    let document = Html::parse_document(html);
    let book_sel = parse_selector("a.book")?;
    let mangas = document
        .select(&book_sel)
        .filter_map(element_to_smanga)
        .collect();
    let pager_sel = parse_selector(".pager a[href]")?;
    let has_next_page = document
        .select(&pager_sel)
        .any(|el| el.text().collect::<String>().contains("下一页"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_manga_details(
    html: &str,
    id: &str,
) -> Result<(SManga, Vec<SManga>), SourceError> {
    let document = Html::parse_document(html);
    let profile_sel = parse_selector(".comic-profile")?;
    let profile = document
        .select(&profile_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing comic profile".to_owned()))?;
    let manga_type = profile_info(profile, "类型")?;
    let h1_sel = parse_selector("h1")?;
    let title = profile
        .select(&h1_sel)
        .next()
        .map(normalized_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let thumbnail_url =
        cover_url(profile).ok_or_else(|| SourceError::Other("missing cover".to_owned()))?;
    let author = profile_info(profile, "作者")?;
    let status_sel = parse_selector("h1 + span")?;
    let status_text = profile
        .select(&status_sel)
        .next()
        .map_or_default(normalized_text);
    let status = match status_text.as_str() {
        "连载中" => STATUS_ONGOING,
        "已完结" => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    };
    let original_language = match manga_type.as_str() {
        "日本漫画" => Some("ja".to_owned()),
        "韩国漫画" => Some("ko".to_owned()),
        "大陆漫画" => Some("zh".to_owned()),
        "港台漫画" => Some("zh-Hant".to_owned()),
        _ => None,
    };
    let desc_sel = parse_selector(".profile-desc")?;
    let description = profile
        .select(&desc_sel)
        .next()
        .map(|el| html_to_markdown(&el.inner_html(), BASE_URL, true))
        .filter(|text| !text.is_empty());
    let tags_sel = parse_selector(".profile-tags a")?;
    let mut genres = vec![manga_type];
    genres.extend(profile.select(&tags_sel).map(normalized_text));
    let manga = SManga {
        url: id.to_owned(),
        title: Some(title),
        thumbnail_url: Some(thumbnail_url),
        author: (!author.is_empty()).then_some(author),
        description,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        original_language,
        genres,
        ..SManga::default()
    };
    let book_sel = parse_selector("a.book")?;
    let related = document
        .select(&book_sel)
        .filter_map(element_to_smanga)
        .filter(|item| item.url != id)
        .collect();
    Ok((manga, related))
}

fn profile_info(profile: ElementRef<'_>, label: &str) -> Result<String, SourceError> {
    let sel = parse_selector(".profile-meta p")?;
    let el = profile
        .select(&sel)
        .find(|p| p.text().collect::<String>().contains(label))
        .ok_or_else(|| SourceError::Other(format!("missing profile info {label}")))?;
    Ok(own_text(el))
}

pub(crate) fn parse_page_list(html: &str) -> Result<Vec<Page>, SourceError> {
    let document = Html::parse_document(html);
    let script_sel = parse_selector("script")?;
    let script = document
        .select(&script_sel)
        .map(|el| el.text().collect::<String>())
        .find(|data| data.contains("imgBaseUrl"))
        .ok_or_else(|| SourceError::Other("missing imgBaseUrl script".to_owned()))?;
    let page_count: i32 = PAGE_COUNT_RE
        .as_ref()
        .and_then(|re| re.captures(&script))
        .and_then(|cap| cap.get(1))
        .and_then(|m| m.as_str().parse().ok())
        .ok_or_else(|| SourceError::Other("missing totalPages".to_owned()))?;
    let folder_caps = FOLDER_RE
        .as_ref()
        .and_then(|re| re.captures(&script))
        .ok_or_else(|| SourceError::Other("missing imgBaseUrl folder".to_owned()))?;
    let manga_folder = folder_caps.get(1).map_or("", |m| m.as_str());
    let folder_id = folder_caps.get(2).map_or("", |m| m.as_str());
    let chapter_name = folder_caps.get(3).map_or("", |m| m.as_str());
    let segment = if folder_id.is_empty() {
        chapter_name
    } else {
        folder_id
    };
    let mut folder_url =
        Url::parse(manga_folder).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut segments = folder_url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("invalid manga folder url".to_owned()))?;
        segments.pop_if_empty();
        segments.push(segment);
    }
    let folder = folder_url.as_str().trim_end_matches('/');
    let pages = (0..page_count)
        .map(|index| Page {
            index,
            url: String::new(),
            image_url: Some(format!("{folder}/{}.webp", index + 1)),
            music_key: None,
        })
        .collect();
    Ok(pages)
}

pub(crate) fn parse_tags(html: &str) -> Result<Vec<TagDto>, SourceError> {
    let document = Html::parse_document(html);
    let sel = parse_selector(".filter-options a[href*=tag=]")?;
    let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    let mut tags = Vec::new();
    for el in document.select(&sel) {
        let Some(href) = el.value().attr("href") else {
            continue;
        };
        let Ok(abs) = base.join(href) else {
            continue;
        };
        let Some(id) = abs
            .query_pairs()
            .find(|(k, _)| k == "tag")
            .map(|(_, v)| v.into_owned())
        else {
            continue;
        };
        tags.push(TagDto {
            name: normalized_text(el),
            id,
        });
    }
    Ok(tags)
}

use ext_common::api::{SManga, SourceError};
use scraper::ElementRef;
use url::Url;

use crate::html::{abs_url, jsoup_text, select_jsoup, strip_domain};
use crate::sites::{AlbumKind, Quirk, Site};

pub(crate) fn album_type(site: &Site, url: &str) -> AlbumKind {
    let haystack = url.to_lowercase();
    site.albums
        .iter()
        .filter(|album| album.kind != AlbumKind::SearchResultsOrBase)
        .find(|album| haystack.contains(&album.path.to_lowercase()))
        .map_or(AlbumKind::Author, |album| album.kind)
}

pub(crate) fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    if el.attr("data-src").is_some() {
        abs_url(base, el, "data-src")
    } else {
        abs_url(base, el, "src")
    }
}

pub(crate) fn manga_from_element(el: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let thumbnail_url = select_jsoup(el, "img")?
        .into_iter()
        .next()
        .map(|img| img_attr(base, img));
    Ok(SManga {
        url: strip_domain(&abs_url(base, el, "href")),
        title: Some(jsoup_text(el)),
        thumbnail_url,
        ..SManga::default()
    })
}

fn first_text(root: ElementRef<'_>, selector: &str) -> Result<String, SourceError> {
    Ok(select_jsoup(root, selector)?
        .into_iter()
        .next()
        .map_or_else(String::new, jsoup_text))
}

pub(crate) fn parse_details(
    root: ElementRef<'_>,
    base: &Url,
    location: &str,
    site: &Site,
) -> Result<SManga, SourceError> {
    let mut manga = SManga {
        url: strip_domain(location),
        ..SManga::default()
    };
    let thumbnail_selector = format!("{} img", site.album_selector);
    manga.thumbnail_url = select_jsoup(root, &thumbnail_selector)?
        .into_iter()
        .next()
        .map(|img| img_attr(base, img));
    let erofus = site.quirks.contains(&Quirk::ErofusDetails);
    manga.author = match album_type(site, &manga.url) {
        AlbumKind::Author => Some(first_text(
            root,
            if erofus {
                "div.navigation-breadcrumb li:nth-child(3)"
            } else {
                "div.top-menu-breadcrumb li:nth-child(2)"
            },
        )?),
        AlbumKind::VariousAuthors => Some(first_text(
            root,
            if erofus {
                "div.navigation-breadcrumb li:nth-child(5)"
            } else {
                "div.top-menu-breadcrumb li:nth-child(3)"
            },
        )?),
        AlbumKind::SearchResultsOrBase => None,
    };
    if erofus {
        let tags = select_jsoup(root, "div.album-tag-container a")?;
        manga.genre = Some(
            tags.into_iter()
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    Ok(manga)
}

fn replace_page_query(location: &str, page: i32) -> Option<String> {
    let start = location.find("page=")?;
    let rest = &location[start + "page=".len()..];
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    Some(format!(
        "{}page={page}{}",
        &location[..start],
        &rest[digits..]
    ))
}

pub(crate) fn next_page_url(
    root: ElementRef<'_>,
    location: &str,
) -> Result<Option<String>, SourceError> {
    let Some(link) = select_jsoup(root, ".pagination span.current + span a")?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    let Ok(page) = jsoup_text(link).trim().parse::<i32>() else {
        return Ok(None);
    };
    if let Some(rewritten) = replace_page_query(location, page) {
        return Ok(Some(rewritten));
    }
    let mut url = Url::parse(location)
        .map_err(|error| SourceError::Other(format!("invalid url {location}: {error}")))?;
    let segments: Vec<String> = url
        .path_segments()
        .map_or_default(|segments| segments.map(str::to_owned).collect());
    if segments
        .last()
        .is_some_and(|last| last.parse::<i32>().is_ok())
    {
        let trimmed = segments
            .get(..segments.len().saturating_sub(1))
            .ok_or(SourceError::NotFound)?
            .join("/");
        url.set_path(&format!("/{trimmed}"));
    }
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("cannot build a path for the page url".to_owned()))?
        .push(&page.to_string());
    Ok(Some(url.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::site;
    use scraper::Html;

    #[test]
    fn album_type_uses_the_filter_list_order() {
        let eightmuses = site("eightmuses").unwrap();
        assert_eq!(
            album_type(&eightmuses, "/porn/album/Various-Authors/Disarten-Comics"),
            AlbumKind::VariousAuthors
        );
        assert_eq!(
            album_type(&eightmuses, "/porn/album/ShadBase-Comics/RickMorty"),
            AlbumKind::Author
        );
        assert_eq!(
            album_type(&eightmuses, "/porn/album/unknown/thing"),
            AlbumKind::Author
        );
        let erofus = site("erofus").unwrap();
        assert_eq!(
            album_type(&erofus, "/comics/various-authors/badonion/x"),
            AlbumKind::VariousAuthors
        );
    }

    #[test]
    fn next_page_appends_a_path_segment() {
        let html = Html::parse_document(
            "<nav class=\"pagination\"><span class=\"current\">1</span><span class=\"page\"><a href=\"?page=2\">2</a></span></nav>",
        );
        assert_eq!(
            next_page_url(
                html.root_element(),
                "https://example.com/porn/album/Various-Authors"
            )
            .unwrap()
            .as_deref(),
            Some("https://example.com/porn/album/Various-Authors/2")
        );
        assert_eq!(
            next_page_url(
                html.root_element(),
                "https://example.com/porn/album/A?page=1"
            )
            .unwrap()
            .as_deref(),
            Some("https://example.com/porn/album/A?page=2")
        );
    }

    #[test]
    fn next_page_absent_when_the_link_is_not_a_number() {
        let html = Html::parse_document(
            "<nav class=\"pagination\"><span class=\"current\">1</span></nav>",
        );
        assert_eq!(
            next_page_url(html.root_element(), "https://example.com/a").unwrap(),
            None
        );
    }
}

use ext_common::api::{Page, SChapter, SourceError};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn abs_attr(base: &Url, value: Option<&str>) -> String {
    match value.map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    abs_attr(base, el.attr(attr))
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = parse_selector("center table tr")?;
    let cell_sel = parse_selector("td")?;
    let link_sel = parse_selector("a")?;
    let rows: Vec<ElementRef<'_>> = doc.select(&row_sel).collect();
    let mut chapters = Vec::new();
    for pair in rows.chunks(2) {
        if pair.len() < 2 {
            chapters.extend(row_chapters(
                *pair
                    .first()
                    .ok_or_else(|| SourceError::Other("invalid pair index".to_owned()))?,
                &[],
                base,
                &cell_sel,
                &link_sel,
            ));
            continue;
        }
        let sections: Vec<String> = pair
            .first()
            .ok_or_else(|| SourceError::Other("invalid pair index".to_owned()))?
            .select(&cell_sel)
            .map(|cell| jsoup_text(cell).trim().to_owned())
            .collect();
        if sections.is_empty() {
            chapters.extend(row_chapters(
                *pair
                    .get(1)
                    .ok_or_else(|| SourceError::Other("invalid pair index".to_owned()))?,
                &[],
                base,
                &cell_sel,
                &link_sel,
            ));
            chapters.extend(row_chapters(
                *pair
                    .first()
                    .ok_or_else(|| SourceError::Other("invalid pair index".to_owned()))?,
                &[],
                base,
                &cell_sel,
                &link_sel,
            ));
        } else {
            chapters.extend(row_chapters(
                *pair
                    .get(1)
                    .ok_or_else(|| SourceError::Other("invalid pair index".to_owned()))?,
                &sections,
                base,
                &cell_sel,
                &link_sel,
            ));
        }
    }
    chapters.reverse();
    Ok(chapters)
}

fn row_chapters(
    row: ElementRef<'_>,
    sections: &[String],
    base: &Url,
    cell_sel: &Selector,
    link_sel: &Selector,
) -> Vec<SChapter> {
    let mut chapters = Vec::new();
    for (index, cell) in row.select(cell_sel).enumerate() {
        for link in cell.select(link_sel) {
            let name = jsoup_text(link);
            if name.is_empty() {
                continue;
            }
            let section = sections
                .get(index)
                .filter(|text| !text.is_empty() && text.starts_with(|c: char| c.is_numeric()));
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: section.map_or_else(|| name.clone(), |prefix| format!("{prefix} {name}")),
                chapter_number: -1.0,
                date_upload: 0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            });
        }
    }
    chapters
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("center img")?;
    let mut pages = Vec::new();
    for img in doc.select(&img_sel) {
        let Some(src) = img.attr("src") else {
            continue;
        };
        if !src.contains("strips/") && !src.contains("pages/") {
            continue;
        }
        let image_url = match img.parent().and_then(ElementRef::wrap) {
            Some(parent) if parent.value().name() == "a" => {
                let href = abs_url(base, parent, "href");
                if href.is_empty() {
                    parent.attr("href").unwrap_or_default().to_owned()
                } else {
                    href
                }
            }
            _ => {
                let resolved = abs_url(base, img, "src");
                if resolved.is_empty() {
                    src.to_owned()
                } else {
                    resolved
                }
            }
        };
        pages.push(Page {
            index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        });
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://example.com/archive.html").unwrap()
    }

    #[test]
    fn year_headers_prefix_only_their_own_column() {
        let html = r"
            <center><table>
            <tr><td></td><td></td><td>1996</td><td></td><td></td></tr>
            <tr><td></td><td></td><td><a href='1996-01.html'>All</a></td><td></td><td></td></tr>
            <tr><td>1997</td><td></td><td></td><td></td><td></td></tr>
            <tr><td><a href='1997-01.html'>1st quarter</a></td><td></td><td></td><td></td><td></td></tr>
            </table></center>
        ";
        let doc = Html::parse_document(html);
        let chapters = parse_chapters(&doc, &base()).unwrap();
        let names: Vec<&str> = chapters.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["1997 1st quarter", "1996 All"]);
        assert_eq!(chapters.first().unwrap().url, "/1997-01.html");
        assert_eq!(chapters.get(1).unwrap().url, "/1996-01.html");
    }

    #[test]
    fn only_page_and_strip_images_become_pages() {
        let html = r"
            <center>
            <img src='b_home.gif'>
            <img src='pages/SO-FNB-01.jpg'>
            <a href='full/SO-FNB-02.jpg'><img src='pages/SO-FNB-02.jpg'></a>
            </center>
        ";
        let doc = Html::parse_document(html);
        let pages = parse_page_list(&doc, &base()).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://example.com/pages/SO-FNB-01.jpg")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://example.com/full/SO-FNB-02.jpg")
        );
    }
}

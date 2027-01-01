use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use indexmap::IndexMap;
use scraper::{ElementRef, Html, Node};

use crate::dto::{ChapterDto, SeriesDetailsDto, SeriesDto};

pub(crate) fn clean_description(raw: &str) -> String {
    if !raw.contains('<') {
        return raw.to_owned();
    }
    let fragment = Html::parse_fragment(raw);
    let mut out = String::new();
    collect_text_without_links(fragment.root_element(), &mut out);
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn collect_text_without_links(element: ElementRef<'_>, out: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => append_normalized_whitespace(out, text),
            Node::Element(el) => {
                let tag = el.name();
                if tag == "a" {
                    continue;
                }
                if tag == "br" {
                    push_space(out);
                    continue;
                }
                let is_block = is_block_tag(tag);
                if is_block {
                    push_space(out);
                }
                if let Some(child_el) = ElementRef::wrap(child) {
                    collect_text_without_links(child_el, out);
                }
                if is_block {
                    push_space(out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "li"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "blockquote"
            | "pre"
            | "tr"
            | "td"
            | "th"
            | "hr"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "nav"
            | "aside"
            | "ul"
            | "ol"
            | "dl"
            | "dt"
            | "dd"
            | "table"
    )
}

fn push_space(out: &mut String) {
    if !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
}

fn append_normalized_whitespace(out: &mut String, text: &str) {
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C') {
            push_space(out);
        } else {
            out.push(ch);
        }
    }
}

#[must_use]
pub(crate) fn to_cover_url(base_url: &str, cover: &str) -> Option<String> {
    if cover.starts_with("http") {
        Some(cover.to_owned())
    } else if cover.starts_with('/') {
        Some(format!("{base_url}{cover}"))
    } else if !cover.is_empty() {
        Some(format!("{base_url}/{cover}"))
    } else {
        None
    }
}

#[must_use]
pub(crate) fn series_to_manga(base_url: &str, title: String, series: &SeriesDto) -> SManga {
    SManga {
        url: series.slug.clone(),
        title: Some(title),
        artist: series.artist.clone(),
        author: series.author.clone(),
        description: series.description.as_deref().map(clean_description),
        thumbnail_url: series
            .cover
            .as_deref()
            .and_then(|cover| to_cover_url(base_url, cover)),
        ..SManga::default()
    }
}

#[must_use]
pub(crate) fn details_to_manga(base_url: &str, series: &SeriesDetailsDto) -> SManga {
    SManga {
        url: series.slug.clone(),
        title: Some(series.title.clone()),
        artist: series.artist.clone(),
        author: series.author.clone(),
        description: series.description.as_deref().map(clean_description),
        thumbnail_url: series
            .cover
            .as_deref()
            .and_then(|cover| to_cover_url(base_url, cover)),
        ..SManga::default()
    }
}

pub(crate) fn parse_chapter_list(
    series: &SeriesDetailsDto,
    manga_url: &str,
    preferred: Option<&str>,
) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for (chapter_num, chapter_dto) in &series.chapters {
        let sort = chapter_dto
            .preferred_sort
            .as_deref()
            .or(series.preferred_sort.as_deref());
        if let Some(sort) = sort {
            chapters.push(parse_chapter_sorted(
                chapter_dto,
                chapter_num,
                sort,
                series,
                preferred,
            )?);
        } else {
            let chapter_number = parse_chapter_number(chapter_num)?;
            for group_num in chapter_dto.groups.keys() {
                let date_upload = chapter_dto
                    .release_date
                    .as_ref()
                    .and_then(|dates| dates.get(group_num))
                    .map_or(0, |secs| secs * 1000);
                chapters.push(SChapter {
                    url: format!("{manga_url}/{chapter_num}"),
                    name: format!("{chapter_num} - {}", chapter_dto.title),
                    date_upload,
                    chapter_number,
                    scanlator: series.groups.get(group_num).cloned(),
                    ..SChapter::default()
                });
            }
        }
    }
    chapters.reverse();
    Ok(chapters)
}

fn parse_chapter_sorted(
    chapter_dto: &ChapterDto,
    chapter_num: &str,
    sort: &[String],
    series: &SeriesDetailsDto,
    preferred: Option<&str>,
) -> Result<SChapter, SourceError> {
    let first_group_id = get_best_scanlator(&chapter_dto.groups, sort, preferred)?;
    let scanlator = series
        .groups
        .get(first_group_id)
        .cloned()
        .unwrap_or_else(|| first_group_id.to_owned());
    let release_secs = chapter_dto
        .release_date
        .as_ref()
        .and_then(|dates| dates.get(first_group_id))
        .copied()
        .ok_or_else(|| {
            SourceError::Other(format!(
                "missing release_date for chapter {chapter_num} group {first_group_id}"
            ))
        })?;
    Ok(SChapter {
        url: format!("{}/{chapter_num}", series.slug),
        name: format!("{chapter_num} - {}", chapter_dto.title),
        date_upload: release_secs * 1000,
        chapter_number: parse_chapter_number(chapter_num)?,
        scanlator: Some(scanlator),
        ..SChapter::default()
    })
}

fn parse_chapter_number(chapter_num: &str) -> Result<f32, SourceError> {
    chapter_num.parse::<f32>().map_err(|error| {
        SourceError::Other(format!("invalid chapter number {chapter_num}: {error}"))
    })
}

fn get_best_scanlator<'a>(
    groups: &'a IndexMap<String, Vec<String>>,
    sort: &[String],
    preferred: Option<&str>,
) -> Result<&'a str, SourceError> {
    if let Some(pref) = preferred
        && let Some((key, _)) = groups.get_key_value(pref)
    {
        return Ok(key.as_str());
    }
    if let Some(key) = sort
        .iter()
        .find_map(|id| groups.get_key_value(id).map(|(k, _)| k.as_str()))
    {
        return Ok(key);
    }
    groups
        .keys()
        .next()
        .map(String::as_str)
        .ok_or_else(|| SourceError::Other("chapter has no groups".to_owned()))
}

pub(crate) fn build_page_list(
    base_url: &str,
    series: &SeriesDetailsDto,
    chapter: &SChapter,
) -> Result<Vec<Page>, SourceError> {
    let chapter_num = chapter.name.split(" - ").next().unwrap_or_default();
    let chapter_dto = series
        .chapters
        .get(chapter_num)
        .ok_or_else(|| SourceError::Other(format!("chapter not found: {chapter_num}")))?;
    let scanlator = series
        .groups
        .iter()
        .find_map(|(key, val)| {
            chapter
                .scanlator
                .as_deref()
                .filter(|scan| *scan == val.as_str())
                .map(|_| key.as_str())
        })
        .unwrap_or_else(|| chapter.scanlator.as_deref().unwrap_or_default());
    let files = chapter_dto
        .groups
        .get(scanlator)
        .ok_or_else(|| SourceError::Other(format!("scanlator not found: {scanlator}")))?;
    files
        .iter()
        .enumerate()
        .map(|(idx, filename)| {
            let index = i32::try_from(idx + 1)
                .map_err(|error| SourceError::Other(format!("page index overflow: {error}")))?;
            Ok(Page {
                index,
                url: String::new(),
                image_url: Some(format!(
                    "{base_url}/media/manga/{}/chapters/{}/{scanlator}/{filename}",
                    series.slug, chapter_dto.folder
                )),
                music_key: None,
            })
        })
        .collect()
}

pub(crate) fn filter_by_lang_suffix(
    lang: &str,
    page: MangasPage,
) -> Result<MangasPage, SourceError> {
    let mangas = match lang {
        "en" => page
            .mangas
            .into_iter()
            .filter(|manga| !manga.url.ends_with("-ES") && !manga.url.ends_with("-PL"))
            .collect(),
        "es" => page
            .mangas
            .into_iter()
            .filter(|manga| manga.url.ends_with("-ES"))
            .collect(),
        "pl" => page
            .mangas
            .into_iter()
            .filter(|manga| manga.url.ends_with("-PL"))
            .collect(),
        other => {
            return Err(SourceError::Other(format!("Unknown language: {other}")));
        }
    };
    Ok(MangasPage {
        mangas,
        has_next_page: page.has_next_page,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_description_keeps_plain_text_verbatim() {
        let plain = "Line 1\r\n\r\nLine 2  with   spaces";
        assert_eq!(clean_description(plain), plain);
    }

    #[test]
    fn clean_description_strips_links_and_normalizes_html() {
        let html =
            "Creator-approved translations by <a href=\"https://example.com\">Hachirumi</a> ";
        assert_eq!(clean_description(html), "Creator-approved translations by");
        let multi = "<p>First  paragraph</p><p>Second <a href=\"#\">ignored</a> line</p>";
        assert_eq!(clean_description(multi), "First paragraph Second line");
    }

    #[test]
    fn to_cover_url_resolves_all_forms() {
        let base = "https://guya.cubari.moe";
        assert_eq!(
            to_cover_url(base, "https://cdn.example/a.png").as_deref(),
            Some("https://cdn.example/a.png")
        );
        assert_eq!(
            to_cover_url(base, "/media/cover.png").as_deref(),
            Some("https://guya.cubari.moe/media/cover.png")
        );
        assert_eq!(
            to_cover_url(base, "media/cover.png").as_deref(),
            Some("https://guya.cubari.moe/media/cover.png")
        );
        assert_eq!(to_cover_url(base, ""), None);
    }

    #[test]
    fn filter_by_lang_suffix_splits_en_es_pl() {
        let make = |slug: &str| SManga {
            url: slug.to_owned(),
            ..SManga::default()
        };
        let page = MangasPage {
            mangas: vec![make("foo"), make("foo-ES"), make("foo-PL"), make("bar")],
            has_next_page: false,
        };
        let en = filter_by_lang_suffix("en", page.clone()).unwrap();
        assert_eq!(
            en.mangas.iter().map(|m| m.url.as_str()).collect::<Vec<_>>(),
            vec!["foo", "bar"]
        );
        let es = filter_by_lang_suffix("es", page.clone()).unwrap();
        assert_eq!(
            es.mangas.iter().map(|m| m.url.as_str()).collect::<Vec<_>>(),
            vec!["foo-ES"]
        );
        let pl = filter_by_lang_suffix("pl", page).unwrap();
        assert_eq!(
            pl.mangas.iter().map(|m| m.url.as_str()).collect::<Vec<_>>(),
            vec!["foo-PL"]
        );
    }

    #[test]
    fn get_best_scanlator_respects_preference_then_sort_then_first() {
        let mut groups = IndexMap::new();
        groups.insert("2".to_owned(), vec!["01.png".to_owned()]);
        groups.insert("3".to_owned(), vec!["01.png".to_owned()]);
        let sort = vec!["1".to_owned(), "3".to_owned(), "2".to_owned()];

        assert_eq!(get_best_scanlator(&groups, &sort, Some("2")).unwrap(), "2");
        assert_eq!(get_best_scanlator(&groups, &sort, Some("9")).unwrap(), "3");
        assert_eq!(get_best_scanlator(&groups, &sort, None).unwrap(), "3");
        assert_eq!(get_best_scanlator(&groups, &[], None).unwrap(), "2");
    }
}

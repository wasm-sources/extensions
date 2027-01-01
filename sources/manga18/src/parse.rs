use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

use crate::date::parse_date;
use crate::html::{abs_url, elements_text, jsoup_text, parse_selector, strip_domain};

const BASE64_DECODER: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("div.story_item")?;
    let link_sel = parse_selector("a")?;
    let title_sel = parse_selector("div.mg_info > div.mg_name a")?;
    let img_sel = parse_selector("img")?;
    let next_sel = parse_selector(".pagination > li:last-child:not(.active)")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let heading = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(heading)),
            thumbnail_url: item
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_tags(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let sel = parse_selector("div.grid_cate li > a")?;
    Ok(doc
        .select(&sel)
        .map(|link| {
            let href = link.attr("href").unwrap_or_default();
            let trimmed = href.strip_suffix('/').unwrap_or(href);
            let slug = trimmed.rsplit('/').next().unwrap_or(trimmed).to_owned();
            (jsoup_text(link), slug)
        })
        .collect())
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info_sel = parse_selector("div.detail_listInfo")?;
    let info = doc
        .select(&info_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing detail_listInfo".to_owned()))?;
    let title_sel = parse_selector("div.detail_name > h1")?;
    let desc_sel = parse_selector("div.detail_reviewContent")?;
    let genre_sel = parse_selector("div.info_value > a[href*=\"/manga-list/\"]")?;
    let thumb_sel = parse_selector("div.detail_avatar > img")?;
    let title = elements_text(doc.select(&title_sel));
    let description = build_description(doc, &desc_sel, info)?;
    let status = match item_value_text(info, "status")?.as_str() {
        "On Going" => 1,
        "Completed" => 2,
        _ => 0,
    };
    let author =
        adjacent_info_value(info, &["author", "autor"])?.filter(|value| value != "Updating");
    let artist = adjacent_info_value(info, &["artist"])?.filter(|value| value != "Updating");
    let genre = info
        .select(&genre_sel)
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let thumbnail_url = doc
        .select(&thumb_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let alt_titles = first_item_value(info, "other name")?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s != "Updating" && !s.eq_ignore_ascii_case(title.trim()))
        .into_iter()
        .collect();
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist,
        author,
        description: Some(description),
        genre: Some(genre),
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        alt_titles,
        ..Default::default()
    })
}

fn build_description(
    doc: &Html,
    desc_sel: &Selector,
    info: ElementRef<'_>,
) -> Result<String, SourceError> {
    let mut description = String::new();
    for element in doc.select(desc_sel) {
        let text = jsoup_text(element);
        if !text.is_empty() {
            description.push_str(&text);
            description.push_str("\n\n");
        }
    }
    if let Some(alt_name) = first_item_value(info, "other name")?
        && alt_name != "Updating"
        && !alt_name.is_empty()
    {
        description.push_str("Alternative Names:\n");
        description.push_str(&alt_name);
    }
    Ok(description)
}

fn first_item_value(info: ElementRef<'_>, needle: &str) -> Result<Option<String>, SourceError> {
    let item_sel = parse_selector("div.item")?;
    let value_sel = parse_selector("div.info_value")?;
    Ok(info
        .select(&item_sel)
        .filter(|item| jsoup_text(*item).to_lowercase().contains(needle))
        .find_map(|item| item.select(&value_sel).next())
        .map(jsoup_text))
}

fn item_value_text(info: ElementRef<'_>, needle: &str) -> Result<String, SourceError> {
    let item_sel = parse_selector("div.item")?;
    let value_sel = parse_selector("div.info_value")?;
    let values = info
        .select(&item_sel)
        .filter(|item| jsoup_text(*item).to_lowercase().contains(needle))
        .flat_map(|item| item.select(&value_sel));
    Ok(elements_text(values))
}

fn adjacent_info_value(
    info: ElementRef<'_>,
    needles: &[&str],
) -> Result<Option<String>, SourceError> {
    let label_sel = parse_selector("div.info_label")?;
    let value_sel = parse_selector("div.info_value")?;
    for label in info.select(&label_sel) {
        let text = jsoup_text(label).to_lowercase();
        if !needles.iter().any(|needle| text.contains(needle)) {
            continue;
        }
        if let Some(sibling) = label.next_siblings().find_map(ElementRef::wrap)
            && value_sel.matches(&sibling)
        {
            return Ok(Some(jsoup_text(sibling)));
        }
    }
    Ok(None)
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = parse_selector("div.chapter_box .item")?;
    let link_sel = parse_selector("a")?;
    let date_sel = parse_selector("p")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let date_text = item.select(&date_sel).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            date_upload: parse_date(date_text.as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages(doc: &Html, base_url: &str) -> Result<Vec<Page>, SourceError> {
    let script_sel = parse_selector("script")?;
    let script = doc
        .select(&script_sel)
        .find(|el| {
            el.text()
                .collect::<String>()
                .to_lowercase()
                .contains("slides_p_path")
        })
        .ok_or_else(|| SourceError::Other("Unable to find script with image data".to_owned()))?;
    let data: String = script.text().collect();
    let after = data.split_once('[').map_or(data.as_str(), |(_, rest)| rest);
    let before = after.split_once(",]").map_or(after, |(head, _)| head);
    let cleaned = before.replace('"', "");
    let mut pages = Vec::new();
    for (idx, encoded) in cleaned.split(',').enumerate() {
        let compact: String = encoded.chars().filter(|ch| !ch.is_whitespace()).collect();
        let bytes = BASE64_DECODER
            .decode(compact.as_bytes())
            .map_err(|error| SourceError::Other(format!("invalid base64 image url: {error}")))?;
        let url = String::from_utf8(bytes)
            .map_err(|error| SourceError::Other(format!("invalid utf8 image url: {error}")))?;
        let image_url = if url.starts_with('/') {
            format!("{base_url}{url}")
        } else {
            url
        };
        pages.push(Page {
            index: i32::try_from(idx).unwrap_or(i32::MAX),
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

    fn url() -> Result<Url, SourceError> {
        Url::parse("https://18porncomic.com/list-manga/1")
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    #[test]
    fn manga_list_parses_items_and_pagination() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="story_item">
              <a href="/comic/secret-class"><img src="https://img.example.com/1.jpg"></a>
              <div class="mg_info"><div class="mg_name"><a href="/comic/secret-class">Secret Class</a></div></div>
            </div>
            <ul class="pagination"><li class="active">1</li><li><a href="/list-manga/2">2</a></li></ul>
            "#,
        );
        let page = parse_manga_list(&doc, &url()?)?;
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "/comic/secret-class"
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("Secret Class")
        );
        assert_eq!(
            page.mangas
                .first()
                .expect("expected test fixture entry")
                .thumbnail_url
                .as_deref(),
            Some("https://img.example.com/1.jpg")
        );
        assert!(page.has_next_page);
        Ok(())
    }

    #[test]
    fn details_parse_fields_and_ignore_updating() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="detail_name"><h1>Secret Class</h1></div>
            <div class="detail_avatar"><img src="/cover.jpg"></div>
            <div class="detail_reviewContent">Synopsis here.</div>
            <div class="detail_listInfo">
              <div class="item">
                <div class="info_label">Other name</div>
                <div class="info_value">Alt Title</div>
              </div>
              <div class="item">
                <div class="info_label">Status</div>
                <div class="info_value">On Going</div>
              </div>
              <div class="item">
                <div class="info_label">Author</div>
                <div class="info_value">Updating</div>
              </div>
              <div class="item">
                <div class="info_label">Artist</div>
                <div class="info_value">Wang Kang Cheol</div>
              </div>
              <div class="item">
                <div class="info_label">Categories</div>
                <div class="info_value">
                  <a href="/manga-list/harem">Harem</a>
                  <a href="/manga-list/mature">Mature</a>
                </div>
              </div>
            </div>
            "#,
        );
        let manga = parse_details(&doc, &url()?)?;
        assert_eq!(manga.title.as_deref(), Some("Secret Class"));
        assert_eq!(manga.author, None);
        assert_eq!(manga.artist.as_deref(), Some("Wang Kang Cheol"));
        assert_eq!(manga.status, 1);
        assert_eq!(manga.genre.as_deref(), Some("Harem, Mature"));
        assert_eq!(
            manga.description.as_deref(),
            Some("Synopsis here.\n\nAlternative Names:\nAlt Title")
        );
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://18porncomic.com/cover.jpg")
        );
        Ok(())
    }

    #[test]
    fn pages_decode_base64_and_resolve_relative_paths() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <script>
              var slides_p_path = ["aHR0cHM6Ly9pbWcuZXhhbXBsZS5jb20vMS5qcGc=","L3VwbG9hZHMvMi5qcGc=",];
            </script>
            "#,
        );
        let pages = parse_pages(&doc, "https://18porncomic.com")?;
        assert_eq!(pages.len(), 2);
        assert_eq!(pages.first().expect("expected test fixture entry").index, 0);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://img.example.com/1.jpg")
        );
        assert_eq!(pages.get(1).expect("expected test fixture entry").index, 1);
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://18porncomic.com/uploads/2.jpg")
        );
        Ok(())
    }

    #[test]
    fn tags_extract_last_path_segment() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"
            <div class="grid_cate">
              <ul>
                <li><a href="https://18porncomic.com/manga-list/action/">Action</a></li>
                <li><a href="/manga-list/harem">Harem</a></li>
              </ul>
            </div>
            "#,
        );
        assert_eq!(
            parse_tags(&doc)?,
            vec![
                ("Action".to_owned(), "action".to_owned()),
                ("Harem".to_owned(), "harem".to_owned()),
            ]
        );
        Ok(())
    }
}

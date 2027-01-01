use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html};
use url::Url;

use crate::date::parse_chapter_date;
use crate::html::{
    abs_url, direct_child_elements, img_attr, jsoup_text, own_text, parse_selector, strip_domain,
};
use crate::markdown::build_description;

const GENRE_LABELS: &[&str] = &["Grafis:", "Tema:", "Konten:", "Jenis Komik:"];
const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilterGroup {
    pub name: String,
    pub param: String,
    pub options: Vec<(String, String)>,
}

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let sel_post = parse_selector("div.animepost")?;
    let sel_link = parse_selector("div.animposx > a")?;
    let sel_title = parse_selector(".tt")?;
    let sel_img = parse_selector("div.limit img")?;
    let sel_next = parse_selector("a.next.page-numbers")?;

    let mut mangas = Vec::new();
    for element in doc.select(&sel_post) {
        let link = element
            .select(&sel_link)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let title_el = element
            .select(&sel_title)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumbnail_url = element
            .select(&sel_img)
            .next()
            .map(|img| img_attr(base, img));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(title_el)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&sel_next).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let sel_title = parse_selector("h1.entry-title")?;
    let sel_thumb = parse_selector(".thumb img")?;
    let sel_desc_p = parse_selector("div.desc > .entry-content-single p")?;

    let raw_title = doc
        .select(&sel_title)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing entry title".to_owned()))?;
    let title = raw_title
        .strip_prefix("Komik")
        .unwrap_or(&raw_title)
        .trim()
        .to_owned();

    let thumbnail_url = doc.select(&sel_thumb).next().map(|img| {
        let url = img_attr(base, img);
        url.split('?').next().unwrap_or(&url).to_owned()
    });

    let author = extract_info(doc, &["Author", "Pengarang"])?;
    let artist = extract_info(doc, &["Artis", "Ilustrator"])?;
    let genre = extract_genres(doc)?;
    let manga_status = parse_status(extract_info(doc, &["Status"])?.as_deref());

    let raw_desc = doc
        .select(&sel_desc_p)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let cleaned_desc = raw_desc
        .split_once("bercerita tentang ")
        .map_or(raw_desc.as_str(), |(_, after)| after);
    let alt_titles = extract_info(doc, &["Judul Alternatif"])?;
    let description = build_description(
        Some(cleaned_desc),
        alt_titles.as_deref(),
        "Judul Alternatif",
    );

    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author,
        artist,
        genre: Some(genre),
        status: manga_status,
        description,
        initialized: true,
        ..SManga::default()
    })
}

fn extract_info(doc: &Html, labels: &[&str]) -> Result<Option<String>, SourceError> {
    let sel_spans = parse_selector(".infox .spe span")?;
    let spans: Vec<ElementRef<'_>> = doc.select(&sel_spans).collect();
    let matched = labels.iter().find_map(|label| {
        let needle = label.to_lowercase();
        spans.iter().copied().find(|span| {
            direct_child_elements(*span, "b").any(|b| own_text(b).to_lowercase().contains(&needle))
        })
    });
    Ok(matched.and_then(|span| {
        let text = jsoup_text(span);
        let after = text
            .split_once(':')
            .map_or(text.as_str(), |(_, rest)| rest)
            .trim();
        (!after.is_empty()).then(|| after.to_owned())
    }))
}

fn extract_genres(doc: &Html) -> Result<String, SourceError> {
    let sel_links = parse_selector(".infox a")?;
    let genres: Vec<String> = doc
        .select(&sel_links)
        .filter(|a| is_genre_link(*a))
        .map(jsoup_text)
        .collect();
    Ok(genres.join(", "))
}

fn is_genre_link(link: ElementRef<'_>) -> bool {
    let mut in_matching_spe_span = false;
    for ancestor in link.ancestors().filter_map(ElementRef::wrap) {
        let el = ancestor.value();
        if el.classes().any(|c| c == "infox") {
            return false;
        }
        if el.classes().any(|c| c == "genre-info") {
            return true;
        }
        if el.name() == "span"
            && direct_child_elements(ancestor, "b").any(|b| {
                let text = own_text(b);
                GENRE_LABELS.iter().any(|prefix| text.starts_with(prefix))
            })
        {
            in_matching_spe_span = true;
        }
        if in_matching_spe_span && el.classes().any(|c| c == "spe") {
            return true;
        }
    }
    false
}

#[must_use]
pub(crate) fn parse_status(raw: Option<&str>) -> i32 {
    let Some(value) = raw else {
        return STATUS_UNKNOWN;
    };
    let lower = value.to_lowercase();
    if lower.contains("berjalan") || lower.contains("ongoing") {
        STATUS_ONGOING
    } else if lower.contains("tamat") || lower.contains("completed") {
        STATUS_COMPLETED
    } else if lower.contains("hiatus") {
        STATUS_ON_HIATUS
    } else {
        STATUS_UNKNOWN
    }
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let sel_items = parse_selector("#chapter_list li")?;
    let sel_link = parse_selector(".lchx a")?;
    let sel_date = parse_selector(".dt a")?;

    let mut chapters = Vec::new();
    for element in doc.select(&sel_items) {
        let link = element
            .select(&sel_link)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let date_upload = element
            .select(&sel_date)
            .next()
            .map_or(0, |el| parse_chapter_date(&jsoup_text(el), now_ms));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let sel_div = parse_selector("div")?;
    let mut pages = Vec::new();
    for div in doc.select(&sel_div) {
        let has_chapter_img = direct_child_elements(div, "img")
            .any(|img| img.attr("alt").is_some_and(|alt| alt.contains("Chapter")));
        if !has_chapter_img {
            continue;
        }
        for img in direct_child_elements(div, "img") {
            let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(img_attr(base, img)),
                music_key: None,
            });
        }
    }
    Ok(pages)
}

pub(crate) fn parse_filter_groups(doc: &Html) -> Result<Vec<FilterGroup>, SourceError> {
    let sel_group = parse_selector("form.filters div.filter.dropdown")?;
    let sel_input = parse_selector("input")?;
    let sel_li = parse_selector("li")?;
    let sel_button = parse_selector("button")?;

    let mut groups = Vec::new();
    for group in doc.select(&sel_group) {
        let Some(first_input) = group.select(&sel_input).next() else {
            continue;
        };
        let param = first_input.attr("name").unwrap_or_default().to_owned();
        let options = group
            .select(&sel_li)
            .filter(|li| direct_child_elements(*li, "input").next().is_some())
            .filter_map(|li| {
                let input = li.select(&sel_input).next()?;
                let value = input.attr("value").unwrap_or_default().to_owned();
                Some((jsoup_text(li), value))
            })
            .collect();
        let name = group
            .select(&sel_button)
            .next()
            .map(own_text)
            .ok_or_else(|| SourceError::Other("missing filter button".to_owned()))?;
        groups.push(FilterGroup {
            name,
            param,
            options,
        });
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_mapping_handles_indonesian_and_english() {
        assert_eq!(parse_status(Some("Berjalan")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Ongoing")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Tamat")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("Completed")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("Hiatus")), STATUS_ON_HIATUS);
        assert_eq!(parse_status(Some("Other")), STATUS_UNKNOWN);
        assert_eq!(parse_status(None), STATUS_UNKNOWN);
    }

    #[test]
    fn details_preserves_genre_order_and_strips_prefixes() -> Result<(), Box<dyn std::error::Error>>
    {
        let html = Html::parse_document(
            r#"
            <h1 class="entry-title">Komik Solo Leveling</h1>
            <div class="thumb"><img src="https://komikindo.ch/cover.jpg?resize=200"></div>
            <div class="infox">
              <div class="spe">
                <span><b>Judul Alternatif:</b> Alt A, Alt B</span>
                <span><b>Status:</b> Tamat</span>
                <span><b>Pengarang:</b> Author X</span>
                <span><b>Ilustrator:</b> Artist Y</span>
                <span><b>Grafis:</b> <a href="/g/1">Shounen</a></span>
                <span><b>Tema:</b> <a href="/t/1">Magic</a></span>
                <span><b>Other:</b> <a href="/o/1">Ignored</a></span>
              </div>
              <div class="genre-info">
                <a href="/a">Action</a>
                <a href="/b">Fantasy</a>
              </div>
            </div>
            <div class="desc">
              <div class="entry-content-single">
                <p>Komik ini bercerita tentang Dunia monster.</p>
              </div>
            </div>
            "#,
        );
        let base = Url::parse("https://komikindo.ch/komik/solo-leveling/")?;
        let details = parse_details(&html, &base)?;
        assert_eq!(details.title.as_deref(), Some("Solo Leveling"));
        assert_eq!(
            details.thumbnail_url.as_deref(),
            Some("https://komikindo.ch/cover.jpg")
        );
        assert_eq!(details.author.as_deref(), Some("Author X"));
        assert_eq!(details.artist.as_deref(), Some("Artist Y"));
        assert_eq!(
            details.genre.as_deref(),
            Some("Shounen, Magic, Action, Fantasy")
        );
        assert_eq!(details.status, STATUS_COMPLETED);
        assert_eq!(
            details.description.as_deref(),
            Some("Dunia monster.\n\n**Judul Alternatif:**\n- Alt A\n- Alt B")
        );
        Ok(())
    }

    #[test]
    fn pages_selects_direct_imgs_of_chapter_container() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document(
            r#"
            <div><img src="https://cdn.example/banner.jpg" alt="Banner"></div>
            <div class="chapter-image">
              <img src="https://cdn.example/1.jpg" alt="Solo Leveling Chapter 1">
              <img data-lazy-src="https://cdn.example/2.jpg" src="https://cdn.example/placeholder.jpg" alt="Page 2">
            </div>
            "#,
        );
        let base = Url::parse("https://komikindo.ch/solo-leveling-chapter-1/")?;
        let pages = parse_pages(&html, &base)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://cdn.example/1.jpg")
        );
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://cdn.example/2.jpg")
        );
        Ok(())
    }

    #[test]
    fn filter_groups_parses_checkbox_and_select_groups() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document(
            r#"
            <form class="filters">
              <div class="filter dropdown">
                <button>Genre <span>All</span></button>
                <ul>
                  <li><input type="checkbox" name="genre[]" value="action"> Action</li>
                  <li><input type="checkbox" name="genre[]" value="drama"> Drama</li>
                </ul>
              </div>
              <div class="filter dropdown">
                <button>Order</button>
                <ul>
                  <li><input type="radio" name="order" value=""> Default</li>
                  <li><input type="radio" name="order" value="popular"> Popular</li>
                </ul>
              </div>
            </form>
            "#,
        );
        let groups = parse_filter_groups(&html)?;
        assert_eq!(groups.len(), 2);
        assert_eq!(
            groups.first().expect("expected test fixture entry").name,
            "Genre"
        );
        assert_eq!(
            groups.first().expect("expected test fixture entry").param,
            "genre[]"
        );
        assert_eq!(
            groups.first().expect("expected test fixture entry").options,
            vec![
                ("Action".to_owned(), "action".to_owned()),
                ("Drama".to_owned(), "drama".to_owned()),
            ]
        );
        assert_eq!(
            groups.get(1).expect("expected test fixture entry").name,
            "Order"
        );
        assert_eq!(
            groups.get(1).expect("expected test fixture entry").param,
            "order"
        );
        assert_eq!(
            groups.get(1).expect("expected test fixture entry").options,
            vec![
                ("Default".to_owned(), String::new()),
                ("Popular".to_owned(), "popular".to_owned()),
            ]
        );
        Ok(())
    }
}

use ext_common::api::{
    ContentRating, ExtraInfo, Filter, MangasPage, Page, ReadingMode, SChapter, SManga, SourceError,
    UpdateStrategy,
};
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{
    abs_url, cover_url, first_segment, jsoup_text, parse_selector, strip_domain, text_or_none,
};
use crate::markdown::DescriptionBuilder;

const STATUSES: &[(&str, i32)] = &[
    ("ongoing", 1),
    ("completed", 2),
    ("hiatus", 6),
    ("cancelled", 5),
];

const TAG_GROUP_ORDER: &[&str] = &["Formats:", "Demographic:", "Genres:", "Themes:", "Moods:"];

pub(crate) fn status_of(text: &str) -> i32 {
    let lower = text.to_lowercase();
    STATUSES
        .iter()
        .find(|(label, _)| *label == lower)
        .map_or(0, |(_, status)| *status)
}

pub(crate) fn mangas_page(
    doc: &Html,
    base: &Url,
    card_selector: &str,
) -> Result<MangasPage, SourceError> {
    let selector = parse_selector(card_selector)?;
    let mangas = doc
        .select(&selector)
        .map(|card| card_to_manga(card, base))
        .collect::<Result<Vec<_>, _>>()?;
    let next_selector = parse_selector(".pagination a.page-next")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_selector).next().is_some(),
    })
}

fn card_to_manga(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title = card
        .select(&parse_selector("h3")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
    let thumbnail_url = card
        .select(&parse_selector("img")?)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let mut status = 0;
    for badge in card.select(&parse_selector(".badge")?) {
        let candidate = status_of(&jsoup_text(badge));
        if candidate != 0 {
            status = candidate;
            break;
        }
    }
    Ok(SManga {
        url: first_segment(&abs_url(base, card, "href")),
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) struct SeriesDetails {
    pub manga: SManga,
    pub chapters: Vec<SChapter>,
}

pub(crate) fn series(doc: &Html, base: &Url, manga: &SManga) -> Result<SeriesDetails, SourceError> {
    let page = doc
        .select(&parse_selector(".series-page")?)
        .next()
        .ok_or_else(|| SourceError::Other("Page not found".to_owned()))?;
    let title = page
        .select(&parse_selector(".series-meta h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let thumbnail_url = page
        .select(&parse_selector(".series-cover img")?)
        .next()
        .map(|img| cover_url(&abs_url(base, img, "src")));
    let credits: Vec<String> = page
        .select(&parse_selector(".series-author")?)
        .next()
        .map_or_else(Vec::new, |element| {
            jsoup_text(element)
                .split(" · ")
                .map(str::to_owned)
                .collect()
        });
    let author = credits
        .iter()
        .find_map(|credit| credit.strip_prefix("by ").map(str::to_owned));
    let artist = credits
        .iter()
        .find_map(|credit| credit.strip_prefix("Art by ").map(str::to_owned));
    let badges: Vec<String> = page
        .select(&parse_selector(".series-badges .badge:not(.lang-badge)")?)
        .map(jsoup_text)
        .collect();
    let status = badges
        .iter()
        .map(|badge| status_of(badge))
        .find(|status| *status != 0)
        .unwrap_or(0);
    let genre = genre_of(page)?;
    let formats = formats_of(page)?;
    let original_language = formats
        .iter()
        .find_map(|f| comic_type_language(f))
        .map(str::to_owned);
    let reading_mode = formats
        .iter()
        .any(|f| f == "Webtoon")
        .then_some(ReadingMode::LongStrip);
    let content_rating = badges.iter().find_map(|b| content_rating_of(b));
    let ratings = page
        .select(&parse_selector(".rating-average")?)
        .next()
        .map(jsoup_text);
    let (rating_val, votes) = ratings.as_deref().map_or((None, None), parse_rating);
    let rating = rating_val
        .and_then(|v| rating_from_scale(v, 5.0, votes.and_then(|c| i32::try_from(c).ok())));
    let alt_titles: Vec<String> = page
        .select(&parse_selector(".series-title-romaji")?)
        .filter_map(text_or_none)
        .collect();
    let extra_info = page
        .select(&parse_selector(".series-published")?)
        .next()
        .map(jsoup_text)
        .map(|text| text.strip_prefix("Published ").unwrap_or(&text).to_owned())
        .filter(|value| !value.trim().is_empty())
        .map_or_default(|value| {
            vec![ExtraInfo {
                label: "Published".to_owned(),
                value,
            }]
        });
    let description = description_of(page)?;
    let chapters = chapters(page, base)?;
    Ok(SeriesDetails {
        manga: SManga {
            url: manga.url.clone(),
            title: Some(title),
            alt_titles,
            artist,
            author,
            description,
            genre,
            status,
            original_language,
            content_rating,
            rating,
            extra_info,
            reading_mode,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        },
        chapters,
    })
}

fn content_rating_of(badge: &str) -> Option<ContentRating> {
    match badge.to_lowercase().as_str() {
        "safe" => Some(ContentRating::Everyone),
        "suggestive" => Some(ContentRating::Teen),
        "mature" => Some(ContentRating::Mature),
        _ => None,
    }
}

fn formats_of(page: ElementRef<'_>) -> Result<Vec<String>, SourceError> {
    let group_selector = parse_selector(".series-tags .tag-group")?;
    let category_selector = parse_selector(".tag-category")?;
    let chip_selector = parse_selector("a.tag-chip")?;
    let mut out = Vec::new();
    for group in page.select(&group_selector) {
        let is_formats = group
            .select(&category_selector)
            .next()
            .is_some_and(|el| jsoup_text(el) == "Formats:");
        if is_formats {
            out.extend(group.select(&chip_selector).map(jsoup_text));
        }
    }
    Ok(out)
}

fn genre_of(page: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let group_selector = parse_selector(".series-tags .tag-group")?;
    let category_selector = parse_selector(".tag-category")?;
    let chip_selector = parse_selector("a.tag-chip")?;
    let groups: Vec<(usize, Vec<String>)> = page
        .select(&group_selector)
        .map(|group| {
            let category = group
                .select(&category_selector)
                .next()
                .map_or_else(String::new, jsoup_text);
            let order = TAG_GROUP_ORDER
                .iter()
                .position(|label| *label == category)
                .unwrap_or(usize::MAX);
            let chips: Vec<String> = group.select(&chip_selector).map(jsoup_text).collect();
            (order, chips)
        })
        .collect();
    let mut sorted = groups;
    sorted.sort_by_key(|(order, _)| *order);
    let mut names: Vec<String> = Vec::new();
    for (_, chips) in sorted {
        for chip in chips {
            if !names.contains(&chip) {
                names.push(chip);
            }
        }
    }
    Ok((!names.is_empty()).then(|| names.join(", ")))
}

fn description_of(page: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let ranking: Vec<String> = page
        .select(&parse_selector(".series-rankings span")?)
        .map(jsoup_text)
        .collect();
    let mut facts: Vec<String> = page
        .select(&parse_selector(".series-badges .badge:not(.lang-badge)")?)
        .map(jsoup_text)
        .filter(|badge| {
            STATUSES
                .iter()
                .all(|(label, _)| *label != badge.to_lowercase())
        })
        .collect();
    facts.extend(ranking);
    let description = page
        .select(&parse_selector(".series-description")?)
        .next()
        .map(|element| crate::markdown::to_markdown(element));
    Ok(DescriptionBuilder::default()
        .info(&facts)
        .markdown(description)
        .build())
}

fn parse_rating(text: &str) -> (Option<f64>, Option<i64>) {
    let number_end = text.find('★').unwrap_or(0);
    let rating = text[..number_end].trim().parse::<f64>().ok();
    let votes = text
        .split('(')
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .and_then(|count| count.parse::<i64>().ok());
    (rating, votes)
}

fn chapters(page: ElementRef<'_>, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = parse_selector("#chapter-list a.chapter-row")?;
    let number_selector = parse_selector(".chapter-num")?;
    let title_selector = parse_selector(".chapter-title")?;
    let mut chapters: Vec<SChapter> = page
        .select(&row_selector)
        .map(|row| {
            let name = row
                .select(&number_selector)
                .next()
                .map_or_else(String::new, jsoup_text);
            let subtitle = row.select(&title_selector).next().and_then(text_or_none);
            let name = match subtitle {
                Some(subtitle) => format!("{name} - {subtitle}"),
                None => name,
            };
            let data_num = row
                .attr("data-num")
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|n| n.is_finite());
            let chapter_number = row
                .attr("data-num")
                .and_then(|value| value.trim().parse::<f32>().ok())
                .unwrap_or(-1.0);
            SChapter {
                url: strip_domain(&abs_url(base, row, "href")),
                name,
                chapter_number,
                number: data_num.map(chapter_number_string),
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            }
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

pub(crate) fn pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let selector = parse_selector("#reader-pages .reader-page img[data-src]")?;
    Ok(doc
        .select(&selector)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, image, "data-src")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn filters() -> Vec<Filter> {
    vec![Filter::Header {
        name: "Tap 'Reset' to load filters".to_owned(),
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://mangastash.org").unwrap()
    }

    #[test]
    fn maps_badge_text_to_statuses() {
        assert_eq!(status_of("Ongoing"), 1);
        assert_eq!(status_of("Completed"), 2);
        assert_eq!(status_of("Hiatus"), 6);
        assert_eq!(status_of("Cancelled"), 5);
        assert_eq!(status_of("Suggestive"), 0);
    }

    #[test]
    fn reads_cards_from_the_browse_grid() {
        let html = r#"
            <div class="series-grid">
              <a href="/romelia-senki/" class="series-card">
                <div class="card-cover">
                  <img src="https://mangastash.org/content/covers/thumbnails/romelia-senki.jpg">
                  <span class="badge bg-green">Ongoing</span>
                </div>
                <h3>The War Chronicles of Romelia</h3>
              </a>
              <nav class="pagination"><a href="/browse/?page=2" class="page-next">Next</a></nav>
            </div>"#;
        let doc = Html::parse_document(html);
        let page = mangas_page(&doc, &base(), ".series-grid a.series-card").expect("page");
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "romelia-senki");
        assert_eq!(page.mangas.first().unwrap().status, 1);
        assert!(page.has_next_page);
    }

    #[test]
    fn reads_the_rating_and_votes() {
        assert_eq!(parse_rating("2.5 ★ (107 ratings)"), (Some(2.5), Some(107)));
        assert_eq!(parse_rating("4 ★ (12 ratings)"), (Some(4.0), Some(12)));
        assert_eq!(parse_rating(""), (None, None));
    }

    #[test]
    fn sorts_tag_groups_and_drops_repeats() {
        let html = r#"
            <div class="series-tags">
              <div class="tag-group"><span class="tag-category">Themes:</span>
                <a class="tag-chip">Military</a></div>
              <div class="tag-group"><span class="tag-category">Genres:</span>
                <a class="tag-chip">Action</a><a class="tag-chip">Military</a></div>
              <div class="tag-group"><span class="tag-category">Formats:</span>
                <a class="tag-chip">Manga</a></div>
            </div>"#;
        let fragment = Html::parse_fragment(html);
        let selector = scraper::Selector::parse("div.series-tags").unwrap();
        let page = fragment.select(&selector).next().unwrap();
        assert_eq!(
            genre_of(page).unwrap().as_deref(),
            Some("Manga, Action, Military")
        );
    }
}

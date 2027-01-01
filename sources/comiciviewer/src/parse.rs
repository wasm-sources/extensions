use ext_common::api::{MangasPage, SManga, SourceError};
use scraper::Html;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector};

pub(crate) fn parse_mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("div.series-list-item")?;
    let link_sel = parse_selector("a.series-list-item-link")?;
    let title_sel = parse_selector("div.series-list-item-h span[data-e2e=sliTitle]")?;
    let img_sel = parse_selector("img.series-list-item-img")?;
    let next_sel = parse_selector("a.g-pager-link.mode-active + a.g-pager-link")?;

    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing series-list-item-link".to_owned()))?;
        let href = abs_url(base, link, "href");
        let parsed = Url::parse(&href)
            .map_err(|error| SourceError::Other(format!("invalid series url {href}: {error}")))?;
        let url = series_hash(&parsed)?;
        let heading = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
        let thumbnail_url = item
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "src"));
        mangas.push(SManga {
            url,
            title: Some(jsoup_text(heading)),
            thumbnail_url,
            ..SManga::default()
        });
    }

    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn series_hash(url: &Url) -> Result<String, SourceError> {
    let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
    let index = segments
        .iter()
        .position(|segment| *segment == "series")
        .ok_or_else(|| SourceError::Other(format!("Unrecognized series url: {url}")))?;
    segments
        .get(index + 1)
        .map(|segment| (*segment).to_owned())
        .ok_or_else(|| SourceError::Other(format!("Unrecognized series url: {url}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_hash_handles_all_url_shapes() {
        let u1 = Url::parse("https://mangalt.jp/series/abc123").unwrap();
        assert_eq!(series_hash(&u1).unwrap(), "abc123");

        let u2 = Url::parse("https://mangalt.jp/series/def456/new").unwrap();
        assert_eq!(series_hash(&u2).unwrap(), "def456");

        let u3 = Url::parse("https://mangalt.jp/mag/series/ghi789").unwrap();
        assert_eq!(series_hash(&u3).unwrap(), "ghi789");

        let bad = Url::parse("https://mangalt.jp/other/123").unwrap();
        assert!(series_hash(&bad).is_err());
    }

    #[test]
    fn parse_mangas_page_extracts_items_and_pagination() {
        let html = Html::parse_document(
            r#"
            <div class="series-list-item">
                <a class="series-list-item-link" href="/series/hash1/new"></a>
                <div class="series-list-item-h"><span data-e2e="sliTitle">  Title One  </span></div>
                <img class="series-list-item-img" src="/covers/1.jpg" />
            </div>
            <div class="series-list-item">
                <a class="series-list-item-link" href="/mag/series/hash2"></a>
                <div class="series-list-item-h"><span data-e2e="sliTitle">Title Two</span></div>
            </div>
            <a class="g-pager-link mode-active" href="/series/list/up/1">1</a>
            <a class="g-pager-link" href="/series/list/up/2">2</a>
            "#,
        );
        let base = Url::parse("https://mangalt.jp/series/list/up/1").unwrap();
        let page = parse_mangas_page(&html, &base).unwrap();
        assert!(page.has_next_page);
        assert_eq!(page.mangas.len(), 2);
        assert_eq!(page.mangas.first().unwrap().url, "hash1");
        assert_eq!(
            page.mangas.first().unwrap().title.as_deref(),
            Some("Title One")
        );
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://mangalt.jp/covers/1.jpg")
        );
        assert_eq!(page.mangas.get(1).unwrap().url, "hash2");
        assert_eq!(page.mangas.get(1).unwrap().thumbnail_url, None);
    }
}

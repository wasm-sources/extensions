use super::*;
use ext_common::api::Http;
use ext_common::webview_tape::{TapeWebView, WebViewTape};

struct Spanish;

#[async_trait]
impl Http for Spanish {
    async fn send(&self, request: Request) -> Result<Response> {
        let props = match request.url.as_str() {
            "https://imperiomanhwa.com/" => {
                r#"{"genres":[{"slug":"accion","name":"Acción"}],"content":{"sections":[{"code":"bl","label":"BL"}]}}"#
            }
            "https://imperiomanhwa.com/buscar/?q=una%20vez&page=2" => {
                r#"{"series":[],"pagination":{"next":null}}"#
            }
            _ => return Err(error(request.url)),
        };
        Ok(Response {
            url: request.url,
            code: 200,
            headers: vec![],
            body: format!(
                r#"<script data-page="app">{{"component":"Library","props":{props}}}</script>"#
            )
            .into_bytes(),
        })
    }
}

#[tokio::test]
async fn spanish_search_and_filters_follow_displayed_positions() -> Result<()> {
    let view = Arc::new(TapeWebView::new(WebViewTape::default()));
    let site = sites::site("emperorscan").map_err(error)?;
    let source = ImperioManhwa::new(
        site,
        Net::Host(Arc::new(Spanish)),
        Arc::<TapeWebView>::clone(&view),
        Arc::new(|| 0),
    );
    let change = FilterChange {
        position: 1,
        select_state: Some(1),
        ..FilterChange::default()
    };
    let initial = source.filters().await?;
    assert!(
        matches!(initial.get(1).expect("expected test fixture entry"),Filter::Select{name,..} if name=="Tipo")
    );
    let mut target = source.library(1)?;
    source
        .apply_filters(&mut target, std::slice::from_ref(&change))
        .await;
    assert_eq!(target.query(), Some("orden=vistas&tipo=manga"));
    let refreshed = source.filters().await?;
    assert!(
        matches!(refreshed.get(1).expect("expected test fixture entry"),Filter::Select{name,..} if name=="Género")
    );
    assert!(
        matches!(refreshed.get(4).expect("expected test fixture entry"),Filter::Select{name,..} if name=="Sección")
    );
    let mut target = source.library(1)?;
    source
        .apply_filters(&mut target, std::slice::from_ref(&change))
        .await;
    assert_eq!(target.query(), Some("orden=vistas&genero=accion"));
    assert!(!source.search(2, "una vez", &[change]).await?.has_next_page);
    view.verify().unwrap();
    Ok(())
}

#[tokio::test]
async fn legacy_paths_and_deep_links() -> Result<()> {
    let view = Arc::new(TapeWebView::new(WebViewTape::default()));
    let site = sites::site("emperorscan").map_err(error)?;
    let source = ImperioManhwa::new(
        site,
        Net::Host(Arc::new(Spanish)),
        Arc::<TapeWebView>::clone(&view),
        Arc::new(|| 0),
    );
    let mut manga = SManga {
        url: "123".into(),
        ..SManga::default()
    };
    manga
        .memo
        .insert("path".into(), Value::from("/manga/book/"));
    let mut chapter = SChapter {
        url: "one".into(),
        ..SChapter::default()
    };
    chapter
        .memo
        .insert("mangaPath".into(), Value::from("/manga/book/"));
    assert_eq!(
        source.manga_url(&manga),
        "https://imperiomanhwa.com/manga/book/"
    );
    let link = source.chapter_url(&chapter);
    assert_eq!(link, "https://imperiomanhwa.com/manga/book/one/");
    assert_eq!(source.path(&url(&link)?).as_deref(), Some("/manga/book/"));
    assert!(
        !source
            .is_resolvable("https://imperiomanhwa.com/manga/page/2/")
            .await?
    );
    assert!(
        !source
            .is_resolvable("https://other.test/manga/book/")
            .await?
    );
    view.verify().unwrap();
    Ok(())
}

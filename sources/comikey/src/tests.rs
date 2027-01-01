use super::*;
use ext_common::api::{STATUS_ON_HIATUS, STATUS_ONGOING, STATUS_UNKNOWN};
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use serde_json::{Value, json};

fn source(config: Config, view: &TapeWebView) -> Comikey {
    Comikey::new(
        config,
        Net::Tape(std::path::PathBuf::new()),
        Arc::new(view.clone()),
        || 123,
    )
}

fn tape(outcome: &Value) -> Result<TapeWebView, SourceError> {
    serde_json::from_value(json!({"sessions":[{
        "options":{"blockImages":true},
        "steps":[
            {"call":{"method":"addInitScript","script":reader::script(BASE)},"outcome":{"Ok":null}},
            {"call":{"method":"goto","url":"https://comikey.com/read/book/","headers":[["X-Requested-With",reader::requested_with(123)]],"waitUntil":"DOM_CONTENT_LOADED"},"outcome":{"Ok":null}},
            {"call":{"method":"waitForJs","expression":reader::POLL,"timeoutMs":30000},"outcome":outcome},
            {"call":{"method":"close"},"outcome":{"Ok":null}}
        ]
    }]})).map(TapeWebView::new).map_err(|e|error(e.to_string()))
}

fn chapter() -> SChapter {
    SChapter {
        url: "/read/book/".into(),
        ..SChapter::default()
    }
}

#[tokio::test]
async fn reader_selects_webp_and_closes() -> Result<(), SourceError> {
    let mut payload = json!({
        "manifestUrl":"https://cdn.example/dir/manifest?sig=1","act":"a+b",
        "manifest":{"metadata":{"readingProgression":"ttb"},"readingOrder":[
            {"href":"tall","width":10,"height":20,"type":"image/webp","alternate":[
                {"href":"wide","width":20,"height":10,"type":"image/webp"},
                {"href":"ignored","width":30,"height":30,"type":"image/png"}
            ]},
            {"href":"../page?act=own","width":5,"height":5,"type":"image/webp"}
        ]}
    });
    for (direction, file) in [("ttb", "wide"), ("rtl", "tall")] {
        *payload
            .get_mut("manifest")
            .expect("expected test fixture entry")
            .get_mut("metadata")
            .expect("expected test fixture entry")
            .get_mut("readingProgression")
            .expect("expected test fixture entry") = json!(direction);
        let view = tape(&json!({"Ok":payload.to_string()}))?;
        let pages = source(SOURCES[0], &view).page_list(&chapter()).await?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url,
            Some(format!("https://cdn.example/dir/{file}?sig=1&act=a%2Bb"))
        );
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://cdn.example/page?act=own")
        );
        assert_eq!(pages.get(1).expect("expected test fixture entry").index, 1);
        view.verify()?;
    }
    Ok(())
}

#[tokio::test]
async fn reader_errors_close() -> Result<(), SourceError> {
    for (outcome, message) in [
        (json!({"Err":"timeout"}), "Timed out decrypting image links"),
        (
            json!({"Ok":r#"{"error":"Locked chapter, unlock in WebView."}"#}),
            "Locked chapter",
        ),
        (json!({"Ok":"{}"}), "Missing manifest URL"),
        (json!({"Ok":"malformed"}), "expected value"),
    ] {
        let view = tape(&outcome)?;
        let err = source(SOURCES[0], &view)
            .page_list(&chapter())
            .await
            .unwrap_err();
        assert!(err.to_string().starts_with(message), "{err}");
        view.verify()?;
    }
    Ok(())
}

#[tokio::test]
async fn source_ids_and_hosts() -> Result<(), SourceError> {
    let manifest: Value = serde_json::from_str(include_str!("../extension.json")).unwrap();
    let view = TapeWebView::new(WebViewTape::default());
    for (i, config) in SOURCES.into_iter().enumerate() {
        let s = source(config, &view);
        let info = s.info();
        let entry = manifest
            .get("sources")
            .expect("expected test fixture entry")
            .get(i)
            .expect("expected test fixture entry");
        assert_eq!(entry["id"], info.id);
        assert_eq!(entry["name"], info.name);
        assert_eq!(entry["lang"], info.lang);
        assert_eq!(entry["baseUrl"], info.base_url.as_deref().unwrap());
        assert!(
            s.is_resolvable(&format!("{}/comics/test/10/", config.base))
                .await?
        );
        assert!(
            !s.is_resolvable(&format!("{}/comics/test/", config.base))
                .await?
        );
        assert_eq!(
            s.is_resolvable("https://br.comikey.com/comics/test/10/")
                .await?,
            i == 4
        );
        assert!(
            s.search(1, "https://other.test/comics/book/10/", &[])
                .await
                .is_err()
        );
    }
    view.verify()
}

#[test]
fn episode_ids_numbers_and_visibility() -> Result<(), SourceError> {
    let body=json!({"episodes":[
        {"id":"plain","title":"Free","releasedAt":"bad"},
        {"id":"EPI-ab-c","title":"Owned","subtitle":"Title","releasedAt":"2020-01-01T00:00:00Z","number":2.5,"owned":true,"finalPrice":5},
        {"id":"EPI-locked","title":"Locked","releasedAt":"2020-01-01T00:00:00Z","finalPrice":5},
        {"id":"future","title":"Later","releasedAt":"2030-01-01T00:00:00Z"}
    ]}).to_string();
    let chapters = |lang, webtoon, hide| {
        parse::chapters(
            body.as_bytes(),
            "book",
            lang,
            webtoon,
            hide,
            1_700_000_000_000,
        )
    };
    let list = chapters("id", false, true)?;
    assert_eq!(list.len(), 2);
    assert_eq!(
        list.first().expect("expected test fixture entry").url,
        "/read/book/ab-c/bab-bahasa-2-5/"
    );
    assert_eq!(
        list.first().expect("expected test fixture entry").name,
        "Owned: Title"
    );
    assert_eq!(
        list.get(1).expect("expected test fixture entry").url,
        "/read/book/plain/bab-bahasa-0/"
    );
    assert_eq!(
        chapters("es", true, false)?
            .first()
            .expect("expected test fixture entry")
            .url,
        "/read/book/locked/episode-0/"
    );
    assert_eq!(
        chapters("pt-BR", false, true)?
            .first()
            .expect("expected test fixture entry")
            .url,
        "/read/book/ab-c/chapter-2-5/"
    );
    assert_eq!(
        parse::episodes_url("12", "pt-BR", Some("a+b"))?,
        "https://gundam.comikey.net/comic/12/episodes?language=pt-br&token=a%2Bb"
    );
    Ok(())
}

#[tokio::test]
async fn portuguese_settings_and_status() -> Result<(), SourceError> {
    let view = TapeWebView::new(WebViewTape::default());
    let s = source(SOURCES[4], &view);
    let prefs = s.set_preference(0, PrefValue::Bool(true)).await?;
    assert!(matches!(
        *prefs.first().expect("expected test fixture entry"),
        Preference::SwitchPreference {
            current_value: Some(true),
            ..
        }
    ));
    let filters = [FilterChange {
        position: 3,
        select_state: Some(4),
        ..FilterChange::default()
    }];
    assert_eq!(
        s.search_url(2, "x", &filters)?,
        "https://br.comikey.com/comics/?page=2&order=-views&filter=completo"
    );
    assert_eq!(parse::status(0, "Toda semana"), STATUS_ONGOING);
    assert_eq!(parse::status(0, "EM PAUSA"), STATUS_ON_HIATUS);
    assert_eq!(parse::status(0, "Hiato"), STATUS_ON_HIATUS);
    assert_eq!(parse::status(0, ""), STATUS_UNKNOWN);
    view.verify()
}

#[test]
fn fetch_headers() -> Result<(), SourceError> {
    let xhr = Fetch::Xhr.request(BASE, "https://gundam.comikey.net/comic.public/1/episodes")?;
    for (name, value) in [
        ("Origin", BASE),
        ("Sec-Fetch-Mode", "cors"),
        ("Sec-Fetch-Site", "cross-site"),
    ] {
        assert!(xhr.headers.contains(&(name.into(), value.into())));
    }
    let image = Fetch::Image.request(BASE, "https://media.comikey.com/cover")?;
    assert!(
        image
            .headers
            .contains(&("Sec-Fetch-Site".into(), "same-site".into()))
    );
    Ok(())
}

#[test]
fn details_extract_token_and_related_series() -> Result<(), SourceError> {
    let response=Response{
        code:200,url:"https://br.comikey.com/comics/book/10/".into(),headers:vec![],
        body:br#"<script id="comic">{"link":"/comics/book/10/","name":"Book","format":2,"author":[],"artist":[],"tags":[],"description":"Story","excerpt":"Excerpt","full_cover":"/cover","update_status":0,"update_text":"Hiato"}</script>
        <script>GUNDAM.token = "abc+def";</script>
        <div class="similar-series"><li><a href="/comics/other/11/" title="Other"><img src="/img"></a></li><li><a title=" "></a></li></div>"#.to_vec()
    };
    let detail = parse::details(&response, SOURCES[4].base)?;
    assert_eq!(detail.token.as_deref(), Some("abc+def"));
    assert!(detail.webtoon);
    assert_eq!(detail.related.len(), 1);
    assert_eq!(
        detail
            .related
            .first()
            .expect("expected test fixture entry")
            .url,
        "/comics/other/11/"
    );
    assert_eq!(
        detail
            .related
            .first()
            .expect("expected test fixture entry")
            .thumbnail_url
            .as_deref(),
        Some("https://br.comikey.com/img")
    );
    Ok(())
}

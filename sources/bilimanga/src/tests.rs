use super::*;
use ext_common::api::Http;
use ext_common::webview_tape::{TapeWebView, WebViewTape};
use serde_json::{Value, json};
use std::collections::VecDeque;

const LINK: &str = "https://www.bilimanga.net/read/1/2.html";
const HTML: &str = r#"<div id="acontentz"><img class="imagecontent" data-src="a" id="old"><img class="imagecontent" data-src="b"></div>"#;

fn view(outcome: &Value) -> serde_json::Result<TapeWebView> {
    let html = r#"<html><head><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' data:"></head><body><div id="acontentz"><img class="imagecontent" data-src="a" id="ptest0"><img class="imagecontent" data-src="b" id="ptest1"></div></body></html>"#;
    let script = r#"Array.from(document.querySelectorAll('#acontentz img.imagecontent[id^="ptest"]'), (img) => img.dataset.src)"#;
    serde_json::from_value(json!({"sessions":[{"options":{"blockImages":true},"steps":[
    {"call":{"method":"loadHtml","baseUrl":LINK,"html":html},"outcome":{"Ok":null}},
    {"call":{"method":"evalJs","script":script},"outcome":outcome},
    {"call":{"method":"close"},"outcome":{"Ok":null}}
    ]}]}))
    .map(TapeWebView::new)
}

fn with_view(tape: &TapeWebView) -> BiliManga {
    let mut source = source(vec![]);
    source.webview = Arc::new(tape.clone());
    source
}

#[tokio::test]
async fn reader_order() {
    let tape = view(&json!({"Ok":r#"["b","a"]"#})).unwrap();
    let pages = reader::reader_order(&with_view(&tape), LINK, HTML, "ptest").await;
    tape.verify().unwrap();
    let pages = pages.unwrap();
    assert_eq!(pages.first().unwrap().image_url.as_deref(), Some("b"));
    assert_eq!(pages.get(1).unwrap().image_url.as_deref(), Some("a"));
    assert_eq!(pages.get(1).unwrap().index, 1);
}

#[tokio::test]
async fn closes_after_mismatch_or_failure() {
    for outcome in [
        json!({"Ok":"[]"}),
        json!({"Err":"script failed"}),
        json!({"Ok":"null"}),
    ] {
        let tape = view(&outcome).unwrap();
        let result = reader::reader_order(&with_view(&tape), LINK, HTML, "ptest").await;
        tape.verify().unwrap();
        assert_eq!(result.unwrap_err(), other(reader::FAILED));
    }
}

#[tokio::test]
async fn empty_reader_errors() {
    let tape = TapeWebView::new(WebViewTape::default());
    for (html, message) in [
        ("", "章節鏈接錯誤"),
        ("<div id=acontentz></div>", "漫畫可能已下架或需要足夠的權限"),
        (
            "<div id=acontentz>電腦端</div>",
            "不支持電腦端查看，請在高級設置中更換移動端UA標識",
        ),
    ] {
        assert_eq!(
            reader::reader_order(&with_view(&tape), LINK, html, "ptest")
                .await
                .unwrap_err(),
            other(message)
        );
    }
    tape.verify().unwrap();
}

struct Mock(Mutex<VecDeque<(String, Vec<u8>)>>);

#[async_trait]
impl Http for Mock {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let (url, body) = self
            .0
            .lock()
            .map_err(other)?
            .pop_front()
            .ok_or(SourceError::NotFound)?;
        assert_eq!(request.url, url);
        if request.method == "POST" {
            assert_eq!(
                request.body.as_deref(),
                Some(b"token=a%26b&search_code=1709".as_slice())
            );
        }
        Ok(Response {
            code: 200,
            url,
            headers: vec![],
            body,
        })
    }
}

fn source(responses: Vec<(String, Vec<u8>)>) -> BiliManga {
    BiliManga::new(
        Net::Host(Arc::new(Mock(Mutex::new(responses.into())))),
        Arc::new(TapeWebView::new(WebViewTape::default())),
    )
}

#[tokio::test]
async fn redirects_hidden_chapters() {
    for (fragment, n) in [("prev", 1), ("next", 3)] {
        let url = format!("{BASE}/read/1/{n}_2.html");
        let source = source(vec![
            (
                LINK.into(),
                b"url_previous:'1.html',url_next:'/read/1/3.html'".to_vec(),
            ),
            (url.clone(), HTML.as_bytes().to_vec()),
        ]);
        let response = source
            .chapter_document(&format!("/read/1/2.html#{fragment}"))
            .await
            .unwrap();
        assert_eq!(response.url, url);
    }
}

fn bitmap() -> image::ImageResult<Vec<u8>> {
    let mut image = image::RgbImage::from_pixel(52, 20, image::Rgb([255; 3]));
    for (i, digit) in (0_u8..).zip([1, 7, 0, 9]) {
        for delta in [1, 0] {
            let colour = image::Rgb([i * 40, delta * 100, 30]);
            for (y, row) in (4..).zip(
                captcha::DIGITS
                    .get(digit)
                    .ok_or_else(|| std::io::Error::other("missing test digit"))?,
            ) {
                for (x, b) in (2 + u32::from(i) * 12..).zip(row.bytes()) {
                    if b == b'#' {
                        image.put_pixel(x + u32::from(delta), y + u32::from(delta), colour);
                    }
                }
            }
        }
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

#[test]
fn solve_search_captcha() {
    assert_eq!(captcha::solve(&bitmap().unwrap()).unwrap(), "1709");
}

#[tokio::test]
async fn submits_captcha_and_hidden_fields() {
    let form=br#"<form action="/submit"><img src="/checkcode.php"><input type="hidden" name="token" value="a&amp;b"></form>"#;
    let list =
        br#"<a class="book-layout" href="/detail/1.html"><img alt="Book" data-src="/cover"></a>"#;
    let source = source(vec![
        (format!("{BASE}/search/love_1.html"), form.to_vec()),
        (format!("{BASE}/checkcode.php"), bitmap().unwrap()),
        (format!("{BASE}/submit"), list.to_vec()),
    ]);
    source
        .set_preference(2, PrefValue::Bool(true))
        .await
        .unwrap();
    let result = source.search(1, "love", &[]).await.unwrap();
    assert_eq!(
        result.mangas.first().unwrap().title.as_deref(),
        Some("Book")
    );
}

#[tokio::test]
async fn script_error_closes_reader() {
    let tape=TapeWebView::new(serde_json::from_value(json!({"sessions":[{"options":{"blockImages":true},"steps":[{"call":{"method":"close"},"outcome":{"Ok":null}}]}]})).unwrap());
    let html = format!("{HTML}<script src='/reader.js'></script>");
    let result = reader::reader_order(&with_view(&tape), LINK, &html, "ptest").await;
    tape.verify().unwrap();
    assert_eq!(result.unwrap_err(), other(reader::FAILED));
}

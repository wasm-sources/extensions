use crate::{BASE, BiliManga, HOST, Request, other, parse::css};
use ext_common::{
    Response,
    api::{OpenOptions, Page, SourceError, WebViewSession},
    webview::with_session,
};
use scraper::{Html, Node};
use url::Url;

pub(crate) const FAILED: &str = "頁面順序讀取失敗，請重試";
const BAD_LINK: &str = "章節鏈接錯誤";

impl BiliManga {
    pub(super) async fn chapter_document(&self, path: &str) -> Result<Response, SourceError> {
        let mut url = Url::parse(&format!("{BASE}{path}")).map_err(other)?;
        let marker = match url.fragment() {
            Some("prev") => "url_previous:'",
            Some("next") => "url_next:'",
            _ => return self.document(url.as_str()).await,
        };
        url.set_fragment(None);
        let response = self.document(url.as_str()).await?;
        let html = response.text();
        let path = html
            .split_once(marker)
            .and_then(|(_, s)| s.split_once('\''))
            .map(|(path, _)| path.replace('.', "_2."))
            .ok_or_else(|| other(BAD_LINK))?;
        let target = Url::parse(&response.url)
            .and_then(|u| u.join(&path))
            .map_err(|_error| other(BAD_LINK))?;
        self.document(target.as_str()).await
    }

    pub(super) async fn reader(&self, path: &str) -> Result<Vec<Page>, SourceError> {
        let response = self.chapter_document(path).await?;
        let prefix = format!("p{:x}", rand::random::<u64>());
        reader_order(self, &response.url, &response.text(), &prefix).await
    }
}

struct Reader {
    html: String,
    count: usize,
    scripts: Vec<(String, Url)>,
}

fn scripts(doc: &mut Html, base: &Url, prefix: &str) -> Result<Vec<(String, Url)>, SourceError> {
    let nodes: Vec<_> = doc.select(&css("script[src]")?).map(|el| el.id()).collect();
    let mut scripts = Vec::new();
    for id in nodes {
        let Some(mut node) = doc.tree.get_mut(id) else {
            continue;
        };
        if let Node::Element(el) = node.value()
            && let Some((_, src)) = el.attrs.iter_mut().find(|(key, _)| &*key.local == "src")
            && let Ok(url) = base.join(src)
            && matches!(url.scheme(), "https" | "http")
            && url.host_str() == Some(HOST)
            && url.path().strip_suffix(".js").is_some()
        {
            let marker = format!("__{prefix}_script_{}__", scripts.len());
            *src = marker.clone().into();
            scripts.push((marker, url));
        } else {
            node.detach();
        }
    }
    Ok(scripts)
}

fn stamp(html: &str, prefix: &str, base: &Url) -> Result<Reader, SourceError> {
    let mut doc = Html::parse_document(html);
    let ids: Vec<_> = doc.select(&css(".imagecontent")?).map(|e| e.id()).collect();
    if ids.is_empty() {
        return Err(other(match doc.select(&css("#acontentz")?).next() {
            Some(e) if e.text().collect::<String>().contains("電腦端") => {
                "不支持電腦端查看，請在高級設置中更換移動端UA標識"
            }
            Some(_) => "漫畫可能已下架或需要足夠的權限",
            None => BAD_LINK,
        }));
    }
    let template = Html::parse_fragment("<i id=''></i>");
    let name = template
        .select(&css("i")?)
        .next()
        .and_then(|e| e.value().attrs.first())
        .ok_or_else(|| other(FAILED))?
        .0
        .clone();
    for (index, &id) in ids.iter().enumerate() {
        if let Some(mut node) = doc.tree.get_mut(id)
            && let Node::Element(el) = node.value()
        {
            el.attrs.retain(|(key, _)| key != &name);
            el.attrs
                .push((name.clone(), format!("{prefix}{index}").into()));
        }
    }
    let scripts = scripts(&mut doc, base, prefix)?;
    let policy = r#"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' data:">"#;
    let mut output = doc.html();
    if let Some(start) = output
        .find("<head")
        .and_then(|i| output[i..].find('>').map(|n| i + n + 1))
    {
        output.insert_str(start, policy);
    }
    Ok(Reader {
        html: output,
        count: ids.len(),
        scripts,
    })
}

async fn render_html(
    session: &dyn WebViewSession,
    url: &str,
    source: &BiliManga,
    mut reader: Reader,
) -> Result<(), SourceError> {
    for (marker, script) in reader.scripts {
        if matches!(source.net, ext_common::Net::Host(_)) && !script.path().starts_with("/files/") {
            source.site.wait(10, 10);
        }
        let request = Request::get(script)
            .header("Cookie", "night=1")
            .header("Referer", url)
            .header("Sec-Fetch-Dest", "script")
            .header("Sec-Fetch-Mode", "no-cors")
            .header("Sec-Fetch-Site", "same-origin");
        let response = source.net.send(request).await?.success()?;
        let encoded = url::form_urlencoded::byte_serialize(&response.body)
            .collect::<String>()
            .replace('+', "%20");
        reader.html = reader.html.replace(
            &marker,
            &format!("data:text/javascript;charset=utf-8,{encoded}"),
        );
    }
    session.load_html(url, &reader.html).await
}

async fn eval_json(session: &dyn WebViewSession, prefix: &str) -> Result<Vec<String>, SourceError> {
    let script = format!(
        r#"Array.from(document.querySelectorAll('#acontentz img.imagecontent[id^="{prefix}"]'), (img) => img.dataset.src)"#
    );
    let raw = session.eval_js(&script).await?;
    serde_json::from_str(&raw).map_err(other)
}

pub(crate) async fn reader_order(
    source: &BiliManga,
    url: &str,
    html: &str,
    prefix: &str,
) -> Result<Vec<Page>, SourceError> {
    let rendered = stamp(html, prefix, &Url::parse(url).map_err(other)?)?;
    let count = rendered.count;
    let urls = with_session(
        source.webview.as_ref(),
        OpenOptions::default().block_images(true),
        |session| async move {
            render_html(session.as_ref(), url, source, rendered).await?;
            eval_json(session.as_ref(), prefix).await
        },
    )
    .await
    .map_err(|_error| other(FAILED))?;
    if urls.len() != count {
        return Err(other(FAILED));
    }
    Ok((0..)
        .zip(urls)
        .map(|(index, image)| Page {
            index,
            url: String::new(),
            image_url: Some(image),
            music_key: None,
        })
        .collect())
}

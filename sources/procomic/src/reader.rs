use crate::{BASE, COOKIE, MIRROR, ProComic, chapter_url, error};
use ext_common::{
    Request,
    api::{Fetched, OpenOptions, Page, SChapter, SourceError, WaitUntil, WebViewSession},
    webview::with_session,
};
use image::{
    GenericImageView, Pixel, Rgb, RgbImage, codecs::jpeg::JpegEncoder, imageops::FilterType,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::{OnceLock, atomic::Ordering};
use url::Url;

const TIMEOUT: u32 = 120_000;
const PREFIX: &str = "http://procomic.pieces/#";
const SLOT: &str = r"index=>{
if (/\b5\d\d:/.test(document.title)) return {error:true};
const row=document.querySelector('[data-reader-image-row]');
if (!row) return null;
const list=row.parentElement;
const status=[...list.children].find(c=>!c.querySelector('img') && c.textContent.trim());
const fetched=performance.getEntriesByType('resource').some(e=>e.name.includes('/chapter-deferred-media/') && e.responseEnd>0);
if (!fetched) {
    if(status) status.scrollIntoView({block:'center'});
    return null;
}
if(status) return status.querySelector('button') ? {error:true} : null;
const slot=list.children[index];
if(!slot) return null;
const images=[...slot.querySelectorAll('img')].filter(i=>!i.hasAttribute('srcset') &&
    /\.procomic\.im\/(i\/|chapters\/|api\/cdn-image\?)/.test(i.src) &&
    i.checkVisibility({visibilityProperty:true,opacityProperty:true}));
if(!images.length || images.some(i=>!i.complete)){
    slot.scrollIntoView({block:'center'});
    return null;
}
const pieces=images.filter(i=>i.style.left).map(i=>({url:i.src,left:parseFloat(i.style.left)/100,
    top:parseFloat(i.style.top)/100,width:parseFloat(i.style.width)/100,height:parseFloat(i.style.height)/100}));
const info={count:list.children.length,origin:location.origin};
return pieces.length ? {...info,pieces} : {...info,url:images[0].src};
}";

pub(super) fn script(index: usize) -> String {
    format!("({SLOT})({index})")
}

#[derive(Deserialize, Serialize)]
struct Piece {
    url: String,
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}
#[derive(Deserialize)]
struct Slot {
    count: usize,
    origin: String,
    url: Option<String>,
    pieces: Option<Vec<Piece>>,
}

fn validate(url: &str) -> Result<(), SourceError> {
    static PATH: OnceLock<Result<Regex, regex::Error>> = OnceLock::new();
    let paths = PATH
        .get_or_init(|| Regex::new(r"^/(i/|chapters/|api/cdn-image$)"))
        .as_ref()
        .map_err(|e| error(e.to_string()))?;
    let u = Url::parse(url).map_err(|e| error(e.to_string()))?;
    if u.scheme() == "https"
        && u.host_str().is_some_and(|h| h.ends_with(".procomic.im"))
        && paths.is_match(u.path())
    {
        Ok(())
    } else {
        Err(error("Unexpected page image"))
    }
}
fn check_pieces(pieces: &[Piece]) -> Result<(), SourceError> {
    if pieces.is_empty() {
        return Err(error("Empty page"));
    }
    for p in pieces {
        validate(&p.url)?;
        if !(p.left >= 0.0
            && p.top >= 0.0
            && p.width > 0.0
            && p.height > 0.0
            && p.left + p.width <= 1.000_01
            && p.top + p.height <= 1.000_01)
        {
            return Err(error("Invalid piece bounds"));
        }
    }
    Ok(())
}
impl Slot {
    fn descriptor(self) -> Result<String, SourceError> {
        if let Some(url) = self.url {
            validate(&url)?;
            return Ok(url);
        }
        let pieces = self.pieces.ok_or_else(|| error("Missing page images"))?;
        check_pieces(&pieces)?;
        let json = serde_json::to_string(&pieces).map_err(|e| error(e.to_string()))?;
        let mut url = Url::parse(PREFIX).map_err(|e| error(e.to_string()))?;
        url.set_fragment(Some(
            &url::form_urlencoded::byte_serialize(json.as_bytes()).collect::<String>(),
        ));
        Ok(url.into())
    }
}

async fn read(
    session: &dyn WebViewSession,
    base: &str,
    chapter: &SChapter,
) -> Result<Option<Vec<Page>>, SourceError> {
    let url = chapter_url(base, chapter).ok_or(SourceError::NotFound)?;
    let headers = [("Cookie".into(), COOKIE.into())];
    for attempt in 0..=2 {
        session.goto(&url, &headers, WaitUntil::Load).await?;
        let current =
            Url::parse(&session.current_url().await?).map_err(|e| error(e.to_string()))?;
        let origin = current.origin().ascii_serialization();
        if !matches!(origin.as_str(), BASE | MIRROR) {
            return Err(error("Unexpected reader origin"));
        }
        if !current.path().split('/').any(|s| s == "chapter") {
            return Ok(None);
        }
        let mut pages = Vec::new();
        loop {
            let raw = session.wait_for_js(&script(pages.len()), TIMEOUT).await?;
            let value: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| error(e.to_string()))?;
            if value.get("error").is_some() {
                if attempt == 2 {
                    return Err(error("The site is not responding, try again later"));
                }
                break;
            }
            let slot: Slot = serde_json::from_value(value).map_err(|e| error(e.to_string()))?;
            if slot.origin != origin || slot.count <= pages.len() {
                return Err(error("Unexpected reader page"));
            }
            let count = slot.count;
            pages.push(Page {
                index: i32::try_from(pages.len()).map_err(|e| error(e.to_string()))?,
                url: origin.clone(),
                image_url: Some(slot.descriptor()?),
                music_key: None,
            });
            if pages.len() == count {
                return Ok(Some(pages));
            }
        }
    }
    Err(SourceError::NotFound)
}

impl ProComic {
    pub(super) async fn pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        with_session(
            self.view.as_ref(),
            OpenOptions::default().timeout_ms(TIMEOUT),
            |session| async move {
                let first = self.base();
                for base in [first, if first == BASE { MIRROR } else { BASE }] {
                    if let Some(pages) = read(session.as_ref(), base, chapter).await? {
                        self.mirror.store(
                            pages.first().is_some_and(|p| p.url == MIRROR),
                            Ordering::Relaxed,
                        );
                        return Ok(pages);
                    }
                }
                Err(error(
                    "The site did not open the chapter, open it in WebView",
                ))
            },
        )
        .await
    }
    pub(super) async fn image(&self, url: &str, origin: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(
                Request::get(url)
                    .header("Referer", format!("{origin}/"))
                    .header("Sec-Fetch-Dest", "image")
                    .header("Sec-Fetch-Mode", "no-cors"),
            )
            .await?
            .success()?
            .into_fetched())
    }
    pub(super) async fn download(&self, page: &Page) -> Result<Fetched, SourceError> {
        let origin = page.url.as_str();
        if !matches!(origin, BASE | MIRROR) {
            return Err(error("Unexpected reader origin"));
        }
        let image = page.image_url.as_deref().ok_or(SourceError::NotFound)?;
        if let Some(encoded) = image.strip_prefix(PREFIX) {
            let (json, _) = url::form_urlencoded::parse(encoded.as_bytes())
                .next()
                .ok_or(SourceError::NotFound)?;
            let pieces: Vec<Piece> =
                serde_json::from_str(&json).map_err(|e| error(e.to_string()))?;
            check_pieces(&pieces)?;
            self.stitch(pieces, origin).await
        } else {
            validate(image)?;
            self.image(image, origin).await
        }
    }
    async fn stitch(&self, pieces: Vec<Piece>, origin: &str) -> Result<Fetched, SourceError> {
        let mut canvas = None;
        for p in pieces {
            let data = self.image(&p.url, origin).await?;
            let tile = image::load_from_memory(&data.body).map_err(|e| error(e.to_string()))?;
            let canvas = if let Some(c) = &mut canvas {
                c
            } else {
                let w = rounded(f64::from(tile.width()) / p.width)?;
                let h = rounded(f64::from(tile.height()) / p.height)?;
                if w.saturating_mul(h) > 64_000_000 {
                    return Err(error("Page too large"));
                }
                canvas.insert(RgbImage::from_pixel(w, h, Rgb([255; 3])))
            };
            let (w, h) = (f64::from(canvas.width()), f64::from(canvas.height()));
            let (x, y) = (rounded(p.left * w)?, rounded(p.top * h)?);
            let right = rounded((p.left + p.width) * w)?.min(canvas.width());
            let bottom = rounded((p.top + p.height) * h)?.min(canvas.height());
            if right <= x || bottom <= y {
                return Err(error("Empty piece"));
            }
            let tile = tile.resize_exact(right - x, bottom - y, FilterType::Nearest);
            for (dx, dy, pixel) in tile.pixels() {
                let dest = canvas.get_pixel_mut(x + dx, y + dy);
                let mut rgba = dest.to_rgba();
                rgba.blend(&pixel);
                *dest = rgba.to_rgb();
            }
        }
        let mut body = Vec::new();
        JpegEncoder::new_with_quality(&mut body, 95)
            .encode_image(&canvas.ok_or(SourceError::NotFound)?)
            .map_err(|e| error(e.to_string()))?;
        Ok(Fetched {
            content_type: "image/jpeg".into(),
            body,
        })
    }
}

fn rounded(n: f64) -> Result<u32, SourceError> {
    n.round()
        .to_string()
        .parse::<u32>()
        .map_err(|e| error(e.to_string()))
}

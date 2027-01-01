use std::future::Future;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use ext_common::api::SourceError;
use regex::Regex;
use scraper::{Html, Selector};
use tokio::sync::Mutex;
use url::Url;

use crate::apicore_key::read_apicore_key;
use crate::site_key::SiteKey;

const KEY_ERROR: &str = "Couldn't read the site's key, try again later";
const READ_RETRY: Duration = Duration::from_secs(60);

static APICORE_IMPORT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\./(apicore-[\w-]+\.js)").ok());
static SECURE_IMPORT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\./(secure-[\w-]+\.js)").ok());
static BUILD_ID_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^main-([a-z0-9]+)-").ok());

struct CachedKey {
    site_key: SiteKey,
    build: String,
}

#[derive(Default)]
struct State {
    cached: Option<CachedKey>,
    retry_at: Option<Instant>,
    reread_for: Option<String>,
}

pub(crate) struct SiteKeys {
    state: Mutex<State>,
}

impl SiteKeys {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
        }
    }

    pub(crate) async fn current<F, Fut>(
        &self,
        base_url: &str,
        fetch_text: F,
    ) -> Result<SiteKey, SourceError>
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<String, SourceError>>,
    {
        let mut state = self.state.lock().await;
        if let Some(cached) = &state.cached {
            return Ok(cached.site_key.clone());
        }
        if state
            .retry_at
            .is_some_and(|retry_at| Instant::now() < retry_at)
        {
            return Err(SourceError::Other(KEY_ERROR.to_owned()));
        }
        let Some(key) = extract(base_url, &fetch_text).await? else {
            state.retry_at = Some(Instant::now() + READ_RETRY);
            return Err(SourceError::Other(KEY_ERROR.to_owned()));
        };
        let site_key = key.site_key.clone();
        state.cached = Some(key);
        drop(state);
        Ok(site_key)
    }

    pub(crate) async fn on_key_retired(&self) {
        self.state.lock().await.cached = None;
    }

    pub(crate) async fn note_build(&self, build_id: Option<&str>) {
        let Some(build_id) = build_id else {
            return;
        };
        let mut state = self.state.lock().await;
        let Some(ours) = state.cached.as_ref().map(|c| c.build.as_str()) else {
            return;
        };
        if state.reread_for.as_deref() != Some(build_id) && is_newer_build(build_id, ours) {
            state.reread_for = Some(build_id.to_owned());
            state.cached = None;
        }
    }
}

async fn extract<F, Fut>(base_url: &str, fetch_text: &F) -> Result<Option<CachedKey>, SourceError>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<String, SourceError>>,
{
    let home_url = Url::parse(base_url).map_err(|error| SourceError::Other(error.to_string()))?;
    let home_html = fetch_text(home_url.to_string()).await?;
    let Some(main_url) = extract_main_script_url(&home_html, &home_url) else {
        return Ok(None);
    };
    let Some(last_segment) = main_url.path_segments().and_then(Iterator::last) else {
        return Ok(None);
    };
    let Some(build) = BUILD_ID_RE
        .as_ref()
        .and_then(|re| re.captures(last_segment))
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
    else {
        return Ok(None);
    };
    let main_js = fetch_text(main_url.to_string()).await?;
    let Some(apicore_name) = APICORE_IMPORT_RE
        .as_ref()
        .and_then(|re| re.captures(&main_js))
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
    else {
        return Ok(None);
    };
    let Ok(apicore_url) = main_url.join(&apicore_name) else {
        return Ok(None);
    };
    let apicore_js = fetch_text(apicore_url.to_string()).await?;
    if let Some(site_key) = read_apicore_key(&apicore_js, true) {
        return Ok(Some(CachedKey { site_key, build }));
    }
    let Some(secure_name) = SECURE_IMPORT_RE
        .as_ref()
        .and_then(|re| re.captures(&main_js))
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
    else {
        return Ok(None);
    };
    let Ok(secure_url) = main_url.join(&secure_name) else {
        return Ok(None);
    };
    let Some(site_key) = read_apicore_key(&fetch_text(secure_url.to_string()).await?, false) else {
        return Ok(None);
    };
    Ok(Some(CachedKey { site_key, build }))
}

fn extract_main_script_url(html: &str, home_url: &Url) -> Option<Url> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse("script[src*='/dist/main-']").ok()?;
    let src = doc.select(&selector).next()?.value().attr("src")?;
    home_url.join(src).ok()
}

fn is_newer_build(theirs: &str, ours: &str) -> bool {
    let Ok(their_num) = u64::from_str_radix(theirs, 36) else {
        return false;
    };
    let Ok(our_num) = u64::from_str_radix(ours, 36) else {
        return false;
    };
    their_num > our_num
}

use std::sync::LazyLock;

use regex::Regex;
use rquickjs::{Context, Runtime};

use crate::site_key::SiteKey;

const PRELUDE: &str = include_str!("../js/dist/prelude.js");
const FIND_KEY: &str = include_str!("../js/dist/find-key.js");

static IMPORT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"import\{n as ([\w$]+),r as ([\w$]+),t as ([\w$]+)\}from"[^"]*";?"#).ok()
});
static EXPORT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"export\{[^}]*\};?").ok());

#[must_use]
pub(crate) fn read_apicore_key(source: &str, legacy: bool) -> Option<SiteKey> {
    let rewritten = IMPORT_RE.as_ref()?.replace_all(
        source,
        "const $1=globalThis.__n,$2=globalThis.__r,$3=globalThis.__t;",
    );
    let script = EXPORT_RE.as_ref()?.replace_all(&rewritten, "");

    let runtime = Runtime::new().ok()?;
    let context = Context::full(&runtime).ok()?;
    let raw: String = context.with(|ctx| {
        ctx.eval::<(), _>(PRELUDE).ok()?;
        let _evaluation = ctx.eval::<(), _>(script.as_ref());
        ctx.eval::<(), _>(FIND_KEY).ok()?;
        ctx.globals().get::<_, Option<String>>("__comixKey").ok()?
    })?;

    let mut parts = raw.split(',');
    let kid = parts.next()?.to_owned();
    let material: Option<Vec<u8>> = parts.map(|part| part.parse::<u8>().ok()).collect();
    SiteKey::of(kid, &material?, legacy)
}

use ext_common::api::SourceError;
use rquickjs::{Context, Runtime};

const BROWSER_STUBS: &str = r"
var window = this;
var document = new Proxy(function () {}, {
    get: function () { return document; },
    apply: function () { return document; },
});
";

const DECODE: &str = r"
raw = raw.split('');
nonce = nonce.match(/\d+[a-zA-Z]+/g);
var len = nonce.length;
while (len--) {
    var offset = parseInt(nonce[len]) & 255;
    var noise = nonce[len].replace(/\d+/g, '');
    raw.splice(offset, noise.length);
}
raw.join('');
";

fn after_last<'a>(text: &'a str, needle: &str) -> &'a str {
    match text.rfind(needle) {
        Some(index) => &text[index + needle.len()..],
        None => text,
    }
}

fn before<'a>(text: &'a str, needle: &str) -> &'a str {
    match text.find(needle) {
        Some(index) => &text[..index],
        None => text,
    }
}

fn strip_quoted(text: &str) -> &str {
    let text = text.strip_prefix('\'').unwrap_or(text);
    let text = text.strip_suffix("',").unwrap_or(text);
    text.strip_suffix('\'').unwrap_or(text)
}

pub(crate) fn decode_data(html: &str) -> Result<String, SourceError> {
    let nonce = before(after_last(after_last(html, "window["), "] = "), "</script>").trim();
    let raw = strip_quoted(before(after_last(html, "var DATA ="), "PRELOAD_NUM").trim());
    if nonce.is_empty() || raw.is_empty() {
        return Err(SourceError::Other("missing chapter data".to_owned()));
    }
    let script = format!("{BROWSER_STUBS} var raw = \"{raw}\"; var nonce = {nonce}{DECODE}");
    let runtime =
        Runtime::new().map_err(|error| SourceError::Other(format!("js runtime: {error}")))?;
    let context = Context::full(&runtime)
        .map_err(|error| SourceError::Other(format!("js context: {error}")))?;
    context.with(|context| {
        context
            .eval::<String, _>(script)
            .map_err(|error| SourceError::Other(format!("js decode: {error}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_quoted_data_wrapper() {
        assert_eq!(strip_quoted("'abc',"), "abc");
        assert_eq!(strip_quoted("abc"), "abc");
    }

    #[test]
    fn finds_the_last_window_assignment() {
        let html = "window[\"x\"] = 1; window[\"no\"+\"nce\"] = \"a\" + \"b\";</script>";
        assert_eq!(
            before(after_last(after_last(html, "window["), "] = "), "</script>").trim(),
            "\"a\" + \"b\";"
        );
    }

    #[test]
    fn evaluates_the_nonce_expression() {
        let html = format!(
            "x window[\"no\"+\"nce\"] = \"d\" + (+eval(\"4 * 1 / 4\")).toString() + \"a\";</script> var DATA = '{data}', PRELOAD_NUM = 2",
            data = "YWJj"
        );
        let decoded = decode_data(&html);
        assert_eq!(decoded.ok().as_deref(), Some("YJj"));
    }
}

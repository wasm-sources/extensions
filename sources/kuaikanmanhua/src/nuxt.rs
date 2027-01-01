use rquickjs::{Context, Runtime};
use scraper::{Html, Selector};

pub(crate) fn evaluate(html: &str) -> Option<String> {
    let definition = nuxt_definition(html)?;
    let runtime = Runtime::new().ok()?;
    let context = Context::full(&runtime).ok()?;
    context.with(|ctx| {
        ctx.eval::<(), _>("var window = {};").ok()?;
        ctx.eval::<(), _>(definition.as_str()).ok()?;
        ctx.eval::<String, _>("JSON.stringify(window.__NUXT__)")
            .ok()
    })
}

fn nuxt_definition(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse("script").ok()?;
    doc.select(&selector)
        .map(|script| script.text().collect::<String>())
        .find(|data| data.to_lowercase().contains("__nuxt__"))
        .filter(|data| !data.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_a_parameterized_nuxt_payload() {
        let html = r#"<html><body><script>window.__NUXT__=(function(a,b){return {layout:"default",data:[{id:a,title:b}]}})(766,"怦然心动");</script></body></html>"#;
        let json = evaluate(html).expect("payload");
        assert_eq!(
            json,
            r#"{"layout":"default","data":[{"id":766,"title":"怦然心动"}]}"#
        );
    }

    #[test]
    fn missing_script_is_rejected() {
        assert!(evaluate("<html></html>").is_none());
    }
}

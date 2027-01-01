use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

pub(crate) fn select_jsoup<'a>(
    root: ElementRef<'a>,
    selector: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let mut out = Vec::new();
    for part in split_top_level(selector, ',') {
        out.extend(select_part(root, part.trim())?);
    }
    Ok(out)
}

fn select_part<'a>(root: ElementRef<'a>, part: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let (head, tail) = split_descendant(part);
    let (base, has, not_has) = decompose(head);
    let base_sel = parse_selector(base.trim())?;
    let has_sels = has
        .iter()
        .map(|inner| parse_selector(inner.trim()))
        .collect::<Result<Vec<_>, _>>()?;
    let not_has_sels = not_has
        .iter()
        .map(|inner| parse_selector(inner.trim()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    for el in select_self_and_descendants(root, &base_sel) {
        if !has_sels.iter().all(|sel| el.select(sel).next().is_some()) {
            continue;
        }
        if not_has_sels
            .iter()
            .any(|sel| el.select(sel).next().is_some())
        {
            continue;
        }
        match tail {
            Some(tail) => {
                let tail_sel = parse_selector(tail.trim())?;
                out.extend(el.select(&tail_sel));
            }
            None => out.push(el),
        }
    }
    Ok(out)
}

fn select_self_and_descendants<'a>(root: ElementRef<'a>, sel: &Selector) -> Vec<ElementRef<'a>> {
    let mut out = Vec::new();
    if sel.matches(&root) {
        out.push(root);
    }
    out.extend(root.select(sel));
    out
}

fn decompose(compound: &str) -> (String, Vec<String>, Vec<String>) {
    let mut base = compound.to_owned();
    let mut has = Vec::new();
    let mut not_has = Vec::new();
    while let Some((start, end, outer)) = find_call(&base, ":not(") {
        let inner = find_call(&outer, ":has(")
            .filter(|(open, close, _)| *open == 0 && *close == outer.len());
        let Some((_, _, inner)) = inner else {
            break;
        };
        not_has.push(inner);
        base.replace_range(start..end, "");
    }
    while let Some((start, end, inner)) = find_call(&base, ":has(") {
        has.push(inner);
        base.replace_range(start..end, "");
    }
    (quote_attribute_values(&base), has, not_has)
}

fn find_call(text: &str, marker: &str) -> Option<(usize, usize, String)> {
    let start = text.find(marker)?;
    let open = start + marker.len() - 1;
    let mut depth = 0usize;
    for (idx, ch) in text[open..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let inner_start = open + 1;
                    let inner_end = open + idx;
                    return Some((
                        start,
                        open + idx + 1,
                        text[inner_start..inner_end].to_owned(),
                    ));
                }
            }
            _ => {}
        }
    }
    None
}

fn split_descendant(part: &str) -> (&str, Option<&str>) {
    let mut depth = 0usize;
    let mut split = None;
    for (idx, ch) in part.char_indices() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            ' ' if depth == 0 => split = Some(idx),
            _ => {}
        }
    }
    match split {
        Some(idx) => (&part[..idx], Some(&part[idx + 1..])),
        None => (part, None),
    }
}

fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut depth = 0usize;
    let mut parts = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            _ if ch == separator && depth == 0 => {
                parts.push(&text[start..idx]);
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

fn quote_attribute_values(css: &str) -> String {
    let mut out = String::new();
    let mut rest = css;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..=open]);
        rest = &rest[open + 1..];
        let Some(close) = rest.find(']') else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&quote_value(&rest[..close]));
        out.push(']');
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

fn quote_value(attr: &str) -> String {
    for op in ["*=", "^=", "$=", "~=", "|=", "="] {
        if let Some(pos) = attr.find(op) {
            let name = attr[..pos].trim();
            let value = attr[pos + op.len()..].trim();
            if value.starts_with('"') || value.starts_with('\'') {
                return format!("{name}{op}{value}");
            }
            return format!("{name}{op}\"{value}\"");
        }
    }
    attr.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(html: &str) -> Html {
        Html::parse_document(html)
    }

    #[test]
    fn select_jsoup_matches_has_and_not_has() -> Result<(), SourceError> {
        let html = doc(
            "<div class=\"gallery\">
               <a class=\"c-tile\" href=\"/a\"><img src=\"/a.jpg\"></a>
               <a class=\"c-tile\" href=\"/b\"><img src=\"/b.jpg\"><span class=\"members-only\"></span></a>
               <a class=\"c-tile\"><div></div></a>
             </div>",
        );
        let hits = select_jsoup(
            html.root_element(),
            "a.c-tile:has(img):not(:has(.members-only))",
        )?;
        assert_eq!(hits.len(), 1);
        assert_eq!(
            hits.first()
                .expect("expected test fixture entry")
                .attr("href"),
            Some("/a")
        );
        Ok(())
    }

    #[test]
    fn select_jsoup_quotes_unquoted_attribute_values() -> Result<(), SourceError> {
        let html = doc("<a class=\"c-tile\" href=\"/porn/album/x\"><img src=\"/x.jpg\"></a>");
        let hits = select_jsoup(
            html.root_element(),
            "a.c-tile:has(img)[href*=/porn/album/] img",
        )?;
        assert_eq!(hits.len(), 1);
        assert_eq!(
            abs_url(
                &Url::parse("https://example.com/")
                    .map_err(|error| SourceError::Other(error.to_string()))?,
                *hits.first().expect("expected test fixture entry"),
                "src"
            ),
            "https://example.com/x.jpg"
        );
        Ok(())
    }

    #[test]
    fn select_jsoup_handles_plain_selectors() -> Result<(), SourceError> {
        let html =
            doc("<div class=\"top-menu-breadcrumb\"><ul><li>Home</li><li>Author</li></ul></div>");
        let hits = select_jsoup(
            html.root_element(),
            "div.top-menu-breadcrumb li:nth-child(2)",
        )?;
        assert_eq!(hits.len(), 1);
        assert_eq!(
            jsoup_text(*hits.first().expect("expected test fixture entry")),
            "Author"
        );
        Ok(())
    }
}

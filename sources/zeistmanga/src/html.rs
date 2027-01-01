use std::collections::HashSet;

use ext_common::api::SourceError;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn regex(pattern: &str) -> Result<Regex, SourceError> {
    Regex::new(pattern)
        .map_err(|error| SourceError::Other(format!("invalid regex {pattern}: {error}")))
}

pub(crate) fn required<T>(value: Option<T>, what: &str) -> Result<T, SourceError> {
    value.ok_or_else(|| SourceError::Other(format!("missing {what}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn elements_text<'a>(elements: impl IntoIterator<Item = ElementRef<'a>>) -> String {
    elements
        .into_iter()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn raw_text(el: ElementRef<'_>) -> String {
    el.text().collect()
}

pub(crate) fn has_class(el: ElementRef<'_>, name: &str) -> bool {
    el.value()
        .classes()
        .any(|class| class.eq_ignore_ascii_case(name))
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

pub(crate) fn first<'a>(
    root: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(select(root, css)?.into_iter().next())
}

pub(crate) fn select<'a>(
    root: ElementRef<'a>,
    css: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    select_within(root, css, true)
}

fn select_within<'a>(
    root: ElementRef<'a>,
    css: &str,
    include_self: bool,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    if !has_jsoup_pseudo(css) {
        let sel = parse_selector(css)?;
        let mut out = Vec::new();
        if include_self && sel.matches(&root) {
            out.push(root);
        }
        out.extend(root.select(&sel));
        return Ok(out);
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for branch in split_top_level(css, ',') {
        let branch = branch.trim();
        if branch.is_empty() {
            continue;
        }
        for el in eval_branch(root, branch, include_self)? {
            if seen.insert(el.id()) {
                out.push(el);
            }
        }
    }
    Ok(out)
}

fn has_jsoup_pseudo(css: &str) -> bool {
    [
        ":contains(",
        ":containsOwn(",
        ":containsData(",
        ":matchesOwn(",
        ":has(",
    ]
    .iter()
    .any(|needle| css.contains(needle))
}

#[derive(Clone, Copy)]
enum Combinator {
    Descendant,
    Child,
    AdjacentSibling,
    GeneralSibling,
}

fn eval_branch<'a>(
    root: ElementRef<'a>,
    branch: &str,
    include_self: bool,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    if !has_jsoup_pseudo(branch) {
        let sel = parse_selector(branch)?;
        let mut out = Vec::new();
        if include_self && sel.matches(&root) {
            out.push(root);
        }
        out.extend(root.select(&sel));
        return Ok(out);
    }
    let steps = split_combinators(branch);
    let mut current: Vec<ElementRef<'a>> = Vec::new();
    for (index, (combinator, raw_compound)) in steps.into_iter().enumerate() {
        let compound = parse_compound(raw_compound)?;
        let candidates: Vec<ElementRef<'a>> = if index == 0 {
            let mut list = Vec::new();
            if include_self {
                list.push(root);
            }
            list.extend(root.descendants().filter_map(ElementRef::wrap));
            list
        } else {
            next_candidates(&current, combinator.unwrap_or(Combinator::Descendant))
        };
        let mut seen = HashSet::new();
        let mut matched = Vec::new();
        for el in candidates {
            if seen.insert(el.id()) && matches_compound(el, &compound)? {
                matched.push(el);
            }
        }
        current = matched;
    }
    Ok(current)
}

fn next_candidates<'a>(current: &[ElementRef<'a>], combinator: Combinator) -> Vec<ElementRef<'a>> {
    let mut out = Vec::new();
    for &el in current {
        match combinator {
            Combinator::Descendant => {
                out.extend(el.descendants().skip(1).filter_map(ElementRef::wrap));
            }
            Combinator::Child => {
                out.extend(el.children().filter_map(ElementRef::wrap));
            }
            Combinator::AdjacentSibling => {
                if let Some(sibling) = el.next_siblings().find_map(ElementRef::wrap) {
                    out.push(sibling);
                }
            }
            Combinator::GeneralSibling => {
                out.extend(el.next_siblings().filter_map(ElementRef::wrap));
            }
        }
    }
    out
}

enum Pseudo {
    Contains(String),
    ContainsOwn(String),
    ContainsData(String),
    MatchesOwn(Regex),
    Has(String),
}

struct Compound {
    base: Option<Selector>,
    pseudos: Vec<Pseudo>,
}

fn parse_compound(raw: &str) -> Result<Compound, SourceError> {
    let mut base = String::new();
    let mut pseudos = Vec::new();
    let mut rest = raw.trim();
    while !rest.is_empty() {
        if let Some((prefix, kind, arg, tail)) = take_jsoup_pseudo(rest) {
            base.push_str(prefix);
            let unquoted = strip_quotes(arg.trim());
            let pseudo = match kind {
                "contains" => Pseudo::Contains(unquoted.to_lowercase()),
                "containsOwn" => Pseudo::ContainsOwn(unquoted.to_lowercase()),
                "containsData" => Pseudo::ContainsData(unquoted.to_lowercase()),
                "matchesOwn" => Pseudo::MatchesOwn(regex(unquoted)?),
                "has" => Pseudo::Has(unquoted.to_owned()),
                _ => {
                    return Err(SourceError::Other(format!(
                        "unsupported pseudo selector :{kind}"
                    )));
                }
            };
            pseudos.push(pseudo);
            rest = tail;
        } else {
            base.push_str(rest);
            break;
        }
    }
    let base = (!base.trim().is_empty())
        .then(|| parse_selector(base.trim()))
        .transpose()?;
    Ok(Compound { base, pseudos })
}

fn matches_compound(el: ElementRef<'_>, compound: &Compound) -> Result<bool, SourceError> {
    if let Some(base) = &compound.base
        && !base.matches(&el)
    {
        return Ok(false);
    }
    for pseudo in &compound.pseudos {
        let matched = match pseudo {
            Pseudo::Contains(needle) => jsoup_text(el).to_lowercase().contains(needle),
            Pseudo::ContainsOwn(needle) => own_text(el).to_lowercase().contains(needle),
            Pseudo::ContainsData(needle) => raw_text(el).to_lowercase().contains(needle),
            Pseudo::MatchesOwn(re) => re.is_match(&own_text(el)),
            Pseudo::Has(sub) => !select_within(el, sub, false)?.is_empty(),
        };
        if !matched {
            return Ok(false);
        }
    }
    Ok(true)
}

fn strip_quotes(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(value)
}

fn take_jsoup_pseudo(input: &str) -> Option<(&str, &'static str, &str, &str)> {
    let kinds = [
        ("containsOwn", ":containsOwn("),
        ("containsData", ":containsData("),
        ("contains", ":contains("),
        ("matchesOwn", ":matchesOwn("),
        ("has", ":has("),
    ];
    let mut best: Option<(usize, &'static str, usize)> = None;
    for (kind, marker) in kinds {
        if let Some(pos) = input.find(marker)
            && best.is_none_or(|(best_pos, _, _)| pos < best_pos)
        {
            best = Some((pos, kind, marker.len()));
        }
    }
    let (pos, kind, marker_len) = best?;
    let arg_start = pos + marker_len;
    let mut depth = 1usize;
    let mut end = None;
    for (offset, ch) in input[arg_start..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(arg_start + offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end?;
    Some((
        &input[..pos],
        kind,
        &input[arg_start..end],
        &input[end + 1..],
    ))
}

fn split_top_level(input: &str, delimiter: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut parens = 0usize;
    let mut brackets = 0usize;
    for (index, ch) in input.char_indices() {
        match ch {
            '(' => parens += 1,
            ')' => parens = parens.saturating_sub(1),
            '[' => brackets += 1,
            ']' => brackets = brackets.saturating_sub(1),
            c if c == delimiter && parens == 0 && brackets == 0 => {
                parts.push(&input[start..index]);
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&input[start..]);
    parts
}

fn split_combinators(input: &str) -> Vec<(Option<Combinator>, &str)> {
    let mut steps = Vec::new();
    let mut parens = 0usize;
    let mut brackets = 0usize;
    let mut start = 0;
    let mut next_comb: Option<Combinator> = None;
    let bytes = input.as_bytes();
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        match byte {
            b'(' => parens += 1,
            b')' => parens = parens.saturating_sub(1),
            b'[' => brackets += 1,
            b']' => brackets = brackets.saturating_sub(1),
            b'>' | b'+' | b'~' | b' ' | b'\t' if parens == 0 && brackets == 0 => {
                let token = input[start..i].trim();
                if !token.is_empty() {
                    steps.push((next_comb, token));
                }
                let mut comb = Combinator::Descendant;
                while let Some(&byte) = bytes.get(i) {
                    match byte {
                        b'>' => comb = Combinator::Child,
                        b'+' => comb = Combinator::AdjacentSibling,
                        b'~' => comb = Combinator::GeneralSibling,
                        b' ' | b'\t' => {}
                        _ => break,
                    }
                    i += 1;
                }
                next_comb = Some(comb);
                start = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    let tail = input[start..].trim();
    if !tail.is_empty() {
        steps.push((next_comb, tail));
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_jsoup_pseudo_selectors() {
        let html = Html::parse_document(
            r#"<div id="extra-info">
                <dl><dt>Author</dt><dd>Alice</dd></dl>
                <dl><dt>Artist</dt><dd>Bob</dd></dl>
            </div>
            <div class="infotable">
                <div class="fmed"><b>Orijinal isim</b><span>Orig Title</span></div>
            </div>
            <script>loadChapterGrid("My Manga")</script>"#,
        );
        let root = html.root_element();
        let author = first(root, "#extra-info dl:has(dt:contains(Author)) dd")
            .unwrap()
            .unwrap();
        assert_eq!(jsoup_text(author), "Alice");
        let alt = first(
            root,
            ".infotable .fmed:has(b:matchesOwn(^Orijinal isim$)) span",
        )
        .unwrap()
        .unwrap();
        assert_eq!(jsoup_text(alt), "Orig Title");
        let script = first(root, "script:containsData(loadChapterGrid)")
            .unwrap()
            .unwrap();
        assert!(raw_text(script).contains("My Manga"));
    }

    #[test]
    fn evaluates_sibling_combinators_with_contains() {
        let html = Html::parse_document(
            r#"<dl><dt>Genre</dt><dd><a rel="tag">Action</a><a rel="tag">Drama</a></dd></dl>
            <h3>Sinopsis</h3><p>First</p><p>Second</p>"#,
        );
        let root = html.root_element();
        let genres: Vec<String> = select(root, "dt:contains(Genre) + dd a[rel=tag]")
            .unwrap()
            .into_iter()
            .map(jsoup_text)
            .collect();
        assert_eq!(genres, vec!["Action", "Drama"]);
        let synopsis: Vec<String> = select(root, "h3:contains(Sinopsis) ~ p")
            .unwrap()
            .into_iter()
            .map(jsoup_text)
            .collect();
        assert_eq!(synopsis, vec!["First", "Second"]);
    }
}

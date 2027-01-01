pub(super) const DIGITS: [[&str; 10]; 10] = [
    [
        "...##...", "..####..", ".##..##.", "##....##", "##....##", "##....##", "##....##",
        ".##..##.", "..####..", "...##...",
    ],
    [
        "..##..", ".###..", "####..", "..##..", "..##..", "..##..", "..##..", "..##..", "..##..",
        "######",
    ],
    [
        "..####..", ".##..##.", "##....##", "......##", ".....##.", "....##..", "...##...",
        "..##....", ".##.....", "########",
    ],
    [
        ".#####..", "##...##.", "......##", ".....##.", "...###..", ".....##.", "......##",
        "......##", "##...##.", ".#####..",
    ],
    [
        ".....##.", "....###.", "...####.", "..##.##.", ".##..##.", "##...##.", "########",
        ".....##.", ".....##.", ".....##.",
    ],
    [
        "#######.", "##......", "##......", "##.###..", "###..##.", "......##", "......##",
        "##....##", ".##..##.", "..####..",
    ],
    [
        "..####..", ".##..##.", "##....#.", "##......", "##.###..", "###..##.", "##....##",
        "##....##", ".##..##.", "..####..",
    ],
    [
        "########", "......##", "......##", ".....##.", "....##..", "...##...", "..##....",
        ".##.....", "##......", "##......",
    ],
    [
        "..####..", ".##..##.", "##....##", ".##..##.", "..####..", ".##..##.", "##....##",
        "##....##", ".##..##.", "..####..",
    ],
    [
        "..####..", ".##..##.", "##....##", "##....##", ".##..###", "..###.##", "......##",
        ".#....##", ".##..##.", "..####..",
    ],
];

use crate::{other, parse::css};
use ext_common::api::SourceError;
use scraper::Html;
use std::collections::{HashMap, HashSet};
use url::Url;

pub(crate) const UNSOLVED: &str = "無法自動識別搜尋驗證碼，請在 WebView 中搜尋一次並輸入驗證碼";

pub(crate) struct Challenge {
    pub image: Url,
    pub action: Url,
    pub fields: Vec<(String, String)>,
}

pub(crate) fn challenge(html: &str, base: &Url) -> Result<Option<Challenge>, SourceError> {
    let doc = Html::parse_document(html);
    let Some(form) = doc
        .select(&css("form:has(img[src*='checkcode.php'])")?)
        .next()
    else {
        return Ok(None);
    };
    let image = form
        .select(&css("img")?)
        .next()
        .and_then(|e| e.attr("src"))
        .ok_or_else(|| other(UNSOLVED))?;
    let fields = form
        .select(&css("input[type=hidden]")?)
        .map(|e| {
            (
                e.attr("name").unwrap_or_default().into(),
                e.attr("value").unwrap_or_default().into(),
            )
        })
        .collect();
    Ok(Some(Challenge {
        image: base.join(image).map_err(other)?,
        action: base
            .join(form.attr("action").unwrap_or_default())
            .map_err(other)?,
        fields,
    }))
}

type Points = HashSet<(i64, i64)>;

fn match_digit(points: &Points) -> (f32, i64, char) {
    let min_x = points.iter().map(|p| p.0).min().unwrap_or_default();
    let min_y = points.iter().map(|p| p.1).min().unwrap_or_default();
    let mut best = (f32::NEG_INFINITY, min_x, '0');
    for (digit, rows) in ('0'..='9').zip(DIGITS) {
        let size = rows
            .iter()
            .flat_map(|row| row.bytes())
            .filter(|b| *b == b'#')
            .fold(0.0, |n, _| n + 1.0);
        for x in min_x - 2..=min_x + 2 {
            for y in min_y - 2..=min_y + 2 {
                let mut score = -size;
                for (j, row) in (y..).zip(rows) {
                    for (i, b) in (x..).zip(row.bytes()) {
                        if points.contains(&(i, j)) {
                            score += if b == b'#' { 2.0 } else { -1.0 };
                        }
                    }
                }
                if score / size > best.0 {
                    best = (score / size, x, digit);
                }
            }
        }
    }
    best
}

pub(crate) fn solve(bytes: &[u8]) -> Result<String, SourceError> {
    let bitmap = image::load_from_memory(bytes)
        .map_err(|_error| other(UNSOLVED))?
        .into_rgba8();
    let mut groups = HashMap::<_, Points>::new();
    for x in 0..bitmap.width() {
        let mut counts = HashMap::new();
        for y in 0..bitmap.height() {
            *counts.entry(*bitmap.get_pixel(x, y)).or_insert(0_u32) += 1;
        }
        let background = (0..bitmap.height())
            .rev()
            .map(|y| *bitmap.get_pixel(x, y))
            .max_by_key(|p| counts.get(p).copied().unwrap_or(0));
        for y in 0..bitmap.height() {
            let colour = *bitmap.get_pixel(x, y);
            if Some(colour) != background {
                groups
                    .entry(colour)
                    .or_default()
                    .insert((x.into(), y.into()));
            }
        }
    }
    let colours: Vec<_> = groups.values().filter(|s| s.len() >= 12).collect();
    let mut glyphs: Vec<_> = colours
        .iter()
        .copied()
        .filter(|&set| {
            !colours.iter().any(|&other| {
                !std::ptr::eq(set, other)
                    && set
                        .iter()
                        .filter(|&&(x, y)| other.contains(&(x - 1, y - 1)))
                        .count()
                        * 2
                        > set.len()
            })
        })
        .map(match_digit)
        .collect();
    glyphs.sort_by(|a, b| b.0.total_cmp(&a.0));
    glyphs.truncate(4);
    glyphs.sort_by_key(|g| g.1);
    Ok(glyphs.iter().map(|g| g.2).collect())
}

const SEPARATOR: &str = "@#%&;№%#&**#!@";

#[derive(Default)]
struct Parsed {
    part: String,
    chapter: String,
    name: String,
}

fn parse(input: Option<&str>) -> Parsed {
    let Some(input) = input.filter(|text| !text.is_empty()) else {
        return Parsed::default();
    };
    let mut parts: Vec<&str> = input.split(SEPARATOR).collect();
    while parts.len() > 1 && parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    match parts.as_slice() {
        [part, chapter, name] => Parsed {
            part: (*part).to_owned(),
            chapter: (*chapter).to_owned(),
            name: (*name).to_owned(),
        },
        [part, chapter] => Parsed {
            part: (*part).to_owned(),
            chapter: (*chapter).to_owned(),
            name: String::new(),
        },
        [name] => Parsed {
            part: String::new(),
            chapter: String::new(),
            name: (*name).to_owned(),
        },
        _ => Parsed::default(),
    }
}

pub(crate) fn generate_id(input: Option<&str>) -> f64 {
    let Some(input) = input.filter(|text| !text.is_empty()) else {
        return -1.0;
    };
    let parsed = parse(Some(input));
    let part_number = parsed.part.trim().parse::<i64>().unwrap_or(0);
    let chapter_number = parsed.chapter.trim().parse::<f64>().unwrap_or(0.0);
    let formatted_chapter = if parsed.chapter.contains('.') {
        let segments: Vec<&str> = parsed.chapter.split('.').collect();
        let first = segments.first().copied().unwrap_or("");
        segments
            .iter()
            .map(|part| {
                if *part == first && part.len() == 1 {
                    format!("0{part}")
                } else {
                    (*part).to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(".")
    } else if parsed.chapter.chars().count() == 1 {
        format!("0{}", parsed.chapter)
    } else {
        parsed.chapter
    };
    let id_string = if part_number > 0 {
        format!("{part_number}{formatted_chapter}")
    } else {
        format!("{chapter_number}")
    };
    id_string.parse::<f64>().unwrap_or(-1.0)
}

#[must_use]
pub(crate) fn format(input: Option<&str>) -> String {
    let parsed = parse(input);
    let chapter_label = if parsed.chapter.is_empty() {
        String::new()
    } else {
        format!(
            "Розділ {}{}",
            parsed.chapter,
            if parsed.name.is_empty() { "" } else { ":" }
        )
    };
    [
        if parsed.part.is_empty() {
            String::new()
        } else {
            format!("Том {}", parsed.part)
        },
        chapter_label,
        parsed.name,
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" ")
}

#[must_use]
pub(crate) fn chapter_number(input: Option<&str>) -> Option<String> {
    parse(input)
        .chapter
        .parse()
        .ok()
        .map(ext_common::metadata::chapter_number_string)
}
pub(crate) fn number(input: Option<&str>) -> f32 {
    let parsed = parse(input);
    if parsed.chapter.is_empty() {
        -1.0
    } else {
        parsed.chapter.parse::<f32>().unwrap_or(-1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_volume_and_chapter() {
        assert_eq!(format(Some("3@#%&;№%#&**#!@126")), "Том 3 Розділ 126");
        assert_eq!(
            format(Some("3@#%&;№%#&**#!@126@#%&;№%#&**#!@Name")),
            "Том 3 Розділ 126: Name"
        );
        assert_eq!(format(Some("Name only")), "Name only");
        assert_eq!(format(None), "");
    }

    #[test]
    fn builds_chapter_ids_from_part_and_chapter() {
        assert_eq!(generate_id(Some("1@#%&;№%#&**#!@0")), 100.0);
        assert_eq!(generate_id(Some("1@#%&;№%#&**#!@1")), 101.0);
        assert_eq!(generate_id(Some("1@#%&;№%#&**#!@99")), 199.0);
        assert_eq!(generate_id(Some("1@#%&;№%#&**#!@100.5")), 1100.5);
        assert_eq!(generate_id(Some("0@#%&;№%#&**#!@10")), 10.0);
        assert_eq!(generate_id(Some("0@#%&;№%#&**#!@")), 0.0);
        assert_eq!(generate_id(None), -1.0);
    }

    #[test]
    fn reads_chapter_numbers() {
        assert_eq!(number(Some("3@#%&;№%#&**#!@126")), 126.0);
        assert_eq!(number(Some("3@#%&;№%#&**#!@126.5")), 126.5);
        assert_eq!(number(Some("no chapter")), -1.0);
        assert_eq!(number(None), -1.0);
    }
}

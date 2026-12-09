use ext_common::api::{Filter, FilterChange};

pub const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

pub const SORTS: [(&str, &str); 4] = [
    ("Mais vistos", "VIEWS"),
    ("A-Z", "AZ"),
    ("Recentes", "DATE"),
    ("Melhor avaliados", "RATING"),
];

pub const FORMATS: [(&str, &str); 6] = [
    ("Todos", "ALL"),
    ("Webtoon", "WEBTOON"),
    ("Manhwa", "MANHWA"),
    ("Manhua", "MANHUA"),
    ("Mangá", "MANGÁ"),
    ("Shoujo", "SHOUJO"),
];

pub const STATUSES: [(&str, &str); 5] = [
    ("Todos", "ALL"),
    ("Em lançamento", "LANÇANDO"),
    ("Completo", "COMPLETO"),
    ("Hiato", "HIATO"),
    ("Cancelado", "CANCELADO"),
];

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

pub fn filters() -> Vec<Filter> {
    vec![
        select("Ordenar por", &SORTS),
        select("Formato", &FORMATS),
        select("Status", &STATUSES),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

pub fn selected(changes: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let index = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < options.len())
        .unwrap_or(0);
    options
        .get(index)
        .map_or(String::new(), |(_, value)| (*value).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_sort_select() {
        assert_eq!(selected(&[], 0, &SORTS), "VIEWS");
        let change = FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        };
        assert_eq!(selected(&[change], 0, &SORTS), "DATE");
    }
}

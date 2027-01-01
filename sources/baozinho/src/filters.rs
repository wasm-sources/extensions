use ext_common::api::{Filter, FilterChange, SourceError};
use serde::Deserialize;
use url::form_urlencoded;

use crate::{API_URL, FILTER_TTL_MS};

pub(crate) const POPULAR: &str = "populares_total";

const ORDERS: &[(&str, &str)] = &[
    ("Mais populares", POPULAR),
    ("Populares da semana", "populares_semana"),
    ("Melhor avaliadas", "rating"),
    ("Atualizadas", "atualizadas"),
    ("Recém-adicionadas", "recentes"),
    ("A-Z", "alfabetica_az"),
    ("Z-A", "alfabetica_za"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Em lançamento", "em_lancamento"),
    ("Finalizado", "finalizado"),
    ("Hiato", "hiato"),
    ("Cancelado", "cancelado"),
];

#[derive(Deserialize)]
pub(crate) struct Tag {
    id: i32,
    nome: String,
    #[serde(default, rename = "obrasCount")]
    works_count: i32,
}

#[derive(Deserialize)]
pub(crate) struct Format {
    nome: String,
    slug: String,
}

pub(crate) struct FilterData {
    tags: Vec<Tag>,
    formats: Vec<Format>,
}

impl FilterData {
    pub(crate) fn new(mut tags: Vec<Tag>, formats: Vec<Format>) -> Self {
        tags.retain(|tag| tag.works_count > 0);
        Self { tags, formats }
    }
}

#[derive(Default)]
pub(crate) struct Filters {
    cached: Option<(FilterData, i64)>,
    failed_attempts: u8,
}

impl Filters {
    pub(crate) fn should_fetch(&self, now: i64) -> bool {
        self.failed_attempts < 3
            && self
                .cached
                .as_ref()
                .is_none_or(|(_, fetched)| now.saturating_sub(*fetched) > FILTER_TTL_MS)
    }

    pub(crate) fn finish_fetch(&mut self, data: Option<FilterData>, now: i64) {
        if let Some(data) = data {
            self.cached = Some((data, now));
            self.failed_attempts = 0;
        } else {
            self.failed_attempts += 1;
        }
    }

    pub(crate) fn list(&self) -> Vec<Filter> {
        let mut list = vec![
            select("Ordenar por", ORDERS.iter().map(|(label, _)| *label)),
            select("Status", STATUSES.iter().map(|(label, _)| *label)),
        ];
        if let Some((data, _)) = &self.cached {
            list.push(select(
                "Formato",
                std::iter::once("Todos")
                    .chain(data.formats.iter().map(|format| format.nome.as_str())),
            ));
            list.push(Filter::Group {
                name: "Gêneros (qualquer um dos marcados)".into(),
                filters: data
                    .tags
                    .iter()
                    .map(|tag| Filter::CheckBox {
                        name: tag.nome.clone(),
                        default: false,
                    })
                    .collect(),
            });
        } else {
            list.push(Filter::Separator {
                name: String::new(),
            });
            list.push(Filter::Header {
                name: "Toque em 'Redefinir' para carregar os filtros".into(),
            });
        }
        list
    }

    pub(crate) fn search(&self, changes: &[FilterChange]) -> Result<Search<'_>, SourceError> {
        let order = ORDERS
            .get(selection(changes, 0)?)
            .ok_or_else(|| invalid_selection(0))?
            .1;
        let status = STATUSES
            .get(selection(changes, 1)?)
            .ok_or_else(|| invalid_selection(1))?
            .1;
        let mut search = Search {
            status,
            ..Search::new(order)
        };
        if let Some((data, _)) = &self.cached {
            if let Some(index) = selection(changes, 2)?.checked_sub(1) {
                search.format = &data
                    .formats
                    .get(index)
                    .ok_or_else(|| invalid_selection(2))?
                    .slug;
            }
            let mut checked = vec![false; data.tags.len()];
            for change in changes.iter().filter(|change| change.position == 3) {
                if let Some(inner) = change.group_change.as_deref()
                    && let Some(value) = inner.check_box_state
                    && let Ok(index) = usize::try_from(inner.position)
                    && let Some(state) = checked.get_mut(index)
                {
                    *state = value;
                }
            }
            search.tag_ids = data
                .tags
                .iter()
                .zip(checked)
                .filter(|(_, selected)| *selected)
                .map(|(tag, _)| tag.id)
                .collect();
        }
        Ok(search)
    }
}

fn select<'a>(name: &str, labels: impl Iterator<Item = &'a str>) -> Filter {
    Filter::Select {
        name: name.into(),
        values: labels.map(str::to_owned).collect(),
        default: 0,
    }
}

fn selection(changes: &[FilterChange], position: i32) -> Result<usize, SourceError> {
    let index = changes
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.select_state)
        .next_back()
        .unwrap_or(0);
    usize::try_from(index).map_err(|_error| invalid_selection(position))
}

fn invalid_selection(position: i32) -> SourceError {
    SourceError::Other(format!("Invalid select state for filter {position}"))
}

pub(crate) struct Search<'a> {
    order: &'a str,
    status: &'a str,
    format: &'a str,
    tag_ids: Vec<i32>,
}

impl<'a> Search<'a> {
    pub(crate) fn new(order: &'a str) -> Self {
        Self {
            order,
            status: "",
            format: "",
            tag_ids: Vec::new(),
        }
    }

    pub(crate) fn url(&self, page: i32, query: &str) -> String {
        let mut query_pairs = form_urlencoded::Serializer::new(String::new());
        query_pairs
            .append_pair("page", &page.to_string())
            .append_pair("orderBy", self.order);
        for (key, value) in [
            ("q", query.trim()),
            ("status", self.status),
            ("formatoSlug", self.format),
        ] {
            if !value.is_empty() {
                query_pairs.append_pair(key, value);
            }
        }
        for tag in &self.tag_ids {
            query_pairs.append_pair("tagIds", &tag.to_string());
        }
        format!(
            "{API_URL}/obras?{}",
            query_pairs.finish().replace('+', "%20")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_query_and_appends_each_tag_in_order() {
        let search = Search {
            order: "rating",
            status: "hiato",
            format: "mangá",
            tag_ids: vec![8, 3],
        };
        assert_eq!(
            search.url(5, "  cão + gato & ~  "),
            format!(
                "{API_URL}/obras?page=5&orderBy=rating&q=c%C3%A3o%20%2B%20gato%20%26%20%7E&status=hiato&formatoSlug=mang%C3%A1&tagIds=8&tagIds=3"
            )
        );
        assert_eq!(
            Search::new(POPULAR).url(1, "  "),
            format!("{API_URL}/obras?page=1&orderBy={POPULAR}")
        );
    }

    #[test]
    fn maps_group_positions_to_tags_with_works() {
        let tags = serde_json::from_str(
            r#"[{"id":14,"nome":"Empty"},{"id":17,"nome":"First","obrasCount":2},{"id":4,"nome":"Next","obrasCount":1}]"#,
        ).unwrap();
        let formats = serde_json::from_str(r#"[{"nome":"Example","slug":"example"}]"#).unwrap();
        let changes: Vec<FilterChange> = serde_json::from_str(
            r#"[
            {"position":2,"selectState":1},
            {"position":3,"groupChange":{"position":1,"checkBoxState":true}},
            {"position":3,"groupChange":{"position":0,"checkBoxState":true}}
        ]"#,
        )
        .unwrap();
        let mut filters = Filters::default();
        filters.finish_fetch(Some(FilterData::new(tags, formats)), 0);
        let search = filters.search(&changes).unwrap();
        assert_eq!(search.format, "example");
        assert_eq!(search.tag_ids, [17, 4]);
    }
}

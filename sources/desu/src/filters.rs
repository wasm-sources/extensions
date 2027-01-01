use ext_common::api::{Filter, FilterChange, TriState};

pub(crate) const ORDER_LABELS: &[&str] = &[
    "По добавлению",
    "По алфавиту",
    "По популярности",
    "По обновлению",
];
pub(crate) const ORDER_VALUES: &[&str] = &["id", "name", "popular", "updated"];
pub(crate) const ORDER_POPULAR: usize = 2;
pub(crate) const ORDER_UPDATED: usize = 3;

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Манга", "manga"),
    ("Манхва", "manhwa"),
    ("Маньхуа", "manhua"),
    ("Ваншот", "one_shot"),
    ("Комикс", "comics"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Выходит", "ongoing"),
    ("Издано", "released"),
    ("Переводится", "continued"),
    ("Завершено", "completed"),
    ("Без 18+", "no18plus"),
];

pub(crate) const POS_ORDER: usize = 0;
pub(crate) const POS_TYPES: usize = 1;
pub(crate) const POS_STATUSES: usize = 2;
pub(crate) const POS_GENRES: usize = 3;
pub(crate) const POS_TAGS: usize = 4;

fn select(name: &str, labels: &[&str], default: usize) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: labels.iter().map(|label| (*label).to_owned()).collect(),
        default: i32::try_from(default).unwrap_or_default(),
    }
}

fn check_box_group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn tri_state_group(name: &str, options: &[(&str, i64, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _, _)| Filter::TriState {
                name: (*label).to_owned(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select("Сортировка", ORDER_LABELS, ORDER_POPULAR),
        check_box_group("Тип", TYPES),
        check_box_group("Статус", STATUSES),
        tri_state_group("Жанры", crate::options::GENRES),
        tri_state_group("Теги", crate::options::TAGS),
    ]
}

pub(crate) struct SearchState {
    pub order: usize,
    pub types: Vec<bool>,
    pub statuses: Vec<bool>,
    pub genres: Vec<TriState>,
    pub tags: Vec<TriState>,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            order: ORDER_POPULAR,
            types: vec![false; TYPES.len()],
            statuses: vec![false; STATUSES.len()],
            genres: vec![TriState::Ignore; crate::options::GENRES.len()],
            tags: vec![TriState::Ignore; crate::options::TAGS.len()],
        }
    }
}

impl SearchState {
    pub(crate) fn apply(&mut self, change: &FilterChange) {
        let Ok(position) = usize::try_from(change.position) else {
            return;
        };
        match position {
            POS_ORDER => {
                if let Some(index) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                    && index < ORDER_VALUES.len()
                {
                    self.order = index;
                }
            }
            POS_TYPES => apply_checks(&mut self.types, change, TYPES),
            POS_STATUSES => apply_checks(&mut self.statuses, change, STATUSES),
            POS_GENRES => apply_tri_states(&mut self.genres, change, crate::options::GENRES),
            POS_TAGS => apply_tri_states(&mut self.tags, change, crate::options::TAGS),
            _ => {}
        }
    }

    #[must_use]
    pub(crate) fn params(&self) -> Vec<(String, String)> {
        let mut params = Vec::new();
        let statuses = checked_values(&self.statuses, STATUSES);
        if !statuses.is_empty() {
            params.push(("status".to_owned(), statuses.join(",")));
        }
        let types = checked_values(&self.types, TYPES);
        if !types.is_empty() {
            params.push(("kinds".to_owned(), types.join(",")));
        }
        let genres = tri_state_params(&self.genres, crate::options::GENRES);
        let tags = tri_state_params(&self.tags, crate::options::TAGS);
        let mut all = genres;
        all.extend(tags);
        if !all.is_empty() {
            params.push(("genres".to_owned(), all.join(",")));
        }
        params.push((
            "order_by".to_owned(),
            ORDER_VALUES
                .get(self.order)
                .copied()
                .unwrap_or("popular")
                .to_owned(),
        ));
        params
    }
}

fn apply_checks(target: &mut [bool], change: &FilterChange, options: &[(&str, &str)]) {
    let Some(child) = change.group_change.as_deref() else {
        return;
    };
    let Ok(position) = usize::try_from(child.position) else {
        return;
    };
    if position >= options.len() {
        return;
    }
    if let Some(value) = child.check_box_state
        && let Some(slot) = target.get_mut(position)
    {
        *slot = value;
    }
}

fn apply_tri_states(target: &mut [TriState], change: &FilterChange, options: &[(&str, i64, &str)]) {
    let Some(child) = change.group_change.as_deref() else {
        return;
    };
    let Ok(position) = usize::try_from(child.position) else {
        return;
    };
    if position >= options.len() {
        return;
    }
    if let Some(state) = child.tri_state
        && let Some(slot) = target.get_mut(position)
    {
        *slot = state;
    }
}

fn checked_values(checked: &[bool], options: &[(&str, &str)]) -> Vec<String> {
    options
        .iter()
        .enumerate()
        .filter(|(index, _)| checked.get(*index).copied().unwrap_or(false))
        .map(|(_, (_, value))| (*value).to_owned())
        .collect()
}

fn tri_state_params(states: &[TriState], options: &[(&str, i64, &str)]) -> Vec<String> {
    options
        .iter()
        .enumerate()
        .filter_map(|(index, (_, id, slug))| match states.get(index) {
            Some(TriState::Include) => Some(format!("{id}-{slug}")),
            Some(TriState::Exclude) => Some(format!("{id}-!{slug}")),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_popular_catalog_url() {
        let state = SearchState::default();
        assert_eq!(
            state.params(),
            vec![("order_by".to_owned(), "popular".to_owned())]
        );
    }

    #[test]
    fn builds_status_kind_and_genre_parameters() {
        let mut state = SearchState::default();
        state.apply(&FilterChange {
            position: i32::try_from(POS_TYPES).unwrap_or_default(),
            group_change: Some(Box::new(FilterChange {
                position: 1,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        });
        state.apply(&FilterChange {
            position: i32::try_from(POS_GENRES).unwrap_or_default(),
            group_change: Some(Box::new(FilterChange {
                position: 2,
                tri_state: Some(TriState::Exclude),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        });
        let params = state.params();
        assert!(params.contains(&("kinds".to_owned(), "manhwa".to_owned())));
        assert!(params.contains(&("genres".to_owned(), "70-!Color".to_owned())));
    }
}

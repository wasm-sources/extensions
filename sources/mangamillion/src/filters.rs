use ext_common::api::{Filter, FilterChange};

use crate::dto::{SearchParameter, Tag};

pub(crate) const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) struct Group<'a> {
    pub name: &'static str,
    pub rating: bool,
    pub tags: &'a [Tag],
}

pub(crate) fn groups(parameters: &SearchParameter) -> Vec<Group<'_>> {
    [
        ("Genre", false, parameters.genres.as_slice()),
        ("Theme", false, parameters.themes.as_slice()),
        ("Highlights", false, parameters.highlights.as_slice()),
        ("Rating", true, parameters.ratings.as_slice()),
    ]
    .into_iter()
    .filter(|(_, _, tags)| !tags.is_empty())
    .map(|(name, rating, tags)| Group { name, rating, tags })
    .collect()
}

pub(crate) fn build(parameters: &SearchParameter) -> Vec<Filter> {
    groups(parameters)
        .into_iter()
        .map(|group| Filter::Group {
            name: group.name.to_owned(),
            filters: group
                .tags
                .iter()
                .map(|tag| Filter::CheckBox {
                    name: tag.name.clone(),
                    default: false,
                })
                .collect(),
        })
        .collect()
}

pub(crate) fn checked_ids(groups: &[Group<'_>], changes: &[FilterChange]) -> (Vec<i32>, Vec<i32>) {
    let mut tag_ids = Vec::new();
    let mut rating_ids = Vec::new();
    for (position, group) in groups.iter().enumerate() {
        let states = group_states(changes, position, group.tags.len());
        let target = if group.rating {
            &mut rating_ids
        } else {
            &mut tag_ids
        };
        target.extend(
            group
                .tags
                .iter()
                .zip(states)
                .filter(|(_, checked)| *checked)
                .map(|(tag, _)| tag.id),
        );
    }
    (tag_ids, rating_ids)
}

fn group_states(changes: &[FilterChange], position: usize, len: usize) -> Vec<bool> {
    let mut states = vec![false; len];
    for change in changes
        .iter()
        .filter(|change| usize::try_from(change.position).ok() == Some(position))
    {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(slot) = usize::try_from(inner.position)
                .ok()
                .and_then(|index| states.get_mut(index))
        {
            *slot = inner.check_box_state == Some(true);
        }
    }
    states
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(id: i32, name: &str) -> Tag {
        Tag {
            id,
            name: name.to_owned(),
        }
    }

    fn checkbox(position: i32, index: i32, checked: bool) -> FilterChange {
        FilterChange {
            position,
            text_state: None,
            check_box_state: None,
            tri_state: None,
            select_state: None,
            sort_state: None,
            group_change: Some(Box::new(FilterChange {
                position: index,
                text_state: None,
                check_box_state: Some(checked),
                tri_state: None,
                select_state: None,
                sort_state: None,
                group_change: None,
            })),
        }
    }

    #[test]
    fn checked_boxes_map_to_tag_and_rating_ids() {
        let parameters = SearchParameter {
            genres: vec![tag(10, "Action"), tag(11, "Romance")],
            themes: Vec::new(),
            highlights: vec![tag(20, "Hot")],
            ratings: vec![tag(30, "All ages")],
        };
        let changes = [checkbox(0, 1, true), checkbox(1, 0, true)];
        let (tag_ids, rating_ids) = checked_ids(&groups(&parameters), &changes);
        assert_eq!(tag_ids, vec![11, 20]);
        assert_eq!(rating_ids, Vec::<i32>::new());
        let (_, ratings) = checked_ids(&groups(&parameters), &[checkbox(2, 0, true)]);
        assert_eq!(ratings, vec![30]);
    }

    #[test]
    fn empty_groups_are_not_offered() {
        let parameters = SearchParameter {
            ratings: vec![tag(1, "Safe")],
            ..SearchParameter::default()
        };
        assert_eq!(build(&parameters).len(), 1);
    }
}

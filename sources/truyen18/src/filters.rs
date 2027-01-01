use ext_common::api::Filter;

pub(crate) const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![Filter::Header {
        name: FILTER_FETCH_HINT.to_owned(),
    }]
}

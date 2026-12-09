use ext_common::api::Filter;

pub const FILTER_FETCH_HINT: &str = "اضغط على 'إعادة تعيين' لتحميل الفلاتر";

pub fn filter_list() -> Vec<Filter> {
    vec![Filter::Header {
        name: FILTER_FETCH_HINT.to_owned(),
    }]
}

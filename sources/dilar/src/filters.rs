use super::{BASE, Dilar, Result, error};
use ext_common::{
    Request,
    api::{Filter, FilterChange, TriState},
};
use serde::{Deserialize, Serialize};

const TYPES: [(&str, &str); 8] = [
    ("مانها", "3"),
    ("مانجا", "1"),
    ("مانهوا (كوريا)", "2"),
    ("عربي", "4"),
    ("دوجينشي", "6"),
    ("روسي", "8"),
    ("اندونيسي", "7"),
    ("كوميك", "5"),
];
const STATUS: [(&str, &str); 5] = [
    ("مستمر", "ongoing"),
    ("مكتمل", "completed"),
    ("متوقف", "hiatus"),
    ("ملغية", "cancelled"),
    ("مرخصة", "licensed"),
];

#[derive(Clone, Deserialize)]
pub(crate) struct Group {
    name: String,
    categories: Vec<Category>,
}
#[derive(Clone, Deserialize)]
struct Category {
    name: String,
    id: String,
}

fn tri(name: &str) -> Filter {
    Filter::TriState {
        name: name.into(),
        default: TriState::Ignore,
    }
}
fn check(name: &str) -> Filter {
    Filter::CheckBox {
        name: name.into(),
        default: false,
    }
}
fn group(name: &str, filters: impl Iterator<Item = Filter>) -> Filter {
    Filter::Group {
        name: name.into(),
        filters: filters.collect(),
    }
}

#[derive(Default, Serialize)]
struct Selection<T> {
    include: Vec<T>,
    exclude: Vec<T>,
}
impl<T> Selection<T> {
    fn add(&mut self, state: Option<TriState>, id: T) {
        match state {
            Some(TriState::Include) => self.include.push(id),
            Some(TriState::Exclude) => self.exclude.push(id),
            _ => {}
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Search<'a> {
    query: &'a str,
    page: i32,
    series_type: Selection<&'static str>,
    categories: Selection<i32>,
    oneshot: bool,
    story_status: Selection<&'static str>,
    translation_status: Selection<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    over17: Option<bool>,
}

fn child(changes: &[FilterChange], group: usize, index: usize) -> Option<&FilterChange> {
    changes
        .iter()
        .rev()
        .filter(|c| usize::try_from(c.position) == Ok(group))
        .filter_map(|c| c.group_change.as_deref())
        .find(|c| usize::try_from(c.position) == Ok(index))
}

impl Dilar {
    async fn groups(&self) -> Result<Vec<Group>> {
        let cached = self.categories.lock().map_err(error)?.clone();
        if let Some(groups) = cached {
            return Ok(groups);
        }
        let groups: Vec<Group> = self
            .api(Request::get(format!("{BASE}/api/categories")))
            .await?;
        *self.categories.lock().map_err(error)? = Some(groups.clone());
        Ok(groups)
    }
    pub async fn filter_list(&self) -> Result<Vec<Filter>> {
        let mut list = vec![
            group("نوع السلسلة", TYPES.iter().map(|v| tri(v.0))),
            group("حالة القصة", STATUS[..4].iter().map(|v| check(v.0))),
            group("حالة الترجمة", STATUS.iter().map(|v| check(v.0))),
            check("ون شوت"),
            Filter::Select {
                name: "17+".into(),
                values: ["الكل", "+17 فقط", "بدون +17"].map(String::from).into(),
                default: 0,
            },
        ];
        if let Some(groups) = self.categories.lock().map_err(error)?.as_ref() {
            list.extend(
                groups
                    .iter()
                    .map(|g| group(&g.name, g.categories.iter().map(|c| tri(&c.name)))),
            );
            return Ok(list);
        }
        let _preload = self.groups().await;
        list.extend([
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "اضغط على 'إعادة تعيين' لتحميل الفلاتر".into(),
            },
        ]);
        Ok(list)
    }
    pub async fn search_body(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<Vec<u8>> {
        let mut series_type = Selection::default();
        for (i, (_, id)) in TYPES.into_iter().enumerate() {
            series_type.add(child(changes, 0, i).and_then(|c| c.tri_state), id);
        }
        series_type.exclude.push("99");
        let mut categories = Selection::default();
        if changes.iter().any(|c| c.position >= 5) {
            for (i, g) in self.groups().await?.iter().enumerate() {
                for (j, c) in g.categories.iter().enumerate() {
                    if let Some(change) = child(changes, i + 5, j) {
                        categories.add(change.tri_state, c.id.parse().map_err(error)?);
                    }
                }
            }
        }
        let checked = |position, count| Selection {
            include: STATUS
                .iter()
                .take(count)
                .enumerate()
                .filter(|(i, _)| {
                    child(changes, position, *i).and_then(|c| c.check_box_state) == Some(true)
                })
                .map(|(_, v)| v.1)
                .collect(),
            exclude: vec![],
        };
        let state = |position| changes.iter().rev().find(|c| c.position == position);
        serde_json::to_vec(&Search {
            query,
            page,
            series_type,
            categories,
            oneshot: state(3).and_then(|c| c.check_box_state).unwrap_or_default(),
            story_status: checked(1, 4),
            translation_status: checked(2, 5),
            over17: match state(4).and_then(|c| c.select_state) {
                Some(1) => Some(true),
                Some(2) => Some(false),
                _ => None,
            },
        })
        .map_err(error)
    }
}

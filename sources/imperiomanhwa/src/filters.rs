use super::{Filter, FilterChange, ImperioManhwa, Result, Url};
use serde::Deserialize;

#[derive(Default)]
pub(super) struct Cache {
    home: Option<Home>,
    fetched: i64,
    failures: u8,
    visible: bool,
}

#[derive(Deserialize)]
struct Home {
    genres: Vec<OptionRow>,
    content: Content,
}
#[derive(Deserialize)]
struct Content {
    #[serde(default)]
    sections: Vec<OptionRow>,
}
#[derive(Deserialize)]
struct OptionRow {
    #[serde(alias = "label")]
    name: String,
    #[serde(alias = "code")]
    slug: String,
}

struct Select<'a> {
    name: &'a str,
    param: &'static str,
    options: Vec<(&'a str, &'a str)>,
    default: i32,
}

impl ImperioManhwa {
    fn selects<'a>(&self, home: Option<&'a Home>) -> Vec<Select<'a>> {
        let all = (self.local("All", "Todos"), "");
        let dynamic = |name, param, rows: &'a [OptionRow]| Select {
            name,
            param,
            default: 0,
            options: std::iter::once(all)
                .chain(rows.iter().map(|r| (r.name.as_str(), r.slug.as_str())))
                .collect(),
        };
        let mut selects = vec![Select {
            name: self.local("Sort by", "Ordenar por"),
            param: "orden",
            default: 2,
            options: vec![
                (self.local("Latest update", "Recientes"), "reciente"),
                (self.local("Newest", "Nuevas"), "nuevas"),
                (self.local("Most viewed", "Más vistas"), "vistas"),
                (self.local("Top rated", "Mejor valoradas"), "valoradas"),
                (self.local("Most followed", "Más seguidas"), "seguidas"),
                ("A-Z", "alfabetico"),
            ],
        }];
        if let Some(data) = home
            && !data.genres.is_empty()
        {
            selects.push(dynamic(
                self.local("Genre", "Género"),
                "genero",
                &data.genres,
            ));
        }
        selects.push(Select {
            name: self.local("Type", "Tipo"),
            param: "tipo",
            default: 0,
            options: vec![
                all,
                ("Manga", "manga"),
                ("Manhwa", "manhwa"),
                ("Manhua", "manhua"),
                ("Webtoon", "webtoon"),
            ],
        });
        selects.push(Select {
            name: self.local("Status", "Estado"),
            param: "estado",
            default: 0,
            options: vec![
                all,
                (self.local("Ongoing", "En curso"), "ongoing"),
                (self.local("Completed", "Finalizado"), "completed"),
                (self.local("Hiatus", "En pausa"), "hiatus"),
                (self.local("Cancelled", "Cancelado"), "cancelled"),
            ],
        });
        if let Some(data) = home
            && !data.content.sections.is_empty()
        {
            selects.push(dynamic(
                self.local("Section", "Sección"),
                "seccion",
                &data.content.sections,
            ));
        }
        selects
    }

    pub(super) async fn build_filters(&self) -> Result<Vec<Filter>> {
        let mut data = self.filters.lock().await;
        data.visible = data.home.is_some();
        let mut result: Vec<_> = self
            .selects(data.home.as_ref())
            .into_iter()
            .map(|s| Filter::Select {
                name: s.name.into(),
                values: s
                    .options
                    .into_iter()
                    .map(|(label, _)| label.into())
                    .collect(),
                default: s.default,
            })
            .collect();
        let now = (self.now)();
        if data.failures < 3 && (!data.visible || now.saturating_sub(data.fetched) > 259_200_000) {
            if let Ok(home) = self.props(&self.base()?).await {
                data.home = Some(home);
                data.fetched = now;
                data.failures = 0;
            } else {
                data.failures += 1;
            }
        }
        if !data.visible {
            result.push(Filter::Separator {
                name: String::new(),
            });
            result.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
        }
        drop(data);
        Ok(result)
    }

    pub(super) async fn apply_filters(&self, target: &mut Url, changes: &[FilterChange]) {
        let data = self.filters.lock().await;
        for (index, select) in self
            .selects(data.home.as_ref().filter(|_| data.visible))
            .into_iter()
            .enumerate()
        {
            let state = changes
                .iter()
                .rev()
                .find(|c| usize::try_from(c.position) == Ok(index))
                .and_then(|c| c.select_state)
                .unwrap_or(select.default);
            if let Ok(i) = usize::try_from(state)
                && let Some((_, value)) = select.options.get(i)
                && !value.is_empty()
            {
                target.query_pairs_mut().append_pair(select.param, value);
            }
        }
    }
}

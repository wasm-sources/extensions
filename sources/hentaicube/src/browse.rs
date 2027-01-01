use crate::{
    HentaiCube,
    parse::{self, GenreRoute},
};
use ext_common::api::{Filter, FilterChange, MangasPage, SourceError};
use std::fmt::Write;

const SORT: [(&str, &str); 7] = [
    ("Relevance", ""),
    ("Latest", "latest"),
    ("A-Z", "alphabet"),
    ("Rating", "rating"),
    ("Trending", "trending"),
    ("Most Views", "views"),
    ("New", "new-manga"),
];
const STATUS: [(&str, &str); 5] = [
    ("Completed", "end"),
    ("Ongoing", "on-going"),
    ("Canceled", "canceled"),
    ("On Hold", "on-hold"),
    ("Upcoming", "upcoming"),
];
const TAXONOMIES: [&str; 3] = ["wp-manga-author", "wp-manga-artist", "wp-manga-release"];

pub(super) enum Browse {
    Popular,
    Latest,
    Search,
}

fn select(name: &str, labels: impl IntoIterator<Item = impl Into<String>>) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: labels.into_iter().map(Into::into).collect(),
        default: 0,
    }
}

fn group(name: &str, labels: impl IntoIterator<Item = impl Into<String>>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: labels
            .into_iter()
            .map(|name| Filter::CheckBox {
                name: name.into(),
                default: false,
            })
            .collect(),
    }
}

impl HentaiCube {
    async fn load_genres(&self) -> Result<&[GenreRoute], SourceError> {
        self.genres
            .get_or_try_init(|| async {
                let url = format!("{}/the-loai-genres/", self.base().await);
                parse::genres(&self.document(&url).await?.success()?)
            })
            .await
            .map(Vec::as_slice)
    }

    pub(super) async fn build_filters(&self) -> Vec<Filter> {
        let mut filters: Vec<_> = ["Author", "Artist", "Year of Released"]
            .into_iter()
            .map(|name| Filter::Text {
                name: name.into(),
                default: String::new(),
            })
            .collect();
        filters.push(group("Status", STATUS.map(|(name, _)| name)));
        filters.push(select("Order By", SORT.map(|(name, _)| name)));
        filters.push(select("Adult Content", ["All", "None", "Only"]));
        filters.push(Filter::Separator {
            name: String::new(),
        });
        if let Some(genres) = self.genres.get() {
            filters.push(Filter::Header {
                name: "Genres filter may not work for all sources".into(),
            });
            filters.push(select("Genre condition", ["OR", "AND"]));
            filters.push(group("Genres", genres.iter().map(|g| g.name.clone())));
        } else {
            let _preload = self.load_genres().await;
            filters.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
        }
        filters
    }

    pub(super) async fn ajax_list(
        &self,
        page: i32,
        mode: &Browse,
        query: &str,
        filters: &[FilterChange],
        alternative: bool,
    ) -> Result<MangasPage, SourceError> {
        let mut form = Form::new();
        form.add("action", "madara_load_more");
        form.add("page", page.wrapping_sub(1).to_string());
        form.add("template", "madara-core/content/content-archive");
        form.add("vars[paged]", "1");
        form.add("vars[template]", "archive");
        form.add("vars[posts_per_page]", "25");
        form.add("vars[post_type]", "wp-manga");
        form.add("vars[post_status]", "publish");
        form.add("vars[manga_archives_item_layout]", "big_thumbnail");
        match mode {
            Browse::Popular => add_sort(&mut form, "views"),
            Browse::Latest => add_sort(&mut form, "latest"),
            Browse::Search => {
                let genres = if change(filters, 9).is_some() {
                    self.load_genres().await?
                } else {
                    &[]
                };
                Self::add_filters(&mut form, filters, genres);
            }
        }
        if alternative {
            form.add(
                "vars[meta_query][alternative][key]",
                "_wp_manga_alternative",
            );
            form.add("vars[meta_query][alternative][value]", query);
            form.add("vars[meta_query][alternative][compare]", "LIKE");
        } else if !query.trim().is_empty() {
            form.add("vars[s]", query);
        }

        let base = self.base().await;
        let response = self
            .post(
                format!("{base}/wp-admin/admin-ajax.php"),
                form.0,
                &format!("{base}/"),
            )
            .await?
            .success()?;
        let mangas = parse::archive(&response)?;
        Ok(MangasPage {
            has_next_page: mangas.len() == 25,
            mangas,
        })
    }

    fn add_filters(form: &mut Form, filters: &[FilterChange], genres: &[GenreRoute]) {
        let mut tax = 0;
        for (i, taxonomy) in TAXONOMIES.into_iter().enumerate() {
            if let Some(value) = change(filters, i)
                .and_then(|change| change.text_state.as_ref())
                .filter(|text| !text.trim().is_empty())
            {
                form.add(&format!("vars[tax_query][{tax}][taxonomy]"), taxonomy);
                form.add(&format!("vars[tax_query][{tax}][field]"), "name");
                form.add(&format!("vars[tax_query][{tax}][terms]"), value);
                tax += 1;
            }
        }
        let statuses = selected(filters, 3, STATUS.len());
        if !statuses.is_empty() {
            form.add("vars[meta_query][status][key]", "_wp_manga_status");
            form.add("vars[meta_query][status][compare]", "IN");
            for (i, status) in statuses.into_iter().enumerate() {
                form.add(
                    &format!("vars[meta_query][status][value][{i}]"),
                    STATUS.get(status).unwrap_or(&STATUS[0]).1,
                );
            }
        }
        add_sort(form, sort(filters, 4));
        match index(filters, 5) {
            1 => {
                form.add("vars[meta_query][adult][relation]", "OR");
                form.add("vars[meta_query][adult][0][key]", "manga_adult_content");
                form.add("vars[meta_query][adult][0][compare]", "NOT EXISTS");
                form.add("vars[meta_query][adult][1][key]", "manga_adult_content");
                form.add("vars[meta_query][adult][1][value]", "yes");
                form.add("vars[meta_query][adult][1][compare]", "NOT LIKE");
            }
            2 => {
                form.add("vars[meta_query][adult][key]", "manga_adult_content");
                form.add("vars[meta_query][adult][value]", "yes");
                form.add("vars[meta_query][adult][compare]", "LIKE");
            }
            _ => {}
        }
        let selected_genres = selected(filters, 9, genres.len());
        if !selected_genres.is_empty() {
            if index(filters, 8) == 1 {
                form.add(&format!("vars[tax_query][{tax}][operator]"), "AND");
            }
            form.add(
                &format!("vars[tax_query][{tax}][taxonomy]"),
                "wp-manga-genre",
            );
            form.add(&format!("vars[tax_query][{tax}][field]"), "slug");
            for (i, genre) in selected_genres
                .into_iter()
                .filter_map(|idx| genres.get(idx))
                .enumerate()
            {
                form.add(&format!("vars[tax_query][{tax}][terms][{i}]"), &genre.slug);
            }
        }
    }
}

fn change(filters: &[FilterChange], position: usize) -> Option<&FilterChange> {
    filters
        .iter()
        .rev()
        .find(|change| usize::try_from(change.position) == Ok(position))
}

fn index(filters: &[FilterChange], position: usize) -> usize {
    change(filters, position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

fn selected(filters: &[FilterChange], position: usize, size: usize) -> Vec<usize> {
    (0..size)
        .filter(|&i| {
            filters
                .iter()
                .rev()
                .filter(|item| usize::try_from(item.position) == Ok(position))
                .filter_map(|item| item.group_change.as_deref())
                .find(|item| usize::try_from(item.position) == Ok(i))
                .and_then(|item| item.check_box_state)
                == Some(true)
        })
        .collect()
}

fn sort(filters: &[FilterChange], position: usize) -> &'static str {
    SORT.get(index(filters, position))
        .map_or("", |(_, value)| value)
}

fn add_sort(form: &mut Form, sort: &str) {
    let key = match sort {
        "latest" => "_latest_update",
        "views" => "_wp_manga_views",
        "trending" => "_wp_manga_week_views_value",
        "alphabet" => {
            form.add("vars[orderby]", "post_title");
            form.add("vars[order]", "ASC");
            return;
        }
        "new-manga" => {
            form.add("vars[orderby]", "date");
            form.add("vars[order]", "DESC");
            return;
        }
        "rating" => {
            form.add(
                "vars[meta_query][query_average_reviews][key]",
                "_manga_avarage_reviews",
            );
            form.add("vars[meta_query][query_average_reviews][compare]", "EXISTS");
            form.add(
                "vars[meta_query][query_total_reviews][key]",
                "_manga_total_votes",
            );
            form.add("vars[meta_query][query_total_reviews][compare]", "EXISTS");
            form.add("vars[orderby][query_average_reviews]", "DESC");
            form.add("vars[orderby][query_total_reviews]", "DESC");
            return;
        }
        _ => return,
    };
    form.add("vars[orderby]", "meta_value_num");
    form.add("vars[meta_key]", key);
    form.add("vars[order]", "DESC");
}

struct Form(String);

impl Form {
    fn new() -> Self {
        Self(String::new())
    }

    fn add(&mut self, name: &str, value: impl AsRef<str>) {
        if !self.0.is_empty() {
            self.0.push('&');
        }
        form_escape(&mut self.0, name);
        self.0.push('=');
        form_escape(&mut self.0, value.as_ref());
    }
}

fn form_escape(out: &mut String, input: &str) {
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._*".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
}

use serde::Serialize;

const COMIC_BODY: &str = "{\n    id\n    title\n    description\n    status\n    imageUrl\n    authors {\n        id\n        name\n    }\n    categories {\n        id\n        name\n    }\n    warnings\n}";

pub(crate) const PAGE_SIZE: i32 = 30;

#[derive(Clone, Copy, PartialEq, Eq)]
#[expect(
    dead_code,
    reason = "the original enum lists every order the API accepts"
)]
pub(crate) enum OrderBy {
    DateUpdated,
    DateCreated,
    Views,
    MonthViews,
    Id,
    ComicDateUpdated,
    FavoriteAdded,
    FavoriteCount,
}

impl OrderBy {
    const fn name(self) -> &'static str {
        match self {
            Self::DateUpdated => "DATE_UPDATED",
            Self::DateCreated => "DATE_CREATED",
            Self::Views => "VIEWS",
            Self::MonthViews => "MONTH_VIEWS",
            Self::Id => "ID",
            Self::ComicDateUpdated => "COMIC_DATE_UPDATED",
            Self::FavoriteAdded => "FAVORITE_ADDED",
            Self::FavoriteCount => "FAVORITE_COUNT",
        }
    }
}

#[derive(Serialize)]
struct Pagination {
    offset: i32,
    #[serde(rename = "orderBy")]
    order_by: &'static str,
    status: &'static str,
    asc: bool,
    limit: i32,
    #[serde(rename = "sexyLevel")]
    sexy_level: Option<i32>,
}

#[derive(Serialize)]
struct ListingVariables {
    pagination: Pagination,
    #[serde(rename = "categoryId")]
    category_id: Vec<String>,
}

#[derive(Serialize)]
struct KeywordVariables {
    keyword: String,
}

#[derive(Serialize)]
struct ComicVariables {
    #[serde(rename = "comicId")]
    comic_id: String,
}

#[derive(Serialize)]
struct ChapterVariables {
    #[serde(rename = "chapterId")]
    chapter_id: String,
}

pub(crate) struct Listing {
    offset: i32,
    order_by: OrderBy,
    status: &'static str,
    sexy_level: Option<i32>,
    category_id: Vec<String>,
}

impl Listing {
    pub(crate) fn new(page: i32, order_by: OrderBy) -> Self {
        Self {
            offset: (page - 1).saturating_mul(PAGE_SIZE),
            order_by,
            status: "",
            sexy_level: None,
            category_id: Vec::new(),
        }
    }

    pub(crate) const fn status(mut self, status: &'static str) -> Self {
        self.status = status;
        self
    }

    pub(crate) const fn sexy_level(mut self, sexy_level: Option<i32>) -> Self {
        self.sexy_level = sexy_level;
        self
    }

    pub(crate) fn category_id(mut self, category_id: Vec<String>) -> Self {
        self.category_id = category_id;
        self
    }

    fn variables(&self) -> ListingVariables {
        ListingVariables {
            pagination: Pagination {
                offset: self.offset,
                order_by: self.order_by.name(),
                status: self.status,
                asc: false,
                limit: PAGE_SIZE,
                sexy_level: self.sexy_level,
            },
            category_id: self.category_id.clone(),
        }
    }
}

fn trim_indent(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let indents: Vec<usize> = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.chars().take_while(|ch| *ch == ' ').count())
        .collect();
    let Some(min_indent) = indents.iter().min().copied() else {
        return String::new();
    };
    if min_indent == 0 {
        let start = lines.iter().position(|line| !line.trim().is_empty());
        let end = lines.iter().rposition(|line| !line.trim().is_empty());
        return match (start, end) {
            (Some(start), Some(end)) => lines.get(start..=end).unwrap_or_default().join("\n"),
            _ => String::new(),
        };
    }
    lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.chars().skip(min_indent).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn category_clause(categories_empty: bool) -> &'static str {
    if categories_empty {
        "allCategory { id name }"
    } else {
        ""
    }
}

pub(crate) fn common_query(listing: &Listing, categories_empty: bool) -> String {
    let operation = if listing.order_by == OrderBy::DateUpdated {
        "recentUpdate"
    } else {
        "hotComics"
    };
    let template = format!(
        "\n        query commonQuery($pagination: Pagination!) {{\n            comics: {operation}(pagination: $pagination) {COMIC_BODY}\n            {}\n        }}\n        ",
        category_clause(categories_empty)
    );
    trim_indent(&template)
}

pub(crate) fn listing_query(categories_empty: bool) -> String {
    let template = format!(
        "\n        query comicByCategories($categoryId: [ID!]!, $pagination: Pagination!) {{\n            comics: comicByCategories(categoryId: $categoryId, pagination: $pagination) {COMIC_BODY}\n            {}\n        }}\n        ",
        category_clause(categories_empty)
    );
    trim_indent(&template)
}

pub(crate) fn search_query(categories_empty: bool) -> String {
    let template = format!(
        "\n        query searchComicsAndAuthors($keyword: String!) {{\n            searchComicsAndAuthors(keyword: $keyword) {{\n                comics {COMIC_BODY}\n            }}\n            {}\n        }}\n        ",
        category_clause(categories_empty)
    );
    trim_indent(&template)
}

pub(crate) fn page_list_query(categories_empty: bool) -> String {
    let template = format!(
        "\n        query imagesByChapterId($chapterId: ID!) {{\n            imagesByChapterId(chapterId: $chapterId) {{\n                kid\n            }}\n            {}\n        }}\n        ",
        category_clause(categories_empty)
    );
    trim_indent(&template)
}

pub(crate) fn manga_query(fetch_details: bool, fetch_chapters: bool) -> String {
    let mut query = String::from("query mangaQuery($comicId: ID!) {");
    if fetch_details {
        query.push_str("comicById(comicId: $comicId) ");
        query.push_str(COMIC_BODY);
    }
    if fetch_chapters {
        query.push_str("chaptersByComicId(comicId: $comicId) { id serial type size dateCreated }");
    }
    query.push('}');
    trim_indent(&query)
}

fn body<T: Serialize>(operation: &str, query: &str, variables: &T) -> Vec<u8> {
    let operation = serde_json::to_string(operation).unwrap_or_default();
    let query = serde_json::to_string(query).unwrap_or_default();
    let variables = serde_json::to_string(variables).unwrap_or_default();
    format!("{{\"operationName\":{operation},\"query\":{query},\"variables\":{variables}}}")
        .into_bytes()
}

pub(crate) fn common_body(listing: &Listing, categories_empty: bool) -> Vec<u8> {
    body(
        "commonQuery",
        &common_query(listing, categories_empty),
        &listing.variables(),
    )
}

pub(crate) fn listing_body(listing: &Listing, categories_empty: bool) -> Vec<u8> {
    body(
        "comicByCategories",
        &listing_query(categories_empty),
        &listing.variables(),
    )
}

pub(crate) fn search_body(keyword: &str, categories_empty: bool) -> Vec<u8> {
    body(
        "searchComicsAndAuthors",
        &search_query(categories_empty),
        &KeywordVariables {
            keyword: keyword.to_owned(),
        },
    )
}

pub(crate) fn manga_body(id: &str, fetch_details: bool, fetch_chapters: bool) -> Vec<u8> {
    body(
        "mangaQuery",
        &manga_query(fetch_details, fetch_chapters),
        &ComicVariables {
            comic_id: id.to_owned(),
        },
    )
}

pub(crate) fn page_list_body(chapter_id: &str, categories_empty: bool) -> Vec<u8> {
    body(
        "imagesByChapterId",
        &page_list_query(categories_empty),
        &ChapterVariables {
            chapter_id: chapter_id.to_owned(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_indent_keeps_lines_and_spaces_when_a_line_has_no_indent() {
        assert_eq!(trim_indent("\n  a\n    b\n}\n  "), "  a\n    b\n}");
    }

    #[test]
    fn trim_indent_dedents_and_drops_blank_lines() {
        assert_eq!(
            trim_indent("\n    a\n        b\n    \n    c\n"),
            "a\n    b\nc"
        );
    }

    #[test]
    fn manga_query_embeds_both_blocks_in_declaration_order() {
        assert_eq!(
            manga_query(true, false),
            format!(
                "query mangaQuery($comicId: ID!) {{comicById(comicId: $comicId) {COMIC_BODY}}}"
            )
        );
        assert!(manga_query(false, true).ends_with("dateCreated }}"));
    }

    #[test]
    fn listing_variables_keep_the_declaration_order() {
        let json =
            String::from_utf8(listing_body(&Listing::new(2, OrderBy::MonthViews), false)).unwrap();
        assert!(json.contains(
            r#""variables":{"pagination":{"offset":30,"orderBy":"MONTH_VIEWS","status":"","asc":false,"limit":30,"sexyLevel":null},"categoryId":[]}"#
        ));
    }
}

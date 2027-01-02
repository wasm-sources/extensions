use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct LinkedDataDto {
    #[serde(rename = "@graph", default)]
    graph: Vec<NodeDto>,
}

impl LinkedDataDto {
    pub(crate) fn artist(&self) -> Option<&str> {
        self.graph
            .iter()
            .find_map(|node| node.illustrator.as_ref())
            .map(|person| person.name.as_str())
    }
}

#[derive(Deserialize)]
struct NodeDto {
    illustrator: Option<PersonDto>,
}

#[derive(Deserialize)]
struct PersonDto {
    name: String,
}

#[derive(Clone)]
pub(crate) struct GenreOption {
    pub(crate) name: String,
    pub(crate) slug: String,
}

pub(crate) const ENTRIES_QUERY: &str = "\n    query ($inputs: InputEntries) {\n        entries(inputs: $inputs) {\n            docs {\n                title\n                title_normalized\n                thumbnail\n            }\n            totalPages\n        }\n    }\n";

pub(crate) const ENTRY_QUERY: &str = "\n    query ($inputs: InputEntries) {\n        entry(inputs: $inputs) {\n            title\n            title_normalized\n            thumbnail\n            description\n            status\n            modified_date\n            authors { name }\n            genres { name }\n            entries_setting { premium }\n            entries_data {\n                volume_name\n                chapters {\n                    name\n                    index\n                }\n            }\n        }\n    }\n";

pub(crate) const PAGES_QUERY: &str = "\n    query ($inputs: InputEntries) {\n        entry(inputs: $inputs) {\n            title\n            title_normalized\n            entries_data {\n                volume_name\n                chapters {\n                    name\n                    index\n                    images\n                }\n            }\n        }\n    }\n";

pub(crate) const GENRES_QUERY: &str = "\n    query ($limit: Int) {\n        genres(limit: $limit) {\n            name\n            uid\n        }\n    }\n";

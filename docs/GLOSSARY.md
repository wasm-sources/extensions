# Glossary

| Term | Meaning | Rust |
|---|---|---|
| Source | One site in one language, with a stable id | `suwayomi_source_api::Source` |
| SManga / SChapter / Page | Manga, chapter, page as the source returns them | same names in source-api |
| MangasPage | One page of a listing plus has-next | `MangasPage` |
| Filter | Search filter the source offers | `Filter` |
| Theme (multisrc) | Shared base class for many sites (galleryadults) | module inside the port crate |
| Site key | Comix signing material read from apicore-*.js | `comix::SiteKey` |
| WAF challenge | Comix Turnstile page at /@waf/challenge | `SourceError` with a browser hint |

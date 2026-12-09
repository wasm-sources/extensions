# WASM Sources — Extensions

Signed WebAssembly (`wasm32-wasip2`) manga extensions compatible with [Koma Server](https://github.com/koma-reader/koma-server).

## Add Repository

Store URL:

```text
https://wasm-sources.github.io/extensions/index.json
```

### In Koma Server

1. Open your Koma Server WebUI.
2. Go to **Settings → Browse → Extension repositories**.
3. Click **Add repository** and paste `https://wasm-sources.github.io/extensions/index.json`.

### Migrating from Suwayomi

When you add this store in Koma Server, any existing installed APK extensions with matching package IDs are automatically offered as updates or replacements with their WASM equivalents, preserving your library, reading progress, and categories.

## Repository Layout

```text
.
├── .github/workflows/   # Automated wasm32-wasip2 build, signing, and GitHub Pages deploy
├── docs/                # Architecture decisions, glossary, and porting notes
├── sources/             # Extension crates, shared helpers (ext-common), store generator, and test fixtures
│   ├── ext-common/
│   ├── store/
│   ├── record/
│   └── <extension>/
├── Cargo.toml
└── LICENSE
```

## Building & Testing Locally

Requires Rust (stable, edition 2024) with the `wasm32-wasip2` target:

```bash
rustup target add wasm32-wasip2
```

Run tests for specific crates:

```bash
cargo test -p store -p hentaifox -p comix -p yiimanga
```

Build a single extension to WebAssembly:

```bash
cargo build --release --target wasm32-wasip2 -p comix
```

## Disclaimer

This repository does not host, store, or distribute any copyrighted media. Each extension only parses publicly accessible web pages on behalf of the user.

## License

Licensed under the [Apache License 2.0](LICENSE).

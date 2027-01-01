use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const VERIFIED_WEBVIEW: &[&str] = &[
    "imperiomanhwa",
    "mangarawbest",
    "procomic",
    "reimanga",
    "spyfakku",
    "webtoonlib",
    "yupmanga",
];
const ENGINE: u32 = 1;
const LIB: &str = "1.6";
const LANDING_HTML: &str = include_str!("../index.html");

type Result<T> = std::result::Result<T, String>;

fn fail(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn read_json(path: &Path) -> Result<Value> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut out, byte| {
            use std::fmt::Write as _;
            let _formatted = write!(out, "{byte:02x}");
            out
        })
}

fn warning(code: i64) -> &'static str {
    match code {
        1 => "MIXED",
        2 => "NSFW",
        _ => "SAFE",
    }
}

struct Paths {
    rust: PathBuf,
    wasm: PathBuf,
    out: PathBuf,
    base_url: String,
}

fn imports_webview(bytes: &[u8]) -> Result<bool> {
    for payload in wasmparser::Parser::new(0).parse_all(bytes) {
        if let wasmparser::Payload::ComponentImportSection(imports) = payload.map_err(fail)? {
            for import in imports {
                let name = import.map_err(fail)?.name.name;
                if name.split('@').next() == Some("suwayomi:extension/webview") {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn publish_wasm(paths: &Paths, bytes: &[u8]) -> Result<(String, String)> {
    let digest = sha256_hex(bytes);
    let dir = paths.out.join("wasm");
    std::fs::create_dir_all(&dir).map_err(fail)?;
    std::fs::write(dir.join(format!("{digest}.wasm")), bytes).map_err(fail)?;
    Ok((format!("wasm/{digest}.wasm"), digest))
}

fn icon_url(paths: &Paths, pkg: &str) -> Result<String> {
    let icons = paths.rust.join("../icons");
    let target = paths.out.join("icon");
    std::fs::create_dir_all(&target).map_err(fail)?;
    let custom = icons.join(format!("{pkg}.png"));
    if custom.is_file() {
        std::fs::copy(&custom, target.join(format!("{pkg}.png"))).map_err(fail)?;
        return Ok(format!("{}/icon/{pkg}.png", paths.base_url));
    }
    let default_src = icons.join("default.png");
    if !default_src.is_file() {
        return Err(format!(
            "missing icon for {pkg} and {}",
            default_src.display()
        ));
    }
    let default_dst = target.join("default.png");
    if !default_dst.is_file() {
        std::fs::copy(&default_src, &default_dst).map_err(fail)?;
    }
    Ok(format!("{}/icon/default.png", paths.base_url))
}

fn entry(
    paths: &Paths,
    package: &Value,
    sites: &Value,
    wasm: &(String, String),
    descriptor: Option<&Value>,
) -> Result<Value> {
    let pkg = package["pkg"].as_str().ok_or("package.pkg missing")?;
    let code = package["versionCode"]
        .as_i64()
        .ok_or("package.versionCode missing")?;
    let sources: Vec<Value> = sites
        .as_array()
        .ok_or("sites missing")?
        .iter()
        .map(|site| json!({"id": site["id"], "name": site["name"], "language": site["lang"], "homeUrl": site["baseUrl"]}))
        .collect();
    let mut entry = json!({
        "name": package["name"],
        "packageName": pkg,
        "extensionLib": LIB,
        "versionCode": code,
        "versionName": format!("{LIB}.{code}"),
        "contentWarning": warning(package["contentWarning"].as_i64().unwrap_or(0)),
        "resources": {"apkUrl": "", "iconUrl": icon_url(paths, pkg)?},
        "sources": sources,
        "wasm": wasm.0,
        "sha256": wasm.1,
        "engine": ENGINE,
    });
    if let Some(descriptor) = descriptor {
        entry
            .as_object_mut()
            .ok_or("invalid store entry")?
            .insert("descriptor".to_owned(), descriptor.clone());
    }
    Ok(entry)
}

fn crate_entries(paths: &Paths, krate: &Path) -> Result<Vec<Value>> {
    let name = krate
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    let has_wasm = krate.join("src/wasm.rs").is_file();
    let standalone = krate.join("extension.json");
    let sites = krate.join("sites");
    if !has_wasm || !(standalone.is_file() || sites.is_dir()) {
        return Ok(Vec::new());
    }
    let bytes = std::fs::read(paths.wasm.join(format!("{name}.wasm")))
        .map_err(|error| format!("{name}.wasm: {error}"))?;
    if !VERIFIED_WEBVIEW.contains(&name.as_str())
        && imports_webview(&bytes).map_err(|error| format!("{name}.wasm: {error}"))?
    {
        return Ok(Vec::new());
    }
    let wasm = publish_wasm(paths, &bytes)?;
    if standalone.is_file() {
        let file = read_json(&standalone)?;
        return Ok(vec![entry(
            paths,
            file.pointer("/package").unwrap_or(&serde_json::Value::Null),
            file.pointer("/sources").unwrap_or(&serde_json::Value::Null),
            &wasm,
            None,
        )?]);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&sites)
        .map_err(fail)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    files.sort();
    files
        .iter()
        .map(|path| {
            let descriptor = read_json(path)?;
            entry(
                paths,
                descriptor
                    .pointer("/package")
                    .unwrap_or(&serde_json::Value::Null),
                descriptor
                    .pointer("/sites")
                    .unwrap_or(&serde_json::Value::Null),
                &wasm,
                Some(&descriptor),
            )
        })
        .collect()
}

fn signing_key() -> Result<SigningKey> {
    let seed = std::env::var("STORE_SIGNING_KEY")
        .map_err(|_error| "STORE_SIGNING_KEY is not set (base64 of a 32-byte Ed25519 seed)")?;
    let bytes: [u8; 32] = STANDARD
        .decode(seed.trim())
        .ok()
        .and_then(|raw| raw.try_into().ok())
        .ok_or("STORE_SIGNING_KEY is not base64 of 32 bytes")?;
    Ok(SigningKey::from_bytes(&bytes))
}

fn build_index(paths: &Paths, key: &SigningKey, sequence: u64) -> Result<Vec<u8>> {
    let mut crates: Vec<PathBuf> = std::fs::read_dir(&paths.rust)
        .map_err(fail)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    crates.sort();
    let mut extensions = Vec::new();
    for krate in crates {
        extensions.extend(crate_entries(paths, &krate)?);
    }
    let index = json!({
        "name": "WASM Sources",
        "badgeLabel": "WASM",
        "signingKey": STANDARD.encode(key.verifying_key().as_bytes()),
        "contact": {"website": paths.base_url},
        "sequence": sequence,
        "extensionList": {"extensions": extensions},
    });
    let mut bytes = serde_json::to_vec_pretty(&index).map_err(fail)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn run(args: &[String]) -> Result<usize> {
    let [wasm, out, base_url] = args else {
        return Err("usage: store <wasm-dir> <out-dir> <base-url>".to_owned());
    };
    let paths = Paths {
        rust: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."),
        wasm: PathBuf::from(wasm),
        out: PathBuf::from(out),
        base_url: base_url.trim_end_matches('/').to_owned(),
    };
    let key = signing_key()?;
    let sequence = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(fail)?
        .as_secs();
    let bytes = build_index(&paths, &key, sequence)?;
    std::fs::write(paths.out.join("index.json"), &bytes).map_err(fail)?;
    let signature = STANDARD.encode(key.sign(&bytes).to_bytes());
    std::fs::write(paths.out.join("index.json.sig"), signature).map_err(fail)?;
    let index: Value = serde_json::from_slice(&bytes).map_err(fail)?;
    let count = index
        .pointer("/extensionList/extensions")
        .unwrap_or(&serde_json::Value::Null)
        .as_array()
        .map_or(0, Vec::len);
    let html = LANDING_HTML
        .replace("__INDEX_URL__", &format!("{}/index.json", paths.base_url))
        .replace("__COUNT__", &count.to_string());
    std::fs::write(paths.out.join("index.html"), html).map_err(fail)?;
    Ok(count)
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(count) => {
            println!("signed index.json with {count} extensions");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signature, Verifier};

    use super::*;

    fn component(name: &str) -> Vec<u8> {
        use wasm_encoder::{
            Component, ComponentImportSection, ComponentTypeRef, ComponentTypeSection,
            CustomSection, InstanceType,
        };

        let mut component = Component::new();
        if VERIFIED_WEBVIEW.contains(&name) || matches!(name, "achymanga" | "allanime") {
            let mut types = ComponentTypeSection::new();
            types.instance(&InstanceType::new());
            component.section(&types);
            let mut imports = ComponentImportSection::new();
            imports.import(
                "suwayomi:extension/webview@0.1.0",
                ComponentTypeRef::Instance(0),
            );
            component.section(&imports);
        }
        component.section(&CustomSection {
            name: "crate".into(),
            data: name.as_bytes().into(),
        });
        component.finish()
    }

    fn test_paths() -> Paths {
        let out = std::env::temp_dir().join(format!("store-test-{}", std::process::id()));
        std::fs::create_dir_all(&out).unwrap();
        let wasm = out.join("in");
        std::fs::create_dir_all(&wasm).unwrap();
        let rust = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        for krate in std::fs::read_dir(&rust).unwrap().flatten() {
            let name = krate.file_name().to_string_lossy().into_owned();
            if krate.path().join("src/wasm.rs").is_file() {
                std::fs::write(wasm.join(format!("{name}.wasm")), component(&name)).unwrap();
            }
        }
        Paths {
            rust,
            wasm,
            out,
            base_url: "https://example.org/store".to_owned(),
        }
    }

    #[test]
    fn index_keeps_64_bit_ids_and_verifies() {
        let paths = test_paths();
        let out = &paths.out;
        let key = SigningKey::from_bytes(&[5; 32]);
        let bytes = build_index(&paths, &key, 42).unwrap();
        let signature = Signature::from_bytes(&key.sign(&bytes).to_bytes());
        key.verifying_key().verify(&bytes, &signature).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(
            text.contains("562792527363909585"),
            "manhwaddict id lost precision"
        );
        let index: Value = serde_json::from_str(&text).unwrap();
        let entries = index
            .pointer("/extensionList/extensions")
            .unwrap()
            .as_array()
            .unwrap();
        let pilot = sha256_hex(&component("mangarawbest"));
        let published = entries
            .iter()
            .find(|entry| entry["packageName"] == "eu.kanade.tachiyomi.extension.ja.mangarawbest")
            .unwrap();
        assert_eq!(published["sha256"], pilot);
        assert_eq!(published["wasm"], format!("wasm/{pilot}.wasm"));
        assert!(out.join(format!("wasm/{pilot}.wasm")).is_file());
        assert!(
            !entries
                .iter()
                .any(|entry| entry["packageName"] == "eu.kanade.tachiyomi.extension.all.achymanga")
        );
        for pkg in [
            "eu.kanade.tachiyomi.extension.ar.dilar",
            "eu.kanade.tachiyomi.extension.ar.procomic",
            "eu.kanade.tachiyomi.extension.en.coffeemangaunoriginal",
            "eu.kanade.tachiyomi.extension.en.reimanga",
            "eu.kanade.tachiyomi.extension.en.spyfakku",
            "eu.kanade.tachiyomi.extension.en.webtoonlib",
            "eu.kanade.tachiyomi.extension.es.emperorscan",
            "eu.kanade.tachiyomi.extension.es.yupmanga",
        ] {
            let found = entries
                .iter()
                .find(|entry| entry["packageName"] == pkg)
                .unwrap_or_else(|| panic!("missing verified package {pkg}"));
            assert_eq!(
                *found.pointer("/resources/iconUrl").unwrap(),
                format!("https://example.org/store/icon/{pkg}.png")
            );
        }
        assert!(
            !entries
                .iter()
                .any(|entry| entry["packageName"] == "eu.kanade.tachiyomi.extension.en.allanime")
        );
        for crate_name in ["achymanga", "allanime"] {
            let unverified = sha256_hex(&component(crate_name));
            assert!(!out.join(format!("wasm/{unverified}.wasm")).exists());
        }
        let manhwaddict = entries
            .iter()
            .find(|e| e["packageName"] == "eu.kanade.tachiyomi.extension.en.manhwaddict")
            .unwrap();
        assert_eq!(
            *manhwaddict.pointer("/descriptor/sites/0/id").unwrap(),
            json!(562_792_527_363_909_585_i64)
        );
        assert_eq!(manhwaddict["sha256"], sha256_hex(&component("yiimanga")));
        assert!(
            out.join(format!("wasm/{}.wasm", sha256_hex(&component("yiimanga"))))
                .is_file()
        );
        for entry in entries {
            let url = entry
                .pointer("/resources/iconUrl")
                .unwrap()
                .as_str()
                .unwrap();
            let rel = url.strip_prefix("https://example.org/store/").unwrap();
            assert!(out.join(rel).is_file(), "missing published icon {rel}");
        }
        assert!(out.join("icon/default.png").is_file());
        assert!(entries.iter().any(|e| e["packageName"]
            == "eu.kanade.tachiyomi.extension.en.comix"
            && e.get("descriptor").is_none()));
        let mut pkgs: Vec<_> = entries.iter().map(|e| &e["packageName"]).collect();
        pkgs.sort_by_key(ToString::to_string);
        pkgs.dedup();
        assert_eq!(pkgs.len(), entries.len(), "duplicate package");
        std::fs::remove_dir_all(out).unwrap();
    }
}

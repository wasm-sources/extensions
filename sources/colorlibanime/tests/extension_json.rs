use std::path::Path;

use colorlibanime::sites::descriptor;

#[test]
fn descriptors_match_package_and_source_identity() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
    for (stem, id) in [
        ("komikzoid", 2_556_223_347_862_084_050),
        ("sektekomik", 7_081_372_932_062_301_579),
    ] {
        let config = descriptor(&dir.join(format!("{stem}.json"))).unwrap();
        let [site] = config.sites.as_slice() else {
            panic!("expected one source in {stem}");
        };
        assert_eq!(site.id, id);
        assert_eq!(site.lang, "id");
        assert_eq!(site.base_url, format!("https://01.{stem}.id"));
        assert_eq!(
            config.package.pkg,
            format!("eu.kanade.tachiyomi.extension.id.{stem}")
        );
        assert_eq!(config.package.name, site.name);
    }
}

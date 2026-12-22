use super::*;
use serde_json::json;
use std::fs;

const APACHE: &str = "Apache License\nVersion 2.0\nEND OF TERMS AND CONDITIONS";

struct Registry(PathBuf);

impl Registry {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("aster-notices-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn package(&self, name: &str, license: &str, files: &[(&str, &str)]) -> Package {
        let dir = self.0.join(name);
        fs::create_dir_all(&dir).unwrap();
        for (file, text) in files { fs::write(dir.join(file), text).unwrap(); }
        Package { name: name.into(), version: "1.0.0".into(), license: license.into(), dir, license_file: None }
    }
}

impl Drop for Registry {
    fn drop(&mut self) { fs::remove_dir_all(&self.0).unwrap(); }
}

#[test]
fn external_packages_in_the_dependency_tree_are_listed_once() {
    let package = |name: &str, version: &str, source: Option<&str>| json!({
        "name": name, "version": version, "source": source, "license": "MIT", "license_file": null, "manifest_path": format!("/registry/{name}/Cargo.toml"),
    });
    let metadata = json!({ "packages": [
        package("aster", "1.0.0", None), package("inner", "1.0.0", None), package("both", "1.0.0", Some("registry")),
        package("both", "2.0.0", Some("registry")), package("macros", "1.0.0", Some("registry")), package("unrelated", "1.0.0", Some("registry")),
    ] });
    let tree = "aster v1.0.0 (/src/aster)\nboth v2.0.0\nmacros v1.0.0 (proc-macro)\n\ninner v1.0.0 (/src/inner)\nboth v1.0.0\nboth v2.0.0 (*)\n";
    let names: Vec<_> = linked(tree, &metadata).unwrap().into_iter().map(|p| format!("{} {}", p.name, p.version)).collect();
    assert_eq!(names, ["both 1.0.0", "both 2.0.0", "macros 1.0.0"]);
    for tree in ["", "aster v1.0.0 (/src/aster)", "absent v1.0.0", "both"] { assert!(linked(tree, &metadata).is_err(), "{tree}"); }
}

#[test]
fn equal_texts_are_printed_once_and_every_package_is_listed() {
    let registry = Registry::new("equal");
    let packages = BTreeSet::from([
        registry.package("one", "MIT", &[("LICENSE", "Shared text\r\n"), ("lib.rs", "code"), ("license.rs", "code")]),
        registry.package("two", "MIT", &[("LICENSE-MIT.md", "Shared text\n"), ("NOTICE", "Second notice")]),
    ]);
    let notices = render(&["Console".into(), "Fonts".into()], &packages).unwrap();
    assert_eq!(notices.matches("Shared text").count(), 1);
    assert!(notices.contains("License text for: one 1.0.0, two 1.0.0\n\nShared text"));
    assert!(notices.contains("License text for: two 1.0.0\n\nSecond notice"));
    assert!(notices.contains("two 1.0.0 (MIT) https://crates.io/crates/two/1.0.0"));
    assert!(notices.contains("Console") && notices.contains("Fonts") && !notices.contains("code"));
}

#[test]
fn a_package_without_a_text_needs_a_license_the_file_already_contains() {
    let registry = Registry::new("missing");
    let apache = || registry.package("apache", "Apache-2.0", &[("LICENSE", APACHE)]);
    let render = |package: Package| super::render(&[], &BTreeSet::from([apache(), package]));
    let notices = render(registry.package("bare", "MIT OR Apache-2.0", &[])).unwrap();
    assert!(notices.contains("License text for: apache 1.0.0, bare 1.0.0\n\nApache License"));
    for license in ["MIT", "Apache-2.0 AND ISC", "Apache-2.0-custom"] {
        assert!(render(registry.package("bare", license, &[])).unwrap_err().contains("bare 1.0.0"), "{license}");
    }
}

#[test]
fn bundled_notices_exist_in_the_repository() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for file in BUNDLED { assert!(!read(&root.join(file)).unwrap().is_empty(), "{file}"); }
}

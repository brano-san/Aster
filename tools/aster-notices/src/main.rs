use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const PROGRAM: &str = "aster";
const BUNDLED: [&str; 3] = [
    "THIRD-PARTY-LICENSES.txt",
    "crates/aster-platform-linux/assets/LICENSE-AsterSans.txt",
    "crates/aster-platform-linux/assets/LICENSE-AsterIcons.txt",
];
const PREFIXES: [&str; 6] = ["license", "licence", "copying", "copyright", "notice", "unlicense"];
const SEPARATOR: &str = "\n\n================================================================================\n\n";

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Package {
    name: String,
    version: String,
    license: String,
    dir: PathBuf,
    license_file: Option<PathBuf>,
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value[key].as_str().ok_or_else(|| format!("cargo metadata has no {key}"))
}

fn list<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], String> {
    value[key].as_array().map(Vec::as_slice).ok_or_else(|| format!("cargo metadata has no {key}"))
}

fn linked(tree: &str, metadata: &Value) -> Result<BTreeSet<Package>, String> {
    let mut packages = HashMap::new();
    for package in list(metadata, "packages")? { packages.insert((text(package, "name")?, text(package, "version")?), package); }
    let mut result = BTreeSet::new();
    for line in tree.lines().filter(|line| !line.is_empty()) {
        let mut words = line.split(' ');
        let (name, version) = words.next().zip(words.next().and_then(|word| word.strip_prefix('v')))
            .ok_or_else(|| format!("unexpected line from cargo tree: {line}"))?;
        let package = packages.get(&(name, version)).ok_or_else(|| format!("{name} {version} is not described"))?;
        if package["source"].is_null() { continue; }
        let dir = Path::new(text(package, "manifest_path")?).parent().ok_or("a manifest has no folder")?.to_owned();
        result.insert(Package {
            name: name.to_owned(),
            version: version.to_owned(),
            license: package["license"].as_str().unwrap_or("see the license text").to_owned(),
            license_file: package["license_file"].as_str().map(|file| dir.join(file)),
            dir,
        });
    }
    if result.is_empty() { return Err(format!("cargo tree lists no packages for {PROGRAM}")); }
    Ok(result)
}

fn license_name(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    PREFIXES.iter().any(|prefix| name.starts_with(prefix)) && !name.ends_with(".rs")
}

fn read(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
    Ok(text.trim_start_matches('\u{feff}').trim_matches('\n').trim_end().to_owned())
}

fn license_texts(package: &Package) -> Result<BTreeSet<String>, String> {
    let entries = std::fs::read_dir(&package.dir).map_err(|e| format!("{}: {e}", package.dir.display()))?;
    let mut files: BTreeSet<PathBuf> = package.license_file.iter().cloned().collect();
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_file() && license_name(&path) { files.insert(path); }
    }
    let texts = files.iter().map(|path| read(path)).collect::<Result<BTreeSet<_>, _>>()?;
    Ok(texts.into_iter().filter(|text| !text.is_empty()).collect())
}

fn is_apache(text: &str) -> bool {
    text.trim_start().starts_with("Apache License") && text.contains("END OF TERMS AND CONDITIONS")
}

fn allows_apache(license: &str) -> bool {
    !license.contains(" AND ") && license.split([' ', '/', '(', ')']).any(|id| id == "Apache-2.0")
}

fn render(bundled: &[String], packages: &BTreeSet<Package>) -> Result<String, String> {
    let mut owners: BTreeMap<String, Vec<&Package>> = BTreeMap::new();
    let mut silent = Vec::new();
    for package in packages {
        let texts = license_texts(package)?;
        if texts.is_empty() { silent.push(package); }
        for text in texts { owners.entry(text).or_default().push(package); }
    }
    for package in silent {
        let apache = owners.iter_mut().find(|(text, _)| is_apache(text)).filter(|_| allows_apache(&package.license));
        let Some((_, users)) = apache else {
            return Err(format!("{} {} has no license text (declared: {})", package.name, package.version, package.license));
        };
        users.push(package);
        users.sort();
    }
    let mut parts = vec!["Aster contains the third-party components listed in this file.".to_owned()];
    parts.extend_from_slice(bundled);
    let crates: Vec<_> = packages.iter()
        .map(|p| format!("{} {} ({}) https://crates.io/crates/{}/{}", p.name, p.version, p.license, p.name, p.version)).collect();
    parts.push(format!("Rust packages\n\n{}", crates.join("\n")));
    let mut texts: Vec<_> = owners.into_iter().collect();
    texts.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    for (text, users) in texts {
        let users: Vec<_> = users.iter().map(|p| format!("{} {}", p.name, p.version)).collect();
        parts.push(format!("License text for: {}\n\n{text}", users.join(", ")));
    }
    Ok(parts.join(SEPARATOR) + "\n")
}

fn cargo(args: &[&str]) -> Result<Vec<u8>, String> {
    let program = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(program).args(args).arg("--locked")
        .stderr(std::process::Stdio::inherit()).output().map_err(|e| format!("cargo {}: {e}", args[0]))?;
    if !output.status.success() { return Err(format!("cargo {}: {}", args[0], output.status)); }
    Ok(output.stdout)
}

fn run(target: &str, output: &Path) -> Result<(), String> {
    let metadata = cargo(&["metadata", "--format-version", "1", "--filter-platform", target])?;
    let metadata = serde_json::from_slice(&metadata).map_err(|e| format!("cargo metadata: {e}"))?;
    let tree = cargo(&["tree", "-p", PROGRAM, "-e", "normal", "--target", target, "--prefix", "none"])?;
    let root = Path::new(text(&metadata, "workspace_root")?);
    let bundled = BUNDLED.iter().map(|file| read(&root.join(file))).collect::<Result<Vec<_>, _>>()?;
    let packages = linked(&String::from_utf8_lossy(&tree), &metadata)?;
    let notices = render(&bundled, &packages)?;
    if let Some(dir) = output.parent() { std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?; }
    std::fs::write(output, &notices).map_err(|e| format!("{}: {e}", output.display()))?;
    println!("{}: {} packages, {} bytes", output.display(), packages.len(), notices.len());
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [target, output] => run(target, Path::new(output)),
        _ => Err("usage: aster-notices <target-triple> <output-file>".to_owned()),
    };
    if let Err(error) = result {
        eprintln!("aster-notices: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
#[path = "../test/main.rs"]
mod tests;

use crate::guard::{read_prefix, read_small};
use globset::Glob;
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
use ignore::WalkBuilder;
use serde_json::Value as Json;
use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
};
use toml::Value;
const SKIP: &[&str] = &[
    "node_modules",
    ".venv",
    "venv",
    "site-packages",
    "vendor",
    "vendors",
    "third_party",
    "third-party",
    "external",
    "externals",
    "target",
    "dist",
    "build",
    "__pycache__",
    ".git",
    ".cache",
    ".tox",
    ".mypy_cache",
    "coverage",
    "generated",
    "gen",
];
fn supported(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|x| x.to_str()),
        Some("py" | "pyi" | "rs" | "ts" | "tsx" | "mts" | "cts")
    )
}
fn marker(p: &Path) -> bool {
    [
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "setup.cfg",
        "tsconfig.json",
    ]
    .iter()
    .any(|f| p.join(f).is_file())
}
fn read_toml(p: &Path) -> Option<Value> {
    read_small(p, MAX_CONFIG_BYTES).ok()?.parse().ok()
}
fn matches(p: &Path, pattern: &str) -> bool {
    Glob::new(pattern)
        .ok()
        .is_some_and(|g| g.compile_matcher().is_match(p))
}
fn strings(v: Option<&Value>) -> impl Iterator<Item = &str> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}
fn js_strings(v: Option<&Json>) -> impl Iterator<Item = &str> {
    v.and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
}
fn jsonc(s: &str) -> Result<Json, serde_json::Error> {
    let mut out = Vec::new();
    let mut string = false;
    let mut esc = false;
    let mut it = s.bytes().peekable();
    while let Some(b) = it.next() {
        if string {
            out.push(b);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                string = false;
            }
            continue;
        }
        match b {
            b'"' => {
                string = true;
                out.push(b);
            }
            b'/' if it.peek() == Some(&b'/') => {
                it.next();
                for c in it.by_ref() {
                    if c == b'\n' {
                        out.push(c);
                        break;
                    }
                }
            }
            b'/' if it.peek() == Some(&b'*') => {
                it.next();
                let mut prev = 0;
                for c in it.by_ref() {
                    if prev == b'*' && c == b'/' {
                        break;
                    }
                    prev = c;
                }
                out.push(b' ');
            }
            _ => out.push(b),
        }
    }
    string = false;
    esc = false;
    let mut clean = Vec::new();
    for (i, &b) in out.iter().enumerate() {
        if string {
            clean.push(b);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                string = false;
            }
            continue;
        }
        if b == b'"' {
            string = true;
        }
        if b == b','
            && matches!(
                out[i + 1..].iter().find(|c| !c.is_ascii_whitespace()),
                Some(b']' | b'}')
            )
        {
            continue;
        }
        clean.push(b);
    }
    serde_json::from_slice(&clean)
}
fn generated(p: &Path) -> bool {
    let name = p.file_name().and_then(|x| x.to_str()).unwrap_or("");
    if name.ends_with(".generated.ts")
        || name.ends_with(".generated.rs")
        || name.ends_with("_pb2.py")
    {
        return true;
    }
    let Ok(b) = read_prefix(p, 8192) else {
        return true;
    };
    String::from_utf8_lossy(&b).lines().take(20).any(|l| {
        let l = l.trim_start();
        if !l
            .as_bytes()
            .first()
            .is_some_and(|b| matches!(b, b'#' | b'/' | b'*'))
        {
            return false;
        }
        let l = l.to_ascii_lowercase();
        [
            "@generated",
            "auto-generated",
            "automatically generated",
            "code generated",
            "do not edit",
        ]
        .iter()
        .any(|x| l.contains(x))
    })
}
fn workspace(p: &Path) -> (Vec<String>, Vec<String>) {
    let c = read_toml(&p.join("Cargo.toml"));
    let w = c.as_ref().and_then(|v| v.get("workspace"));
    let js = read_small(&p.join("package.json"), MAX_CONFIG_BYTES)
        .ok()
        .and_then(|s| jsonc(&s).ok());
    let npm = js.as_ref().and_then(|v| v.get("workspaces"));
    let members = strings(w.and_then(|v| v.get("members")))
        .chain(js_strings(npm.and_then(|v| {
            if v.is_array() {
                Some(v)
            } else {
                v.get("packages")
            }
        })))
        .map(str::to_owned)
        .collect();
    let excludes = strings(w.and_then(|v| v.get("exclude")))
        .map(str::to_owned)
        .collect();
    (members, excludes)
}
struct TsScope {
    dir: PathBuf,
    files: Vec<String>,
    includes: Vec<String>,
    excludes: Vec<String>,
    defaults: bool,
}
fn ts_pattern(p: &Path, g: &str, dir: &Path) -> bool {
    if g.starts_with('/') || g.split('/').any(|x| x == "..") {
        return false;
    }
    let g = g.strip_prefix("./").unwrap_or(g);
    matches(p, g)
        || (!g.contains('*')
            && !g.contains('?')
            && (dir.join(g).is_dir() || Path::new(g).extension().is_none())
            && p.starts_with(g))
}
impl TsScope {
    fn allows(&self, p: &Path) -> Option<bool> {
        let rel = p.strip_prefix(&self.dir).ok()?;
        if self
            .files
            .iter()
            .any(|f| rel == Path::new(f.strip_prefix("./").unwrap_or(f)))
        {
            return Some(true);
        }
        if self.excludes.iter().any(|x| ts_pattern(rel, x, &self.dir)) {
            return Some(false);
        }
        Some(self.defaults || self.includes.iter().any(|x| ts_pattern(rel, x, &self.dir)))
    }
}
fn ts_config(
    root: &Path,
    p: &Path,
    seen: &mut HashSet<PathBuf>,
    outputs: &mut Vec<PathBuf>,
    refs: &mut BTreeSet<PathBuf>,
    scopes: &mut Vec<TsScope>,
    warnings: &mut Vec<String>,
) {
    let Ok(p) = p.canonicalize() else { return };
    if !p.starts_with(root) || !seen.insert(p.clone()) {
        return;
    }
    let dir = p.parent().unwrap_or(root);
    let Some(cfg) = read_small(&p, MAX_CONFIG_BYTES)
        .ok()
        .and_then(|s| jsonc(&s).ok())
    else {
        warnings.push(format!(
            "cannot read TypeScript config {}; limiting discovery",
            p.display()
        ));
        scopes.push(TsScope {
            dir: dir.to_path_buf(),
            files: Vec::new(),
            includes: Vec::new(),
            excludes: Vec::new(),
            defaults: false,
        });
        return;
    };
    for key in ["outDir", "declarationDir", "outFile"] {
        if let Some(s) = cfg
            .get("compilerOptions")
            .and_then(|v| v.get(key))
            .and_then(Json::as_str)
        {
            let output = dir.join(s);
            let clean = normalize(&output);
            if clean.starts_with(root) && clean != root {
                outputs.push(clean);
            }
        }
    }
    if cfg.get("include").is_some() || cfg.get("files").is_some() || cfg.get("exclude").is_some() {
        let includes = js_strings(cfg.get("include")).map(str::to_owned).collect();
        let files = js_strings(cfg.get("files")).map(str::to_owned).collect();
        let excludes = js_strings(cfg.get("exclude")).map(str::to_owned).collect();
        scopes.push(TsScope {
            dir: dir.to_path_buf(),
            includes,
            files,
            excludes,
            defaults: cfg.get("include").is_none() && cfg.get("files").is_none(),
        });
    }
    let ext = cfg.get("extends");
    for e in ext
        .and_then(Json::as_str)
        .into_iter()
        .chain(js_strings(ext))
    {
        if e.starts_with('.') {
            let e = dir.join(e);
            let e = if e.exists() {
                e
            } else {
                PathBuf::from(format!("{}.json", e.display()))
            };
            ts_config(root, &e, seen, outputs, refs, scopes, warnings);
        } else {
            warnings.push(format!(
                "not resolving external TypeScript extends in {}",
                p.display()
            ));
        }
    }
    for v in cfg
        .get("references")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(x) = v.get("path").and_then(Json::as_str) {
            let path = dir.join(x);
            let target = if path.is_dir() {
                path.join("tsconfig.json")
            } else {
                path
            };
            if let Ok(c) = target.canonicalize() {
                if c.starts_with(root) {
                    if let Some(parent) = c.parent() {
                        refs.insert(parent.to_path_buf());
                    }
                    ts_config(root, &c, seen, outputs, refs, scopes, warnings);
                }
            }
        }
    }
}
fn normalize(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in p.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            _ => out.push(part.as_os_str()),
        }
    }
    out
}
pub fn discover(
    start: &Path,
    explicit: bool,
) -> Result<(PathBuf, Vec<PathBuf>, usize, Vec<String>), String> {
    let start_abs = if start.is_absolute() {
        start.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(start)
    };
    if start_abs.ancestors().any(|p| {
        p.symlink_metadata()
            .ok()
            .is_some_and(|m| m.file_type().is_symlink())
    }) {
        return Err("symbolic link is outside the edit scope".into());
    }
    let start = start_abs.canonicalize().map_err(|e| e.to_string())?;
    let single = if start.is_file() {
        if !supported(&start) {
            return Err(format!("unsupported file {}", start.display()));
        }
        Some(start.clone())
    } else {
        None
    };
    let start = if single.is_some() {
        start.parent().unwrap_or(&start).to_path_buf()
    } else {
        start
    };
    if start
        .components()
        .any(|c| c.as_os_str().to_str().is_some_and(|s| SKIP.contains(&s)))
    {
        return Ok((
            start,
            Vec::new(),
            1,
            vec!["excluded non-first-party path".into()],
        ));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut root = None;
    for p in start.ancestors() {
        if p.parent().is_none() || Some(p) == home.as_deref() {
            break;
        }
        if marker(p) {
            if root.is_none() {
                root = Some(p.to_path_buf());
            }
            let (members, exclude) = workspace(p);
            if start.strip_prefix(p).ok().is_some_and(|rel| {
                rel.ancestors().any(|a| {
                    members.iter().any(|s| matches(a, s)) && !exclude.iter().any(|s| matches(a, s))
                })
            }) {
                root = Some(p.to_path_buf());
            }
        }
        if p.join(".git").exists() {
            if root.is_none() {
                root = Some(p.to_path_buf());
            }
            break;
        }
    }
    let root = root
        .or_else(|| {
            if explicit && start.parent().is_some() && Some(start.as_path()) != home.as_deref() {
                Some(start.clone())
            } else {
                None
            }
        })
        .ok_or("no safe project root; provide an explicit project path")?;
    let (members, exclude) = workspace(&root);
    let mut outputs = Vec::new();
    let mut refs = BTreeSet::new();
    let mut warnings = Vec::new();
    let mut configs = HashSet::new();
    let mut scopes = Vec::new();
    if let Some(v) = read_toml(&root.join("Cargo.toml")) {
        for sec in ["dependencies", "dev-dependencies", "build-dependencies"] {
            if let Some(t) = v.get(sec).and_then(Value::as_table) {
                for d in t.values() {
                    if let Some(s) = d.get("path").and_then(Value::as_str) {
                        let p = normalize(&root.join(s));
                        if p.starts_with(&root)
                            && p != root
                            && p.strip_prefix(&root)
                                .ok()
                                .is_some_and(|rel| !members.iter().any(|g| matches(rel, g)))
                        {
                            outputs.push(p);
                        }
                    }
                }
            }
        }
    }
    for conf in [".cargo/config.toml", ".cargo/config"] {
        if let Some(s) = read_toml(&root.join(conf))
            .as_ref()
            .and_then(|v| v.get("build"))
            .and_then(|v| v.get("target-dir"))
            .and_then(Value::as_str)
        {
            let p = normalize(&root.join(s));
            if p.starts_with(&root) && p != root {
                outputs.push(p);
            }
        }
    }
    let mut paths = Vec::new();
    let mut rejected = 0;
    let mut walk = WalkBuilder::new(&root);
    walk.hidden(false)
        .require_git(false)
        .follow_links(false)
        .parents(false)
        .git_global(false);
    let prefix = root.clone();
    let excluded_patterns = exclude.clone();
    let selected_file = single.clone();
    walk.filter_entry(move |e| {
        if e.depth() == 0 {
            return true;
        }
        if let Some(target) = &selected_file {
            let is_directory = e.file_type().is_some_and(|t| t.is_dir());
            if is_directory {
                if !target.starts_with(e.path()) {
                    return false;
                }
            } else if e.path() != target
                && !e
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("tsconfig") && n.ends_with(".json"))
            {
                return false;
            }
        }
        let rel = e.path().strip_prefix(&prefix).unwrap_or(e.path());
        !e.file_type().is_some_and(|k| k.is_dir())
            || !(e.file_name().to_str().is_some_and(|n| SKIP.contains(&n))
                || excluded_patterns.iter().any(|p| matches(rel, p))
                || e.path().join(".git").exists())
    });
    let mut iter = walk.build();
    while let Some(entry) = iter.next() {
        let e = match entry {
            Ok(e) => e,
            Err(e) => {
                warnings.push(e.to_string());
                continue;
            }
        };
        if e.depth() == 0 {
            continue;
        }
        let p = e.path();
        let rel = p.strip_prefix(&root).unwrap_or(p);
        if exclude.iter().any(|s| matches(rel, s))
            || p.components()
                .skip(root.components().count())
                .any(|c| c.as_os_str().to_str().is_some_and(|s| SKIP.contains(&s)))
        {
            if supported(p) && e.file_type().is_some_and(|t| t.is_file()) {
                rejected += 1;
            }
            continue;
        }
        if e.file_type().is_some_and(|t| t.is_dir()) {
            continue;
        }
        if e.file_type().is_some_and(|t| t.is_symlink()) {
            rejected += usize::from(supported(p));
            continue;
        }
        if !e.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        if e.file_name()
            .to_str()
            .is_some_and(|n| n.starts_with("tsconfig") && n.ends_with(".json"))
        {
            ts_config(
                &root,
                p,
                &mut configs,
                &mut outputs,
                &mut refs,
                &mut scopes,
                &mut warnings,
            );
        }
        if supported(p) {
            paths.push(p.to_path_buf());
        }
    }
    paths.retain(|p| {
        let dev_layout = p.strip_prefix(&root).ok().is_some_and(|r| {
            r.components().any(|c| {
                matches!(
                    c.as_os_str().to_str(),
                    Some(
                        "tests"
                            | "test"
                            | "__tests__"
                            | "examples"
                            | "scripts"
                            | "tools"
                            | "benchmarks"
                            | "benches"
                    )
                )
            })
        });
        let ts = matches!(
            p.extension().and_then(|s| s.to_str()),
            Some("ts" | "tsx" | "mts" | "cts")
        );
        let nearest = scopes
            .iter()
            .filter(|s| p.starts_with(&s.dir))
            .map(|s| s.dir.components().count())
            .max();
        let near = scopes
            .iter()
            .filter(|s| p.starts_with(&s.dir) && Some(s.dir.components().count()) == nearest);
        let excluded_by_config = near.clone().any(|s| {
            let rel = p.strip_prefix(&s.dir).unwrap_or(p);
            s.excludes.iter().any(|x| ts_pattern(rel, x, &s.dir))
        });
        let config_allows = !ts
            || !excluded_by_config
                && (dev_layout || near.clone().all(|s| s.allows(p) == Some(true)));
        let allowed = config_allows
            && !outputs.iter().any(|x| p.starts_with(x))
            && !generated(p)
            && p.parent()
                .into_iter()
                .flat_map(Path::ancestors)
                .take_while(|a| *a != root.as_path())
                .all(|a| {
                    if a.join(".git").exists() {
                        return false;
                    }
                    let rel = a.strip_prefix(&root).unwrap_or(a);
                    !marker(a) || refs.contains(a) || members.iter().any(|s| matches(rel, s))
                });
        if !allowed {
            rejected += 1;
        }
        allowed
    });
    if let Some(file) = single {
        paths.retain(|p| *p == file);
        if paths.is_empty() {
            warnings.push(format!(
                "explicit file outside source scope: {}",
                file.display()
            ));
        }
    }
    paths.sort();
    paths.dedup();
    warnings.sort();
    warnings.dedup();
    if rejected > 0 {
        warnings.push(format!(
            "{rejected} candidate files excluded by source scope or generated-file rules"
        ));
    }
    Ok((root, paths, rejected, warnings))
}

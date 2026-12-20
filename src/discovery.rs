use crate::guard::{read_prefix, read_small};
use globset::GlobBuilder;
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
use ignore::WalkBuilder;
use serde_json::Value as Json;
use std::path::{Path, PathBuf};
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
    crate::language::Language::from_path(p).is_some()
}

fn is_tsconfig(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("tsconfig") && n.ends_with(".json"))
}

fn skipped(p: &Path) -> bool {
    p.components()
        .any(|c| c.as_os_str().to_str().is_some_and(|s| SKIP.contains(&s)))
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
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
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
mod cargo;
mod jsonc;
mod typescript;
use jsonc::jsonc;

fn generated(p: &Path) -> Result<bool, String> {
    let name = p.file_name().and_then(|x| x.to_str()).unwrap_or("");
    if name.ends_with(".generated.ts")
        || name.ends_with(".generated.rs")
        || name.ends_with("_pb2.py")
    {
        return Ok(true);
    }
    let b = read_prefix(p, 8192).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(String::from_utf8_lossy(&b).lines().take(20).any(|l| {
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
    }))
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

fn project_root(start: &Path, explicit: bool) -> Result<PathBuf, String> {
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
    root.or_else(|| {
        if explicit && start.parent().is_some() && Some(start) != home.as_deref() {
            Some(start.to_path_buf())
        } else {
            None
        }
    })
    .ok_or("no safe project root; provide an explicit project path".into())
}

fn entries(root: &Path, single: Option<PathBuf>, exclude: &[String]) -> ignore::Walk {
    let mut walk = WalkBuilder::new(root);
    walk.hidden(false)
        .require_git(false)
        .follow_links(false)
        .parents(false)
        .git_global(false);
    let root = root.to_path_buf();
    let exclude = exclude.to_vec();
    walk.filter_entry(move |e| {
        if e.depth() == 0 {
            return true;
        }
        let path = e.path();
        if !e.file_type().is_some_and(|t| t.is_dir()) {
            return single
                .as_ref()
                .is_none_or(|target| path == target || is_tsconfig(path));
        }
        let rel = path.strip_prefix(&root).unwrap_or(path);
        single.as_ref().is_none_or(|file| file.starts_with(path))
            && !skipped(rel)
            && !exclude.iter().any(|pattern| matches(rel, pattern))
            && !path.join(".git").exists()
    });
    walk.build()
}

pub struct Discovery {
    pub root: PathBuf,
    pub files: Vec<PathBuf>,
    pub excluded: usize,
    pub warnings: Vec<String>,
}
pub fn discover(start: &Path, explicit: bool) -> Result<Discovery, String> {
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

    let metadata = start.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err(format!(
            "expected a regular file or directory: {}",
            start.display()
        ));
    }
    let single = if metadata.is_file() {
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
    if skipped(&start) {
        return Ok(Discovery {
            root: start,
            files: Vec::new(),
            excluded: 1,
            warnings: vec!["excluded non-first-party path".into()],
        });
    }
    let root = project_root(&start, explicit)?;
    let (members, exclude) = workspace(&root);
    let mut ts = typescript::Configs::default();
    let cargo_outputs = cargo::outputs(&root, &members);
    let mut candidates = Vec::new();
    let mut rejected = 0;
    for entry in entries(&root, single.clone(), &exclude) {
        let e = entry.map_err(|err| err.to_string())?;
        if e.depth() == 0 {
            continue;
        }
        let p = e.path();
        let Some(kind) = e.file_type() else {
            continue;
        };
        if !kind.is_file() && !kind.is_symlink() {
            continue;
        }
        let rel = p.strip_prefix(&root).unwrap_or(p);
        if skipped(rel) || exclude.iter().any(|pattern| matches(rel, pattern)) {
            rejected += usize::from(kind.is_file() && supported(p));
        } else if kind.is_symlink() {
            rejected += usize::from(supported(p));
        } else if is_tsconfig(p) {
            ts.load(&root, p);
        } else if supported(p) {
            candidates.push(p.to_path_buf());
        }
    }

    // Configs can appear after their sources in the directory walk.
    let mut paths = Vec::new();
    for candidate in candidates {
        let p = candidate.as_path();
        let allowed = ts.allowed(p, &root)
            && !cargo_outputs
                .iter()
                .chain(&ts.outputs)
                .any(|x| p.starts_with(x))
            && p.parent()
                .into_iter()
                .flat_map(Path::ancestors)
                .take_while(|a| *a != root.as_path())
                .all(|a| {
                    if a.join(".git").exists() {
                        return false;
                    }
                    let rel = a.strip_prefix(&root).unwrap_or(a);
                    !marker(a) || ts.refs.contains(a) || members.iter().any(|s| matches(rel, s))
                })
            && !generated(p)?;
        if allowed {
            paths.push(candidate);
        } else {
            rejected += 1;
        }
    }

    let mut warnings = ts.warnings;
    if let Some(file) = single {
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

    Ok(Discovery {
        root,
        files: paths,
        excluded: rejected,
        warnings,
    })
}

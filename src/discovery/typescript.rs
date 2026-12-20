use super::{js_strings, jsonc, matches, normalize, read_small, MAX_CONFIG_BYTES};
use serde_json::Value as Json;
use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
};
pub(super) struct TsScope {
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
        Some(self.defaults || self.includes.iter().any(|x| ts_pattern(rel, x, &self.dir)))
    }
}
pub(super) fn ts_config(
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

pub(super) fn allowed(p: &Path, root: &Path, scopes: &[TsScope]) -> bool {
    if !matches!(
        p.extension().and_then(|s| s.to_str()),
        Some("ts" | "tsx" | "mts" | "cts")
    ) {
        return true;
    }
    let dev_layout = p.strip_prefix(root).ok().is_some_and(|r| {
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
    let nearest = scopes
        .iter()
        .filter(|s| p.starts_with(&s.dir))
        .map(|s| s.dir.components().count())
        .max();
    let mut near = scopes
        .iter()
        .filter(|s| p.starts_with(&s.dir) && Some(s.dir.components().count()) == nearest);
    let excluded_by_config = near.clone().any(|s| {
        let rel = p.strip_prefix(&s.dir).unwrap_or(p);
        // An excluded directory also excludes every file below it.
        s.excludes.iter().any(|x| {
            rel.ancestors()
                .filter(|a| !a.as_os_str().is_empty())
                .any(|a| ts_pattern(a, x, &s.dir))
        })
    });

    !excluded_by_config && (dev_layout || near.all(|s| s.allows(p) == Some(true)))
}

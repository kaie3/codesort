use super::{js_strings, jsonc, matches, normalize, read_small, MAX_CONFIG_BYTES};
use serde_json::Value as Json;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};
#[derive(Default)]
struct TsScope {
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
    fn allows(&self, dir: &Path, rel: &Path, dev_layout: bool) -> bool {
        // Excluding a directory also excludes its descendants.
        let excluded = self.excludes.iter().any(|pattern| {
            rel.ancestors()
                .take_while(|a| !a.as_os_str().is_empty())
                .any(|a| ts_pattern(a, pattern, dir))
        });
        !excluded
            && (dev_layout
                || self.defaults
                || self
                    .files
                    .iter()
                    .any(|f| rel == Path::new(f.strip_prefix("./").unwrap_or(f)))
                || self
                    .includes
                    .iter()
                    .any(|pattern| ts_pattern(rel, pattern, dir)))
    }
}

#[derive(Default)]
pub(super) struct Configs {
    seen: HashSet<PathBuf>,
    scopes: HashMap<PathBuf, Vec<TsScope>>,
    pub(super) outputs: Vec<PathBuf>,
    pub(super) refs: BTreeSet<PathBuf>,
    pub(super) warnings: Vec<String>,
}

impl Configs {
    pub(super) fn load(&mut self, root: &Path, p: &Path) {
        let mut pending = vec![p.to_path_buf()];
        while let Some(path) = pending.pop() {
            self.load_one(root, &path, &mut pending);
        }
    }

    fn load_one(&mut self, root: &Path, p: &Path, pending: &mut Vec<PathBuf>) {
        let Ok(p) = p.canonicalize() else { return };
        if !p.starts_with(root) || !self.seen.insert(p.clone()) {
            return;
        }
        let dir = p.parent().unwrap_or(root);
        let Some(cfg) = read_small(&p, MAX_CONFIG_BYTES)
            .ok()
            .and_then(|s| jsonc(&s).ok())
        else {
            self.warnings.push(format!(
                "cannot read TypeScript config {}; limiting discovery",
                p.display()
            ));
            self.scopes
                .entry(dir.to_owned())
                .or_default()
                .push(TsScope::default());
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
                    self.outputs.push(clean);
                }
            }
        }
        if cfg.get("include").is_some()
            || cfg.get("files").is_some()
            || cfg.get("exclude").is_some()
        {
            let includes = js_strings(cfg.get("include")).map(str::to_owned).collect();
            let files = js_strings(cfg.get("files")).map(str::to_owned).collect();
            let excludes = js_strings(cfg.get("exclude")).map(str::to_owned).collect();
            self.scopes
                .entry(dir.to_owned())
                .or_default()
                .push(TsScope {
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
                pending.push(e);
            } else {
                self.warnings.push(format!(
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
                            self.refs.insert(parent.to_path_buf());
                        }
                        pending.push(c);
                    }
                }
            }
        }
    }

    pub(super) fn allowed(&self, p: &Path, root: &Path) -> bool {
        use crate::language::Language;
        if !matches!(
            Language::from_path(p),
            Some(Language::TypeScript | Language::Tsx)
        ) {
            return true;
        }
        let Some((dir, scopes)) = p
            .ancestors()
            .find_map(|dir| self.scopes.get(dir).map(|s| (dir, s)))
        else {
            return true;
        };
        let dev_dirs = [
            "tests",
            "test",
            "__tests__",
            "examples",
            "scripts",
            "tools",
            "benchmarks",
            "benches",
        ];
        let dev_layout = p.strip_prefix(root).is_ok_and(|rel| {
            rel.components().any(|c| {
                c.as_os_str()
                    .to_str()
                    .is_some_and(|s| dev_dirs.contains(&s))
            })
        });
        let rel = p.strip_prefix(dir).expect("scope is an ancestor");
        scopes.iter().all(|s| s.allows(dir, rel, dev_layout))
    }
}

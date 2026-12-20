use super::{matches, normalize, read_toml};
use std::path::{Path, PathBuf};
use toml::Value;
pub(super) fn outputs(root: &Path, members: &[String]) -> Vec<PathBuf> {
    let mut outputs = Vec::new();
    if let Some(v) = read_toml(&root.join("Cargo.toml")) {
        for sec in ["dependencies", "dev-dependencies", "build-dependencies"] {
            if let Some(t) = v.get(sec).and_then(Value::as_table) {
                for d in t.values() {
                    if let Some(s) = d.get("path").and_then(Value::as_str) {
                        let p = normalize(&root.join(s));
                        if p.starts_with(root)
                            && p != root
                            && p.strip_prefix(root)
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
            if p.starts_with(root) && p != root {
                outputs.push(p);
            }
        }
    }
    outputs
}

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_codesort"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}
fn put(root: &Path, name: &str, s: &str) {
    let p = root.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, s).unwrap();
}
fn ok(o: Output) -> Output {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    o
}
#[test]
fn diff_and_check_do_not_write_and_default_is_idempotent() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let src = "def z():\r\n    return 'あ'\r\n\r\ndef a():\r\n    return 2\r\n";
    put(p, "a.py", src);
    assert_eq!(run(p, &["--check", "a.py"]).status.code(), Some(1));
    assert!(!ok(run(p, &["--diff", "a.py"])).stdout.is_empty());
    assert_eq!(fs::read_to_string(p.join("a.py")).unwrap(), src);
    ok(run(p, &["a.py"]));
    let s = fs::read_to_string(p.join("a.py")).unwrap();
    assert!(
        s.starts_with("def a") && s.contains("あ") && s.replace("\r\n", "").find('\n').is_none(),
        "{s:?}"
    );
    ok(run(p, &["--check", "a.py"]));
}
#[test]
fn order_sensitive_and_invalid_source_are_preserved() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let s = "d = {\"z\": 1, \"a\": 2}\nassert list(d) == [\"z\", \"a\"]\n";
    put(p, "ordered.py", s);
    ok(run(p, &["ordered.py"]));
    assert_eq!(fs::read_to_string(p.join("ordered.py")).unwrap(), s);
    let s = "def broken(:\n";
    put(p, "broken.py", s);
    assert_eq!(run(p, &["broken.py"]).status.code(), Some(2));
    assert_eq!(fs::read_to_string(p.join("broken.py")).unwrap(), s);
}
#[test]
fn discovers_first_party_and_excludes_managed_paths() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::create_dir(p.join(".git")).unwrap();
    put(
        p,
        "pyproject.toml",
        "[project]\nname = 'sample'\nversion = '0.0.0'\n",
    );
    put(p, ".gitignore", "ignored.py\n");
    put(p, "src/pkg/module.py", "value = 1\n");
    put(p, "tests/test_sample.py", "value = 1\n");
    put(p, "vendor/not_first_party.py", "value = 1\n");
    put(p, "ignored.py", "value = 1\n");
    let o = ok(run(p, &["--list-files"]));
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(
        s.contains("module.py") && s.contains("test_sample.py"),
        "{s}"
    );
    assert!(
        !s.contains("not_first_party.py") && !s.contains("ignored.py"),
        "{s}"
    );
}
#[test]
fn sequences_require_explicit_permission() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "a.py", "value = [10, 2, 1]\n");
    ok(run(p, &["--check", "a.py"]));
    ok(run(p, &["--sequences", "a.py"]));
    assert_eq!(
        fs::read_to_string(p.join("a.py")).unwrap(),
        "value = [1, 2, 10]\n"
    );
}
#[test]
fn top_down_calls_and_other_languages() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    for (name, src, first) in [
        (
            "a.rs",
            "fn a_helper() {}\nfn z_start() { a_helper(); }\n",
            "fn z_start",
        ),
        (
            "a.ts",
            "function aHelper() {}\nfunction zStart() { aHelper(); }\n",
            "function zStart",
        ),
        (
            "a.py",
            "def a_helper():\n    pass\n\ndef z_start():\n    a_helper()\n",
            "def z_start",
        ),
    ] {
        put(p, name, src);
        ok(run(p, &[name]));
        let result = fs::read_to_string(p.join(name)).unwrap();
        assert!(result.starts_with(first), "{name}: {result}");
        ok(run(p, &["--check", name]));
    }
}
#[test]
fn overload_implementation_stays_next_to_signatures() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let src = "class C {\n  z(n: number): number;\n  z(s: string): string;\n  z(x: number | string) { return x; }\n  a() { return true; }\n}\n";
    put(p, "a.ts", src);
    ok(run(p, &["a.ts"]));
    assert_eq!(fs::read_to_string(p.join("a.ts")).unwrap(), src);
}
#[test]
fn explicit_file_still_respects_exclusions_and_symlink_ancestors() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "pyproject.toml", "[project]\nname = 'sample'\n");
    put(p, ".gitignore", "ignored.py\n");
    let src = "def z():\n    pass\n\ndef a():\n    pass\n";
    put(p, "ignored.py", src);
    ok(run(p, &["ignored.py"]));
    assert_eq!(fs::read_to_string(p.join("ignored.py")).unwrap(), src);
    #[cfg(unix)]
    {
        let other = tempfile::tempdir().unwrap();
        put(other.path(), "external.py", src);
        std::os::unix::fs::symlink(other.path(), p.join("alias")).unwrap();
        assert_eq!(run(p, &["alias/external.py"]).status.code(), Some(2));
        assert_eq!(
            fs::read_to_string(other.path().join("external.py")).unwrap(),
            src
        );
    }
}
#[test]
fn broken_tsconfig_narrows_discovery() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "tsconfig.json", "{broken");
    put(p, "feature/a.ts", "function f() {}\n");
    let o = ok(run(p, &["--list-files"]));
    assert!(!String::from_utf8_lossy(&o.stdout).contains("a.ts"));
    assert!(String::from_utf8_lossy(&o.stderr).contains("limiting discovery"));
}
#[test]
fn rust_plain_initializers_sort_but_effectful_ones_do_not() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(
        p,
        "a.rs",
        "fn f(){ let _ = Data { y: 2, x: 1 }; let _ = Data { y: first(), x: second() }; }\n",
    );
    ok(run(p, &["a.rs"]));
    let result = fs::read_to_string(p.join("a.rs")).unwrap();
    assert!(result.contains("Data { x: 1, y: 2 }"), "{result}");
    assert!(
        result.contains("Data { y: first(), x: second() }"),
        "{result}"
    );
    ok(run(p, &["--check", "a.rs"]));
}
#[test]
fn typescript_plain_named_function_exports_sort() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(
        p,
        "a.ts",
        "export function z() {}\nexport function a() {}\n",
    );
    ok(run(p, &["a.ts"]));
    let result = fs::read_to_string(p.join("a.ts")).unwrap();
    assert!(result.starts_with("export function a"), "{result}");
}
#[test]
fn rust_workspace_includes_member_but_not_excluded_crate() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(
        p,
        "Cargo.toml",
        "[workspace]\nmembers = ['packages/*']\nexclude = ['packages/foreign']\n",
    );
    for (name, file) in [("app", "ours.rs"), ("foreign", "foreign.rs")] {
        put(
            p,
            &format!("packages/{name}/Cargo.toml"),
            "[package]\nname = 'pkg'\n",
        );
        put(
            p,
            &format!("packages/{name}/src/{file}"),
            "fn source() {}\n",
        );
    }
    let o = ok(run(&p.join("packages/app/src"), &["--list-files"]));
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(s.contains("ours.rs") && !s.contains("foreign.rs"), "{s}");
}
#[test]
fn exported_overloads_remain_contiguous() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let source="export function zebra(x: string): string;\nexport function zebra(x: number): number;\nexport function zebra(x: string | number) { return x; }\nexport function alpha() {}\n";
    put(p, "a.ts", source);
    ok(run(p, &["a.ts"]));
    assert_eq!(fs::read_to_string(p.join("a.ts")).unwrap(), source);
}
#[test]
fn ts_config_exclusion_applies_to_dev_layout() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(
        p,
        "tsconfig.json",
        r#"{"include":["src"],"exclude":["tests/vendor-example"]}"#,
    );
    put(p, "src/core.ts", "function a() {}\n");
    put(p, "tests/local.ts", "function a() {}\n");
    put(p, "tests/vendor-example/copied.ts", "function a() {}\n");
    let o = ok(run(p, &["--list-files"]));
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(
        s.contains("core.ts") && s.contains("local.ts") && !s.contains("copied.ts"),
        "{s}"
    );
}
#[test]
fn typescript_decorator_stays_on_original_method() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let source = "class Example {\n  @mark\n  zebra() {}\n  alpha() {}\n}\n";
    put(p, "a.ts", source);
    ok(run(p, &["a.ts"]));
    assert_eq!(fs::read_to_string(p.join("a.ts")).unwrap(), source);
}

#[cfg(unix)]
#[test]
fn write_guards_preserve_permissions_and_reject_readonly_or_special_modes() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "pyproject.toml", "[project]\nname = 'fixture'\n");
    let src = "def z():\n    pass\n\ndef a():\n    pass\n";
    let f = p.join("script.py");
    for mode in [0o444, 0o4644] {
        put(p, "script.py", src);
        fs::set_permissions(&f, fs::Permissions::from_mode(mode)).unwrap();
        ok(run(p, &["--diff", "script.py"]));
        assert_eq!(run(p, &["script.py"]).status.code(), Some(2));
        assert_eq!(fs::read_to_string(&f).unwrap(), src);
        // Restore the regular mode for fixture setup on non-root runners.
        fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
    }
    fs::set_permissions(&f, fs::Permissions::from_mode(0o750)).unwrap();
    ok(run(p, &["script.py"]));
    assert_eq!(
        fs::metadata(&f).unwrap().permissions().mode() & 0o777,
        0o750
    );
}

#[test]
fn hard_links_and_oversized_sources_are_not_modified() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "pyproject.toml", "[project]\nname = 'fixture'\n");
    let src = "def z():\n    pass\n\ndef a():\n    pass\n";
    put(p, "linked.py", src);
    fs::hard_link(p.join("linked.py"), p.join("second.py")).unwrap();
    assert_eq!(run(p, &["linked.py"]).status.code(), Some(2));
    assert_eq!(fs::read_to_string(p.join("linked.py")).unwrap(), src);

    let big = "#".repeat(4 * 1024 * 1024 + 1);
    put(p, "large.py", &big);
    let out = run(p, &["large.py"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("size limit"));
    assert_eq!(fs::read_to_string(p.join("large.py")).unwrap(), big);
}

#[test]
fn selecting_one_file_does_not_process_siblings() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "pyproject.toml", "[project]\nname = 'fixture'\n");
    let before = "def z():\n    pass\n\ndef a():\n    pass\n";
    put(p, "left/selected.py", before);
    put(p, "left/sibling.py", before);
    put(p, "right/sibling.py", before);
    let list = ok(run(p, &["--list-files", "left/selected.py"]));
    assert_eq!(
        String::from_utf8_lossy(&list.stdout).trim(),
        "left/selected.py"
    );
    ok(run(p, &["left/selected.py"]));
    assert_ne!(
        fs::read_to_string(p.join("left/selected.py")).unwrap(),
        before
    );
    assert_eq!(
        fs::read_to_string(p.join("left/sibling.py")).unwrap(),
        before
    );
    assert_eq!(
        fs::read_to_string(p.join("right/sibling.py")).unwrap(),
        before
    );
}

#[test]
fn attribute_bearing_source_is_not_replaced() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "pyproject.toml", "[project]\nname = 'fixture'\n");
    let source = "def z():\n    pass\n\ndef a():\n    pass\n";
    put(p, "annotated.py", source);
    let file = fs::File::open(p.join("annotated.py")).unwrap();
    use rustix::fs::{fsetxattr, XattrFlags};
    match fsetxattr(&file, "user.codesort-fixture", b"keep", XattrFlags::CREATE) {
        Ok(()) => (),
        Err(rustix::io::Errno::OPNOTSUPP) => return,
        Err(e) => panic!("could not set fixture attribute: {e}"),
    }
    let result = run(p, &["annotated.py"]);
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("extended attributes"));
    assert_eq!(fs::read_to_string(p.join("annotated.py")).unwrap(), source);
}

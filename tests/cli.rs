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

#[test]
fn parallel_output_and_errors_follow_file_order() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "pyproject.toml", "[project]\n");
    let src = "def z(): pass\ndef a(): pass\n";
    for name in ["z.py", "a.py", "c.py", "e.py", "g.py"] {
        put(p, name, src);
    }
    put(p, "b.py", "def broken(\n");
    for mode in ["--diff", "--check"] {
        let serial = run(p, &[mode, "-j", "1"]);
        let parallel = run(p, &[mode, "--jobs", "4"]);
        assert_eq!(serial.status.code(), Some(2));
        assert_eq!(serial, parallel);
        assert!(String::from_utf8_lossy(&parallel.stderr).contains("would change: 5"));
    }
    assert_eq!(run(p, &["-j", "0"]).status.code(), Some(2));
    assert_eq!(fs::read_to_string(p.join("a.py")).unwrap(), src);
    let out = run(p, &["-j", "2"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("changed: 5"));
    assert_eq!(fs::read_to_string(p.join("b.py")).unwrap(), "def broken(\n");
    for name in ["z.py", "a.py", "c.py", "e.py", "g.py"] {
        assert_eq!(
            fs::read_to_string(p.join(name)).unwrap(),
            "def a(): pass\ndef z(): pass\n"
        );
    }
    put(p, "b.py", "pass\n");
    ok(run(p, &["--check", "-j", "4"]));
}

#[test]
fn special_path_never_expands_to_project() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "pyproject.toml", "");
    let src = "def z(): pass\ndef a(): pass\n";
    put(p, "other.py", src);
    let _socket = std::os::unix::net::UnixListener::bind(p.join("socket")).unwrap();
    assert_eq!(run(p, &["socket"]).status.code(), Some(2));
    assert_eq!(fs::read_to_string(p.join("other.py")).unwrap(), src);
}

#[test]
fn unreadable_source_fails_check() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "a.py", "pass\n");
    fs::set_permissions(p.join("a.py"), fs::Permissions::from_mode(0o000)).unwrap();
    // A privileged runner can still open mode 000.
    if fs::File::open(p.join("a.py")).is_err() {
        let out = run(p, &["--check", "a.py"]);
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("a.py"));
    }
}

#[test]
fn glob_star_does_not_cross_directories() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "tsconfig.json", r#"{"include":["src/*.ts"]}"#);
    let src = "function z() {}\nfunction a() {}\n";
    put(p, "src/a.ts", src);
    put(p, "src/sub/b.ts", src);
    assert_eq!(ok(run(p, &["--list-files"])).stdout, b"src/a.ts\n");
    ok(run(p, &[]));
    assert_eq!(fs::read_to_string(p.join("src/sub/b.ts")).unwrap(), src);
    ok(run(p, &["--check"]));
    put(p, "tsconfig.json", r#"{"exclude":["src/*"]}"#);
    assert!(ok(run(p, &["--list-files"])).stdout.is_empty());
    put(p, "tsconfig.json", r#"{"include":["src/**/*.ts"]}"#);
    assert_eq!(run(p, &["--check"]).status.code(), Some(1));
}

#[test]
fn preserve_decorated_parameters_attributes_and_normalized_duplicates() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    for (name, src) in [
        ("a.py", "def K(): return 1\ndef K(): return 2\nprint(K())\n"),
        (
            "a.ts",
            "class C {\n  zebra(@record x: number) {}\n  alpha(@record x: number) {}\n}\n",
        ),
        (
            "a.rs",
            "#[routes]\n// attached\nimpl Handler {\n    fn zebra() {}\n    fn alpha() {}\n}\n",
        ),
    ] {
        put(p, name, src);
        ok(run(p, &[name]));
        assert_eq!(fs::read_to_string(p.join(name)).unwrap(), src);
        ok(run(p, &["--check", name]));
    }
}

#[test]
fn normalized_references_cycles_and_large_groups() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "pyproject.toml", "");
    let src = "def K(): pass\ndef z(): return K()\n";
    put(p, "unicode.py", src);
    ok(run(p, &["unicode.py"]));
    assert_eq!(
        fs::read_to_string(p.join("unicode.py")).unwrap(),
        "def z(): return K()\ndef K(): pass\n"
    );
    let mut chain = String::from("def f0000(): return f0001()\n");
    for i in 1..1024 {
        chain.push_str(&format!("def f{i:04}(): return f{:04}()\n", i - 1));
    }
    put(p, "chain.py", &chain);
    ok(run(p, &["chain.py"]));
    let result = fs::read_to_string(p.join("chain.py")).unwrap();
    assert!(result.starts_with("def f1023()"));
    assert!(result.ends_with("def f0000(): return f0001()\ndef f0001(): return f0000()\n"));
    ok(run(p, &["--check", "."]));
}

#[test]
fn unadorned_methods_still_sort_and_then_stabilize() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "pyproject.toml", "");
    put(p, "a.ts", "class C {\n  z() {}\n  a() {}\n}\n");
    put(p, "a.rs", "impl C {\n    fn z() {}\n    fn a() {}\n}\n");
    ok(run(p, &[]));
    assert_eq!(
        fs::read_to_string(p.join("a.ts")).unwrap(),
        "class C {\n  a() {}\n  z() {}\n}\n"
    );
    assert_eq!(
        fs::read_to_string(p.join("a.rs")).unwrap(),
        "impl C {\n    fn a() {}\n    fn z() {}\n}\n"
    );
    ok(run(p, &["--check"]));
}

#[test]
fn nearest_typescript_configs_apply_together() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "tsconfig.json",
        r#"{"include":["app/**"],"references":[{"path":"lib"}]}"#,
    );
    put(root, "lib/tsconfig.json", r#"{"include":["*.ts"]}"#);
    put(root, "lib/tsconfig.test.json", r#"{"exclude":["skip.ts"]}"#);
    let source = "function z() {}\nfunction a() {}\n";
    for file in ["lib/ok.ts", "lib/skip.ts", "lib/sub/deep.ts", "other.ts"] {
        put(root, file, source);
    }
    assert_eq!(ok(run(root, &["--list-files"])).stdout, b"lib/ok.ts\n");
    ok(run(root, &[]));
    for file in ["lib/skip.ts", "lib/sub/deep.ts", "other.ts"] {
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), source);
    }
    ok(run(root, &["--check"]));
}

fn assert_sorted(file: &str, input: &str, expected: &str) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    put(p, "pyproject.toml", "");
    put(p, file, input);
    ok(run(p, &[file]));
    assert_eq!(
        fs::read_to_string(p.join(file)).unwrap(),
        expected,
        "{file}"
    );
    ok(run(p, &["--check", file]));
}

#[test]
fn comments_travel_with_their_declaration() {
    for (file, z, a) in [
        (
            "a.py",
            "# Zebra\r\n# Second line\r\ndef z(): pass\r\n",
            "# Alpha\r\ndef a(): pass\r\n",
        ),
        ("a.rs", "/// Zebra\nfn z() {}\n", "/// Alpha\nfn a() {}\n"),
        (
            "a.ts",
            "/** Zebra */\nexport function z() {}\n",
            "// Alpha\nexport function a() {}\n",
        ),
    ] {
        assert_sorted(file, &format!("{z}\n{a}"), &format!("{a}\n{z}"));
    }
    assert_sorted(
        "a.ts",
        "class C {\n  // Zebra\n  z() {}\n  // Alpha\n  a() {}\n}\n",
        "class C {\n  // Alpha\n  a() {}\n  // Zebra\n  z() {}\n}\n",
    );
}

#[test]
fn directives_attributes_and_detached_comments_are_barriers() {
    for (file,src) in [
        ("a.py","#!/usr/bin/python3\ndef z(): pass\ndef a(): pass\n"),
        ("a.py","# File header\n\ndef z(): pass\ndef a(): pass\n"),
        ("a.ts","// @ts-ignore\nfunction z() {}\nfunction a() {}\n"),
        ("a.rs","#[test]\n// attached\nfn z() {}\nfn a() {}\n"),
        ("a.rs","fn z() {} // inline\nfn a() {}\n"),
        ("a.ts","function z(x: string): string;\n// impl\nfunction z(x: string) {return x}\nfunction a() {}\n"),
    ] {assert_sorted(file,src,src);}
}

#[test]
fn local_names_are_not_sibling_references() {
    for (file, z, a) in [
        ("a.py", "def z(a): return a\n", "def a(): pass\n"),
        (
            "a.py",
            "def z():\n    a = 1\n    return a\n",
            "def a(): pass\n",
        ),
        (
            "a.ts",
            "export function z(a: number) {return a}\n",
            "export function a() {}\n",
        ),
        (
            "a.ts",
            "function z() {const a=1; return a}\n",
            "function a() {}\n",
        ),
        ("a.rs", "fn z(a: u8) -> u8 { a }\n", "fn a() {}\n"),
        ("a.rs", "fn z() {let a = 1; drop(a);}\n", "fn a() {}\n"),
    ] {
        assert_sorted(file, &format!("{z}{a}"), &format!("{a}{z}"));
    }
}

#[test]
fn a_local_binding_does_not_hide_outer_calls() {
    for (file, a, z) in [
        ("a.rs", "fn a() -> u8 { 1 }\n", "fn z() {let a = a();}\n"),
        (
            "a.ts",
            "function a() {}\n",
            "function z() {{const a=1;} a();}\n",
        ),
        (
            "a.py",
            "def a(): pass\n",
            "def z():\n    def inner(a): return a\n    a()\n",
        ),
    ] {
        assert_sorted(file, &format!("{a}{z}"), &format!("{z}{a}"));
    }
}

#[test]
fn deeply_nested_expression_is_visited_without_recursion() {
    let open = "(".repeat(12000);
    let close = ")".repeat(12000);
    assert_sorted(
        "deep.ts",
        &format!("function a() {{}}\nfunction z() {{return {open}a(){close}}}\n"),
        &format!("function z() {{return {open}a(){close}}}\nfunction a() {{}}\n"),
    );
}

#[test]
fn first_python_method_keeps_comments_outside_the_block_node() {
    assert_sorted(
        "methods.py",
        "class C:\n    # Zebra\n    def z(self): pass\n    # Alpha\n    def a(self): pass\n",
        "class C:\n    # Alpha\n    def a(self): pass\n    # Zebra\n    def z(self): pass\n",
    );
}

#[test]
fn deep_cyclic_config_chain_preserves_exclusions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, "tsconfig.json", r#"{"extends":"./base0.json"}"#);
    for i in 0..256 {
        put(
            root,
            &format!("base{i}.json"),
            &format!(r#"{{"extends":"./base{}.json"}}"#, i + 1),
        );
    }
    put(
        root,
        "base256.json",
        r#"{"extends":"./base0.json","exclude":["skip.ts"]}"#,
    );
    let src = "function z() {}\nfunction a() {}\n";
    put(root, "skip.ts", src);
    put(root, "ok.ts", src);
    assert_eq!(ok(run(root, &["--list-files"])).stdout, b"ok.ts\n");
    ok(run(root, &[]));
    assert_eq!(fs::read_to_string(root.join("skip.ts")).unwrap(), src);
    ok(run(root, &["--check"]));
}

#[test]
fn self_calls_and_explicit_globals_are_preserved() {
    assert_sorted(
        "methods.py",
        "class C:\n    def a(self): pass\n    def z(self, a): return self.a()\n",
        "class C:\n    def z(self, a): return self.a()\n    def a(self): pass\n",
    );
    assert_sorted(
        "global.py",
        "def a(): pass\ndef z():\n    global a\n    a = a()\n",
        "def z():\n    global a\n    a = a()\ndef a(): pass\n",
    );
}

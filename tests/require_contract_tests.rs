//! Pins docs/REQUIRE_CONTRACT.md for CommonJS require and Node-shaped resolution.
use amberjs::nodejs_core::commonjs_resolver::{resolve_commonjs_module, ResolvedModule};
use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;
use std::fs;
use std::process::Command;
use tempfile::TempDir;

fn runtime() -> MinimalRuntime {
    MinimalRuntime::new().expect("Failed to create runtime")
}

fn run(code: &str) -> String {
    runtime()
        .execute_code(code)
        .unwrap_or_else(|err| panic!("Execution failed: {err}"))
        .trim()
        .to_string()
}

fn js_path(path: &std::path::Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('\'', "\\'")
}

fn resolved_file(module: ResolvedModule) -> std::path::PathBuf {
    match module {
        ResolvedModule::File(path) => path,
        ResolvedModule::Builtin(name) => panic!("expected file, got builtin {name}"),
    }
}

fn resolved_builtin(module: ResolvedModule) -> String {
    match module {
        ResolvedModule::Builtin(name) => name,
        ResolvedModule::File(path) => panic!("expected builtin, got {}", path.display()),
    }
}

#[test]
#[serial]
fn require_module_exports_and_main_bindings() {
    let dir = TempDir::new().expect("temp");
    let entry = dir.path().join("entry.js");
    fs::write(&entry, "").expect("entry");
    let mut rt = runtime();
    rt.set_main_module_path(&entry);
    let code = r#"
        [
          typeof require,
          module.exports === exports,
          require.main === module,
          typeof require.resolve,
          typeof module.createRequire,
          typeof require('module').createRequire,
          typeof require.cache,
          Array.isArray(module.children),
          module.children.length,
          module.parent === null
        ].join('|');
    "#;
    let result = rt
        .execute_code(code)
        .unwrap_or_else(|err| panic!("Execution failed: {err}"));
    assert_eq!(
        result.trim(),
        "function|true|true|function|function|function|undefined|true|0|true"
    );
}

#[test]
#[serial]
fn module_exports_reassign_and_identity_cache() {
    let dir = TempDir::new().expect("temp");
    let root = js_path(dir.path());
    fs::write(
        dir.path().join("reassign.js"),
        "module.exports = { ok: true }; exports.nope = 1;",
    )
    .expect("reassign");
    fs::write(
        dir.path().join("counter.js"),
        "let n = 0; module.exports = { tick() { return ++n; } };",
    )
    .expect("counter");
    let code = format!(
        r#"
        globalThis.__dirname = '{root}';
        const a = require('./reassign.js');
        const once = require('./counter.js');
        const twice = require('./counter.js');
        [JSON.stringify(a), once === twice, once.tick(), twice.tick()].join('|');
        "#
    );
    assert_eq!(run(&code), r#"{"ok":true}|true|1|2"#);
}

#[test]
#[serial]
fn nested_require_uses_module_dirname_not_mutated_global() {
    let dir = TempDir::new().expect("temp");
    let nested = dir.path().join("nested");
    fs::create_dir_all(&nested).expect("nested");
    fs::write(nested.join("sibling.js"), "module.exports = { v: 11 };").expect("sibling");
    fs::write(
        nested.join("loader.js"),
        r#"
        globalThis.__dirname = '/tmp/wrong';
        module.exports = require('./sibling.js');
        "#,
    )
    .expect("loader");
    let root = js_path(dir.path());
    let code = format!(
        r#"
        globalThis.__dirname = '{root}';
        require('./nested/loader.js').v;
        "#
    );
    assert_eq!(run(&code), "11");
}

#[test]
#[serial]
fn resolve_builtins_and_unknown_node_prefix() {
    assert_eq!(
        resolved_builtin(resolve_commonjs_module("node:fs", std::path::Path::new(".")).unwrap()),
        "fs"
    );
    let code = r#"
        const missing = (() => {
          try { require('node:not-a-real-builtin'); return 'ok'; }
          catch (e) { return [e.name, e.code, e.message].join(':'); }
        })();
        [require.resolve('fs'), require.resolve('node:path'), missing].join('|');
    "#;
    assert_eq!(
        run(code),
        "fs|path|Error:ERR_UNKNOWN_BUILTIN_MODULE:Cannot find module 'node:not-a-real-builtin'"
    );
}

#[test]
#[serial]
fn builtin_fs_and_path_objects_load_without_graduating_their_apis() {
    let code = r#"
        [
          typeof require('fs').readFileSync,
          typeof require('node:fs').readFileSync,
          typeof require('path').join,
          require('path').join('a', 'b')
        ].join('|');
    "#;
    assert_eq!(run(code), "function|function|function|a/b");
}

#[test]
#[serial]
fn relative_json_typescript_and_directory_index() {
    let dir = TempDir::new().expect("temp");
    let lib = dir.path().join("lib");
    fs::create_dir_all(&lib).expect("lib");
    fs::write(dir.path().join("data.json"), r#"{"x":3}"#).expect("json");
    fs::write(
        dir.path().join("typed.ts"),
        "const n: number = 9; module.exports = { n };",
    )
    .expect("ts");
    fs::write(lib.join("index.js"), "exports.value = 99;").expect("index");
    let root = js_path(dir.path());
    let code = format!(
        r#"
        globalThis.__dirname = '{root}';
        [require('./data.json').x, require('./typed.ts').n, require('./lib').value].join('|');
        "#
    );
    assert_eq!(run(&code), "3|9|99");
}

#[test]
#[serial]
fn package_main_exports_conditions_and_ignores_module_field() {
    let dir = TempDir::new().expect("temp");
    let app = dir.path().join("app");
    let pkg = app.join("node_modules/pkg");
    let cond = app.join("node_modules/cond");
    let modfield = app.join("node_modules/modfield");
    fs::create_dir_all(pkg.join("dist")).expect("pkg");
    fs::create_dir_all(&cond).expect("cond");
    fs::create_dir_all(modfield.join("dist")).expect("modfield");
    fs::write(
        pkg.join("package.json"),
        r#"{"name":"pkg","main":"dist/main.js"}"#,
    )
    .unwrap();
    fs::write(
        pkg.join("dist/main.js"),
        "module.exports = { answer: 123 };",
    )
    .unwrap();
    fs::write(
        cond.join("package.json"),
        r#"{"name":"cond","exports":{".":{"require":"./cjs.js","import":"./esm.js","default":"./def.js"}}}"#,
    )
    .unwrap();
    fs::write(cond.join("cjs.js"), "module.exports = { mode: 'cjs' };").unwrap();
    fs::write(cond.join("esm.js"), "module.exports = { mode: 'esm' };").unwrap();
    fs::write(cond.join("def.js"), "module.exports = { mode: 'def' };").unwrap();
    fs::write(
        modfield.join("package.json"),
        r#"{"name":"modfield","module":"dist/esm.js","main":"dist/cjs.js"}"#,
    )
    .unwrap();
    fs::write(
        modfield.join("dist/cjs.js"),
        "module.exports = { mode: 'cjs' };",
    )
    .unwrap();
    fs::write(
        modfield.join("dist/esm.js"),
        "module.exports = { mode: 'module-field' };",
    )
    .unwrap();

    let root = js_path(&app);
    let code = format!(
        r#"
        globalThis.__dirname = '{root}';
        [require('pkg').answer, require('cond').mode, require('modfield').mode].join('|');
        "#
    );
    assert_eq!(run(&code), "123|cjs|cjs");
}

#[test]
#[serial]
fn package_exports_block_unexported_subpath_with_reason_token() {
    let dir = TempDir::new().expect("temp");
    let app = dir.path().join("app");
    let pkg = app.join("node_modules/pkg");
    fs::create_dir_all(&pkg).expect("pkg");
    fs::write(
        pkg.join("package.json"),
        r#"{"name":"pkg","exports":{"./public.js":"./public.js"}}"#,
    )
    .unwrap();
    fs::write(pkg.join("public.js"), "module.exports = { ok: 1 };").unwrap();
    fs::write(pkg.join("secret.js"), "module.exports = { secret: 1 };").unwrap();
    let root = js_path(&app);
    let code = format!(
        r#"
        globalThis.__dirname = '{root}';
        try {{ require('pkg/secret.js'); 'leak'; }}
        catch (e) {{
          [e.message.includes('ERR_PACKAGE_PATH_NOT_EXPORTED'), e.code, e.requireStack === undefined].join('|');
        }}
        "#
    );
    assert_eq!(run(&code), "true|ERR_PACKAGE_PATH_NOT_EXPORTED|true");
}

#[test]
#[serial]
fn package_imports_hash_and_node_modules_walk() {
    let dir = TempDir::new().expect("temp");
    let app = dir.path().join("app");
    let nested = app.join("src/deep");
    let dep = app.join("node_modules/dep");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(&dep).unwrap();
    fs::write(
        app.join("package.json"),
        r##"{"name":"app","imports":{"#config":"./src/config.js"}}"##,
    )
    .unwrap();
    fs::write(
        app.join("src/config.js"),
        "module.exports = { answer: 42 };",
    )
    .unwrap();
    fs::write(dep.join("index.js"), "module.exports = { name: 'dep' };").unwrap();

    let from = js_path(&nested);
    let code = format!(
        r##"
        globalThis.__dirname = '{from}';
        [require('#config').answer, require('dep').name].join('|');
        "##
    );
    assert_eq!(run(&code), "42|dep");
}

#[test]
#[serial]
fn missing_relative_has_message_and_code() {
    let dir = TempDir::new().expect("temp");
    let root = js_path(dir.path());
    let code = format!(
        r#"
        globalThis.__dirname = '{root}';
        try {{ require('./missing-file.js'); 'ok'; }}
        catch (e) {{
          [e.name, e.code, e.message.includes("Cannot find module './missing-file.js' from")].join('|');
        }}
        "#
    );
    assert_eq!(run(&code), "Error|MODULE_NOT_FOUND|true");
}

#[test]
#[serial]
fn create_require_resolves_relative_without_resolve_helper() {
    let dir = TempDir::new().expect("temp");
    fs::write(dir.path().join("data.json"), r#"{"x":5}"#).unwrap();
    let filename = js_path(&dir.path().join("entry.js"));
    let code = format!(
        r#"
        const created = require('module').createRequire('{filename}');
        [typeof created.resolve, created('./data.json').x, created('path').join('a','b')].join('|');
        "#
    );
    assert_eq!(run(&code), "undefined|5|a/b");
}

#[test]
#[serial]
fn circular_commonjs_sees_partial_exports() {
    let dir = TempDir::new().expect("temp");
    fs::write(
        dir.path().join("a.js"),
        r#"
        exports.name = 'A';
        const b = require('./b.js');
        exports.fromB = b.name;
        "#,
    )
    .unwrap();
    fs::write(
        dir.path().join("b.js"),
        r#"
        exports.name = 'B';
        const a = require('./a.js');
        exports.fromA = a.name;
        exports.partialA = typeof a.name;
        "#,
    )
    .unwrap();
    let root = js_path(dir.path());
    let code = format!(
        r#"
        globalThis.__dirname = '{root}';
        const a = require('./a.js');
        const b = require('./b.js');
        [a.name, a.fromB, b.fromA, b.partialA].join('|');
        "#
    );
    assert_eq!(run(&code), "A|B|A|string");
}

#[test]
#[serial]
fn require_esm_namespace_and_type_module_js() {
    let dir = TempDir::new().expect("temp");
    fs::write(dir.path().join("lib.mjs"), "export const v = 3;").unwrap();
    let pkg = dir.path().join("esm-pkg");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("package.json"), r#"{"type":"module"}"#).unwrap();
    fs::write(pkg.join("mod.js"), "export const mode = 'esm-js';").unwrap();
    let root = js_path(dir.path());
    let code = format!(
        r#"
        globalThis.__dirname = '{root}';
        const m = require('./lib.mjs');
        const j = require('./esm-pkg/mod.js');
        [m.v, Object.keys(m).join(','), j.mode].join('|');
        "#
    );
    assert_eq!(run(&code), "3|v|esm-js");
}

#[test]
fn resolver_prefers_exports_string_over_main() {
    let dir = TempDir::new().expect("temp");
    let app = dir.path().join("app");
    let pkg = app.join("node_modules/pkg");
    fs::create_dir_all(pkg.join("dist")).unwrap();
    fs::write(
        pkg.join("package.json"),
        r#"{"name":"pkg","main":"dist/main.js","exports":"./dist/exports.js"}"#,
    )
    .unwrap();
    fs::write(pkg.join("dist/main.js"), "module.exports = { answer: 1 };").unwrap();
    let exports_path = pkg.join("dist/exports.js");
    fs::write(&exports_path, "module.exports = { answer: 2026 };").unwrap();
    let resolved = resolved_file(resolve_commonjs_module("pkg", &app).unwrap());
    assert_eq!(resolved, fs::canonicalize(exports_path).unwrap());
}

#[test]
#[serial]
fn cli_run_loads_relative_commonjs_entry_graph() {
    let binary = env!("CARGO_BIN_EXE_amber");
    let dir = TempDir::new().expect("temp");
    fs::write(dir.path().join("dep.js"), "module.exports = { v: 8 };").unwrap();
    let entry = dir.path().join("entry.js");
    fs::write(
        &entry,
        "const dep = require('./dep.js');\nconsole.log(dep.v);\n",
    )
    .unwrap();
    let output = Command::new(binary)
        .arg("run")
        .arg(&entry)
        .output()
        .expect("spawn amber");
    assert!(
        output.status.success(),
        "amber run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "8");
}

#[test]
#[serial]
fn sandbox_denies_require_of_sibling_file_with_permission_typeerror() {
    let binary = env!("CARGO_BIN_EXE_amber");
    let dir = TempDir::new().expect("temp");
    fs::write(
        dir.path().join("secret.js"),
        "module.exports = { leaked: true };\n",
    )
    .unwrap();
    let entry = dir.path().join("entry.js");
    fs::write(
        &entry,
        r#"
        let name = '';
        let message = '';
        try {
          require('./secret.js');
        } catch (e) {
          name = e && e.name ? String(e.name) : '';
          message = String(e && e.message || e).toLowerCase();
        }
        console.log([name, message.includes('permission denied')].join('|'));
        "#,
    )
    .unwrap();
    let output = Command::new(binary)
        .args(["run", "--sandbox"])
        .arg(&entry)
        .output()
        .expect("spawn amber run --sandbox");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "sandbox require denial probe must run: {combined}"
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "TypeError|true",
        "sandbox must deny sibling require with TypeError / permission denied: {combined}"
    );
}

/// Runs `entry.js` from a directory holding `files` with the real CLI.
/// Returns stdout, stderr and the exit code.
fn run_cli(files: &[(&str, &str)]) -> (String, String, Option<i32>) {
    let dir = TempDir::new().expect("temp");
    for (name, source) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        fs::write(path, source).expect("write module");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_amber"))
        .arg("run")
        .arg(dir.path().join("entry.js"))
        .output()
        .expect("spawn amber");
    (
        String::from_utf8_lossy(&output.stdout).trim().to_string(),
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
        output.status.code(),
    )
}

#[test]
#[serial]
fn load_errors_reach_the_caller_unchanged() {
    let (stdout, stderr, code) = run_cli(&[
        (
            "throws.js",
            "globalThis.thrown = new RangeError('boom'); throw thrown;",
        ),
        ("outer.js", "module.exports = require('./throws.js');"),
        ("missing.js", "require('not-installed');"),
        ("null.js", "null.field;"),
        ("value.js", "throw 'plain string';"),
        ("undefined.js", "throw undefined;"),
        (
            "entry.js",
            r#"
            function load(file) {
              try {
                return ['returned', require(file)];
              } catch (error) {
                return ['threw', error];
              }
            }
            const throws = load('./throws.js');
            console.log(throws[0], throws[1] === globalThis.thrown);
            const outer = load('./outer.js');
            console.log(outer[0], outer[1] === globalThis.thrown, outer[1].message);
            const missing = load('./missing.js');
            console.log(missing[0], missing[1].message.startsWith("Cannot find module 'not-installed'"));
            const typeError = load('./null.js');
            console.log(typeError[0], typeError[1] instanceof TypeError);
            console.log(load('./value.js').join('|'));
            console.log(load('./undefined.js').join('|'));
            "#,
        ),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        stdout,
        "threw true\nthrew true boom\nthrew true\nthrew true\nthrew|plain string\nthrew|"
    );
}

#[test]
#[serial]
fn failed_module_is_not_cached_and_runs_again() {
    let (stdout, stderr, code) = run_cli(&[
        (
            "good.js",
            "globalThis.goodRuns = (globalThis.goodRuns || 0) + 1;",
        ),
        (
            "flaky.js",
            r#"
            require('./good.js');
            globalThis.runs = (globalThis.runs || 0) + 1;
            exports.partial = true;
            if (globalThis.runs < 3) throw new Error('run ' + globalThis.runs);
            module.exports = 'ready';
            "#,
        ),
        (
            "entry.js",
            r#"
            for (let i = 0; i < 4; i++) {
              try {
                console.log(require('./flaky.js'));
              } catch (error) {
                console.log(error.message);
              }
            }
            console.log(globalThis.runs, globalThis.goodRuns);
            console.log(__filename.endsWith('entry.js'));
            "#,
        ),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "run 1\nrun 2\nready\nready\n3 1\ntrue");
}

#[test]
#[serial]
fn uncaught_load_error_exits_with_code_1() {
    for (source, expected) in [
        ("throw new RangeError('boom');", "RangeError: boom"),
        (
            "require('not-installed');",
            "Cannot find module 'not-installed'",
        ),
        ("null.field;", "TypeError: Cannot read properties of null"),
        ("const = 1;", "SyntaxError: Unexpected token '='"),
        ("throw 'plain string';", "plain string"),
    ] {
        let (stdout, stderr, code) = run_cli(&[
            ("dep.js", source),
            ("entry.js", "require('./dep.js'); console.log('continued');"),
        ]);
        assert_eq!(code, Some(1), "{source}: {stdout}\n{stderr}");
        assert!(!stdout.contains("continued"), "{source}: {stdout}");
        assert!(stderr.contains(expected), "{source}: {stderr}");
    }
}

#[test]
#[serial]
fn load_error_stack_names_the_module_file_and_line() {
    let (stdout, stderr, code) = run_cli(&[
        ("throws.js", "\n\n  throw new Error('line three');"),
        ("syntax.js", "const ok = 1;\nconst = 2;"),
        ("missing.js", "\nrequire('not-installed');"),
        (
            "entry.js",
            r#"
            for (const file of ['./throws.js', './syntax.js', './missing.js']) {
              try {
                require(file);
              } catch (error) {
                console.log(/(\w+\.js:\d+:\d+)/.exec(error.stack)[1], /:-\d/.test(error.stack));
              }
            }
            "#,
        ),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        stdout,
        "throws.js:3:9 false\nsyntax.js:2:7 false\nmissing.js:2:1 false"
    );
}

#[test]
#[serial]
fn es_module_load_errors_reach_the_caller_unchanged() {
    let (stdout, stderr, code) = run_cli(&[
        ("throws.mjs", "throw new TypeError('from esm');"),
        ("syntax.mjs", "export const a = ;"),
        ("throws.cjs", "throw new RangeError('from cjs');"),
        ("imports.mjs", "import './throws.cjs';"),
        ("missing.mjs", "import './absent.mjs';"),
        (
            "entry.js",
            r#"
            for (const file of ['./throws.mjs', './syntax.mjs', './imports.mjs', './missing.mjs']) {
              try {
                require(file);
                console.log('returned');
              } catch (error) {
                console.log(error.name, error.message.split(':')[0]);
              }
            }
            "#,
        ),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        stdout,
        "TypeError from esm\nSyntaxError Unexpected token ';'\nRangeError from cjs\n\
         Error Cannot resolve ES module './absent.mjs'"
    );
}

#[test]
#[serial]
fn dynamic_import_works_inside_a_required_commonjs_module() {
    let (stdout, stderr, code) = run_cli(&[
        ("lib/value.mjs", "export const value = 42;"),
        (
            "lib/load.js",
            "module.exports = async () => (await import('./value.mjs')).value;",
        ),
        (
            "entry.js",
            "require('./lib/load.js')().then((value) => console.log(value));",
        ),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "42");
}

#[test]
#[serial]
fn circular_commonjs_sees_reassigned_module_exports() {
    // semver's shape: range.js exports its class, then requires comparator.js,
    // which requires range.js back and uses the class later.
    let (stdout, stderr, code) = run_cli(&[
        (
            "range.js",
            r#"
            class Range {
              constructor(raw) { this.raw = raw; }
              first() { return new Comparator(this.raw); }
            }
            module.exports = Range;
            const Comparator = require('./comparator.js');
            "#,
        ),
        (
            "comparator.js",
            r#"
            class Comparator {
              constructor(raw) { this.raw = raw; }
              range() { return new Range(this.raw); }
            }
            module.exports = Comparator;
            const Range = require('./range.js');
            "#,
        ),
        (
            "early.js",
            "exports.stage = 'partial'; exports.seen = require('./late.js'); module.exports = 'final';",
        ),
        (
            "late.js",
            "module.exports = JSON.stringify(require('./early.js'));",
        ),
        (
            "entry.js",
            r#"
            const Range = require('./range.js');
            const range = new Range('1.x').first().range();
            console.log(range instanceof Range, range.raw);
            console.log(require('./early.js'), require('./late.js'));
            "#,
        ),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "true 1.x\nfinal {\"stage\":\"partial\"}");
}

#[test]
#[serial]
fn deeply_nested_requires_load_in_an_unoptimized_build() {
    let modules: Vec<(String, String)> = (0..40)
        .map(|i| {
            let source = if i == 39 {
                "module.exports = 1;".to_string()
            } else {
                format!("module.exports = 1 + require('./m{}.js');", i + 1)
            };
            (format!("m{i}.js"), source)
        })
        .collect();
    let mut files: Vec<(&str, &str)> = modules
        .iter()
        .map(|(name, source)| (name.as_str(), source.as_str()))
        .collect();
    files.push(("entry.js", "console.log(require('./m0.js'));"));
    let (stdout, stderr, code) = run_cli(&files);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "40");
}

#[test]
#[serial]
fn missing_module_code_supports_optional_dependencies() {
    let (stdout, stderr, code) = run_cli(&[
        (
            "optional.js",
            r#"
            module.exports = (load) => {
              try {
                return load();
              } catch (error) {
                if (error.code !== 'MODULE_NOT_FOUND') throw error;
                return 'fallback';
              }
            };
            "#,
        ),
        ("wrapper.js", "module.exports = require('./lib/inner.js');"),
        ("lib/inner.js", "require('not-installed');"),
        (
            "lib/resolves.js",
            "module.exports = () => require.resolve('./absent.js');",
        ),
        ("broken.js", "null.field;"),
        (
            "entry.js",
            r#"
            const path = require('path');
            const optional = require('./optional.js');
            const names = (error) => error.requireStack.map((file) => path.basename(file)).join('<');
            const created = require('module').createRequire(path.join(__dirname, 'lib', 'virtual.js'));

            console.log(optional(() => require('not-installed')));
            console.log(optional(() => require.resolve('not-installed')));
            console.log(optional(() => require('./wrapper.js')));
            console.log(optional(() => created('./absent.js')));
            try {
              optional(() => require('./broken.js'));
            } catch (error) {
              console.log(error.name, error.code, error.requireStack);
            }
            const loads = [
              () => require('not-installed'),
              () => require('./wrapper.js'),
              () => require('./lib/resolves.js')(),
              () => require.resolve('node:not-a-real-builtin'),
              () => created('./absent.js'),
            ];
            for (const load of loads) {
              try {
                load();
              } catch (error) {
                console.log(error.code, names(error));
              }
            }
            "#,
        ),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        stdout,
        "fallback\nfallback\nfallback\nfallback\n\
         TypeError undefined undefined\n\
         MODULE_NOT_FOUND entry.js\n\
         MODULE_NOT_FOUND inner.js<wrapper.js<entry.js\n\
         MODULE_NOT_FOUND resolves.js<entry.js\n\
         MODULE_NOT_FOUND entry.js\n\
         MODULE_NOT_FOUND virtual.js"
    );
}

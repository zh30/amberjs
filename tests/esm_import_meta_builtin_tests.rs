//! `import.meta` and builtin imports in real ES modules.
//!
//! Every case writes module files to disk and runs them with the `amber`
//! binary, so the checks go through the V8 module host hooks that a user's
//! `.mjs`, `"type": "module"` and `.ts` files go through.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

/// Every builtin name that `require` accepts with and without `node:`.
const NODE_BUILTINS: &[&str] = &[
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "constants",
    "crypto",
    "diagnostics_channel",
    "dns",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "module",
    "net",
    "os",
    "path",
    "perf_hooks",
    "process",
    "querystring",
    "readline",
    "stream",
    "stream/promises",
    "string_decoder",
    "timers",
    "timers/promises",
    "tls",
    "tty",
    "url",
    "util",
    "vm",
    "worker_threads",
    "zlib",
];

/// Reports `import.meta` as JSON. `dep` must sit next to the module.
const REPORT_META: &str = r#"
const attempt = (specifier) => {
  try { return import.meta.resolve(specifier); } catch (error) { return error.code; }
};
console.log(JSON.stringify({
  url: import.meta.url,
  filename: import.meta.filename,
  dirname: import.meta.dirname,
  main: import.meta.main,
  env: import.meta.env.AMBER_META_TEST,
  sameEnv: import.meta.env === process.env,
  relative: attempt('./missing dir/x.js'),
  package: attempt('pkg/sub'),
  builtin: attempt('fs'),
  prefixed: attempt('node:path'),
  absent: attempt('no-such-package'),
  dep: dep(),
}));
"#;

const DEP: &str = "export const dep = () => ({ url: import.meta.url, main: import.meta.main });\n";

/// A project directory whose path needs percent-encoding in a URL.
struct Project {
    _temp: TempDir,
    root: PathBuf,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = dunce_canonicalize(temp.path()).join("my app #1");
        let project = Self { _temp: temp, root };
        for (name, source) in files {
            project.write(name, source);
        }
        project
    }

    fn write(&self, name: &str, source: &str) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).expect("create dir");
        fs::write(path, source).expect("write module");
    }

    fn url(&self, name: &str) -> String {
        url::Url::from_file_path(self.root.join(name))
            .expect("file url")
            .into()
    }

    fn amber(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_amber"))
            .args(args)
            .current_dir(&self.root)
            .env("AMBER_META_TEST", "from-env")
            .output()
            .expect("run amber")
    }

    fn run(&self, entry: &str) -> String {
        let output = self.amber(&["run", entry]);
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success(),
            "{entry} failed\nstdout: {stdout}\nstderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        stdout
    }

    /// First stdout line that is a JSON object.
    fn run_json(&self, entry: &str) -> Value {
        let stdout = self.run(entry);
        stdout
            .lines()
            .find_map(|line| serde_json::from_str(line).ok().filter(Value::is_object))
            .unwrap_or_else(|| panic!("no JSON in stdout: {stdout}"))
    }

    fn run_failure(&self, args: &[&str]) -> String {
        let output = self.amber(args);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(!output.status.success(), "{args:?} should fail: {stderr}");
        stderr
    }
}

/// `canonicalize` without the `\\?\` prefix Windows adds.
fn dunce_canonicalize(path: &Path) -> PathBuf {
    let path = path.canonicalize().expect("canonicalize");
    match path.to_string_lossy().strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    }
}

fn assert_import_meta(package_json: Option<&str>, entry: &str, dep: &str) {
    let source = format!("import {{ dep }} from './{dep}';\n{REPORT_META}");
    let project = Project::new(&[
        (entry, &source),
        (dep, DEP),
        (
            "node_modules/pkg/package.json",
            r#"{"name":"pkg","exports":{"./sub":{"import":"./esm.mjs","require":"./cjs.cjs"}}}"#,
        ),
        ("node_modules/pkg/esm.mjs", "export {};"),
        ("node_modules/pkg/cjs.cjs", ""),
    ]);
    if let Some(package_json) = package_json {
        project.write("package.json", package_json);
    }

    let meta = project.run_json(entry);
    let url = project.url(entry);
    assert!(url.contains("my%20app%20%231"), "{url}");
    assert_eq!(meta["url"], url);
    assert_eq!(
        meta["filename"],
        project.root.join(entry).to_string_lossy().as_ref()
    );
    assert_eq!(meta["dirname"], project.root.to_string_lossy().as_ref());
    assert_eq!(meta["main"], true);
    assert_eq!(meta["env"], "from-env");
    assert_eq!(meta["sameEnv"], true);
    assert_eq!(meta["relative"], project.url("missing dir/x.js"));
    assert_eq!(meta["package"], project.url("node_modules/pkg/esm.mjs"));
    assert_eq!(meta["builtin"], "node:fs");
    assert_eq!(meta["prefixed"], "node:path");
    assert_eq!(meta["absent"], "ERR_MODULE_NOT_FOUND");
    assert_eq!(meta["dep"]["url"], project.url(dep));
    assert_eq!(meta["dep"]["main"], false);
}

#[test]
fn import_meta_in_mjs_entry() {
    assert_import_meta(None, "app.mjs", "dep.mjs");
}

#[test]
fn import_meta_in_type_module_entry() {
    assert_import_meta(Some(r#"{"type":"module"}"#), "app.js", "dep.js");
}

#[test]
fn import_meta_in_typescript_entry() {
    assert_import_meta(None, "app.ts", "dep.ts");
}

#[test]
fn import_meta_first_read_in_a_timer_is_complete() {
    let project = Project::new(&[(
        "late.mjs",
        "setTimeout(() => console.log(JSON.stringify({ url: import.meta.url, main: import.meta.main })), 5);",
    )]);
    let meta = project.run_json("late.mjs");
    assert_eq!(meta["url"], project.url("late.mjs"));
    assert_eq!(meta["main"], true);
}

#[test]
fn import_meta_env_follows_process_env_permissions() {
    let project = Project::new(&[(
        "env.mjs",
        "console.log('value:' + import.meta.env.AMBER_META_TEST);",
    )]);
    let stderr = project.run_failure(&["run", "--sandbox", "--allow-read=.", "env.mjs"]);
    assert!(stderr.contains("permission denied"), "{stderr}");
    assert!(stderr.contains("AMBER_META_TEST"), "{stderr}");
}

#[test]
fn scripts_have_no_import_meta_global() {
    let project = Project::new(&[(
        "script.cjs",
        "console.log('meta:' + typeof (globalThis.import && globalThis.import.meta));",
    )]);
    assert!(project.run("script.cjs").contains("meta:undefined"));
}

#[test]
fn every_requirable_builtin_is_importable() {
    let mut source = String::from(
        "import { createRequire } from 'node:module';\n\
         const require = createRequire(import.meta.url);\n\
         const loaded = [];\n",
    );
    for (index, name) in NODE_BUILTINS.iter().enumerate() {
        for (tag, specifier) in [("a", name.to_string()), ("b", format!("node:{name}"))] {
            source.push_str(&format!(
                "import default_{tag}{index}, * as ns_{tag}{index} from '{specifier}';\n\
                 loaded.push(['{specifier}', default_{tag}{index}, ns_{tag}{index}]);\n"
            ));
        }
    }
    source.push_str(
        r#"
const problems = [];
for (const [specifier, defaultExport, namespace] of loaded) {
  const required = require(specifier);
  // These two build a new exports object for every require() call.
  const fresh = require(specifier) !== required;
  if (!fresh && defaultExport !== required) problems.push(specifier + ' default');
  const names = Object.keys(required).filter((name) => name !== 'default' && !name.startsWith('_amber'));
  if (names.length === 0) problems.push(specifier + ' is empty');
  for (const name of names) {
    if (!(name in namespace)) problems.push(specifier + '.' + name + ' missing');
    else if (!Object.is(namespace[name], defaultExport[name])) problems.push(specifier + '.' + name);
  }
  if ((await import(specifier)).default !== defaultExport) problems.push(specifier + ' import()');
}
console.log(JSON.stringify({ count: loaded.length, problems }));
"#,
    );
    let project = Project::new(&[("all.mjs", &source)]);
    let report = project.run_json("all.mjs");
    assert_eq!(report["problems"], serde_json::json!([]));
    assert_eq!(report["count"], NODE_BUILTINS.len() * 2);
}

#[test]
fn builtin_named_imports_work_from_each_module_kind() {
    const SOURCE: &str = r#"
import EventEmitter, { once } from 'events';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { relative, sep } from 'node:path';
import { spawnSync } from 'child_process';
import { format, stripVTControlCharacters } from 'util';
import { kv } from './kv.mjs';
const emitter = new EventEmitter();
const seen = once(emitter, 'ready');
emitter.emit('ready', 7);
console.log(JSON.stringify({
  event: (await seen)[0],
  self: readFileSync(fileURLToPath(import.meta.url), 'utf8').includes('stripVTControlCharacters'),
  relative: relative('/a/b', '/a/c').split(sep).join('/'),
  spawn: typeof spawnSync,
  text: stripVTControlCharacters(format('\u001b[31m%s\u001b[0m', 'red')),
  kv,
}));
"#;
    let project = Project::new(&[
        (
            "kv.mjs",
            "import * as ns from 'amber:kv';\nexport const kv = Object.keys(ns).length > 0;",
        ),
        ("app.mjs", SOURCE),
        ("app.ts", SOURCE),
        ("esm/package.json", r#"{"type":"module"}"#),
        ("esm/app.js", SOURCE),
        ("esm/kv.mjs", "export const kv = true;"),
    ]);
    for entry in ["app.mjs", "app.ts", "esm/app.js"] {
        assert_eq!(
            project.run_json(entry),
            serde_json::json!({
                "event": 7, "self": true, "relative": "../c",
                "spawn": "function", "text": "red", "kv": true,
            }),
            "{entry}"
        );
    }
}

#[test]
fn unknown_builtin_import_names_the_module() {
    let project = Project::new(&[("bad.mjs", "import 'node:not_a_module';")]);
    let stderr = project.run_failure(&["run", "bad.mjs"]);
    assert!(
        stderr.contains("No such built-in module: node:not_a_module"),
        "{stderr}"
    );
}

#[test]
fn missing_named_builtin_export_is_a_link_error() {
    let project = Project::new(&[("bad.mjs", "import { notThere } from 'node:path';")]);
    let stderr = project.run_failure(&["run", "bad.mjs"]);
    assert!(stderr.contains("notThere"), "{stderr}");
}

#[test]
fn typescript_dependencies_load_as_esm_or_commonjs() {
    let project = Project::new(&[
        (
            "app.mjs",
            "import { twice } from './esm.ts';\nimport legacy from './legacy.ts';\n\
             console.log(JSON.stringify({ twice: twice(4), legacy: legacy.answer }));",
        ),
        (
            "esm.ts",
            "import { basename } from 'node:path';\n\
             export const twice = (n: number): number => basename('/x/' + n * 2) as unknown as number;",
        ),
        (
            "legacy.ts",
            "import type { Stats } from 'node:fs';\nconst answer: number = 42;\nmodule.exports = { answer };",
        ),
    ]);
    assert_eq!(
        project.run_json("app.mjs"),
        serde_json::json!({ "twice": "8", "legacy": 42 })
    );
}

#[test]
fn require_of_esm_honours_the_module_exports_name() {
    let project = Project::new(&[
        (
            "main.cjs",
            "const make = require('./factory.mjs');\nconst plain = require('./plain.mjs');\n\
             console.log(JSON.stringify({ make: make(), again: require('./factory.mjs') === make, plain: plain.named }));",
        ),
        (
            "factory.mjs",
            "const make = () => 'made';\nexport default make;\nexport { make as 'module.exports' };",
        ),
        ("plain.mjs", "export const named = 1;"),
    ]);
    assert_eq!(
        project.run_json("main.cjs"),
        serde_json::json!({ "make": "made", "again": true, "plain": 1 })
    );
}

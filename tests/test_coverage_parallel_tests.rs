//! `amber test --coverage`（行/分支/函数覆盖率 + lcov）与
//! `amber test --parallel`（用例粒度并行、隔离、确定性报告）的端到端测试。

use serde_json::Value;
use serial_test::serial;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Instant;
use tempfile::tempdir;

fn amber() -> &'static str {
    env!("CARGO_BIN_EXE_amber")
}

fn run_amber(dir: &Path, args: &[&str], workers: Option<usize>) -> Output {
    let mut command = Command::new(amber());
    command.args(args).current_dir(dir);
    if let Some(workers) = workers {
        command.env("AMBER_TEST_WORKERS", workers.to_string());
    }
    command.output().expect("run amber")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

/// 去掉头部（含 worker 数）后得到与并发度无关的报告。
fn stable_stdout(output: &Output) -> String {
    text(&output.stdout)
        .lines()
        .filter(|line| !(line.starts_with("Running ") && line.contains("--parallel")))
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Default, Debug)]
struct LcovFile {
    da: BTreeMap<usize, u64>,
    brda: BTreeMap<(usize, usize, usize), Option<u64>>,
    fnda: BTreeMap<String, u64>,
    fn_lines: BTreeMap<String, usize>,
    totals: BTreeMap<String, usize>,
}

fn parse_lcov(lcov: &str) -> BTreeMap<String, LcovFile> {
    let mut files = BTreeMap::new();
    let mut current: Option<(String, LcovFile)> = None;
    for line in lcov.lines() {
        if let Some(path) = line.strip_prefix("SF:") {
            let name = Path::new(path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string();
            current = Some((name, LcovFile::default()));
        } else if line == "end_of_record" {
            if let Some((name, file)) = current.take() {
                files.insert(name, file);
            }
        } else if let Some((_, file)) = current.as_mut() {
            if let Some(rest) = line.strip_prefix("DA:") {
                let (l, h) = rest.split_once(',').unwrap();
                file.da.insert(l.parse().unwrap(), h.parse().unwrap());
            } else if let Some(rest) = line.strip_prefix("BRDA:") {
                let parts: Vec<&str> = rest.split(',').collect();
                let hits = if parts[3] == "-" {
                    None
                } else {
                    Some(parts[3].parse().unwrap())
                };
                file.brda.insert(
                    (
                        parts[0].parse().unwrap(),
                        parts[1].parse().unwrap(),
                        parts[2].parse().unwrap(),
                    ),
                    hits,
                );
            } else if let Some(rest) = line.strip_prefix("FNDA:") {
                let (h, n) = rest.split_once(',').unwrap();
                file.fnda.insert(n.to_string(), h.parse().unwrap());
            } else if let Some(rest) = line.strip_prefix("FN:") {
                let (l, n) = rest.split_once(',').unwrap();
                file.fn_lines.insert(n.to_string(), l.parse().unwrap());
            } else if let Some((key, value)) = line.split_once(':') {
                if matches!(key, "LF" | "LH" | "BRF" | "BRH" | "FNF" | "FNH") {
                    file.totals.insert(key.to_string(), value.parse().unwrap());
                }
            }
        }
    }
    files
}

const BRANCHY_LIB: &str = r#"function classify(n) {
  if (n < 0) {
    return "neg";
  } else if (n === 0) {
    return "zero";
  }
  return n > 100 ? "big" : "small";
}

function describeValue(v) {
  switch (v) {
    case 1:
      return "one";
    case 2:
      return "two";
    default:
      return "many";
  }
}

function fallback(a, b) {
  return a || b;
}

function unused() {
  return "never called";
}

module.exports = { classify, describeValue, fallback, unused };
"#;

const BRANCHY_TEST: &str = r#"const { classify, describeValue, fallback } = require("./lib.js");

describe("lib", () => {
  test("neg", () => {
    expect(classify(-1)).toBe("neg");
  });
  test("small", () => {
    expect(classify(5)).toBe("small");
    expect(describeValue(1)).toBe("one");
    expect(fallback(0, 2)).toBe(2);
  });
});
"#;

fn write_branchy_project(dir: &Path) {
    fs::write(dir.join("lib.js"), BRANCHY_LIB).unwrap();
    fs::write(dir.join("lib.test.js"), BRANCHY_TEST).unwrap();
}

#[test]
#[serial]
fn coverage_reports_line_branch_and_function_hits_in_lcov() {
    let dir = tempdir().unwrap();
    write_branchy_project(dir.path());

    let output = run_amber(dir.path(), &["test", "--coverage", "lib.test.js"], None);
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        text(&output.stdout),
        text(&output.stderr)
    );

    let lcov = fs::read_to_string(dir.path().join("coverage/lcov.info")).expect("lcov.info");
    let files = parse_lcov(&lcov);
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        vec!["lib.js"],
        "test files must not be part of the report: {lcov}"
    );
    let lib = &files["lib.js"];

    // 函数覆盖率
    assert_eq!(lib.fnda["classify"], 2, "{lcov}");
    assert_eq!(lib.fnda["describeValue"], 1, "{lcov}");
    assert_eq!(lib.fnda["fallback"], 1, "{lcov}");
    assert_eq!(lib.fnda["unused"], 0, "{lcov}");
    assert_eq!(lib.fn_lines["classify"], 1);
    assert_eq!(lib.totals["FNF"], 4);
    assert_eq!(lib.totals["FNH"], 3);

    // 行覆盖率：`return "zero"`（第 5 行）、case 2 / default 分支体等从未执行。
    assert_eq!(lib.da[&3], 1, "return \"neg\" ran once: {lcov}");
    assert_eq!(lib.da[&5], 0, "return \"zero\" never ran: {lcov}");
    assert_eq!(lib.da[&7], 1);
    assert_eq!(lib.da[&13], 1, "case 1 body ran: {lcov}");
    assert_eq!(lib.da[&15], 0, "case 2 body never ran: {lcov}");
    assert_eq!(lib.da[&17], 0, "default body never ran: {lcov}");
    assert_eq!(lib.da[&26], 0, "unused() body never ran: {lcov}");
    assert!(
        !lib.da.contains_key(&1),
        "function declaration line is not a statement: {lcov}"
    );

    // 分支覆盖率：if / else if / 三元 / switch / 逻辑表达式。
    assert_eq!(lib.brda[&(2, 0, 0)], Some(1), "if (n < 0) then: {lcov}");
    assert_eq!(lib.brda[&(2, 0, 1)], Some(1), "if (n < 0) else: {lcov}");
    assert_eq!(
        lib.brda[&(4, 1, 0)],
        Some(0),
        "else-if then never taken: {lcov}"
    );
    assert_eq!(lib.brda[&(4, 1, 1)], Some(1), "else-if else taken: {lcov}");
    assert_eq!(lib.brda[&(7, 2, 0)], Some(0), "ternary consequent: {lcov}");
    assert_eq!(lib.brda[&(7, 2, 1)], Some(1), "ternary alternate: {lcov}");
    let switch_arms: Vec<_> = lib
        .brda
        .iter()
        .filter(|((line, _, _), _)| *line == 11)
        .map(|(_, hits)| *hits)
        .collect();
    assert_eq!(
        switch_arms,
        vec![Some(1), Some(0), Some(0)],
        "switch cases one/two/default: {lcov}"
    );
    let logical_arms: Vec<_> = lib
        .brda
        .iter()
        .filter(|((line, _, _), _)| *line == 22)
        .map(|(_, hits)| *hits)
        .collect();
    assert_eq!(
        logical_arms,
        vec![Some(1), Some(1)],
        "a || b evaluated both operands: {lcov}"
    );
    assert!(lib.totals["BRF"] >= 11);
    assert!(lib.totals["BRH"] < lib.totals["BRF"]);
    assert_eq!(lib.totals["LF"], lib.da.len());
    assert_eq!(
        lib.totals["LH"],
        lib.da.values().filter(|hits| **hits > 0).count()
    );

    // 终端汇总与 JSON 汇总同时包含分支/函数列。
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("% Branch") && stdout.contains("% Funcs"),
        "{stdout}"
    );
    assert!(stdout.contains("lib.js"), "{stdout}");
    let summary: Value = serde_json::from_str(
        &fs::read_to_string(dir.path().join("coverage/coverage-summary.json")).unwrap(),
    )
    .expect("coverage-summary.json is valid JSON");
    let total = &summary["total"];
    assert_eq!(total["functions"]["total"], 4, "{summary}");
    assert_eq!(total["functions"]["covered"], 3, "{summary}");
    assert!(
        total["branches"]["total"].as_u64().unwrap() >= 11,
        "{summary}"
    );
    assert!(
        total["branches"]["covered"].as_u64().unwrap()
            < total["branches"]["total"].as_u64().unwrap(),
        "{summary}"
    );
}

#[test]
#[serial]
fn coverage_instrumentation_keeps_unbraced_statement_semantics() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("flow.js"),
        r#"function run(flag) {
  const log = [];
  if (flag) log.push("then");
  else log.push("else");
  for (let i = 0; i < 3; i++) if (i === 1) log.push("one");
  let n = 0;
  while (n < 2) n++;
  const arrow = (x) => x + n;
  log.push(arrow(1));
  return log.join(",");
}
module.exports = { run };
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("flow.test.js"),
        r#"const { run } = require("./flow.js");
test("unbraced bodies stay conditional", () => {
  expect(run(true)).toBe("then,one,3");
  expect(run(false)).toBe("else,one,3");
});
"#,
    )
    .unwrap();

    for args in [
        vec!["test", "flow.test.js"],
        vec!["test", "--coverage", "flow.test.js"],
    ] {
        let output = run_amber(dir.path(), &args, None);
        assert!(
            output.status.success(),
            "{args:?}: stdout={} stderr={}",
            text(&output.stdout),
            text(&output.stderr)
        );
    }

    let files = parse_lcov(&fs::read_to_string(dir.path().join("coverage/lcov.info")).unwrap());
    let flow = &files["flow.js"];
    assert_eq!(flow.brda[&(3, 0, 0)], Some(1), "then arm");
    assert_eq!(flow.brda[&(3, 0, 1)], Some(1), "else arm");
    assert_eq!(flow.da[&3], 2, "unbraced then ran only when flag is true");
    assert_eq!(flow.da[&4], 1, "unbraced else ran only when flag is false");
}

#[test]
#[serial]
fn coverage_maps_typescript_and_esm_modules_to_original_lines() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("shape.ts"),
        r#"interface Shape {
  kind: "a" | "b";
}
function area(s: Shape): number {
  if (s.kind === "a") {
    return 1;
  }
  return 2;
}
function neverCalled(): void {
  console.log("never");
}
module.exports = { area };
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("math.mjs"),
        r#"export function twice(n) {
  return n ? n * 2 : 0;
}
export function neverUsed() {
  return 1;
}
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("mixed.test.js"),
        r#"const { area } = require("./shape.ts");
test("ts and esm", async () => {
  expect(area({ kind: "a" })).toBe(1);
  const math = await import("./math.mjs");
  expect(math.twice(2)).toBe(4);
});
"#,
    )
    .unwrap();

    let output = run_amber(dir.path(), &["test", "--coverage", "mixed.test.js"], None);
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        text(&output.stdout),
        text(&output.stderr)
    );
    let files = parse_lcov(&fs::read_to_string(dir.path().join("coverage/lcov.info")).unwrap());

    let shape = &files["shape.ts"];
    assert_eq!(shape.fnda["area"], 1);
    assert_eq!(shape.fnda["neverCalled"], 0);
    assert_eq!(
        shape.fn_lines["area"], 4,
        "line numbers refer to original .ts"
    );
    assert_eq!(shape.da[&6], 1);
    assert_eq!(shape.da[&8], 0, "return 2 not reached: {shape:?}");
    assert_eq!(shape.brda[&(5, 0, 0)], Some(1));
    assert_eq!(shape.brda[&(5, 0, 1)], Some(0));
    assert!(
        !shape.da.contains_key(&1) && !shape.da.contains_key(&2),
        "type-only declarations are not executable: {shape:?}"
    );

    let math = &files["math.mjs"];
    assert_eq!(math.fnda["twice"], 1);
    assert_eq!(math.fnda["neverUsed"], 0);
    assert_eq!(math.brda[&(2, 0, 0)], Some(1));
    assert_eq!(math.brda[&(2, 0, 1)], Some(0));
}

#[test]
#[serial]
fn coverage_skips_node_modules_and_files_outside_project() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("node_modules/dep")).unwrap();
    fs::write(
        dir.path().join("node_modules/dep/index.js"),
        "module.exports = () => 1;\n",
    )
    .unwrap();
    fs::write(dir.path().join("own.js"), "module.exports = () => 2;\n").unwrap();
    fs::write(
        dir.path().join("deps.test.js"),
        r#"test("deps", () => {
  expect(require("./node_modules/dep/index.js")()).toBe(1);
  expect(require("./own.js")()).toBe(2);
});
"#,
    )
    .unwrap();

    let output = run_amber(dir.path(), &["test", "--coverage", "deps.test.js"], None);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let lcov = fs::read_to_string(dir.path().join("coverage/lcov.info")).unwrap();
    assert!(lcov.contains("own.js"), "{lcov}");
    assert!(!lcov.contains("node_modules"), "{lcov}");
}

#[test]
#[serial]
fn coverage_with_parallel_matches_serial_coverage() {
    let dir = tempdir().unwrap();
    write_branchy_project(dir.path());

    let serial = run_amber(dir.path(), &["test", "--coverage", "lib.test.js"], None);
    assert!(serial.status.success(), "{}", text(&serial.stderr));
    let serial_lcov =
        parse_lcov(&fs::read_to_string(dir.path().join("coverage/lcov.info")).unwrap());
    fs::remove_dir_all(dir.path().join("coverage")).unwrap();

    let parallel = run_amber(
        dir.path(),
        &["test", "--coverage", "--parallel", "lib.test.js"],
        Some(2),
    );
    assert!(
        parallel.status.success(),
        "stdout={} stderr={}",
        text(&parallel.stdout),
        text(&parallel.stderr)
    );
    let parallel_lcov =
        parse_lcov(&fs::read_to_string(dir.path().join("coverage/lcov.info")).unwrap());

    let s = &serial_lcov["lib.js"];
    let p = &parallel_lcov["lib.js"];
    let covered = |map: &BTreeMap<usize, u64>| -> Vec<(usize, bool)> {
        map.iter().map(|(line, hits)| (*line, *hits > 0)).collect()
    };
    assert_eq!(covered(&s.da), covered(&p.da), "line coverage must agree");
    assert_eq!(s.totals["BRF"], p.totals["BRF"]);
    assert_eq!(s.totals["BRH"], p.totals["BRH"]);
    assert_eq!(s.totals["FNH"], p.totals["FNH"]);
    let fn_covered = |f: &LcovFile| -> Vec<(String, bool)> {
        f.fnda.iter().map(|(n, h)| (n.clone(), *h > 0)).collect()
    };
    assert_eq!(fn_covered(s), fn_covered(p));
}

const ISOLATION_TEST: &str = r#"describe("isolation", () => {
  test("first writes global state", () => {
    expect(globalThis.__leak).toBeUndefined();
    globalThis.__leak = "from first";
    expect(globalThis.__leak).toBe("from first");
  });
  test("second sees a fresh isolate", () => {
    expect(globalThis.__leak).toBeUndefined();
    globalThis.__leak = "from second";
  });
  test("third sees a fresh isolate too", () => {
    expect(globalThis.__leak).toBeUndefined();
  });
});
"#;

#[test]
#[serial]
fn parallel_runs_every_test_case_in_a_fresh_isolate() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("isolation.test.js"), ISOLATION_TEST).unwrap();

    let output = run_amber(
        dir.path(),
        &["test", "--parallel", "isolation.test.js"],
        Some(3),
    );
    let stdout = text(&output.stdout);
    assert!(
        output.status.success(),
        "stdout={stdout} stderr={}",
        text(&output.stderr)
    );
    assert!(stdout.contains("3 test case(s)"), "{stdout}");
    assert!(stdout.contains("one isolate per test case"), "{stdout}");
    assert!(
        stdout.contains("Test result: 3 passed, 0 failed, 0 skipped"),
        "{stdout}"
    );

    // 对照：串行模式下同一文件共享 isolate，状态会泄漏，说明上面的通过来自真正的隔离。
    let serial = run_amber(dir.path(), &["test", "isolation.test.js"], None);
    assert!(
        !serial.status.success(),
        "serial mode shares globals, so the leak must be visible: {}",
        text(&serial.stdout)
    );
}

const ORDERED_TEST: &str = r#"const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
describe("ordering", () => {
  beforeAll(() => console.log("beforeAll hook"));
  test("slow first", async () => {
    await sleep(120);
    console.log("log from slow first");
    expect(1).toBe(1);
  });
  test("medium second", async () => {
    await sleep(60);
    console.error("stderr from medium second");
    expect(2).toBe(2);
  });
  test("instant third", () => {
    console.log("log from instant third");
    expect(3).toBe(3);
  });
  test.skip("skipped fourth", () => {});
  test("failing fifth", async () => {
    await sleep(10);
    expect(5).toBe(6);
  });
});
test("top level sixth", () => {
  expect("six").toBe("six");
});
"#;

#[test]
#[serial]
fn parallel_report_is_deterministic_across_worker_counts() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("a_order.test.js"), ORDERED_TEST).unwrap();
    fs::write(
        dir.path().join("b_other.test.js"),
        "test(\"other file\", () => { console.log(\"other output\"); expect(true).toBe(true); });\n",
    )
    .unwrap();

    let mut reports = Vec::new();
    for workers in [1usize, 2, 8] {
        for _attempt in 0..2 {
            let output = run_amber(
                dir.path(),
                &["test", "--parallel", "--timeout", "30000", "."],
                Some(workers),
            );
            assert_eq!(
                output.status.code(),
                Some(1),
                "failing fifth must fail the run"
            );
            reports.push((workers, stable_stdout(&output), text(&output.stderr)));
        }
    }
    let (_, first_stdout, first_stderr) = &reports[0];
    for (workers, stdout, stderr) in &reports[1..] {
        assert_eq!(
            stdout, first_stdout,
            "stdout differs with {workers} worker(s)"
        );
        assert_eq!(
            stderr, first_stderr,
            "stderr differs with {workers} worker(s)"
        );
    }

    let order = [
        "Running test file: ./a_order.test.js",
        "log from slow first",
        "ordering slow first",
        "ordering medium second",
        "log from instant third",
        "ordering instant third",
        "ordering skipped fourth (skipped)",
        "ordering failing fifth",
        "top level sixth",
        "Running test file: ./b_other.test.js",
        "other output",
    ];
    let mut cursor = 0usize;
    for needle in order {
        let found = first_stdout[cursor..]
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing or out of order in:\n{first_stdout}"));
        cursor += found + needle.len();
    }
    // beforeAll 在每个用例的 isolate 内各执行一次（文档化语义）。
    assert!(
        first_stdout.matches("beforeAll hook").count() >= 4,
        "beforeAll runs once per executed case: {first_stdout}"
    );
    assert!(
        first_stderr.contains("stderr from medium second"),
        "{first_stderr}"
    );
    assert!(
        first_stderr.contains("failing fifth: Expected 5 to be 6"),
        "{first_stderr}"
    );
}

#[test]
#[serial]
fn parallel_executes_test_cases_of_one_file_concurrently() {
    let dir = tempdir().unwrap();
    let mut source =
        String::from("const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));\n");
    for i in 0..6 {
        source.push_str(&format!(
            "test(\"sleeper {i}\", async () => {{ await sleep(500); expect({i}).toBe({i}); }});\n"
        ));
    }
    fs::write(dir.path().join("sleepers.test.js"), source).unwrap();

    let started = Instant::now();
    let output = run_amber(
        dir.path(),
        &[
            "test",
            "--parallel",
            "--timeout",
            "30000",
            "sleepers.test.js",
        ],
        Some(6),
    );
    let elapsed = started.elapsed();
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(
        elapsed.as_millis() < 2500,
        "6 x 500ms cases must overlap (serial floor is 3000ms), took {elapsed:?}"
    );
}

#[test]
#[serial]
fn parallel_bail_reports_the_first_failure_in_declaration_order() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("bail.test.js"),
        r#"const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
test("one", async () => { await sleep(80); expect(1).toBe(1); });
test("two fails", async () => { await sleep(5); expect(1).toBe(2); });
test("three fails earlier in time", () => { expect(1).toBe(3); });
test("four", () => { expect(4).toBe(4); });
"#,
    )
    .unwrap();

    let mut reports = Vec::new();
    for workers in [1usize, 4] {
        let output = run_amber(
            dir.path(),
            &[
                "test",
                "--parallel",
                "--bail",
                "--timeout",
                "30000",
                "bail.test.js",
            ],
            Some(workers),
        );
        assert_eq!(output.status.code(), Some(1));
        reports.push((stable_stdout(&output), text(&output.stderr)));
    }
    assert_eq!(
        reports[0], reports[1],
        "bail output must not depend on workers"
    );
    let (stdout, stderr) = &reports[0];
    assert!(stdout.contains("✓ one"), "{stdout}");
    assert!(stdout.contains("✗ two fails"), "{stdout}");
    assert!(
        !stdout.contains("three fails"),
        "cases after the first failure are dropped: {stdout}"
    );
    assert!(!stdout.contains("four"), "{stdout}");
    assert!(stderr.contains("two fails: Expected 1 to be 2"), "{stderr}");
    assert!(stderr.contains("Stopping on first failure"), "{stderr}");
}

#[test]
#[serial]
fn parallel_honors_only_skip_and_name_filters() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("filters.test.js"),
        r#"test("alpha", () => { expect(1).toBe(1); });
test("beta", () => { expect(1).toBe(1); });
test("gamma", () => { expect(1).toBe(1); });
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("only.test.js"),
        r#"test("kept out", () => { throw new Error("must not run"); });
test.only("focused", () => { expect(1).toBe(1); });
"#,
    )
    .unwrap();

    let skip = run_amber(
        dir.path(),
        &[
            "test",
            "--parallel",
            "--test-skip",
            "beta",
            "filters.test.js",
        ],
        Some(2),
    );
    let stdout = text(&skip.stdout);
    assert!(skip.status.success(), "{stdout} {}", text(&skip.stderr));
    assert!(
        stdout.contains("✓ alpha") && stdout.contains("✓ gamma"),
        "{stdout}"
    );
    assert!(stdout.contains("- beta (skipped)"), "{stdout}");
    assert!(stdout.contains("2 passed, 0 failed, 1 skipped"), "{stdout}");

    let only = run_amber(dir.path(), &["test", "--parallel", "only.test.js"], Some(2));
    let stdout = text(&only.stdout);
    assert!(only.status.success(), "{stdout} {}", text(&only.stderr));
    assert!(stdout.contains("✓ focused"), "{stdout}");
    assert!(stdout.contains("- kept out (skipped)"), "{stdout}");
}

#[test]
#[serial]
fn parallel_reports_collection_errors_and_empty_files_as_failures() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("empty.test.js"), "const x = 1;\n").unwrap();
    let output = run_amber(
        dir.path(),
        &["test", "--parallel", "empty.test.js"],
        Some(2),
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output.stderr).contains("No tests found"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
#[serial]
fn parallel_update_snapshots_falls_back_to_file_level_and_writes_snapshots() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("snap.test.js"),
        r#"test("snapshot", () => { expect({ a: 1 }).toMatchSnapshot(); });
"#,
    )
    .unwrap();

    let output = run_amber(
        dir.path(),
        &["test", "--parallel", "--update-snapshots", "snap.test.js"],
        Some(2),
    );
    let stdout = text(&output.stdout);
    assert!(output.status.success(), "{stdout} {}", text(&output.stderr));
    assert!(
        stdout.contains("file-level"),
        "must say it fell back: {stdout}"
    );
    let snapshot = fs::read_to_string(dir.path().join("__snapshots__/snap.test.js.snap"))
        .expect("snapshot file written");
    assert!(snapshot.contains("snapshot 1"), "{snapshot}");

    // 之后无需 --update-snapshots，用例粒度并行也能读取快照。
    let rerun = run_amber(dir.path(), &["test", "--parallel", "snap.test.js"], Some(2));
    assert!(
        rerun.status.success(),
        "{} {}",
        text(&rerun.stdout),
        text(&rerun.stderr)
    );
    assert!(text(&rerun.stdout).contains("one isolate per test case"));
}

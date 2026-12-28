//! `amber:sqlite`, `amber:std/*`, and `amber:test` resolve to the globals
//! that setup actually installs (`__amber_db`, `__amber_std_*`, `__amber_test`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

fn amber_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_amber"))
}

fn run_amber(args: &[&str], cwd: &Path) -> Output {
    Command::new(amber_bin())
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap_or_else(|err| panic!("failed to spawn amber: {err}"))
}

fn stdout_ok(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "amber failed ({:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status.code()
    );
    stdout.into_owned()
}

#[test]
fn require_amber_sqlite_and_std_aliases() {
    let dir = TempDir::new().expect("temp");
    let output = run_amber(
        &[
            "eval",
            r#"
            const db = require('amber:db');
            const sqlite = require('amber:sqlite');
            const dotenv = require('amber:std/dotenv');
            const cli = require('amber:std/cli');
            const stdFs = require('amber:std/fs');
            const stdCrypto = require('amber:std/crypto');
            const stdAssert = require('amber:std/assert');
            const stdCliColon = require('std:cli');
            if (sqlite !== db) throw new Error('amber:sqlite must alias amber:db');
            if (typeof sqlite.Database !== 'function') throw new Error('Database missing');
            const parsed = dotenv.parse('FOO=bar');
            if (parsed.FOO !== 'bar') throw new Error('dotenv.parse failed');
            if (typeof cli.colors.green !== 'function') throw new Error('cli.colors missing');
            if (stdCliColon !== cli) throw new Error('std:cli must alias amber:std/cli');
            if (typeof stdFs.walkDir !== 'function') throw new Error('std/fs.walkDir missing');
            if (typeof stdCrypto.uuid !== 'function') throw new Error('std/crypto.uuid missing');
            if (typeof stdAssert.assertEquals !== 'function') throw new Error('std/assert missing');
            const mem = new sqlite.Database(':memory:');
            mem.exec('CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT)');
            mem.run('INSERT INTO t (v) VALUES (?)', 'ok');
            const row = mem.query('SELECT v FROM t WHERE id = 1')[0];
            if (row.v !== 'ok') throw new Error('sqlite query mismatch');
            mem.close();
            console.log('aliases-ok');
            "#,
        ],
        dir.path(),
    );
    assert!(stdout_ok(&output).contains("aliases-ok"));
}

#[test]
fn import_amber_sqlite_std_and_test_modules() {
    let dir = TempDir::new().expect("temp");
    fs::write(
        dir.path().join("aliases.mjs"),
        r#"
import sqlite from 'amber:sqlite';
import db from 'amber:db';
import dotenv from 'amber:std/dotenv';
import { describe, it, expect } from 'amber:test';
if (sqlite !== db) throw new Error('esm amber:sqlite must alias amber:db');
if (typeof sqlite.Database !== 'function') throw new Error('Database missing');
if (dotenv.parse('A=1').A !== '1') throw new Error('esm dotenv.parse failed');
if (typeof describe !== 'function' || typeof it !== 'function' || typeof expect !== 'function') {
  throw new Error('amber:test exports missing');
}
expect(1 + 1).toBe(2);
console.log('esm-ok');
"#,
    )
    .expect("write mjs");
    let output = run_amber(&["run", "aliases.mjs"], dir.path());
    assert!(stdout_ok(&output).contains("esm-ok"));
}

#[test]
fn require_amber_test_exports_runner_api() {
    let dir = TempDir::new().expect("temp");
    let output = run_amber(
        &[
            "eval",
            r#"
            const t = require('amber:test');
            if (typeof t.describe !== 'function') throw new Error('describe missing');
            if (typeof t.it !== 'function') throw new Error('it missing');
            if (typeof t.test !== 'function') throw new Error('test missing');
            if (typeof t.expect !== 'function') throw new Error('expect missing');
            t.expect('amber').toContain('mb');
            console.log('test-ok');
            "#,
        ],
        dir.path(),
    );
    assert!(stdout_ok(&output).contains("test-ok"));
}

#[test]
fn amber_test_can_require_amber_test_module() {
    let dir = TempDir::new().expect("temp");
    fs::write(
        dir.path().join("alias.test.js"),
        r#"
const amberTest = require('amber:test');
amberTest.describe('alias suite', () => {
  amberTest.it('uses imported expect', () => {
    amberTest.expect(2 + 2).toBe(4);
  });
});
"#,
    )
    .expect("write test");
    let output = run_amber(&["test", "alias.test.js"], dir.path());
    let stdout = stdout_ok(&output);
    assert!(
        stdout.contains("1 passed") || stdout.contains("Tests passed"),
        "unexpected amber test output:\n{stdout}"
    );
}

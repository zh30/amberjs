//! node-01: createReadStream / callback readdir / mkdtemp / symlink / link / truncate family.
use amberjs::runtime_minimal::MinimalRuntime;
use serial_test::serial;
use std::fs;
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

#[test]
#[serial]
fn callback_readdir_lists_names_and_dirents() {
    let dir = TempDir::new().expect("temp dir");
    fs::write(dir.path().join("a.txt"), "a").expect("seed");
    fs::create_dir(dir.path().join("sub")).expect("subdir");
    let root = js_path(dir.path());
    let code = format!(
        r#"
        const fs = require('fs');
        const root = '{root}';
        (async () => {{
        return await new Promise((resolve, reject) => {{
            fs.readdir(root, (err, names) => {{
                if (err) return reject(err);
                if (!names.includes('a.txt') || !names.includes('sub')) {{
                    return reject(new Error('missing names: ' + names.join(',')));
                }}
                fs.readdir(root, {{ withFileTypes: true }}, (err2, ents) => {{
                    if (err2) return reject(err2);
                    const file = ents.find((e) => e.name === 'a.txt');
                    const sub = ents.find((e) => e.name === 'sub');
                    resolve([file.isFile(), sub.isDirectory(), typeof fs.readdir].join('|'));
                }});
            }});
        }});
        }})()
        "#
    );
    assert_eq!(run(&code), "true|true|function");
}

#[test]
#[serial]
fn mkdtemp_creates_unique_directory() {
    let dir = TempDir::new().expect("temp dir");
    let prefix = js_path(&dir.path().join("tmp-"));
    let code = format!(
        r#"
        const fs = require('fs');
        const prefix = '{prefix}';
        (async () => {{
        const created = fs.mkdtempSync(prefix);
        const syncOk = created.startsWith(prefix) && created.length === prefix.length + 6
            && fs.statSync(created).isDirectory();
        const asyncDir = await fs.promises.mkdtemp(prefix);
        const promiseOk = asyncDir.startsWith(prefix) && asyncDir !== created
            && fs.statSync(asyncDir).isDirectory();
        const cbDir = await new Promise((resolve, reject) => {{
            fs.mkdtemp(prefix, (err, path) => err ? reject(err) : resolve(path));
        }});
        return [syncOk, promiseOk, cbDir.startsWith(prefix), fs.statSync(cbDir).isDirectory()].join('|');
        }})()
        "#
    );
    assert_eq!(run(&code), "true|true|true|true");
}

#[test]
#[serial]
fn symlink_and_readlink_round_trip() {
    let dir = TempDir::new().expect("temp dir");
    let file = dir.path().join("target.txt");
    fs::write(&file, "hello").expect("seed");
    let root = js_path(dir.path());
    let target = js_path(&file);
    let code = format!(
        r#"
        const fs = require('fs');
        const root = '{root}';
        const target = '{target}';
        (async () => {{
        const link = root + '/alias.link';
        fs.symlinkSync(target, link);
        const listed = fs.lstatSync(link).isSymbolicLink();
        const pointed = fs.readlinkSync(link);
        const body = fs.readFileSync(link, 'utf8');
        const cbTarget = await new Promise((resolve, reject) => {{
            fs.readlink(link, (err, value) => err ? reject(err) : resolve(value));
        }});
        const promiseLink = root + '/promise.link';
        await fs.promises.symlink(target, promiseLink);
        const promiseTarget = await fs.promises.readlink(promiseLink);
        return [listed, pointed === target, body, cbTarget === target, promiseTarget === target].join('|');
        }})()
        "#
    );
    assert_eq!(run(&code), "true|true|hello|true|true");
}

#[test]
#[serial]
fn create_read_stream_emits_file_bytes() {
    let dir = TempDir::new().expect("temp dir");
    let file = dir.path().join("payload.txt");
    fs::write(&file, "stream-body").expect("seed");
    let path = js_path(&file);
    let code = format!(
        r#"
        const fs = require('fs');
        const path = '{path}';
        (async () => {{
        const chunks = [];
        await new Promise((resolve, reject) => {{
            const stream = fs.createReadStream(path, {{ encoding: 'utf8' }});
            stream.on('error', reject);
            stream.on('data', (chunk) => chunks.push(String(chunk)));
            stream.on('end', resolve);
        }});
        return chunks.join('');
        }})()
        "#
    );
    assert_eq!(run(&code), "stream-body");
}

#[test]
#[serial]
fn create_write_stream_and_read_stream_pipe() {
    let dir = TempDir::new().expect("temp dir");
    let src = dir.path().join("src.txt");
    let dst = dir.path().join("dst.txt");
    fs::write(&src, "piped-bytes").expect("seed");
    let src_path = js_path(&src);
    let dst_path = js_path(&dst);
    let code = format!(
        r#"
        const fs = require('fs');
        (async () => {{
        await new Promise((resolve, reject) => {{
            const input = fs.createReadStream('{src_path}');
            const output = fs.createWriteStream('{dst_path}');
            input.on('error', reject);
            output.on('error', reject);
            output.on('finish', resolve);
            input.pipe(output);
        }});
        return fs.readFileSync('{dst_path}', 'utf8');
        }})()
        "#
    );
    assert_eq!(run(&code), "piped-bytes");
}

#[test]
#[serial]
fn named_esm_create_read_stream_exists() {
    let dir = TempDir::new().expect("temp dir");
    let script = dir.path().join("read.mjs");
    fs::write(
        &script,
        "import { createReadStream, mkdtempSync, readdir } from 'fs';\n\
         console.log([typeof createReadStream, typeof mkdtempSync, typeof readdir].join('|'));\n",
    )
    .expect("write script");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_amber"))
        .arg("run")
        .arg(&script)
        .output()
        .expect("amber run");
    assert!(
        output.status.success(),
        "named ESM imports failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "function|function|function"
    );
}

#[test]
#[serial]
fn read_stream_and_write_stream_are_distinct_exports() {
    let code = r#"
        const fs = require('fs');
        [
          typeof fs.ReadStream,
          typeof fs.WriteStream,
          fs.ReadStream !== fs.createReadStream,
          fs.WriteStream !== fs.createWriteStream
        ].join('|');
    "#;
    assert_eq!(run(code), "function|function|true|true");
}

#[test]
#[serial]
fn hard_link_and_truncate_round_trip() {
    let dir = TempDir::new().expect("temp dir");
    let file = dir.path().join("source.txt");
    fs::write(&file, "hello-world").expect("seed");
    let root = js_path(dir.path());
    let source = js_path(&file);
    let code = format!(
        r#"
        const fs = require('fs');
        const root = '{root}';
        const source = '{source}';
        (async () => {{
        const hard = root + '/hard.link';
        fs.linkSync(source, hard);
        const linkedBody = fs.readFileSync(hard, 'utf8');
        const cbLink = root + '/cb.link';
        await new Promise((resolve, reject) => {{
            fs.link(source, cbLink, (err) => err ? reject(err) : resolve());
        }});
        const promiseLink = root + '/promise.link';
        await fs.promises.link(source, promiseLink);
        fs.truncateSync(source, 5);
        const truncated = fs.readFileSync(source, 'utf8');
        await new Promise((resolve, reject) => {{
            fs.truncate(source, 3, (err) => err ? reject(err) : resolve());
        }});
        const truncatedAgain = fs.readFileSync(source, 'utf8');
        await fs.promises.truncate(source, 2);
        const promiseTruncated = fs.readFileSync(source, 'utf8');
        return [
          linkedBody,
          fs.readFileSync(cbLink, 'utf8'),
          fs.readFileSync(promiseLink, 'utf8'),
          truncated,
          truncatedAgain,
          promiseTruncated,
          typeof fs.link,
          typeof fs.truncateSync
        ].join('|');
        }})()
        "#
    );
    assert_eq!(
        run(&code),
        "hello-world|he|he|hello|hel|he|function|function"
    );
}

#[test]
#[serial]
fn duplex_end_invokes_final_callback() {
    let code = r#"
        const { Duplex } = require('stream');
        let finalCalled = false;
        const d = new Duplex({
          read() {},
          write(_c, _e, cb) { cb(); },
          final(cb) { finalCalled = true; cb(); }
        });
        d.end();
        String(finalCalled);
    "#;
    assert_eq!(run(code), "true");
}

#[test]
#[serial]
fn duplex_end_invokes_prototype_final_method() {
    let code = r#"
        const { Duplex } = require('stream');
        let finalCalled = false;
        class D extends Duplex {
          _final(cb) { finalCalled = true; cb(); }
        }
        const d = new D({ read() {}, write(_c, _e, cb) { cb(); } });
        d.end();
        String(finalCalled);
    "#;
    assert_eq!(run(code), "true");
}

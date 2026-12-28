//! Regression: `amber:db` BLOB / binary bind parameters must round-trip as bytes.
//!
//! `JSON.stringify(Uint8Array([1, 2, 3]))` is `'{"0":1,"1":2,"2":3}'`. Binding that
//! object used to store TEXT, so a later SELECT read back that string.

use amberjs::runtime_minimal::MinimalRuntime;

#[test]
fn tagged_blob_params_store_sqlite_blob_bytes() {
    let handle = amberjs::database::sqlite::open_database(":memory:", false).expect("open memory");
    amberjs::database::sqlite::exec_database(
        handle,
        "CREATE TABLE blobs (id INTEGER PRIMARY KEY, data BLOB);",
    )
    .expect("create table");

    let (changes, _) = amberjs::database::sqlite::run_statement(
        handle,
        "INSERT INTO blobs (data) VALUES (?)",
        r#"[{"$amberBlob":"AQID"}]"#,
    )
    .expect("insert tagged blob");
    assert_eq!(changes, 1);

    let type_json = amberjs::database::sqlite::query_statement(
        handle,
        "SELECT typeof(data) AS kind, length(data) AS n FROM blobs WHERE id = 1",
        "[]",
    )
    .expect("typeof query");
    let type_rows: serde_json::Value = serde_json::from_str(&type_json).expect("parse typeof");
    assert_eq!(type_rows[0]["kind"], "blob");
    assert_eq!(type_rows[0]["n"], 3);

    let rows_json = amberjs::database::sqlite::query_statement(
        handle,
        "SELECT data FROM blobs WHERE id = 1",
        "[]",
    )
    .expect("select blob");
    let rows: serde_json::Value = serde_json::from_str(&rows_json).expect("parse blob rows");
    assert_eq!(rows[0]["data"]["$amberBlob"], "AQID");

    assert!(amberjs::database::sqlite::close_database(handle));
}

#[test]
fn uint8array_and_buffer_round_trip_as_bytes() {
    let mut runtime = MinimalRuntime::new().expect("create runtime");
    let script = r#"
        const { Database } = require('amber:db');
        const db = new Database(':memory:');
        db.exec('CREATE TABLE blobs (id INTEGER PRIMARY KEY, data BLOB, note TEXT)');

        function assertBytes(label, value, expected) {
            if (typeof value === 'string') {
                throw new Error(label + ' read back a string: ' + value);
            }
            if (Array.isArray(value)) {
                throw new Error(label + ' read back an array, not bytes');
            }
            const isBytes =
                (typeof Uint8Array !== 'undefined' && value instanceof Uint8Array) ||
                (typeof Buffer !== 'undefined' && typeof Buffer.isBuffer === 'function' && Buffer.isBuffer(value));
            if (!isBytes) {
                throw new Error(label + ' is not Buffer or Uint8Array: ' + Object.prototype.toString.call(value));
            }
            if (value.length !== expected.length) {
                throw new Error(label + ' length ' + value.length + ' !== ' + expected.length);
            }
            for (let i = 0; i < expected.length; i++) {
                if (value[i] !== expected[i]) {
                    throw new Error(label + ' byte ' + i + ' is ' + value[i] + ', expected ' + expected[i]);
                }
            }
        }

        db.run('INSERT INTO blobs (data, note) VALUES (?, ?)', new Uint8Array([1, 2, 3]), 'u8');
        const u8row = db.query('SELECT data, typeof(data) AS kind, note FROM blobs WHERE note = ?', 'u8')[0];
        if (u8row.kind !== 'blob') throw new Error('Uint8Array stored as ' + u8row.kind);
        if (u8row.note !== 'u8') throw new Error('TEXT column changed: ' + u8row.note);
        assertBytes('Uint8Array', u8row.data, [1, 2, 3]);

        db.run('INSERT INTO blobs (data, note) VALUES (?, ?)', Buffer.from([0, 255, 128]), 'buf');
        const bufRow = db.prepare('SELECT data, typeof(data) AS kind FROM blobs WHERE note = ?').get('buf');
        if (bufRow.kind !== 'blob') throw new Error('Buffer stored as ' + bufRow.kind);
        assertBytes('Buffer', bufRow.data, [0, 255, 128]);

        const view = new Uint8Array([9, 1, 2, 3, 8]).subarray(1, 4);
        db.prepare('INSERT INTO blobs (data, note) VALUES (?, ?)').run(view, 'view');
        const viewRow = db.prepare('SELECT data FROM blobs WHERE note = ?').get('view');
        assertBytes('subarray', viewRow.data, [1, 2, 3]);

        db.run('INSERT INTO blobs (data, note) VALUES (?, ?)', new Uint8Array([]), 'empty');
        const emptyRow = db.query('SELECT data, length(data) AS n FROM blobs WHERE note = ?', 'empty')[0];
        if (emptyRow.n !== 0) throw new Error('empty blob length ' + emptyRow.n);
        assertBytes('empty', emptyRow.data, []);

        db.close();
    "#;

    runtime
        .execute_code(script)
        .expect("BLOB round-trip script");
}

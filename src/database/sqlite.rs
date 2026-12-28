//! Embedded SQLite Database engine for Amber (`amber:db` / `amber:sqlite`).
//!
//! Provides zero-dependency, in-process SQLite storage powered by native `rusqlite`.
//! Supports both in-memory databases and file-based persistence, prepared statements,
//! and automatic transactions.

use crate::permissions::{
    check_global_permission, check_path, has_restrictions, PermissionAction, PermissionKind,
    ResourceId,
};
use anyhow::{anyhow, Result};
use base64::Engine as _;
use once_cell::sync::Lazy;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::ValueRef;
use rusqlite::{params_from_iter, Connection, OpenFlags};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

/// JSON tag used by the JS `amber:db` layer so Buffer / Uint8Array params survive
/// `JSON.stringify` and round-trip as SQLite BLOBs instead of object strings.
const AMBER_BLOB_KEY: &str = "$amberBlob";

static NEXT_HANDLE: AtomicU32 = AtomicU32::new(1);
static DB_CONNECTIONS: Lazy<Mutex<HashMap<u32, Connection>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// Check a database file before SQLite opens it. SQLite's own `-journal`, `-wal` and
/// `-shm` files next to it count as part of the database.
fn check_database_file(path: &str, readonly: bool) -> Result<(), String> {
    if !has_restrictions() {
        return Ok(());
    }
    if path.starts_with("file:") {
        return check_any_database_file().map_err(|error| {
            format!("{error}: SQLite URI filename '{path}' cannot be checked; use a plain path")
        });
    }
    check_path(PermissionAction::Read, path.as_ref())?;
    if !readonly {
        check_path(PermissionAction::Write, path.as_ref())?;
    }
    Ok(())
}

/// For a file whose path is unknown: only fine when every path is.
fn check_any_database_file() -> Result<(), String> {
    for action in [PermissionAction::Read, PermissionAction::Write] {
        check_global_permission(PermissionKind::FileSystem, action, ResourceId::Any)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// SQL can open files too: `ATTACH`, and `VACUUM INTO`, which attaches its target and
/// writes it even on a read-only connection.
fn authorize_statement(action: AuthAction<'_>) -> Authorization {
    if !has_restrictions() {
        return Authorization::Allow;
    }
    let allowed = match action {
        AuthAction::Attach { filename } => {
            filename.is_empty()
                || filename == ":memory:"
                || check_database_file(filename, false).is_ok()
        }
        // SQLite reports a filename that is not a literal as NULL.
        AuthAction::Unknown { code, .. } => {
            code != rusqlite::ffi::SQLITE_ATTACH || check_any_database_file().is_ok()
        }
        // These move temporary files back onto disk or choose where they go.
        AuthAction::Pragma {
            pragma_name,
            pragma_value: Some(_),
        } => !["temp_store", "temp_store_directory", "data_store_directory"]
            .iter()
            .any(|name| pragma_name.eq_ignore_ascii_case(name)),
        _ => true,
    };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

/// Open a SQLite database and return a unique numeric handle
pub fn open_database(path: &str, readonly: bool) -> Result<u32> {
    let mut conn = if path == ":memory:" || path.is_empty() {
        Connection::open_in_memory()?
    } else {
        check_database_file(path, readonly).map_err(anyhow::Error::msg)?;
        let flags = if readonly {
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_URI
        };
        Connection::open_with_flags(path, flags)?
    };
    if has_restrictions() {
        // Spilled sorts and VACUUM otherwise write to a system temp directory.
        conn.pragma_update(None, "temp_store", "MEMORY")?;
    }
    conn.authorizer(Some(|context: AuthContext<'_>| {
        authorize_statement(context.action)
    }))?;

    let handle = NEXT_HANDLE.fetch_add(1, Ordering::SeqCst);
    let mut conns = DB_CONNECTIONS
        .lock()
        .map_err(|_| anyhow!("Failed to lock DB registry"))?;
    conns.insert(handle, conn);
    Ok(handle)
}

/// Close a database by handle
pub fn close_database(handle: u32) -> bool {
    if let Ok(mut conns) = DB_CONNECTIONS.lock() {
        conns.remove(&handle).is_some()
    } else {
        false
    }
}

/// Execute one or multiple DDL / SQL statements (batch execution)
pub fn exec_database(handle: u32, sql: &str) -> Result<()> {
    let conns = DB_CONNECTIONS
        .lock()
        .map_err(|_| anyhow!("Failed to lock DB registry"))?;
    let conn = conns
        .get(&handle)
        .ok_or_else(|| anyhow!("Database handle {} is closed or invalid", handle))?;
    conn.execute_batch(sql)?;
    Ok(())
}

fn decode_tagged_blob(v: &Value) -> Option<Vec<u8>> {
    let obj = v.as_object()?;
    if obj.len() != 1 {
        return None;
    }
    let encoded = obj.get(AMBER_BLOB_KEY)?.as_str()?;
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()
}

fn json_to_sqlite_value(v: &Value) -> rusqlite::types::Value {
    match v {
        Value::Null => rusqlite::types::Value::Null,
        Value::Bool(b) => rusqlite::types::Value::Integer(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                rusqlite::types::Value::Integer(i)
            } else if let Some(f) = n.as_f64() {
                rusqlite::types::Value::Real(f)
            } else {
                rusqlite::types::Value::Null
            }
        }
        Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        Value::Object(_) => {
            if let Some(bytes) = decode_tagged_blob(v) {
                rusqlite::types::Value::Blob(bytes)
            } else {
                rusqlite::types::Value::Text(v.to_string())
            }
        }
        Value::Array(_) => rusqlite::types::Value::Text(v.to_string()),
    }
}

/// Run a statement (INSERT/UPDATE/DELETE) with parameters, returning (changes, last_insert_rowid)
pub fn run_statement(handle: u32, sql: &str, params_json: &str) -> Result<(usize, i64)> {
    let conns = DB_CONNECTIONS
        .lock()
        .map_err(|_| anyhow!("Failed to lock DB registry"))?;
    let conn = conns
        .get(&handle)
        .ok_or_else(|| anyhow!("Database handle {} is closed or invalid", handle))?;

    let parsed_params: Value = if params_json.is_empty() {
        Value::Array(vec![])
    } else {
        serde_json::from_str(params_json).unwrap_or(Value::Array(vec![]))
    };

    let params_vec: Vec<rusqlite::types::Value> = match parsed_params {
        Value::Array(arr) => arr.iter().map(json_to_sqlite_value).collect(),
        _ => vec![],
    };

    let changes = conn.execute(sql, params_from_iter(params_vec.iter()))?;
    let last_id = conn.last_insert_rowid();
    Ok((changes, last_id))
}

/// Execute a query (SELECT) with parameters, returning a JSON array of row objects
pub fn query_statement(handle: u32, sql: &str, params_json: &str) -> Result<String> {
    let conns = DB_CONNECTIONS
        .lock()
        .map_err(|_| anyhow!("Failed to lock DB registry"))?;
    let conn = conns
        .get(&handle)
        .ok_or_else(|| anyhow!("Database handle {} is closed or invalid", handle))?;

    let parsed_params: Value = if params_json.is_empty() {
        Value::Array(vec![])
    } else {
        serde_json::from_str(params_json).unwrap_or(Value::Array(vec![]))
    };

    let params_vec: Vec<rusqlite::types::Value> = match parsed_params {
        Value::Array(arr) => arr.iter().map(json_to_sqlite_value).collect(),
        _ => vec![],
    };

    let mut stmt = conn.prepare(sql)?;
    let col_names: Vec<String> = stmt
        .column_names()
        .into_iter()
        .map(|s| s.to_string())
        .collect();

    let mut rows = stmt.query(params_from_iter(params_vec.iter()))?;
    let mut results: Vec<Value> = Vec::new();

    while let Some(row) = rows.next()? {
        let mut obj = serde_json::Map::new();
        for (i, name) in col_names.iter().enumerate() {
            let val = match row.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(f) => json!(f),
                ValueRef::Text(s) => {
                    let s_str = String::from_utf8_lossy(s);
                    Value::String(s_str.to_string())
                }
                ValueRef::Blob(b) => {
                    json!({ AMBER_BLOB_KEY: base64::engine::general_purpose::STANDARD.encode(b) })
                }
            };
            obj.insert(name.clone(), val);
        }
        results.push(Value::Object(obj));
    }

    Ok(serde_json::to_string(&results)?)
}

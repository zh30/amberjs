//! Piped `spawn`: live stdio stream stubs + deferred exit callback.
use once_cell::sync::Lazy;
use rusty_v8 as v8;
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;

use super::child_process::{
    call_child_process_callback, child_process_bytes_to_v8_value, string_from_v8_value,
    ChildProcessOutput,
};
use super::child_process_options::{
    configure_spawn_command, write_input_to_stdin, CpOptions, CpStdioMode,
};

static SPAWN_JOB_SEQ: AtomicU64 = AtomicU64::new(1);
static SPAWN_STREAM_SEQ: AtomicU64 = AtomicU64::new(1);
static SPAWN_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone)]
enum SpawnPipeEvent {
    StreamData { stream_id: u64, chunk: Vec<u8> },
    StreamEnd { stream_id: u64 },
    Exit(ChildProcessOutput),
}

static SPAWN_EVENTS: Lazy<Mutex<VecDeque<(u64, SpawnPipeEvent)>>> =
    Lazy::new(|| Mutex::new(VecDeque::new()));

static SPAWN_CALLBACKS: Lazy<Mutex<HashMap<u64, v8::Global<v8::Function>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

static STREAM_LISTENERS: Lazy<Mutex<HashMap<u64, HashMap<String, Vec<v8::Global<v8::Function>>>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

static CHILD_BY_JOB: Lazy<Mutex<HashMap<u64, v8::Global<v8::Object>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

static STREAM_OBJECTS: Lazy<Mutex<HashMap<u64, v8::Global<v8::Object>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

pub fn has_pending_spawn_pipe_work() -> bool {
    SPAWN_IN_FLIGHT.load(Ordering::SeqCst) > 0
        || SPAWN_EVENTS.lock().map(|q| !q.is_empty()).unwrap_or(false)
}

fn next_stream_id() -> u64 {
    SPAWN_STREAM_SEQ.fetch_add(1, Ordering::Relaxed)
}

const STREAM_ID_KEY: &str = "__amberCpStreamId";

fn set_stream_id(scope: &mut v8::PinScope, obj: v8::Local<v8::Object>, stream_id: u64) {
    let key = v8::String::new(scope, STREAM_ID_KEY).unwrap();
    let id_val = v8::Number::new(scope, stream_id as f64);
    obj.set(scope, key.into(), id_val.into());
}

fn stream_id_from_object(scope: &mut v8::PinScope, obj: v8::Local<v8::Object>) -> Option<u64> {
    let key = v8::String::new(scope, STREAM_ID_KEY).unwrap();
    let id_v = obj.get(scope, key.into())?;
    v8::Local::<v8::Number>::try_from(id_v)
        .ok()
        .and_then(|n| n.integer_value(scope))
        .map(|n| n as u64)
}

pub fn cp_pipe_stream_on_callback(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this = args.this();
    // Method `this` for our pipe streams is always an object (Clippy: irrefutable try_from).
    let this_obj = v8::Local::<v8::Object>::try_from(this).unwrap();
    let Some(stream_id) = stream_id_from_object(scope, this_obj) else {
        retval.set(this.into());
        return;
    };
    let event = string_from_v8_value(scope, args.get(0));
    let listener = args.get(1);
    if listener.is_function() {
        if let Ok(listener_fn) = v8::Local::<v8::Function>::try_from(listener) {
            if let Ok(mut map) = STREAM_LISTENERS.lock() {
                let entry = map.entry(stream_id).or_default();
                entry
                    .entry(event)
                    .or_default()
                    .push(v8::Global::new(scope, listener_fn));
            }
        }
    }
    retval.set(this.into());
}

fn create_pipe_stream<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    stream_id: u64,
) -> v8::Local<'s, v8::Object> {
    let stream = v8::Object::new(scope);
    set_stream_id(scope, stream, stream_id);
    let on_tpl = v8::FunctionTemplate::new(scope, cp_pipe_stream_on_callback);
    let on_fn = on_tpl.get_function(scope).unwrap();
    let on_key = v8::String::new(scope, "on").unwrap();
    stream.set(scope, on_key.into(), on_fn.into());
    stream
}

fn cp_stdin_write_callback(
    _scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    // Writable surface is best-effort for cp-01; `options.input` covers common CLI use.
    retval.set(v8::Boolean::new(_scope, true).into());
}

fn create_stdin_stream<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let stdin = v8::Object::new(scope);
    let write_tpl = v8::FunctionTemplate::new(scope, cp_stdin_write_callback);
    let write_fn = write_tpl.get_function(scope).unwrap();
    let write_key = v8::String::new(scope, "write").unwrap();
    stdin.set(scope, write_key.into(), write_fn.into());
    let end_tpl = v8::FunctionTemplate::new(scope, cp_stdin_write_callback);
    let end_fn = end_tpl.get_function(scope).unwrap();
    let end_key = v8::String::new(scope, "end").unwrap();
    stdin.set(scope, end_key.into(), end_fn.into());
    stdin
}

fn invoke_stream_listeners(
    scope: &mut v8::PinScope,
    stream_id: u64,
    event: &str,
    payload: Option<v8::Local<v8::Value>>,
) {
    let listeners: Vec<v8::Global<v8::Function>> = STREAM_LISTENERS
        .lock()
        .ok()
        .and_then(|map| map.get(&stream_id).and_then(|m| m.get(event).cloned()))
        .unwrap_or_default();
    let stream_this: v8::Local<v8::Value> = STREAM_OBJECTS
        .lock()
        .ok()
        .and_then(|map| map.get(&stream_id).cloned())
        .map(|global| v8::Local::new(scope, global).into())
        .unwrap_or_else(|| v8::undefined(scope).into());
    for listener_global in listeners {
        let listener = v8::Local::new(scope, listener_global);
        let call_args: [v8::Local<v8::Value>; 1] = match payload {
            Some(p) => [p],
            None => [v8::undefined(scope).into()],
        };
        let _ = listener.call(scope, stream_this, &call_args);
    }
}

fn read_pipe_to_events(
    stream_id: u64,
    mut reader: Box<dyn Read + Send>,
    label: &'static str,
    capture: Option<std::sync::Arc<Mutex<Vec<u8>>>>,
) {
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => {
                if let Ok(mut q) = SPAWN_EVENTS.lock() {
                    q.push_back((stream_id, SpawnPipeEvent::StreamEnd { stream_id }));
                }
                break;
            }
            Ok(n) => {
                let chunk = buf[..n].to_vec();
                if let Some(cap) = &capture {
                    if let Ok(mut out) = cap.lock() {
                        out.extend_from_slice(&chunk);
                    }
                }
                if let Ok(mut q) = SPAWN_EVENTS.lock() {
                    q.push_back((stream_id, SpawnPipeEvent::StreamData { stream_id, chunk }));
                }
            }
            Err(e) => {
                let msg = format!("{label} read error: {e}");
                if let Ok(mut q) = SPAWN_EVENTS.lock() {
                    q.push_back((
                        stream_id,
                        SpawnPipeEvent::StreamData {
                            stream_id,
                            chunk: msg.into_bytes(),
                        },
                    ));
                    q.push_back((stream_id, SpawnPipeEvent::StreamEnd { stream_id }));
                }
                break;
            }
        }
    }
}

pub fn spawn_with_pipes<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    command: String,
    args: Vec<String>,
    options: CpOptions,
    callback: v8::Global<v8::Function>,
) -> v8::Local<'s, v8::Object> {
    let job_id = SPAWN_JOB_SEQ.fetch_add(1, Ordering::Relaxed);
    let stdout_id = next_stream_id();
    let stderr_id = next_stream_id();

    let child_obj = v8::Object::new(scope);

    let stdout_val = if options.stdio.mode_for_index(1) == CpStdioMode::Pipe {
        let stream = create_pipe_stream(scope, stdout_id);
        if let Ok(mut map) = STREAM_OBJECTS.lock() {
            map.insert(stdout_id, v8::Global::new(scope, stream));
        }
        stream.into()
    } else {
        v8::undefined(scope).into()
    };
    let stdout_key = v8::String::new(scope, "stdout").unwrap();
    child_obj.set(scope, stdout_key.into(), stdout_val);

    let stderr_val = if options.stdio.mode_for_index(2) == CpStdioMode::Pipe {
        let stream = create_pipe_stream(scope, stderr_id);
        if let Ok(mut map) = STREAM_OBJECTS.lock() {
            map.insert(stderr_id, v8::Global::new(scope, stream));
        }
        stream.into()
    } else {
        v8::undefined(scope).into()
    };
    let stderr_key = v8::String::new(scope, "stderr").unwrap();
    child_obj.set(scope, stderr_key.into(), stderr_val);

    let stdin_val = if options.stdio.mode_for_index(0) == CpStdioMode::Pipe {
        create_stdin_stream(scope).into()
    } else {
        v8::undefined(scope).into()
    };
    let stdin_key = v8::String::new(scope, "stdin").unwrap();
    child_obj.set(scope, stdin_key.into(), stdin_val);

    let pid_key = v8::String::new(scope, "pid").unwrap();
    let pid_placeholder = v8::Integer::new(scope, 0);
    child_obj.set(scope, pid_key.into(), pid_placeholder.into());

    let killed_key = v8::String::new(scope, "killed").unwrap();
    child_obj.set(
        scope,
        killed_key.into(),
        v8::Boolean::new(scope, false).into(),
    );

    let exit_code_key = v8::String::new(scope, "exitCode").unwrap();
    child_obj.set(scope, exit_code_key.into(), v8::null(scope).into());

    let signal_key = v8::String::new(scope, "signal").unwrap();
    child_obj.set(scope, signal_key.into(), v8::null(scope).into());

    let on_tpl = v8::FunctionTemplate::new(
        scope,
        super::child_process::child_process_on_pending_callback,
    );
    let on_fn = on_tpl.get_function(scope).unwrap();
    let on_key = v8::String::new(scope, "on").unwrap();
    child_obj.set(scope, on_key.into(), on_fn.into());

    SPAWN_CALLBACKS.lock().unwrap().insert(job_id, callback);
    CHILD_BY_JOB
        .lock()
        .unwrap()
        .insert(job_id, v8::Global::new(scope, child_obj));
    SPAWN_IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
    let input = options.input.clone();
    thread::spawn(move || {
        let output = match spawn_worker(command, args, options, stdout_id, stderr_id) {
            Ok(out) => out,
            Err(err) => ChildProcessOutput {
                stdout: String::new(),
                stderr: err.to_string(),
                exit_code: 1,
            },
        };
        if let Ok(mut q) = SPAWN_EVENTS.lock() {
            q.push_back((job_id, SpawnPipeEvent::Exit(output)));
        }
        SPAWN_IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        let _ = input;
    });

    child_obj
}

fn spawn_worker(
    command: String,
    args: Vec<String>,
    options: CpOptions,
    stdout_id: u64,
    stderr_id: u64,
) -> std::io::Result<ChildProcessOutput> {
    use std::sync::Arc;
    let stdout_buf = Arc::new(Mutex::new(Vec::new()));
    let stderr_buf = Arc::new(Mutex::new(Vec::new()));

    let mut cmd = Command::new(&command);
    cmd.args(&args);
    configure_spawn_command(&mut cmd, &options);
    let mut child: Child = cmd.spawn()?;
    write_input_to_stdin(&mut child, options.input.as_deref())?;
    let mut readers = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        let capture = Arc::clone(&stdout_buf);
        let reader: Box<dyn Read + Send> = Box::new(stdout);
        readers.push(thread::spawn(move || {
            read_pipe_to_events(stdout_id, reader, "stdout", Some(capture));
        }));
    }
    if let Some(stderr) = child.stderr.take() {
        let capture = Arc::clone(&stderr_buf);
        let reader: Box<dyn Read + Send> = Box::new(stderr);
        readers.push(thread::spawn(move || {
            read_pipe_to_events(stderr_id, reader, "stderr", Some(capture));
        }));
    }
    let status = child.wait()?;
    for handle in readers {
        let _ = handle.join();
    }
    let stdout = stdout_buf
        .lock()
        .map(|v| String::from_utf8_lossy(&v).to_string())
        .unwrap_or_default();
    let stderr = stderr_buf
        .lock()
        .map(|v| String::from_utf8_lossy(&v).to_string())
        .unwrap_or_default();
    Ok(ChildProcessOutput {
        stdout,
        stderr,
        exit_code: status.code().unwrap_or(1),
    })
}

pub fn pump_spawn_pipe_events(scope: &mut v8::PinScope) -> usize {
    let mut batch = Vec::new();
    if let Ok(mut q) = SPAWN_EVENTS.lock() {
        while let Some(item) = q.pop_front() {
            batch.push(item);
        }
    }
    let mut delivered = 0usize;
    for (job_id, event) in batch {
        match event {
            SpawnPipeEvent::StreamData { stream_id, chunk } => {
                let chunk_val = child_process_bytes_to_v8_value(scope, &chunk, None);
                invoke_stream_listeners(scope, stream_id, "data", Some(chunk_val));
                delivered += 1;
            }
            SpawnPipeEvent::StreamEnd { stream_id } => {
                invoke_stream_listeners(scope, stream_id, "end", None);
                STREAM_LISTENERS
                    .lock()
                    .ok()
                    .and_then(|mut m| m.remove(&stream_id));
                delivered += 1;
            }
            SpawnPipeEvent::Exit(output) => {
                if let Some(child_global) =
                    CHILD_BY_JOB.lock().ok().and_then(|mut m| m.remove(&job_id))
                {
                    let child = v8::Local::new(scope, child_global);
                    let exit_code_key = v8::String::new(scope, "exitCode").unwrap();
                    let exit_code_val = v8::Integer::new(scope, output.exit_code);
                    child.set(scope, exit_code_key.into(), exit_code_val.into());
                }
                let callback = SPAWN_CALLBACKS
                    .lock()
                    .ok()
                    .and_then(|mut m| m.remove(&job_id));
                if let Some(callback_global) = callback {
                    let callback_local = v8::Local::new(scope, callback_global);
                    call_child_process_callback(scope, callback_local.into(), &output);
                }
                delivered += 1;
            }
        }
    }
    delivered
}

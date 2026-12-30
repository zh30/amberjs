//! Shared `child_process` option parsing and `std::process::Command` configuration.
use rusty_v8 as v8;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn string_from_v8_value(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> String {
    value
        .to_string(scope)
        .map(|value| value.to_rust_string_lossy(scope))
        .unwrap_or_default()
}

fn string_vec_from_v8_array_value(
    scope: &mut v8::PinScope,
    value: v8::Local<v8::Value>,
) -> Vec<String> {
    if !value.is_array() {
        return Vec::new();
    }
    let Ok(array) = v8::Local::<v8::Array>::try_from(value) else {
        return Vec::new();
    };
    let mut values = Vec::new();
    for index in 0..array.length() {
        if let Some(value) = array.get_index(scope, index) {
            values.push(string_from_v8_value(scope, value));
        }
    }
    values
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpStdioMode {
    Pipe,
    Inherit,
    Ignore,
}

#[derive(Clone, Debug, Default)]
pub struct CpStdioConfig {
    pub stdin: Option<CpStdioMode>,
    pub stdout: Option<CpStdioMode>,
    pub stderr: Option<CpStdioMode>,
}

impl CpStdioConfig {
    pub fn spawn_defaults() -> Self {
        Self {
            stdin: Some(CpStdioMode::Pipe),
            stdout: Some(CpStdioMode::Pipe),
            stderr: Some(CpStdioMode::Pipe),
        }
    }

    pub fn mode_for_index(&self, index: usize) -> CpStdioMode {
        let slot = match index {
            0 => self.stdin,
            1 => self.stdout,
            2 => self.stderr,
            _ => None,
        };
        slot.unwrap_or(CpStdioMode::Ignore)
    }

    pub fn to_stdio(&self, index: usize) -> Stdio {
        match self.mode_for_index(index) {
            CpStdioMode::Pipe => Stdio::piped(),
            CpStdioMode::Inherit => Stdio::inherit(),
            CpStdioMode::Ignore => Stdio::null(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CpOptions {
    pub cwd: Option<PathBuf>,
    /// When set, each pair is applied with `Command::env` (merges over inherited env).
    pub env: Vec<(String, String)>,
    pub input: Option<Vec<u8>>,
    pub encoding: Option<String>,
    pub stdio: CpStdioConfig,
}

fn cp_stdio_mode_from_v8(
    scope: &mut v8::PinScope,
    value: v8::Local<v8::Value>,
) -> Option<CpStdioMode> {
    if value.is_string() {
        let s = string_from_v8_value(scope, value);
        return match s.as_str() {
            "pipe" => Some(CpStdioMode::Pipe),
            "inherit" => Some(CpStdioMode::Inherit),
            "ignore" | "discard" => Some(CpStdioMode::Ignore),
            _ => None,
        };
    }
    if let Ok(n) = v8::Local::<v8::Integer>::try_from(value) {
        let fd = n.int32_value(scope).unwrap_or(-1);
        return match fd {
            0 => Some(CpStdioMode::Inherit),
            -1 | 1 => Some(CpStdioMode::Ignore),
            3 | 4 => Some(CpStdioMode::Pipe),
            _ => None,
        };
    }
    None
}

fn parse_stdio_config(scope: &mut v8::PinScope, opts: v8::Local<v8::Object>) -> CpStdioConfig {
    let stdio_key = v8::String::new(scope, "stdio").unwrap();
    let Some(stdio_val) = opts.get(scope, stdio_key.into()) else {
        return CpStdioConfig::spawn_defaults();
    };
    if let Some(mode) = cp_stdio_mode_from_v8(scope, stdio_val) {
        return CpStdioConfig {
            stdin: Some(mode),
            stdout: Some(mode),
            stderr: Some(mode),
        };
    }
    if let Ok(arr) = v8::Local::<v8::Array>::try_from(stdio_val) {
        let mut cfg = CpStdioConfig::spawn_defaults();
        for index in 0..arr.length().min(3) {
            if let Some(entry) = arr.get_index(scope, index) {
                if let Some(mode) = cp_stdio_mode_from_v8(scope, entry) {
                    match index {
                        0 => cfg.stdin = Some(mode),
                        1 => cfg.stdout = Some(mode),
                        2 => cfg.stderr = Some(mode),
                        _ => {}
                    }
                }
            }
        }
        return cfg;
    }
    CpStdioConfig::spawn_defaults()
}

pub(crate) fn v8_value_to_bytes(
    scope: &mut v8::PinScope,
    value: v8::Local<v8::Value>,
) -> Option<Vec<u8>> {
    if value.is_string() {
        return Some(string_from_v8_value(scope, value).into_bytes());
    }
    if let Ok(buf) = v8::Local::<v8::Object>::try_from(value) {
        // Buffer / Uint8Array: read via `.length` and indexed bytes when available.
        let len_key = v8::String::new(scope, "length").unwrap();
        if let Some(len_v) = buf.get(scope, len_key.into()) {
            if let Ok(len_i) = v8::Local::<v8::Integer>::try_from(len_v) {
                let len = len_i.uint32_value(scope).unwrap_or(0) as usize;
                let mut out = Vec::with_capacity(len);
                for i in 0..len {
                    if let Some(byte_v) = buf.get_index(scope, i as u32) {
                        if let Ok(byte_i) = v8::Local::<v8::Integer>::try_from(byte_v) {
                            out.push(byte_i.int32_value(scope).unwrap_or(0) as u8);
                            continue;
                        }
                    }
                    break;
                }
                if out.len() == len {
                    return Some(out);
                }
            }
        }
    }
    None
}

pub fn cp_options_from_v8_object(
    scope: &mut v8::PinScope,
    opts: v8::Local<v8::Object>,
    inherit_stdio_defaults: bool,
) -> CpOptions {
    let mut options = CpOptions {
        stdio: if inherit_stdio_defaults {
            CpStdioConfig::spawn_defaults()
        } else {
            CpStdioConfig::default()
        },
        ..CpOptions::default()
    };

    let cwd_key = v8::String::new(scope, "cwd").unwrap();
    if let Some(cwd_v) = opts.get(scope, cwd_key.into()) {
        if cwd_v.is_string() {
            options.cwd = Some(PathBuf::from(string_from_v8_value(scope, cwd_v)));
        }
    }

    let env_key = v8::String::new(scope, "env").unwrap();
    if let Some(env_v) = opts.get(scope, env_key.into()) {
        if let Ok(env_obj) = v8::Local::<v8::Object>::try_from(env_v) {
            if let Some(names) =
                env_obj.get_own_property_names(scope, v8::GetPropertyNamesArgs::default())
            {
                for i in 0..names.length() {
                    if let Some(key_v) = names.get_index(scope, i) {
                        let key = string_from_v8_value(scope, key_v);
                        if let Some(val_v) = env_obj.get(scope, key_v.into()) {
                            let val = if val_v.is_null() || val_v.is_undefined() {
                                String::new()
                            } else {
                                string_from_v8_value(scope, val_v)
                            };
                            options.env.push((key, val));
                        }
                    }
                }
            }
        }
    }

    let input_key = v8::String::new(scope, "input").unwrap();
    if let Some(input_v) = opts.get(scope, input_key.into()) {
        if let Some(bytes) = v8_value_to_bytes(scope, input_v) {
            options.input = Some(bytes);
        }
    }

    let enc_key = v8::String::new(scope, "encoding").unwrap();
    if let Some(enc_v) = opts.get(scope, enc_key.into()) {
        if !enc_v.is_undefined() && !enc_v.is_null() {
            if let Some(s) = enc_v.to_string(scope) {
                options.encoding = Some(s.to_rust_string_lossy(scope));
            }
        }
    }

    if inherit_stdio_defaults {
        options.stdio = parse_stdio_config(scope, opts);
    }

    options
}

pub fn cp_options_from_v8_value(
    scope: &mut v8::PinScope,
    value: v8::Local<v8::Value>,
    inherit_stdio_defaults: bool,
) -> CpOptions {
    if let Ok(obj) = v8::Local::<v8::Object>::try_from(value) {
        cp_options_from_v8_object(scope, obj, inherit_stdio_defaults)
    } else {
        CpOptions {
            stdio: if inherit_stdio_defaults {
                CpStdioConfig::spawn_defaults()
            } else {
                CpStdioConfig::default()
            },
            ..CpOptions::default()
        }
    }
}

pub fn apply_cp_options(cmd: &mut Command, options: &CpOptions) {
    if let Some(cwd) = &options.cwd {
        cmd.current_dir(cwd);
    }
    for (key, value) in &options.env {
        cmd.env(key, value);
    }
}

pub fn configure_sync_command(cmd: &mut Command, options: &CpOptions) {
    apply_cp_options(cmd, options);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    if options.input.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
}

pub fn configure_spawn_command(cmd: &mut Command, options: &CpOptions) {
    apply_cp_options(cmd, options);
    cmd.stdin(options.stdio.to_stdio(0));
    cmd.stdout(options.stdio.to_stdio(1));
    cmd.stderr(options.stdio.to_stdio(2));
}

pub fn write_input_to_stdin(
    child: &mut std::process::Child,
    input: Option<&[u8]>,
) -> std::io::Result<()> {
    let Some(bytes) = input else {
        return Ok(());
    };
    let Some(mut stdin) = child.stdin.take() else {
        return Ok(());
    };
    if !bytes.is_empty() {
        use std::io::Write;
        stdin.write_all(bytes)?;
        stdin.flush()?;
    }
    // Drop closes the pipe so sync children waiting on stdin EOF can proceed.
    drop(stdin);
    Ok(())
}

pub fn run_shell_command_with_options(
    command: &str,
    options: &CpOptions,
) -> std::io::Result<std::process::Output> {
    let mut cmd = {
        #[cfg(windows)]
        {
            Command::new("cmd")
        }
        #[cfg(not(windows))]
        {
            Command::new("sh")
        }
    };
    #[cfg(windows)]
    {
        cmd.args(["/C", command]);
    }
    #[cfg(not(windows))]
    {
        cmd.arg("-c").arg(command);
    }
    configure_sync_command(&mut cmd, options);
    let mut child = cmd.spawn()?;
    write_input_to_stdin(&mut child, options.input.as_deref())?;
    child.wait_with_output()
}

pub fn run_exec_file_with_options(
    file: &str,
    args: &[String],
    options: &CpOptions,
) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new(file);
    cmd.args(args);
    configure_sync_command(&mut cmd, options);
    let mut child = cmd.spawn()?;
    write_input_to_stdin(&mut child, options.input.as_deref())?;
    child.wait_with_output()
}

/// Resolve `command`, optional `args`, and `options` for spawn-style calls.
pub fn resolve_command_args_options(
    scope: &mut v8::PinScope,
    args: &v8::FunctionCallbackArguments,
    default_stdio: bool,
) -> (String, Vec<String>, CpOptions) {
    let command = args
        .get(0)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();

    let arg1 = args.get(1);
    let arg2 = args.get(2);

    let mut cmd_args = Vec::new();
    let mut options = CpOptions {
        stdio: if default_stdio {
            CpStdioConfig::spawn_defaults()
        } else {
            CpStdioConfig::default()
        },
        ..CpOptions::default()
    };

    if arg1.is_array() {
        cmd_args = string_vec_from_v8_array_value(scope, arg1);
        if arg2.is_object() {
            options = cp_options_from_v8_value(scope, arg2, default_stdio);
        }
    } else if arg1.is_object() && !arg1.is_function() {
        options = cp_options_from_v8_value(scope, arg1, default_stdio);
    }

    (command, cmd_args, options)
}

pub fn trailing_callback_from_spawn_args<'s>(
    args: &v8::FunctionCallbackArguments<'s>,
) -> Option<v8::Local<'s, v8::Function>> {
    let arg1 = args.get(1);
    let arg2 = args.get(2);
    let arg3 = args.get(3);
    if arg1.is_function() {
        return v8::Local::<v8::Function>::try_from(arg1).ok();
    }
    if arg1.is_array() {
        if arg2.is_function() {
            return v8::Local::<v8::Function>::try_from(arg2).ok();
        }
        if arg3.is_function() {
            return v8::Local::<v8::Function>::try_from(arg3).ok();
        }
    } else if arg1.is_object() {
        if arg2.is_function() {
            return v8::Local::<v8::Function>::try_from(arg2).ok();
        }
    } else if arg2.is_function() {
        return v8::Local::<v8::Function>::try_from(arg2).ok();
    }
    None
}

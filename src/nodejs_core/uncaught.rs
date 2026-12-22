//! Uncaught exceptions from callbacks that have no JS caller: timers, `nextTick`,
//! microtasks, and events delivered by the event loop.
//!
//! Every path ends in [`report`], which is where a `process` level
//! `uncaughtException` listener has to be consulted once those events exist.

use crate::web_api::error_event::call_onerror_handler;
use rusty_v8 as v8;
use std::cell::{Cell, RefCell};
use std::fmt;

thread_local! {
    /// Set once an exception is fatal. The event loop turns it into `Err`.
    static PENDING: RefCell<Option<anyhow::Error>> = const { RefCell::new(None) };
    static USER_CODE_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// Fatal uncaught exception. `Display` is the full stderr report.
#[derive(Debug)]
pub struct UncaughtException {
    report: String,
}

impl fmt::Display for UncaughtException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.report)
    }
}

impl std::error::Error for UncaughtException {}

/// Marks user code as running, so [`message_listener`] can tell a user
/// microtask from a failing runtime bootstrap script.
pub struct UserCodeGuard {
    previous: bool,
}

impl UserCodeGuard {
    pub fn enter() -> Self {
        PENDING.with(|pending| pending.borrow_mut().take());
        Self {
            previous: USER_CODE_ACTIVE.with(|active| active.replace(true)),
        }
    }
}

impl Drop for UserCodeGuard {
    fn drop(&mut self) {
        USER_CODE_ACTIVE.with(|active| active.set(self.previous));
    }
}

pub fn is_pending() -> bool {
    PENDING.with(|pending| pending.borrow().is_some())
}

/// Call a callback that has no JS caller. Does nothing once an exception is
/// fatal. Returns whether the callback completed.
pub fn call(
    scope: &mut v8::PinScope,
    callback: v8::Local<v8::Function>,
    args: &[v8::Local<v8::Value>],
) -> bool {
    if is_pending() {
        return false;
    }
    v8::tc_scope!(let scope, scope);
    let receiver = v8::undefined(scope).into();
    let completed = callback.call(scope, receiver, args).is_some();
    settle(scope);
    completed
}

/// Report whatever `scope` caught, if anything, and reset it.
pub fn settle(scope: &mut v8::PinnedRef<v8::TryCatch<v8::HandleScope>>) {
    if !scope.has_caught() {
        return;
    }
    let terminated = scope.has_terminated();
    let exception = scope.exception();
    let message = scope.message();
    scope.reset();
    if is_pending() {
        return;
    }
    if terminated {
        set_pending(anyhow::anyhow!(
            "Script execution terminated (timeout or memory limit reached)"
        ));
    } else if let Some(exception) = exception {
        report(scope, exception, message);
    }
}

/// Return the fatal exception, if any, and drop the work that must not outlive it.
pub fn check(scope: &mut v8::PinScope) -> anyhow::Result<()> {
    let Some(error) = PENDING.with(|pending| pending.borrow_mut().take()) else {
        return Ok(());
    };
    scope.cancel_terminate_execution();
    super::process::clear_next_tick_queue();
    super::timers::cleanup_all_timers();
    Err(error)
}

/// V8 reports a throwing `queueMicrotask` callback here instead of returning it
/// from the microtask checkpoint.
pub extern "C" fn message_listener(
    message: v8::Local<v8::Message>,
    exception: v8::Local<v8::Value>,
) {
    v8::callback_scope!(unsafe let scope, message);
    let context = scope.get_current_context();
    let scope = &mut v8::ContextScope::new(scope, context);
    if !USER_CODE_ACTIVE.with(Cell::get) {
        eprintln!("{}", message.get(scope).to_rust_string_lossy(scope));
    } else if !is_pending() {
        report(scope, exception, Some(message));
    }
}

fn set_pending(error: anyhow::Error) {
    PENDING.with(|pending| *pending.borrow_mut() = Some(error));
}

fn report(
    scope: &mut v8::PinScope,
    exception: v8::Local<v8::Value>,
    message: Option<v8::Local<v8::Message>>,
) {
    v8::tc_scope!(let scope, scope);
    let position = message.map(|message| Position::new(scope, message));
    let text = exception
        .to_detail_string(scope)
        .map(|text| text.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let (file, line, column) = position
        .as_ref()
        .map(|p| (p.file.as_str(), p.line as u32, p.start_column as u32 + 1))
        .unwrap_or_default();
    if call_onerror_handler(scope, &text, file, line, column, Some(exception)) {
        return;
    }
    scope.reset();

    let mut report = position.map(|p| p.render()).unwrap_or_default();
    match error_stack(scope, exception) {
        Some(stack) => {
            if !report.is_empty() {
                report.push('\n');
            }
            report.push_str(&stack);
        }
        None => {
            report.insert(0, '\n');
            report.push_str(&inspect(scope, exception).unwrap_or(text));
        }
    }
    report.push_str(concat!("\n\nAmber v", env!("CARGO_PKG_VERSION")));
    set_pending(UncaughtException { report }.into());
    // Drops the rest of the microtask queue: nothing may run after this.
    scope.terminate_execution();
}

struct Position {
    file: String,
    line: usize,
    start_column: usize,
    end_column: usize,
    source_line: String,
}

impl Position {
    fn new(scope: &mut v8::PinScope, message: v8::Local<v8::Message>) -> Self {
        Self {
            file: message
                .get_script_resource_name(scope)
                .filter(|name| name.is_string())
                .map(|name| name.to_rust_string_lossy(scope))
                .unwrap_or_default(),
            line: message.get_line_number(scope).unwrap_or(0),
            start_column: message.get_start_column(),
            end_column: message.get_end_column(),
            source_line: message
                .get_source_line(scope)
                .map(|line| line.to_rust_string_lossy(scope))
                .unwrap_or_default(),
        }
    }

    /// `file:line`, the source line, and a caret line, like Node.
    fn render(&self) -> String {
        if self.file.is_empty() {
            return String::new();
        }
        let generated = format!("{}:{}", self.file, self.line);
        let frame = format!("{generated}:{}", self.start_column + 1);
        let mapped = crate::runtime_minimal::apply_active_source_map(&frame);
        if mapped.trim_end() != frame {
            // The excerpt would show transpiled code, so print the position only.
            let mapped = mapped.trim_end();
            let location = mapped.rsplit_once(':').map_or(mapped, |(head, _)| head);
            return format!("{location}\n");
        }
        // Keep tabs so the caret lines up with the excerpt above it.
        let indent: String = self
            .source_line
            .chars()
            .take(self.start_column)
            .map(|c| if c == '\t' { '\t' } else { ' ' })
            .collect();
        let carets = "^".repeat(self.end_column.saturating_sub(self.start_column).max(1));
        format!("{generated}\n{}\n{indent}{carets}\n", self.source_line)
    }
}

fn error_stack(scope: &mut v8::PinScope, exception: v8::Local<v8::Value>) -> Option<String> {
    let object = v8::Local::<v8::Object>::try_from(exception).ok()?;
    let key = v8::String::new(scope, "stack")?;
    let stack = object
        .get(scope, key.into())
        .filter(|stack| stack.is_string())?
        .to_rust_string_lossy(scope);
    let stack = crate::runtime_minimal::apply_active_source_map(&stack);
    Some(stack.trim_end().to_string())
}

fn inspect(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> Option<String> {
    if !value.is_object() {
        return None;
    }
    let global = scope.get_current_context().global(scope);
    let util_key = v8::String::new(scope, "util")?;
    let util = global.get(scope, util_key.into())?;
    let util = v8::Local::<v8::Object>::try_from(util).ok()?;
    let inspect_key = v8::String::new(scope, "inspect")?;
    let inspect = util.get(scope, inspect_key.into())?;
    let inspect = v8::Local::<v8::Function>::try_from(inspect).ok()?;
    let result = inspect.call(scope, util.into(), &[value])?;
    Some(result.to_rust_string_lossy(scope))
}

//! Uncaught exceptions from callbacks that have no JS caller: timers, `nextTick`,
//! microtasks, events delivered by the event loop, and HTTP request handlers.
//! Unhandled Promise rejections join them through [`check_all`].
//!
//! A fatal report consults, in order: `globalThis.onerror` returning `true`,
//! then `process` `uncaughtException` listeners. Rejections first emit
//! `unhandledRejection`; with no listener they become an uncaught exception
//! with origin `unhandledRejection`, as in Node.

use crate::web_api::error_event::call_onerror_handler;
use rusty_v8 as v8;
use std::cell::{Cell, RefCell};
use std::fmt;

thread_local! {
    /// Set once an exception is fatal. The event loop turns it into `Err`.
    static PENDING: RefCell<Option<anyhow::Error>> = const { RefCell::new(None) };
    static USER_CODE_ACTIVE: Cell<bool> = const { Cell::new(false) };
    /// Inside a `process` `uncaughtException` emission. A throw from a listener
    /// is fatal and must not be emitted again (Node exits 7 for it).
    static EMITTING_UNCAUGHT: Cell<bool> = const { Cell::new(false) };
    static PENDING_REJECTIONS: RefCell<Vec<PendingRejection>> = const { RefCell::new(Vec::new()) };
    static EMITTED_REJECTIONS: RefCell<Vec<PendingRejection>> = const { RefCell::new(Vec::new()) };
    static HANDLED_REJECTIONS: RefCell<Vec<v8::Global<v8::Promise>>> =
        const { RefCell::new(Vec::new()) };
    /// Promises whose rejection the host itself consumes (module evaluation
    /// promises behind `import()` / `require(esm)`): never unhandled, even
    /// though no JS handler is attached. Entries are added by
    /// [`suppress_rejection`] before V8 reports the rejection and dropped
    /// when the report arrives.
    static SUPPRESSED_REJECTIONS: RefCell<Vec<v8::Global<v8::Promise>>> =
        const { RefCell::new(Vec::new()) };
}

struct PendingRejection {
    promise: v8::Global<v8::Promise>,
    reason: v8::Global<v8::Value>,
}

/// Fatal uncaught exception. `Display` is the full stderr report.
#[derive(Debug)]
pub struct UncaughtException {
    report: String,
    handler_threw: bool,
}

impl UncaughtException {
    /// The `uncaughtException` listener itself threw; Node exits 7 for this.
    pub fn handler_threw(&self) -> bool {
        self.handler_threw
    }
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
        PENDING_REJECTIONS.with(|pending| pending.borrow_mut().clear());
        EMITTED_REJECTIONS.with(|pending| pending.borrow_mut().clear());
        HANDLED_REJECTIONS.with(|pending| pending.borrow_mut().clear());
        SUPPRESSED_REJECTIONS.with(|pending| pending.borrow_mut().clear());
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

/// Put back an error [`check`] took, for callers that must unwind through a
/// `Result<_, String>` boundary and let their own `check` surface it.
pub fn restore_pending(error: anyhow::Error) {
    PENDING.with(|pending| *pending.borrow_mut() = Some(error));
}

pub enum RejectionState {
    /// `unhandledRejection` fired and a listener (or window handler) took it.
    Handled,
    /// Recorded but not yet emitted.
    Pending,
    /// Never recorded (handled before recording, or not tracked by V8).
    Unknown,
}

fn rejection_in(
    scope: &mut v8::PinScope,
    list: &'static std::thread::LocalKey<RefCell<Vec<PendingRejection>>>,
    promise: v8::Local<v8::Promise>,
) -> bool {
    list.with(|queue| {
        queue
            .borrow()
            .iter()
            .any(|rejection| v8::Local::new(scope, &rejection.promise) == promise)
    })
}

/// Where a promise's rejection stands in the tracking above.
pub fn rejection_state(
    scope: &mut v8::PinScope,
    promise: v8::Local<v8::Promise>,
) -> RejectionState {
    if rejection_in(scope, &EMITTED_REJECTIONS, promise) {
        RejectionState::Handled
    } else if rejection_in(scope, &PENDING_REJECTIONS, promise) {
        RejectionState::Pending
    } else {
        RejectionState::Unknown
    }
}

pub fn has_pending_rejections() -> bool {
    PENDING_REJECTIONS.with(|pending| !pending.borrow().is_empty())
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

/// Emit queued `rejectionHandled` / `unhandledRejection` process events, then
/// [`check`]. Call where the loop has just drained microtasks.
pub fn check_all(scope: &mut v8::PinScope) -> anyhow::Result<()> {
    if is_pending() {
        return check(scope);
    }
    let handled = HANDLED_REJECTIONS.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
    for promise_global in handled {
        let promise = v8::Local::new(scope, &promise_global);
        match emit_process(scope, "rejectionHandled", &[promise.into()]) {
            EmitOutcome::Threw(thrown, thrown_message) => {
                let thrown = v8::Local::new(scope, &thrown);
                let thrown_message = thrown_message.as_ref().map(|m| v8::Local::new(scope, m));
                fatal(
                    scope,
                    thrown,
                    thrown_message,
                    "uncaughtException",
                    thrown,
                    None,
                );
            }
            _ => {}
        }
        if is_pending() {
            return check(scope);
        }
    }

    let pending = PENDING_REJECTIONS.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
    for rejection in pending {
        let promise = v8::Local::new(scope, &rejection.promise);
        let reason = v8::Local::new(scope, &rejection.reason);
        let window_handled = dispatch_window_rejection(scope, promise, reason);
        match emit_process(
            scope,
            "unhandledRejection",
            &[reason.into(), promise.into()],
        ) {
            EmitOutcome::Handled => {
                EMITTED_REJECTIONS.with(|queue| queue.borrow_mut().push(rejection));
            }
            EmitOutcome::Threw(thrown, thrown_message) => {
                EMITTED_REJECTIONS.with(|queue| queue.borrow_mut().push(rejection));
                let thrown = v8::Local::new(scope, &thrown);
                let thrown_message = thrown_message.as_ref().map(|m| v8::Local::new(scope, m));
                fatal(
                    scope,
                    thrown,
                    thrown_message,
                    "uncaughtException",
                    thrown,
                    None,
                );
                if is_pending() {
                    return check(scope);
                }
            }
            EmitOutcome::NoListeners => {
                if window_handled {
                    EMITTED_REJECTIONS.with(|queue| queue.borrow_mut().push(rejection));
                    continue;
                }
                let listener_arg = rejection_listener_arg(scope, reason);
                let override_report = if error_stack(scope, reason).is_some() {
                    None
                } else {
                    Some(rejection_report(scope, reason))
                };
                fatal(
                    scope,
                    reason,
                    None,
                    "unhandledRejection",
                    listener_arg,
                    override_report,
                );
                if is_pending() {
                    return check(scope);
                }
                EMITTED_REJECTIONS.with(|queue| queue.borrow_mut().push(rejection));
            }
        }
    }
    check(scope)
}

/// Record a promise V8 rejected with no handler (from the promise reject callback).
pub fn record_rejection(
    scope: &mut v8::PinScope,
    promise: v8::Global<v8::Promise>,
    reason: v8::Global<v8::Value>,
) {
    let suppressed = SUPPRESSED_REJECTIONS.with(|list| {
        let mut list = list.borrow_mut();
        let target = v8::Local::new(scope, &promise);
        match list
            .iter()
            .position(|pending| v8::Local::new(scope, pending) == target)
        {
            Some(position) => {
                list.remove(position);
                true
            }
            None => false,
        }
    });
    if suppressed {
        return;
    }
    PENDING_REJECTIONS.with(|queue| {
        queue
            .borrow_mut()
            .push(PendingRejection { promise, reason });
    });
}

/// Mark a promise's rejection as host-consumed: drop it from the pending
/// queue if already recorded, and ignore V8's report if it has not fired yet.
pub fn suppress_rejection(scope: &mut v8::PinScope, promise: v8::Local<v8::Promise>) {
    let was_pending = PENDING_REJECTIONS.with(|queue| {
        let mut queue = queue.borrow_mut();
        let before = queue.len();
        queue.retain(|rejection| v8::Local::new(scope, &rejection.promise) != promise);
        queue.len() != before
    });
    if !was_pending {
        SUPPRESSED_REJECTIONS.with(|list| list.borrow_mut().push(v8::Global::new(scope, promise)));
    }
}

/// A handler was attached to an already-rejected promise. If its
/// `unhandledRejection` already fired, queue `rejectionHandled`.
pub fn record_handler_added(scope: &mut v8::PinScope, promise: v8::Global<v8::Promise>) {
    let target = v8::Local::new(scope, &promise);
    let mut pending_index = None;
    PENDING_REJECTIONS.with(|queue| {
        let queue = queue.borrow();
        for (index, rejection) in queue.iter().enumerate() {
            if v8::Local::new(scope, &rejection.promise) == target {
                pending_index = Some(index);
                break;
            }
        }
    });
    if let Some(index) = pending_index {
        PENDING_REJECTIONS.with(|queue| {
            queue.borrow_mut().remove(index);
        });
        return;
    }
    let mut emitted_index = None;
    EMITTED_REJECTIONS.with(|queue| {
        let queue = queue.borrow();
        for (index, rejection) in queue.iter().enumerate() {
            if v8::Local::new(scope, &rejection.promise) == target {
                emitted_index = Some(index);
                break;
            }
        }
    });
    if let Some(index) = emitted_index {
        EMITTED_REJECTIONS.with(|queue| {
            queue.borrow_mut().remove(index);
        });
        HANDLED_REJECTIONS.with(|queue| queue.borrow_mut().push(promise));
    }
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

enum EmitOutcome {
    Handled,
    NoListeners,
    Threw(v8::Global<v8::Value>, Option<v8::Global<v8::Message>>),
}

/// Call `process.emit(event, args)`. `Handled` when at least one listener ran.
fn emit_process(
    scope: &mut v8::PinScope,
    event: &str,
    args: &[v8::Local<v8::Value>],
) -> EmitOutcome {
    let global = scope.get_current_context().global(scope);
    let emit_fn = global
        .get(scope, v8::String::new(scope, "process").unwrap().into())
        .and_then(|process| v8::Local::<v8::Object>::try_from(process).ok())
        .and_then(|process| {
            process
                .get(scope, v8::String::new(scope, "emit").unwrap().into())
                .and_then(|emit| v8::Local::<v8::Function>::try_from(emit).ok())
                .map(|emit| (process, emit))
        });
    let Some((process, emit_fn)) = emit_fn else {
        return EmitOutcome::NoListeners;
    };
    v8::tc_scope!(let tc_scope, scope);
    let mut full_args: Vec<v8::Local<v8::Value>> =
        vec![v8::String::new(tc_scope, event).unwrap().into()];
    full_args.extend(args.iter().copied());
    match emit_fn.call(tc_scope, process.into(), &full_args) {
        Some(value) => {
            if value.boolean_value(tc_scope) {
                EmitOutcome::Handled
            } else {
                EmitOutcome::NoListeners
            }
        }
        None => {
            if tc_scope.has_caught() {
                let exception = tc_scope.exception().map(|e| v8::Global::new(tc_scope, e));
                let message = tc_scope.message().map(|m| v8::Global::new(tc_scope, m));
                tc_scope.reset();
                if let Some(exception) = exception {
                    return EmitOutcome::Threw(exception, message);
                }
            }
            EmitOutcome::NoListeners
        }
    }
}

/// The web-compat `unhandledrejection` window event. Returns whether a window
/// handler took it (`onunhandledrejection` set, or the event was prevented).
fn dispatch_window_rejection(
    scope: &mut v8::PinScope,
    promise: v8::Local<v8::Promise>,
    reason: v8::Local<v8::Value>,
) -> bool {
    let global = scope.get_current_context().global(scope);
    let key = v8::String::new(scope, "__amber_dispatch_unhandled_rejection").unwrap();
    let Some(fn_val) = global.get(scope, key.into()) else {
        return false;
    };
    let Ok(func) = v8::Local::<v8::Function>::try_from(fn_val) else {
        return false;
    };
    v8::tc_scope!(let tc_scope, scope);
    match func.call(tc_scope, global.into(), &[promise.into(), reason.into()]) {
        Some(value) => value.boolean_value(tc_scope),
        None => false,
    }
}

fn report(
    scope: &mut v8::PinScope,
    exception: v8::Local<v8::Value>,
    message: Option<v8::Local<v8::Message>>,
) {
    fatal(
        scope,
        exception,
        message,
        "uncaughtException",
        exception,
        None,
    );
}

/// Make `exception` fatal unless `onerror` or an `uncaughtException` listener
/// handles it. `listener_arg` differs from `exception` for non-Error rejection
/// reasons, which Node wraps in an `UnhandledPromiseRejection` error.
fn fatal(
    scope: &mut v8::PinScope,
    exception: v8::Local<v8::Value>,
    message: Option<v8::Local<v8::Message>>,
    origin: &str,
    listener_arg: v8::Local<v8::Value>,
    override_report: Option<String>,
) {
    v8::tc_scope!(let scope, scope);
    let text = exception
        .to_detail_string(scope)
        .map(|text| text.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let position = message.map(|message| Position::new(scope, message));
    let (file, line, column) = position
        .as_ref()
        .map(|p| (p.file.as_str(), p.line as u32, p.start_column as u32 + 1))
        .unwrap_or_default();
    if call_onerror_handler(scope, &text, file, line, column, Some(exception)) {
        return;
    }
    scope.reset();

    if EMITTING_UNCAUGHT.with(Cell::get) {
        let report =
            override_report.unwrap_or_else(|| build_report(scope, exception, message, &text));
        set_pending(
            UncaughtException {
                report,
                handler_threw: true,
            }
            .into(),
        );
        scope.terminate_execution();
        return;
    }

    let origin_value = v8::String::new(scope, origin).unwrap();
    EMITTING_UNCAUGHT.with(|flag| flag.set(true));
    let outcome = emit_process(
        scope,
        "uncaughtException",
        &[listener_arg, origin_value.into()],
    );
    EMITTING_UNCAUGHT.with(|flag| flag.set(false));
    match outcome {
        EmitOutcome::Handled => {}
        EmitOutcome::Threw(thrown, thrown_message) => {
            let thrown = v8::Local::new(scope, &thrown);
            let thrown_message = thrown_message.as_ref().map(|m| v8::Local::new(scope, m));
            let thrown_text = thrown
                .to_detail_string(scope)
                .map(|text| text.to_rust_string_lossy(scope))
                .unwrap_or_default();
            set_pending(
                UncaughtException {
                    report: build_report(scope, thrown, thrown_message, &thrown_text),
                    handler_threw: true,
                }
                .into(),
            );
            scope.terminate_execution();
        }
        EmitOutcome::NoListeners => {
            let report =
                override_report.unwrap_or_else(|| build_report(scope, exception, message, &text));
            set_pending(
                UncaughtException {
                    report,
                    handler_threw: false,
                }
                .into(),
            );
            scope.terminate_execution();
        }
    }
}

fn build_report(
    scope: &mut v8::PinScope,
    exception: v8::Local<v8::Value>,
    message: Option<v8::Local<v8::Message>>,
    text: &str,
) -> String {
    let position = message.map(|message| Position::new(scope, message));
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
            report.push_str(&inspect(scope, exception).unwrap_or_else(|| text.to_string()));
        }
    }
    report.push_str(concat!("\n\nAmber v", env!("CARGO_PKG_VERSION")));
    report
}

/// What an `uncaughtException` listener receives for a rejection: the reason
/// itself for Errors, Node's `UnhandledPromiseRejection` wrapper otherwise.
fn rejection_listener_arg<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    reason: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    if error_stack(scope, reason).is_some() {
        return reason;
    }
    let message = unhandled_rejection_message(scope, reason);
    let error = v8::Exception::error(scope, v8::String::new(scope, &message).unwrap());
    if let Ok(object) = v8::Local::<v8::Object>::try_from(error) {
        let name = v8::String::new(scope, "name").unwrap();
        let wrapped_name = v8::String::new(scope, "UnhandledPromiseRejection").unwrap();
        let _ = object.set(scope, name.into(), wrapped_name.into());
        let code = v8::String::new(scope, "code").unwrap();
        let code_value = v8::String::new(scope, "ERR_UNHANDLED_REJECTION").unwrap();
        let _ = object.set(scope, code.into(), code_value.into());
    }
    error
}

fn rejection_report(scope: &mut v8::PinScope, reason: v8::Local<v8::Value>) -> String {
    format!(
        "UnhandledPromiseRejection: {}{}",
        unhandled_rejection_message(scope, reason),
        concat!("\n\nAmber v", env!("CARGO_PKG_VERSION"))
    )
}

fn unhandled_rejection_message(scope: &mut v8::PinScope, reason: v8::Local<v8::Value>) -> String {
    format!(
        "This error originated either by throwing inside of an async function without a catch block, or by rejecting a promise which was not handled with .catch(). The promise rejected with the reason {}.",
        rejection_reason_text(scope, reason)
    )
}

fn rejection_reason_text(scope: &mut v8::PinScope, reason: v8::Local<v8::Value>) -> String {
    if reason.is_string() {
        let plain = reason.to_rust_string_lossy(scope);
        v8::tc_scope!(let tc_scope, scope);
        let global = tc_scope.get_current_context().global(tc_scope);
        let json = global
            .get(tc_scope, v8::String::new(tc_scope, "JSON").unwrap().into())
            .and_then(|json| v8::Local::<v8::Object>::try_from(json).ok())
            .and_then(|json| {
                json.get(
                    tc_scope,
                    v8::String::new(tc_scope, "stringify").unwrap().into(),
                )
                .and_then(|stringify| v8::Local::<v8::Function>::try_from(stringify).ok())
                .and_then(|stringify| stringify.call(tc_scope, json.into(), &[reason]))
            })
            .map(|value| value.to_rust_string_lossy(tc_scope));
        if let Some(text) = json {
            return text;
        }
        return format!("\"{plain}\"");
    }
    if reason.is_object() {
        return "#<Object>".to_string();
    }
    if reason.is_function() {
        return "#<Function>".to_string();
    }
    reason
        .to_string(scope)
        .map(|text| text.to_rust_string_lossy(scope))
        .unwrap_or_default()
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

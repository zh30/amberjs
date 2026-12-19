//! Line, branch and function coverage for `amber test --coverage`.
//!
//! Every module the test run loads from disk (CommonJS and ES modules, JS and
//! TS) is parsed with oxc and rewritten so that statements, function bodies and
//! branch arms (`if`/`else`, `switch` cases, ternaries, `&&` / `||` / `??`
//! operands) bump counters while V8 executes the code. Line numbers always refer
//! to the **original** source because TypeScript is instrumented before
//! transpilation. Counters live in the isolate (`globalThis.__amberCovData`);
//! the CLI collects them per isolate and merges them here.
//!
//! Test files themselves, `node_modules`, and files outside the project root are
//! not instrumented. Only modules that were actually loaded are reported.

use anyhow::{anyhow, Result};
use oxc::allocator::Allocator;
use oxc::ast::ast::{
    ArrowFunctionBody, ArrowFunctionExpression, BindingPattern, ConditionalExpression, Declaration,
    ExportDefaultDeclarationKind, Expression, ForInStatement, ForOfStatement, ForStatement,
    Function, IfStatement, LogicalExpression, MethodDefinition, ObjectProperty, PropertyKey,
    Statement, SwitchStatement, TSGlobalDeclaration, TSNamespaceDeclaration, VariableDeclarator,
    WhileStatement,
};
use oxc::ast::ast::{DoWhileStatement, TSExternalModuleDeclaration};
use oxc::ast_visit::{walk, Visit};
use oxc::parser::{ParseOptions, Parser};
use oxc::span::{GetSpan, SourceType};
use oxc::syntax::scope::ScopeFlags;
use serde::Deserialize;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// Installs the counter functions in an isolate. Must run before instrumented code.
pub const COVERAGE_RUNTIME_PRELUDE: &str = r#"
(function () {
  if (globalThis.__amberCovData) return;
  const data = Object.create(null);
  const define = (name, value) => Object.defineProperty(globalThis, name, {
    value, configurable: true, writable: true, enumerable: false
  });
  const slot = (file) => data[file] || (data[file] = {
    s: Object.create(null), b: Object.create(null), f: Object.create(null)
  });
  define('__amberCovData', data);
  define('__amberCovS', function (file, id) {
    const s = slot(file).s; s[id] = (s[id] || 0) + 1;
  });
  define('__amberCovB', function (file, id, arm) {
    const b = slot(file).b;
    const arms = b[id] || (b[id] = Object.create(null));
    arms[arm] = (arms[arm] || 0) + 1;
  });
  define('__amberCovF', function (file, id) {
    const f = slot(file).f; f[id] = (f[id] || 0) + 1;
  });
})();
"#;

/// JS expression that serializes this isolate's counters.
pub const COVERAGE_COLLECT_SCRIPT: &str = "JSON.stringify(globalThis.__amberCovData || {})";

// ---------------------------------------------------------------------------
// Static maps (what was instrumented)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct BranchMap {
    pub line: usize,
    pub kind: &'static str,
    pub arms: usize,
}

#[derive(Debug, Clone)]
pub struct FunctionMap {
    pub name: String,
    pub line: usize,
}

/// Everything instrumentation learned about one source file.
#[derive(Debug, Clone, Default)]
pub struct FileMap {
    pub path: PathBuf,
    /// Start line (1-based) of each statement probe; index = probe id.
    pub statements: Vec<usize>,
    pub branches: Vec<BranchMap>,
    pub functions: Vec<FunctionMap>,
}

#[derive(Debug, Clone)]
pub struct InstrumentedSource {
    pub code: String,
    pub map: FileMap,
}

impl InstrumentedSource {
    /// Distinct lines that carry at least one statement probe.
    pub fn executable_lines(&self) -> Vec<usize> {
        let mut lines = self.map.statements.clone();
        lines.sort_unstable();
        lines.dedup();
        lines
    }
}

struct RegisteredFile {
    map: Arc<FileMap>,
    code: Arc<String>,
}

#[derive(Default)]
struct Registry {
    files: Vec<RegisteredFile>,
    by_key: HashMap<(PathBuf, u64), usize>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}

// ---------------------------------------------------------------------------
// Process / thread configuration
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Settings {
    root: PathBuf,
    excluded: HashSet<PathBuf>,
}

fn settings() -> &'static RwLock<Option<Settings>> {
    static SETTINGS: OnceLock<RwLock<Option<Settings>>> = OnceLock::new();
    SETTINGS.get_or_init(|| RwLock::new(None))
}

thread_local! {
    static THREAD_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

fn canonical_or_same(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Enable module instrumentation for this process. `root` bounds which files
/// are instrumented; `excluded` lists test files that must never be.
pub fn configure(root: &Path, excluded: &[PathBuf]) {
    let settings_value = Settings {
        root: canonical_or_same(root),
        excluded: excluded.iter().map(|p| canonical_or_same(p)).collect(),
    };
    if let Ok(mut guard) = settings().write() {
        *guard = Some(settings_value);
    }
}

/// Add more files to the exclusion list (e.g. late-discovered test files).
pub fn exclude_files(files: &[PathBuf]) {
    if let Ok(mut guard) = settings().write() {
        if let Some(current) = guard.as_mut() {
            for file in files {
                current.excluded.insert(canonical_or_same(file));
            }
        }
    }
}

pub fn disable() {
    if let Ok(mut guard) = settings().write() {
        *guard = None;
    }
}

pub fn is_configured() -> bool {
    settings().read().map(|g| g.is_some()).unwrap_or(false)
}

/// Marks the current thread's isolate as coverage-enabled until the guard drops.
/// Worker-thread isolates spawned by user code are never marked, so they never
/// see probes whose counters they do not have.
pub struct ThreadCoverageGuard {
    previous: bool,
}

pub fn activate_current_thread() -> ThreadCoverageGuard {
    let previous = THREAD_ACTIVE.with(|cell| cell.replace(true));
    ThreadCoverageGuard { previous }
}

impl Drop for ThreadCoverageGuard {
    fn drop(&mut self) {
        THREAD_ACTIVE.with(|cell| cell.set(self.previous));
    }
}

fn is_instrumentable_extension(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx")
    )
}

fn looks_like_test_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.contains(".test.")
        || name.contains(".spec.")
        || name.ends_with(".amber-test.cjs")
        || path.components().any(|c| c.as_os_str() == "__tests__")
}

fn should_instrument(path: &Path) -> bool {
    if !THREAD_ACTIVE.with(|cell| cell.get()) {
        return false;
    }
    let Ok(guard) = settings().read() else {
        return false;
    };
    let Some(config) = guard.as_ref() else {
        return false;
    };
    if !is_instrumentable_extension(path) || looks_like_test_file(path) {
        return false;
    }
    if path.components().any(|c| c.as_os_str() == "node_modules") {
        return false;
    }
    let canonical = canonical_or_same(path);
    if config.excluded.contains(&canonical) {
        return false;
    }
    canonical.starts_with(&config.root)
}

/// Runtime hook: called right after a module's source is read from disk and
/// before any transpilation. Returns the original source when coverage is off
/// or the file is out of scope.
pub fn instrument_module_source(path: &Path, source: &str) -> String {
    if !should_instrument(path) {
        return source.to_string();
    }
    match instrument_registered(path, source) {
        Some((_, code)) => code.as_ref().clone(),
        None => source.to_string(),
    }
}

fn source_hash(source: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    hasher.finish()
}

/// Instruments `source` and registers its map. Same (path, content) pairs reuse
/// one id so every isolate reports into the same slot.
fn instrument_registered(path: &Path, source: &str) -> Option<(usize, Arc<String>)> {
    let key = (path.to_path_buf(), source_hash(source));
    {
        let reg = registry().lock().ok()?;
        if let Some(id) = reg.by_key.get(&key) {
            return Some((*id, reg.files[*id].code.clone()));
        }
    }
    let mut reg = registry().lock().ok()?;
    if let Some(id) = reg.by_key.get(&key) {
        return Some((*id, reg.files[*id].code.clone()));
    }
    let id = reg.files.len();
    let instrumented = instrument_with_id(source, path, id)?;
    reg.files.push(RegisteredFile {
        map: Arc::new(instrumented.map),
        code: Arc::new(instrumented.code),
    });
    reg.by_key.insert(key, id);
    Some((id, reg.files[id].code.clone()))
}

/// Instrument without touching the global registry (probe file id = 0).
/// Returns `None` when the source does not parse cleanly.
pub fn instrument_source(source: &str, file_path: &Path) -> Option<InstrumentedSource> {
    instrument_with_id(source, file_path, 0)
}

// ---------------------------------------------------------------------------
// Instrumenter
// ---------------------------------------------------------------------------

struct Insertion {
    offset: usize,
    close: bool,
    seq: usize,
    text: String,
}

struct Instrumenter<'s> {
    file_id: usize,
    line_starts: Vec<usize>,
    insertions: Vec<Insertion>,
    map: FileMap,
    pending_name: Option<String>,
    anonymous_counter: usize,
    consumed_logicals: HashSet<(u32, u32)>,
    _source: &'s str,
}

fn compute_line_starts(source: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in source.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

fn instrument_with_id(source: &str, path: &Path, file_id: usize) -> Option<InstrumentedSource> {
    let allocator = Allocator::default();
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::mjs());
    let options = ParseOptions {
        allow_return_outside_function: true,
        ..ParseOptions::default()
    };
    let parsed = Parser::new(&allocator, source, source_type)
        .with_options(options)
        .parse();
    if parsed.panicked || parsed.diagnostics.has_errors() {
        return None;
    }

    let mut instrumenter = Instrumenter {
        file_id,
        line_starts: compute_line_starts(source),
        insertions: Vec::new(),
        map: FileMap {
            path: path.to_path_buf(),
            ..FileMap::default()
        },
        pending_name: None,
        anonymous_counter: 0,
        consumed_logicals: HashSet::new(),
        _source: source,
    };
    instrumenter.visit_program(&parsed.program);

    let mut insertions = instrumenter.insertions;
    insertions.sort_by_key(|ins| {
        (
            ins.offset,
            if ins.close { 0u8 } else { 1u8 },
            if ins.close {
                usize::MAX - ins.seq
            } else {
                ins.seq
            },
        )
    });

    let mut code = String::with_capacity(source.len() + insertions.len() * 24);
    let mut cursor = 0usize;
    for insertion in &insertions {
        if insertion.offset > source.len() || insertion.offset < cursor {
            return None;
        }
        code.push_str(&source[cursor..insertion.offset]);
        code.push_str(&insertion.text);
        cursor = insertion.offset;
    }
    code.push_str(&source[cursor..]);

    Some(InstrumentedSource {
        code,
        map: instrumenter.map,
    })
}

impl Instrumenter<'_> {
    fn line_of(&self, offset: u32) -> usize {
        let offset = offset as usize;
        self.line_starts.partition_point(|start| *start <= offset)
    }

    fn open(&mut self, offset: u32, text: String) {
        let seq = self.insertions.len();
        self.insertions.push(Insertion {
            offset: offset as usize,
            close: false,
            seq,
            text,
        });
    }

    fn close(&mut self, offset: u32, text: String) {
        let seq = self.insertions.len();
        self.insertions.push(Insertion {
            offset: offset as usize,
            close: true,
            seq,
            text,
        });
    }

    fn new_statement(&mut self, start: u32) -> String {
        let id = self.map.statements.len();
        self.map.statements.push(self.line_of(start));
        format!("__amberCovS({},{});", self.file_id, id)
    }

    fn new_branch(&mut self, kind: &'static str, start: u32, arms: usize) -> usize {
        let id = self.map.branches.len();
        self.map.branches.push(BranchMap {
            line: self.line_of(start),
            kind,
            arms,
        });
        id
    }

    fn branch_probe(&self, branch: usize, arm: usize) -> String {
        format!("__amberCovB({},{},{});", self.file_id, branch, arm)
    }

    fn branch_expr_probe(&self, branch: usize, arm: usize) -> String {
        format!("__amberCovB({},{},{})", self.file_id, branch, arm)
    }

    fn new_function(&mut self, name: Option<String>, start: u32) -> String {
        let id = self.map.functions.len();
        let resolved = name.unwrap_or_else(|| {
            self.anonymous_counter += 1;
            format!("(anonymous_{})", self.anonymous_counter)
        });
        self.map.functions.push(FunctionMap {
            name: resolved,
            line: self.line_of(start),
        });
        format!("__amberCovF({},{});", self.file_id, id)
    }

    /// Wrap a branch arm / loop body that is not already a block.
    fn wrap_body(&mut self, stmt: &Statement<'_>, extra: Option<String>) {
        let span = stmt.span();
        if let Statement::BlockStatement(block) = stmt {
            if let Some(extra) = extra {
                self.open(block.span.start + 1, extra);
            }
            return;
        }
        let mut text = String::from("{");
        if let Some(extra) = extra {
            text.push_str(&extra);
        }
        if should_probe_statement(stmt) {
            text.push_str(&self.new_statement(span.start));
        }
        self.open(span.start, text);
        self.close(span.end, "}".to_string());
    }

    fn wrap_expression(&mut self, expr: &Expression<'_>, branch: usize, arm: usize) {
        let span = expr.span();
        let probe = self.branch_expr_probe(branch, arm);
        self.open(span.start, format!("({probe},"));
        self.close(span.end, ")".to_string());
    }

    fn collect_logical_leaves<'e, 'a>(
        &mut self,
        expr: &'e Expression<'a>,
        leaves: &mut Vec<&'e Expression<'a>>,
    ) {
        if let Expression::LogicalExpression(logical) = expr {
            self.consumed_logicals
                .insert((logical.span.start, logical.span.end));
            self.collect_logical_leaves(&logical.left, leaves);
            self.collect_logical_leaves(&logical.right, leaves);
        } else {
            leaves.push(expr);
        }
    }

    fn function_body_insert_offset(body: &oxc::ast::ast::FunctionBody<'_>) -> u32 {
        match body.statements.first() {
            Some(first) => first.span().start,
            None => body.span.end.saturating_sub(1),
        }
    }
}

fn should_probe_statement(stmt: &Statement<'_>) -> bool {
    match stmt {
        Statement::EmptyStatement(_) => false,
        Statement::FunctionDeclaration(_) => false,
        Statement::VariableDeclaration(decl) => !decl.declare,
        Statement::ClassDeclaration(class) => !class.declare && class.decorators.is_empty(),
        Statement::TSTypeAliasDeclaration(_)
        | Statement::TSInterfaceDeclaration(_)
        | Statement::TSEnumDeclaration(_)
        | Statement::TSExternalModuleDeclaration(_)
        | Statement::TSNamespaceDeclaration(_)
        | Statement::TSGlobalDeclaration(_)
        | Statement::TSImportEqualsDeclaration(_) => false,
        Statement::ImportDeclaration(_)
        | Statement::ExportAllDeclaration(_)
        | Statement::ExportNamedDeclaration(_)
        | Statement::ExportFromDeclaration(_)
        | Statement::TSExportAssignment(_)
        | Statement::TSNamespaceExportDeclaration(_) => false,
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::VariableDeclaration(decl) => !decl.declare,
            Declaration::ClassDeclaration(class) => !class.declare && class.decorators.is_empty(),
            _ => false,
        },
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(_)
            | ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => false,
            ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                !class.declare && class.decorators.is_empty()
            }
            _ => true,
        },
        _ => true,
    }
}

fn static_key_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::StringLiteral(lit) => Some(lit.value.to_string()),
        _ => None,
    }
}

fn is_function_like(expr: &Expression<'_>) -> bool {
    matches!(
        expr,
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
    )
}

impl<'a> Visit<'a> for Instrumenter<'_> {
    fn visit_statements(&mut self, it: &oxc::allocator::Vec<'a, Statement<'a>>) {
        for stmt in it.iter() {
            if should_probe_statement(stmt) {
                let start = stmt.span().start;
                let probe = self.new_statement(start);
                self.open(start, probe);
            }
        }
        walk::walk_statements(self, it);
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        let id = self.new_branch("if", it.span.start, 2);
        if it.alternate.is_none() {
            let probe = self.branch_probe(id, 1);
            self.close(it.consequent.span().end, format!(" else {{{probe}}}"));
        }
        let consequent_probe = self.branch_probe(id, 0);
        self.wrap_body(&it.consequent, Some(consequent_probe));
        if let Some(alternate) = &it.alternate {
            let alternate_probe = self.branch_probe(id, 1);
            self.wrap_body(alternate, Some(alternate_probe));
        }
        walk::walk_if_statement(self, it);
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        self.wrap_body(&it.body, None);
        walk::walk_for_statement(self, it);
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.wrap_body(&it.body, None);
        walk::walk_for_in_statement(self, it);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.wrap_body(&it.body, None);
        walk::walk_for_of_statement(self, it);
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.wrap_body(&it.body, None);
        walk::walk_while_statement(self, it);
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.wrap_body(&it.body, None);
        walk::walk_do_while_statement(self, it);
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        let id = self.new_branch("switch", it.span.start, it.cases.len());
        for (arm, case) in it.cases.iter().enumerate() {
            let offset = case
                .consequent
                .first()
                .map(|first| first.span().start)
                .unwrap_or(case.span.end);
            let probe = self.branch_probe(id, arm);
            self.open(offset, probe);
        }
        walk::walk_switch_statement(self, it);
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        let id = self.new_branch("cond-expr", it.span.start, 2);
        self.wrap_expression(&it.consequent, id, 0);
        self.wrap_expression(&it.alternate, id, 1);
        walk::walk_conditional_expression(self, it);
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        let key = (it.span.start, it.span.end);
        if !self.consumed_logicals.contains(&key) {
            self.consumed_logicals.insert(key);
            let mut leaves: Vec<&Expression<'a>> = Vec::new();
            self.collect_logical_leaves(&it.left, &mut leaves);
            self.collect_logical_leaves(&it.right, &mut leaves);
            let id = self.new_branch("binary-expr", it.span.start, leaves.len());
            for (arm, leaf) in leaves.into_iter().enumerate() {
                self.wrap_expression(leaf, id, arm);
            }
        }
        walk::walk_logical_expression(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let name = it
            .id
            .as_ref()
            .map(|id| id.name.to_string())
            .or_else(|| self.pending_name.take());
        self.pending_name = None;
        if let Some(body) = &it.body {
            let probe = self.new_function(name, it.span.start);
            let offset = Self::function_body_insert_offset(body);
            self.open(offset, probe);
        }
        walk::walk_function(self, it, flags);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let name = self.pending_name.take();
        match &it.body {
            ArrowFunctionBody::FunctionBody(body) => {
                let probe = self.new_function(name, it.span.start);
                let offset = Self::function_body_insert_offset(body);
                self.open(offset, probe);
            }
            expression_body => {
                let span = expression_body.span();
                let function_probe = self.new_function(name, it.span.start);
                let statement_probe = self.new_statement(span.start);
                self.open(
                    span.start,
                    format!(
                        "({},{},",
                        function_probe.trim_end_matches(';'),
                        statement_probe.trim_end_matches(';')
                    ),
                );
                self.close(span.end, ")".to_string());
            }
        }
        walk::walk_arrow_function_expression(self, it);
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        self.pending_name = static_key_name(&it.key);
        walk::walk_method_definition(self, it);
        self.pending_name = None;
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if is_function_like(&it.value) {
            self.pending_name = static_key_name(&it.key);
        }
        walk::walk_object_property(self, it);
        self.pending_name = None;
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&it.id, &it.init) {
            if is_function_like(init) {
                self.pending_name = Some(id.name.to_string());
            }
        }
        walk::walk_variable_declarator(self, it);
        self.pending_name = None;
    }

    fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'a>) {
        if !it.declare {
            walk::walk_ts_namespace_declaration(self, it);
        }
    }

    fn visit_ts_global_declaration(&mut self, it: &TSGlobalDeclaration<'a>) {
        if !it.declare {
            walk::walk_ts_global_declaration(self, it);
        }
    }

    fn visit_ts_external_module_declaration(&mut self, it: &TSExternalModuleDeclaration<'a>) {
        if !it.declare {
            walk::walk_ts_external_module_declaration(self, it);
        }
    }
}

// ---------------------------------------------------------------------------
// Hits (what executed)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct RawFileHits {
    #[serde(default)]
    s: BTreeMap<String, u64>,
    #[serde(default)]
    b: BTreeMap<String, BTreeMap<String, u64>>,
    #[serde(default)]
    f: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default)]
pub struct FileHits {
    pub statements: BTreeMap<usize, u64>,
    pub branches: BTreeMap<(usize, usize), u64>,
    pub functions: BTreeMap<usize, u64>,
}

/// Counters merged across any number of isolates.
#[derive(Debug, Clone, Default)]
pub struct CoverageHits {
    pub files: BTreeMap<usize, FileHits>,
}

impl CoverageHits {
    pub fn new() -> Self {
        Self::default()
    }

    /// Merge the JSON produced by [`COVERAGE_COLLECT_SCRIPT`].
    pub fn merge_json(&mut self, json: &str) -> Result<()> {
        let raw: BTreeMap<String, RawFileHits> = serde_json::from_str(json.trim())
            .map_err(|e| anyhow!("invalid coverage payload: {e}"))?;
        for (file, hits) in raw {
            let Ok(file_id) = file.parse::<usize>() else {
                continue;
            };
            let entry = self.files.entry(file_id).or_default();
            for (id, count) in hits.s {
                if let Ok(id) = id.parse::<usize>() {
                    *entry.statements.entry(id).or_insert(0) += count;
                }
            }
            for (id, arms) in hits.b {
                let Ok(id) = id.parse::<usize>() else {
                    continue;
                };
                for (arm, count) in arms {
                    if let Ok(arm) = arm.parse::<usize>() {
                        *entry.branches.entry((id, arm)).or_insert(0) += count;
                    }
                }
            }
            for (id, count) in hits.f {
                if let Ok(id) = id.parse::<usize>() {
                    *entry.functions.entry(id).or_insert(0) += count;
                }
            }
        }
        Ok(())
    }

    pub fn merge(&mut self, other: &CoverageHits) {
        for (file_id, hits) in &other.files {
            let entry = self.files.entry(*file_id).or_default();
            for (id, count) in &hits.statements {
                *entry.statements.entry(*id).or_insert(0) += count;
            }
            for (key, count) in &hits.branches {
                *entry.branches.entry(*key).or_insert(0) += count;
            }
            for (id, count) in &hits.functions {
                *entry.functions.entry(*id).or_insert(0) += count;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BranchCoverage {
    pub line: usize,
    pub kind: &'static str,
    pub arm_hits: Vec<u64>,
}

#[derive(Debug, Clone)]
pub struct FunctionCoverage {
    pub name: String,
    pub line: usize,
    pub hits: u64,
}

#[derive(Debug, Clone, Default)]
pub struct FileCoverage {
    pub file_path: PathBuf,
    /// (start line, hits) per statement probe.
    pub statements: Vec<(usize, u64)>,
    pub branches: Vec<BranchCoverage>,
    pub functions: Vec<FunctionCoverage>,
}

impl FileCoverage {
    /// Line -> hits (max over statements that start on that line, like istanbul).
    pub fn line_hits(&self) -> BTreeMap<usize, u64> {
        let mut lines: BTreeMap<usize, u64> = BTreeMap::new();
        for (line, hits) in &self.statements {
            let entry = lines.entry(*line).or_insert(0);
            if *hits > *entry {
                *entry = *hits;
            }
        }
        lines
    }

    pub fn total_lines(&self) -> usize {
        self.line_hits().len()
    }

    pub fn covered_lines(&self) -> usize {
        self.line_hits().values().filter(|h| **h > 0).count()
    }

    pub fn total_statements(&self) -> usize {
        self.statements.len()
    }

    pub fn covered_statements(&self) -> usize {
        self.statements.iter().filter(|(_, h)| *h > 0).count()
    }

    pub fn total_branches(&self) -> usize {
        self.branches.iter().map(|b| b.arm_hits.len()).sum()
    }

    pub fn covered_branches(&self) -> usize {
        self.branches
            .iter()
            .map(|b| b.arm_hits.iter().filter(|h| **h > 0).count())
            .sum()
    }

    pub fn total_functions(&self) -> usize {
        self.functions.len()
    }

    pub fn covered_functions(&self) -> usize {
        self.functions.iter().filter(|f| f.hits > 0).count()
    }

    pub fn uncovered_lines(&self) -> Vec<usize> {
        self.line_hits()
            .into_iter()
            .filter(|(_, hits)| *hits == 0)
            .map(|(line, _)| line)
            .collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct CoverageReport {
    pub files: BTreeMap<PathBuf, FileCoverage>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Totals {
    pub lines: (usize, usize),
    pub statements: (usize, usize),
    pub branches: (usize, usize),
    pub functions: (usize, usize),
}

fn pct(covered: usize, total: usize) -> f64 {
    if total == 0 {
        100.0
    } else {
        (covered as f64 / total as f64) * 100.0
    }
}

impl CoverageReport {
    pub fn new() -> Self {
        Self::default()
    }

    /// Join the process-wide instrumentation maps with merged counters.
    pub fn from_hits(hits: &CoverageHits) -> Self {
        let mut report = Self::new();
        let Ok(reg) = registry().lock() else {
            return report;
        };
        for (file_id, file) in reg.files.iter().enumerate() {
            let counters = hits.files.get(&file_id);
            report.files.insert(
                file.map.path.clone(),
                build_file_coverage(&file.map, counters),
            );
        }
        report
    }

    /// Build a report for a single instrumented source (no global registry).
    pub fn from_instrumented(instrumented: &InstrumentedSource, hits: &FileHits) -> Self {
        let mut report = Self::new();
        report.files.insert(
            instrumented.map.path.clone(),
            build_file_coverage(&instrumented.map, Some(hits)),
        );
        report
    }

    pub fn totals(&self) -> Totals {
        let mut totals = Totals::default();
        for file in self.files.values() {
            totals.lines.0 += file.covered_lines();
            totals.lines.1 += file.total_lines();
            totals.statements.0 += file.covered_statements();
            totals.statements.1 += file.total_statements();
            totals.branches.0 += file.covered_branches();
            totals.branches.1 += file.total_branches();
            totals.functions.0 += file.covered_functions();
            totals.functions.1 += file.total_functions();
        }
        totals
    }

    /// lcov tracefile (FN/FNDA/FNF/FNH, BRDA/BRF/BRH, DA/LF/LH).
    pub fn to_lcov(&self) -> String {
        let mut out = String::new();
        for (path, cov) in &self.files {
            out.push_str("TN:\n");
            out.push_str(&format!("SF:{}\n", path.display()));
            let mut used_names: HashSet<String> = HashSet::new();
            let mut names = Vec::new();
            for function in &cov.functions {
                let mut name = function.name.replace(',', "_");
                if !used_names.insert(name.clone()) {
                    name = format!("{}@{}", name, function.line);
                    used_names.insert(name.clone());
                }
                names.push(name);
            }
            for (function, name) in cov.functions.iter().zip(&names) {
                out.push_str(&format!("FN:{},{}\n", function.line, name));
            }
            for (function, name) in cov.functions.iter().zip(&names) {
                out.push_str(&format!("FNDA:{},{}\n", function.hits, name));
            }
            out.push_str(&format!("FNF:{}\n", cov.total_functions()));
            out.push_str(&format!("FNH:{}\n", cov.covered_functions()));
            for (block, branch) in cov.branches.iter().enumerate() {
                for (arm, hits) in branch.arm_hits.iter().enumerate() {
                    out.push_str(&format!(
                        "BRDA:{},{},{},{}\n",
                        branch.line, block, arm, hits
                    ));
                }
            }
            out.push_str(&format!("BRF:{}\n", cov.total_branches()));
            out.push_str(&format!("BRH:{}\n", cov.covered_branches()));
            let line_hits = cov.line_hits();
            for (line, hits) in &line_hits {
                out.push_str(&format!("DA:{},{}\n", line, hits));
            }
            out.push_str(&format!("LF:{}\n", cov.total_lines()));
            out.push_str(&format!("LH:{}\n", cov.covered_lines()));
            out.push_str("end_of_record\n");
        }
        out
    }

    /// istanbul-style `coverage-summary.json` content.
    pub fn to_summary_json(&self) -> serde_json::Value {
        fn metric(covered: usize, total: usize) -> serde_json::Value {
            serde_json::json!({
                "total": total,
                "covered": covered,
                "skipped": 0,
                "pct": (pct(covered, total) * 100.0).round() / 100.0,
            })
        }
        let mut root = serde_json::Map::new();
        let totals = self.totals();
        root.insert(
            "total".to_string(),
            serde_json::json!({
                "lines": metric(totals.lines.0, totals.lines.1),
                "statements": metric(totals.statements.0, totals.statements.1),
                "functions": metric(totals.functions.0, totals.functions.1),
                "branches": metric(totals.branches.0, totals.branches.1),
            }),
        );
        for (path, file) in &self.files {
            root.insert(
                path.display().to_string(),
                serde_json::json!({
                    "lines": metric(file.covered_lines(), file.total_lines()),
                    "statements": metric(file.covered_statements(), file.total_statements()),
                    "functions": metric(file.covered_functions(), file.total_functions()),
                    "branches": metric(file.covered_branches(), file.total_branches()),
                }),
            );
        }
        serde_json::Value::Object(root)
    }

    /// Writes `lcov.info` and `coverage-summary.json` under `output_dir`.
    pub fn write_reports(&self, output_dir: &Path) -> Result<PathBuf> {
        fs::create_dir_all(output_dir)?;
        let lcov_path = output_dir.join("lcov.info");
        let mut file = File::create(&lcov_path).map_err(|e| {
            anyhow!(
                "Failed to create lcov file at {}: {}",
                lcov_path.display(),
                e
            )
        })?;
        file.write_all(self.to_lcov().as_bytes())?;
        let summary_path = output_dir.join("coverage-summary.json");
        fs::write(
            &summary_path,
            serde_json::to_string_pretty(&self.to_summary_json())?,
        )?;
        Ok(lcov_path)
    }

    /// Kept for callers that only need the tracefile.
    pub fn write_lcov(&self, output_dir: &Path) -> Result<PathBuf> {
        self.write_reports(output_dir)
    }

    pub fn render_summary(&self, base_dir: &Path) -> String {
        let mut out = String::new();
        out.push_str("\nCode Coverage Report (line, branch, function):\n");
        let width = 100;
        out.push_str(&format!("{:-<width$}\n", ""));
        out.push_str(&format!(
            "{:<38} {:>8} {:>8} {:>8} {:>8}  {}\n",
            "File", "% Stmts", "% Branch", "% Funcs", "% Lines", "Uncovered Lines"
        ));
        out.push_str(&format!("{:-<width$}\n", ""));
        for (path, file) in &self.files {
            let shown = path
                .strip_prefix(base_dir)
                .unwrap_or(path.as_path())
                .display()
                .to_string();
            out.push_str(&format!(
                "{:<38} {:>8.1} {:>8.1} {:>8.1} {:>8.1}  {}\n",
                shown,
                pct(file.covered_statements(), file.total_statements()),
                pct(file.covered_branches(), file.total_branches()),
                pct(file.covered_functions(), file.total_functions()),
                pct(file.covered_lines(), file.total_lines()),
                compress_ranges(&file.uncovered_lines()),
            ));
        }
        let totals = self.totals();
        out.push_str(&format!("{:-<width$}\n", ""));
        out.push_str(&format!(
            "{:<38} {:>8.1} {:>8.1} {:>8.1} {:>8.1}\n",
            "All files",
            pct(totals.statements.0, totals.statements.1),
            pct(totals.branches.0, totals.branches.1),
            pct(totals.functions.0, totals.functions.1),
            pct(totals.lines.0, totals.lines.1),
        ));
        out.push_str(&format!("{:-<width$}\n", ""));
        if self.files.is_empty() {
            out.push_str(
                "No source modules were instrumented (test files, node_modules and files outside the project are skipped).\n",
            );
        }
        out
    }

    pub fn print_summary(&self) {
        let base = std::env::current_dir().unwrap_or_default();
        println!("{}", self.render_summary(&canonical_or_same(&base)));
    }
}

fn compress_ranges(lines: &[usize]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let start = lines[index];
        let mut end = start;
        while index + 1 < lines.len() && lines[index + 1] == end + 1 {
            index += 1;
            end = lines[index];
        }
        parts.push(if start == end {
            start.to_string()
        } else {
            format!("{start}-{end}")
        });
        index += 1;
    }
    parts.join(",")
}

fn build_file_coverage(map: &FileMap, hits: Option<&FileHits>) -> FileCoverage {
    let statements = map
        .statements
        .iter()
        .enumerate()
        .map(|(id, line)| {
            (
                *line,
                hits.and_then(|h| h.statements.get(&id))
                    .copied()
                    .unwrap_or(0),
            )
        })
        .collect();
    let branches = map
        .branches
        .iter()
        .enumerate()
        .map(|(id, branch)| BranchCoverage {
            line: branch.line,
            kind: branch.kind,
            arm_hits: (0..branch.arms)
                .map(|arm| {
                    hits.and_then(|h| h.branches.get(&(id, arm)))
                        .copied()
                        .unwrap_or(0)
                })
                .collect(),
        })
        .collect();
    let functions = map
        .functions
        .iter()
        .enumerate()
        .map(|(id, function)| FunctionCoverage {
            name: function.name.clone(),
            line: function.line,
            hits: hits
                .and_then(|h| h.functions.get(&id))
                .copied()
                .unwrap_or(0),
        })
        .collect();
    FileCoverage {
        file_path: map.path.clone(),
        statements,
        branches,
        functions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst(source: &str, name: &str) -> InstrumentedSource {
        instrument_source(source, Path::new(name)).expect("instrument")
    }

    #[test]
    fn unbraced_if_body_stays_conditional() {
        let out = inst("if (x) a();\nelse b();\n", "t.js");
        assert!(
            out.code.contains("if (x) {__amberCovB(0,0,0);"),
            "{}",
            out.code
        );
        assert!(
            out.code.contains("else {__amberCovB(0,0,1);"),
            "{}",
            out.code
        );
        assert_eq!(out.map.branches.len(), 1);
        assert_eq!(out.map.branches[0].arms, 2);
    }

    #[test]
    fn missing_else_gets_implicit_arm() {
        let out = inst("if (x) { a(); }\n", "t.js");
        assert!(
            out.code.contains("else {__amberCovB(0,0,1);}"),
            "{}",
            out.code
        );
    }

    #[test]
    fn logical_chain_is_flattened_into_one_branch() {
        let out = inst("const v = a && b || c;\nconst w = x ?? y;\n", "t.js");
        let logical: Vec<_> = out
            .map
            .branches
            .iter()
            .filter(|b| b.kind == "binary-expr")
            .collect();
        assert_eq!(logical.len(), 2, "{:?}", out.map.branches);
        assert_eq!(logical[0].arms, 3, "a && b || c has three operands");
        assert_eq!(logical[1].arms, 2);
    }

    #[test]
    fn typescript_types_and_imports_are_not_instrumented() {
        let src = "import type { A } from './a';\ninterface I { x: number }\ntype T = string;\nexport function f(a: number): number { return a; }\nconst n: number = 1;\n";
        let out = inst(src, "t.ts");
        assert!(out.code.starts_with("import type"), "{}", out.code);
        assert!(!out.code.contains("interface I {__amberCov"));
        assert_eq!(out.map.functions.len(), 1);
        assert_eq!(out.map.functions[0].name, "f");
    }

    #[test]
    fn parse_failure_is_not_instrumented() {
        assert!(instrument_source("function (", Path::new("bad.js")).is_none());
    }

    #[test]
    fn hits_merge_and_lcov_have_all_record_types() {
        let src = "function f(x) {\n  if (x) {\n    return 1;\n  }\n  return 2;\n}\nf(1);\n";
        let out = inst(src, "sample.js");
        let mut hits = CoverageHits::new();
        hits.merge_json(r#"{"0":{"s":{"0":1,"1":1,"2":1},"b":{"0":{"0":1}},"f":{"0":1}}}"#)
            .unwrap();
        let report = CoverageReport::from_instrumented(&out, hits.files.get(&0).unwrap());
        let lcov = report.to_lcov();
        for record in [
            "SF:",
            "FN:",
            "FNDA:1,f",
            "FNF:1",
            "FNH:1",
            "BRDA:",
            "BRF:2",
            "BRH:1",
            "DA:",
            "LF:",
            "LH:",
            "end_of_record",
        ] {
            assert!(lcov.contains(record), "missing {record} in {lcov}");
        }
        assert!(lcov.contains("BRDA:2,0,0,1"), "{lcov}");
        assert!(lcov.contains("BRDA:2,0,1,0"), "{lcov}");
        assert!(
            lcov.lines()
                .any(|l| l.starts_with("DA:") && l.ends_with(",0")),
            "{lcov}"
        );
    }

    #[test]
    fn compress_ranges_groups_consecutive_lines() {
        assert_eq!(compress_ranges(&[1, 2, 3, 7, 9, 10]), "1-3,7,9-10");
    }
}

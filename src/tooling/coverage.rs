//! Execution coverage for `amber test --coverage`.
//!
//! Instruments JavaScript/TypeScript statement starts with oxc, records real
//! hit counts during V8 execution, and writes terminal + lcov reports.
//! Unexecuted instrumented lines are emitted as `DA:line,0` (never fake hit=1).

use anyhow::{anyhow, Result};
use oxc::allocator::Allocator;
use oxc::ast::ast::Statement;
use oxc::ast_visit::{walk, Visit};
use oxc::parser::Parser;
use oxc::span::{GetSpan, SourceType};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct FileCoverage {
    pub file_path: PathBuf,
    /// All instrumented executable statement lines (1-indexed, original source).
    pub executable_lines: Vec<usize>,
    /// Hit counts for instrumented lines (missing key => 0).
    pub line_hits: BTreeMap<usize, u64>,
}

impl FileCoverage {
    pub fn total_lines(&self) -> usize {
        self.executable_lines.len()
    }

    pub fn covered_lines(&self) -> usize {
        self.executable_lines
            .iter()
            .filter(|line| self.line_hits.get(line).copied().unwrap_or(0) > 0)
            .count()
    }
}

#[derive(Debug, Default)]
pub struct CoverageReport {
    pub files: BTreeMap<PathBuf, FileCoverage>,
}

impl CoverageReport {
    pub fn new() -> Self {
        Self::default()
    }

    /// Merge execution hits for `file_path`. Executable lines come from instrumentation.
    pub fn record_execution(
        &mut self,
        file_path: &Path,
        executable_lines: &[usize],
        hits: &BTreeMap<usize, u64>,
    ) {
        let entry = self
            .files
            .entry(file_path.to_path_buf())
            .or_insert_with(|| FileCoverage {
                file_path: file_path.to_path_buf(),
                executable_lines: executable_lines.to_vec(),
                line_hits: BTreeMap::new(),
            });

        if entry.executable_lines.is_empty() {
            entry.executable_lines = executable_lines.to_vec();
        }

        for line in &entry.executable_lines {
            entry.line_hits.entry(*line).or_insert(0);
        }
        for (line, count) in hits {
            *entry.line_hits.entry(*line).or_insert(0) += *count;
        }
    }

    /// Writes report to `coverage/lcov.info`.
    pub fn write_lcov(&self, output_dir: &Path) -> Result<PathBuf> {
        if !output_dir.exists() {
            fs::create_dir_all(output_dir)?;
        }
        let lcov_path = output_dir.join("lcov.info");
        let mut file = File::create(&lcov_path).map_err(|e| {
            anyhow!(
                "Failed to create lcov file at {}: {}",
                lcov_path.display(),
                e
            )
        })?;

        for (path, cov) in &self.files {
            writeln!(file, "TN:")?;
            writeln!(file, "SF:{}", path.display())?;
            let mut lines = cov.executable_lines.clone();
            lines.sort_unstable();
            lines.dedup();
            for line_no in &lines {
                let hits = cov.line_hits.get(line_no).copied().unwrap_or(0);
                writeln!(file, "DA:{},{}", line_no, hits)?;
            }
            let lf = lines.len();
            let lh = lines
                .iter()
                .filter(|line| cov.line_hits.get(line).copied().unwrap_or(0) > 0)
                .count();
            writeln!(file, "LF:{}", lf)?;
            writeln!(file, "LH:{}", lh)?;
            writeln!(file, "end_of_record")?;
        }

        Ok(lcov_path)
    }

    /// Prints a clean summary table to stdout.
    pub fn print_summary(&self) {
        println!("\nCode Coverage Report (execution):");
        println!("{:-<75}", "");
        println!(
            "{:<40} {:>10} {:>10} {:>10}",
            "File", "Stmts", "Covered", "Coverage %"
        );
        println!("{:-<75}", "");

        let mut grand_total = 0;
        let mut grand_covered = 0;

        for (path, cov) in &self.files {
            let total = cov.total_lines();
            let covered = cov.covered_lines();
            let pct = if total > 0 {
                (covered as f64 / total as f64) * 100.0
            } else {
                100.0
            };
            grand_total += total;
            grand_covered += covered;

            let file_display = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown");
            println!(
                "{:<40} {:>10} {:>10} {:>9.1}%",
                file_display, total, covered, pct
            );
        }

        println!("{:-<75}", "");
        let overall_pct = if grand_total > 0 {
            (grand_covered as f64 / grand_total as f64) * 100.0
        } else {
            100.0
        };
        println!(
            "{:<40} {:>10} {:>10} {:>9.1}%",
            "All Files", grand_total, grand_covered, overall_pct
        );
        println!("{:-<75}\n", "");
    }
}

/// Result of instrumenting a source file for coverage.
#[derive(Debug, Clone)]
pub struct InstrumentedSource {
    pub code: String,
    pub executable_lines: Vec<usize>,
}

/// Runtime prelude that must run before instrumented user code.
pub const COVERAGE_PRELUDE: &str = r#"
globalThis.__amberCov = globalThis.__amberCov || Object.create(null);
function __amberCovHit(line) {
  globalThis.__amberCov[line] = (globalThis.__amberCov[line] || 0) + 1;
}
"#;

/// Instrument statement starts so execution increments `__amberCov[line]`.
///
/// Line numbers refer to the **original** source. Parse failures return the
/// original source unchanged with an empty executable-line list (no fake hits).
pub fn instrument_source(source: &str, file_name: &str) -> InstrumentedSource {
    let allocator = Allocator::default();
    let source_type = source_type_for(file_name);
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if parsed.panicked {
        return InstrumentedSource {
            code: source.to_string(),
            executable_lines: Vec::new(),
        };
    }

    let mut collector = StatementSites {
        source,
        sites: Vec::new(),
    };
    collector.visit_program(&parsed.program);

    let mut sites = collector.sites;
    sites.sort_by_key(|(offset, _)| *offset);
    sites.dedup_by_key(|(offset, _)| *offset);

    let mut executable_lines: Vec<usize> = sites.iter().map(|(_, line)| *line).collect();
    executable_lines.sort_unstable();
    executable_lines.dedup();

    // Insert from the end so earlier offsets stay valid.
    let mut code = source.to_string();
    for (offset, line) in sites.into_iter().rev() {
        let probe = format!("__amberCovHit({line});");
        code.insert_str(offset, &probe);
    }

    InstrumentedSource {
        code,
        executable_lines,
    }
}

/// Parse a JSON object of string/number keys → hit counts from the isolate.
pub fn hits_from_json(value: &str) -> BTreeMap<usize, u64> {
    let Ok(raw) = serde_json::from_str::<BTreeMap<String, u64>>(value) else {
        return BTreeMap::new();
    };
    raw.into_iter()
        .filter_map(|(key, count)| key.parse::<usize>().ok().map(|line| (line, count)))
        .collect()
}

struct StatementSites<'a> {
    source: &'a str,
    sites: Vec<(usize, usize)>,
}

impl<'a> Visit<'a> for StatementSites<'a> {
    fn visit_statement(&mut self, stmt: &Statement<'a>) {
        if !matches!(stmt, Statement::EmptyStatement(_)) {
            let start = stmt.span().start as usize;
            if start <= self.source.len() {
                let line = byte_offset_to_line(self.source, start);
                self.sites.push((start, line));
            }
        }
        walk::walk_statement(self, stmt);
    }
}

fn byte_offset_to_line(source: &str, offset: usize) -> usize {
    let prefix = source.get(..offset).unwrap_or(source);
    prefix.bytes().filter(|b| *b == b'\n').count() + 1
}

fn source_type_for(file_name: &str) -> SourceType {
    SourceType::from_path(Path::new(file_name)).unwrap_or_else(|_| {
        if file_name.ends_with(".ts") || file_name.ends_with(".mts") || file_name.ends_with(".cts")
        {
            SourceType::ts()
        } else if file_name.ends_with(".tsx") {
            SourceType::tsx()
        } else if file_name.ends_with(".jsx") {
            SourceType::jsx()
        } else {
            SourceType::mjs()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instrument_marks_unexecuted_lines_zero_in_lcov() {
        let source = "function never() {\n  return 1;\n}\nconst x = 1;\n";
        let instrumented = instrument_source(source, "sample.js");
        assert!(
            !instrumented.executable_lines.is_empty(),
            "expected executable lines"
        );
        assert!(
            instrumented.code.contains("__amberCovHit("),
            "expected probes in instrumented source"
        );

        let mut report = CoverageReport::new();
        let mut hits = BTreeMap::new();
        // Only mark one of the executable lines as hit.
        if let Some(line) = instrumented.executable_lines.first().copied() {
            hits.insert(line, 3);
        }
        report.record_execution(
            Path::new("sample.js"),
            &instrumented.executable_lines,
            &hits,
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let lcov = report.write_lcov(dir.path()).expect("lcov");
        let text = fs::read_to_string(lcov).expect("read");
        assert!(text.contains("DA:"), "expected DA entries");
        assert!(
            text.contains(",0"),
            "unexecuted instrumented lines must be DA:line,0: {text}"
        );
        assert!(
            !text
                .lines()
                .all(|line| !line.starts_with("DA:") || line.ends_with(",1")),
            "must not fake every line as hit=1: {text}"
        );
    }

    #[test]
    fn hits_from_json_parses_line_map() {
        let hits = hits_from_json(r#"{"2":4,"9":1}"#);
        assert_eq!(hits.get(&2), Some(&4));
        assert_eq!(hits.get(&9), Some(&1));
    }
}

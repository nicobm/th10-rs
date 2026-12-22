//! Verification ledger: complements the C++ -> Rust translation ledger with
//! deterministic coverage of golden format/pipeline checks, required runtime
//! scenarios and repository engineering guardrails.
//!
//! Usage:
//!   verify-ledger              print the summary table
//!   verify-ledger --write      regenerate README.md and docs/VERIFICATION_LEDGER.md
//!   verify-ledger --check      verify generated sections and evidence references
//!   verify-ledger --root DIR   run against a specific repository root

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

const README_START: &str = "<!-- VERIFY-LEDGER:START -->";
const README_END: &str = "<!-- VERIFY-LEDGER:END -->";
const DOC_START: &str = "<!-- VERIFICATION-LEDGER:START -->";
const DOC_END: &str = "<!-- VERIFICATION-LEDGER:END -->";

#[derive(Debug)]
struct LedgerError(String);

impl fmt::Display for LedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LedgerError {}

fn fail(message: impl Into<String>) -> LedgerError {
    LedgerError(message.into())
}

type Result<T> = std::result::Result<T, LedgerError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Print,
    Write,
    Check,
}

#[derive(Clone, Debug)]
struct Row {
    name: String,
    group: String,
    evidence: String,
    notes: String,
    covered: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Coverage {
    covered: u64,
    total: u64,
}

impl Coverage {
    fn add(&mut self, other: Coverage) {
        self.covered += other.covered;
        self.total += other.total;
    }
}

#[derive(Clone, Debug)]
struct Guardrail {
    name: String,
    passed: bool,
    detail: String,
}

struct Metrics {
    formats: Coverage,
    headless: Coverage,
    live: Coverage,
    scenarios: Coverage,
    guardrails: Vec<Guardrail>,
    rust_tests: u64,
}

fn read_text(path: &Path) -> Result<String> {
    fs::read_to_string(path)
        .map_err(|error| fail(format!("read {}: {error}", path.display())))
}

fn is_safe_relative(path: &str) -> bool {
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return false;
    }
    let mut components = candidate.components();
    let Some(first) = components.next() else {
        return false;
    };
    matches!(first, Component::Normal(_))
        && components.all(|component| matches!(component, Component::Normal(_)))
}

fn parse_tsv(path: &Path, header: &str) -> Result<Vec<Row>> {
    let raw = read_text(path)?;
    let mut lines = raw.lines();
    let first = lines
        .next()
        .ok_or_else(|| fail(format!("{} is empty", path.display())))?;
    if first != header {
        return Err(fail(format!(
            "{}: unexpected header: {first}",
            path.display()
        )));
    }
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, line) in lines.enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 4 {
            return Err(fail(format!(
                "{}:{}: expected 4 tab-separated fields",
                path.display(),
                index + 2
            )));
        }
        if !seen.insert(fields[0].to_owned()) {
            return Err(fail(format!(
                "{}: duplicate row {}",
                path.display(),
                fields[0]
            )));
        }
        if fields[0].is_empty() || fields[1].is_empty() {
            return Err(fail(format!(
                "{}:{}: empty name or group",
                path.display(),
                index + 2
            )));
        }
        rows.push(Row {
            name: fields[0].to_owned(),
            group: fields[1].to_owned(),
            evidence: fields[2].to_owned(),
            notes: fields[3].to_owned(),
            covered: false,
        });
    }
    Ok(rows)
}

fn contains_rust_test(source: &str, name: &str) -> bool {
    let needle = format!("fn {name}(");
    let lines: Vec<&str> = source.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if !line.contains(&needle) {
            continue;
        }
        let mut cursor = index;
        while cursor > 0 {
            cursor -= 1;
            let previous = lines[cursor].trim();
            if previous.starts_with("#[test]") {
                return true;
            }
            if previous.starts_with("#[")
                || previous.starts_with("///")
                || previous.starts_with("//")
            {
                continue;
            }
            break;
        }
    }
    false
}

fn validate_evidence(root: &Path, row: &mut Row) -> Result<()> {
    if row.evidence == "-" {
        return Ok(());
    }
    let Some((kind, rest)) = row.evidence.split_once(':') else {
        return Err(fail(format!(
            "{}: evidence must start with test: or example:, got {}",
            row.name, row.evidence
        )));
    };
    let Some((file, name)) = rest.split_once("::") else {
        return Err(fail(format!(
            "{}: evidence must be <path>::<name>, got {}",
            row.name, row.evidence
        )));
    };
    if !is_safe_relative(file) {
        return Err(fail(format!(
            "{}: unsafe evidence path {}",
            row.name, file
        )));
    }
    let path = root.join(file);
    if !path.is_file() {
        return Err(fail(format!(
            "{}: missing evidence file {}",
            row.name, file
        )));
    }
    let source = read_text(&path)?;
    let ok = match kind {
        "test" => contains_rust_test(&source, name),
        "example" => source.contains(&format!("\"{name}\"")),
        other => {
            return Err(fail(format!(
                "{}: unknown evidence kind {other}",
                row.name
            )));
        }
    };
    if !ok {
        return Err(fail(format!(
            "{}: evidence {}::{name} not found in {file}",
            row.name, kind
        )));
    }
    row.covered = true;
    Ok(())
}

fn validate_formats(root: &Path, rows: &mut [Row]) -> Result<Coverage> {
    let mut coverage = Coverage::default();
    for row in rows {
        if !row.evidence.starts_with("test:") && row.evidence != "-" {
            return Err(fail(format!(
                "{}: format evidence must be a test: reference or -",
                row.name
            )));
        }
        validate_evidence(root, row)?;
        coverage.total += 1;
        coverage.covered += u64::from(row.covered);
    }
    Ok(coverage)
}

fn validate_scenarios(root: &Path, rows: &mut [Row]) -> Result<(Coverage, Coverage, Coverage)> {
    let mut headless = Coverage::default();
    let mut live = Coverage::default();
    for row in rows {
        let required_prefix = match row.group.as_str() {
            "headless" => "test:",
            "live-assets" => "example:",
            other => {
                return Err(fail(format!(
                    "{}: unknown scenario kind {other}",
                    row.name
                )));
            }
        };
        if !row.evidence.starts_with(required_prefix) && row.evidence != "-" {
            return Err(fail(format!(
                "{}: {} evidence must start with {required_prefix} or be -",
                row.name, row.group
            )));
        }
        validate_evidence(root, row)?;
        let bucket = if row.group == "headless" {
            &mut headless
        } else {
            &mut live
        };
        bucket.total += 1;
        bucket.covered += u64::from(row.covered);
    }
    let mut scenarios = Coverage::default();
    scenarios.add(headless);
    scenarios.add(live);
    Ok((headless, live, scenarios))
}

fn non_rust_script_paths(root: &Path) -> Result<Vec<PathBuf>> {
    const SCRIPT_EXTENSIONS: &[&str] = &[
        "py", "pyw", "sh", "bash", "zsh", "fish", "pl", "rb", "js", "mjs", "cjs", "ts", "lua",
        "php",
    ];
    let mut stack = vec![root.to_path_buf()];
    let mut found = Vec::new();
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|error| fail(format!("read {}: {error}", dir.display())))?;
        for entry in entries {
            let entry = entry.map_err(|error| fail(format!("read entry: {error}")))?;
            let name = entry.file_name();
            if name == ".git" || name == "target" {
                continue;
            }
            let file_type = entry
                .file_type()
                .map_err(|error| fail(format!("file type: {error}")))?;
            let path = entry.path();
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file()
                && let Some(extension) = path.extension().and_then(|value| value.to_str())
                && SCRIPT_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
            {
                found.push(path);
            }
        }
    }
    Ok(found)
}

fn count_rust_tests(root: &Path) -> Result<u64> {
    let mut stack = vec![root.to_path_buf()];
    let mut count = 0u64;
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|error| fail(format!("read {}: {error}", dir.display())))?;
        for entry in entries {
            let entry = entry.map_err(|error| fail(format!("read entry: {error}")))?;
            let name = entry.file_name();
            if name == ".git" || name == "target" {
                continue;
            }
            let file_type = entry
                .file_type()
                .map_err(|error| fail(format!("file type: {error}")))?;
            let path = entry.path();
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file()
                && path.extension().and_then(|value| value.to_str()) == Some("rs")
            {
                let source = read_text(&path)?;
                count += source
                    .lines()
                    .filter(|line| line.trim_start().starts_with("#[test]"))
                    .count() as u64;
            }
        }
    }
    Ok(count)
}

fn collect_guardrails(root: &Path) -> Result<Vec<Guardrail>> {
    let cargo_toml = read_text(&root.join("Cargo.toml"))?;
    let unsafe_forbidden = cargo_toml.contains("unsafe_code = \"forbid\"");
    let clippy_denies =
        cargo_toml.contains("unwrap_used = \"deny\"") && cargo_toml.contains("panic = \"deny\"");
    let scripts = non_rust_script_paths(root)?;
    Ok(vec![
        Guardrail {
            name: "unsafe code forbidden".to_owned(),
            passed: unsafe_forbidden,
            detail: if unsafe_forbidden {
                "Cargo.toml [lints.rust] unsafe_code = forbid".to_owned()
            } else {
                "missing unsafe_code = forbid".to_owned()
            },
        },
        Guardrail {
            name: "unwrap/panic clippy denies".to_owned(),
            passed: clippy_denies,
            detail: if clippy_denies {
                "Cargo.toml [lints.clippy] unwrap_used/panic = deny".to_owned()
            } else {
                "missing unwrap_used/panic denies".to_owned()
            },
        },
        Guardrail {
            name: "Rust-only tooling/scripts".to_owned(),
            passed: scripts.is_empty(),
            detail: if scripts.is_empty() {
                "0 non-Rust scripts found".to_owned()
            } else {
                format!("{} non-Rust script(s) found", scripts.len())
            },
        },
    ])
}

fn percent(part: u64, total: u64) -> String {
    if total == 0 {
        return "0.00%".to_owned();
    }
    format!("{:.2}%", part as f64 * 100.0 / total as f64)
}

fn coverage_row(label: &str, coverage: Coverage) -> String {
    format!(
        "| {label} | {} | {} | {} |\n",
        coverage.covered,
        coverage.total,
        percent(coverage.covered, coverage.total)
    )
}

fn render_summary(metrics: &Metrics) -> String {
    let passed_guardrails = metrics
        .guardrails
        .iter()
        .filter(|item| item.passed)
        .count() as u64;
    let guardrail_total = metrics.guardrails.len() as u64;
    let mut table = String::from(
        "| Metric | Covered | Required | Coverage |\n| :--- | ---: | ---: | ---: |\n",
    );
    table.push_str(&coverage_row(
        "Golden format / pipeline checks",
        metrics.formats,
    ));
    table.push_str(&coverage_row("Headless scenarios", metrics.headless));
    table.push_str(&coverage_row("Live-asset scenarios", metrics.live));
    table.push_str(&coverage_row("All required scenarios", metrics.scenarios));
    table.push_str(&coverage_row(
        "Engineering guardrails",
        Coverage {
            covered: passed_guardrails,
            total: guardrail_total,
        },
    ));
    table
}

fn render_readme(metrics: &Metrics) -> String {
    render_summary(metrics)
}

fn status_label(covered: bool) -> &'static str {
    if covered { "covered" } else { "uncovered" }
}

fn evidence_cell(row: &Row) -> String {
    if row.evidence == "-" {
        "—".to_owned()
    } else {
        format!("`{}`", row.evidence)
    }
}

fn render_docs(metrics: &Metrics, formats: &[Row], scenarios: &[Row]) -> String {
    let passed_guardrails = metrics
        .guardrails
        .iter()
        .filter(|item| item.passed)
        .count() as u64;
    let guardrail_total = metrics.guardrails.len() as u64;
    let mut out = String::from(
        "> Generated by `cargo run --release --bin verify-ledger -- --write`. Do not edit the tables manually.\n\n### Summary\n\n",
    );
    out.push_str(&render_summary(metrics));
    out.push_str(&format!(
        "\nDetected Rust `#[test]` functions: {}.\n\n### Engineering guardrails\n\n| Check | Status | Detail |\n| :--- | :--- | :--- |\n",
        metrics.rust_tests
    ));
    for guardrail in &metrics.guardrails {
        out.push_str(&format!(
            "| {} | {} | {} |\n",
            guardrail.name,
            if guardrail.passed { "pass" } else { "fail" },
            guardrail.detail
        ));
    }
    out.push_str(&format!(
        "\nGuardrails passing: {} / {} ({}).\n\n### Golden format / pipeline coverage\n\n| Check | Family | Evidence | Status | Notes |\n| :--- | :--- | :--- | :--- | :--- |\n",
        passed_guardrails,
        guardrail_total,
        percent(passed_guardrails, guardrail_total)
    ));
    for row in formats {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            row.name,
            row.group,
            evidence_cell(row),
            status_label(row.covered),
            row.notes
        ));
    }
    out.push_str("\n### Required scenario coverage\n\n| Scenario | Kind | Evidence | Status | Notes |\n| :--- | :--- | :--- | :--- | :--- |\n");
    for row in scenarios {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            row.name,
            row.group,
            evidence_cell(row),
            status_label(row.covered),
            row.notes
        ));
    }
    out
}

fn replace_block(text: &str, start: &str, end: &str, body: &str) -> Result<String> {
    let start_at = text
        .find(start)
        .ok_or_else(|| fail(format!("missing marker {start}")))?;
    let body_start = start_at + start.len();
    let end_rel = text[body_start..]
        .find(end)
        .ok_or_else(|| fail(format!("missing marker {end}")))?;
    let body_end = body_start + end_rel;
    Ok(format!(
        "{}{}\n{}{}",
        &text[..body_start],
        if body.ends_with('\n') { "" } else { "\n" },
        body,
        &text[body_end..]
    ))
}

fn find_root(start: &Path) -> Result<PathBuf> {
    let mut dir = start.to_path_buf();
    loop {
        if dir.join("tools/verify-ledger/formats.tsv").is_file() {
            return Ok(dir);
        }
        if !dir.pop() {
            return Err(fail(format!(
                "could not locate repository root from {}",
                start.display()
            )));
        }
    }
}

fn parse_args() -> Result<(Mode, PathBuf)> {
    let mut mode = Mode::Print;
    let mut root = None;
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--write" => {
                if mode == Mode::Check {
                    return Err(fail("--write and --check are mutually exclusive"));
                }
                mode = Mode::Write;
            }
            "--check" => {
                if mode == Mode::Write {
                    return Err(fail("--write and --check are mutually exclusive"));
                }
                mode = Mode::Check;
            }
            "--root" => {
                let Some(path) = iter.next() else {
                    return Err(fail("--root needs a path"));
                };
                root = Some(PathBuf::from(path));
            }
            "-h" | "--help" => {
                println!("Usage: verify-ledger [--write|--check] [--root <repo-dir>]");
                std::process::exit(0);
            }
            other => return Err(fail(format!("unknown argument {other}"))),
        }
    }
    let root = match root {
        Some(root) => root,
        None => find_root(&std::env::current_dir().map_err(|error| fail(error.to_string()))?)?,
    };
    Ok((mode, root))
}

fn run() -> Result<()> {
    let (mode, root) = parse_args()?;
    let mut formats = parse_tsv(
        &root.join("tools/verify-ledger/formats.tsv"),
        "format\tfamily\tevidence\tnotes",
    )?;
    let mut scenarios = parse_tsv(
        &root.join("tools/verify-ledger/scenarios.tsv"),
        "scenario\tkind\tevidence\tnotes",
    )?;
    let formats_coverage = validate_formats(&root, &mut formats)?;
    let (headless, live, scenario_coverage) = validate_scenarios(&root, &mut scenarios)?;
    let guardrails = collect_guardrails(&root)?;
    let rust_tests = count_rust_tests(&root)?;
    let metrics = Metrics {
        formats: formats_coverage,
        headless,
        live,
        scenarios: scenario_coverage,
        guardrails,
        rust_tests,
    };

    let readme_block = render_readme(&metrics);
    let docs_block = render_docs(&metrics, &formats, &scenarios);
    let readme_path = root.join("README.md");
    let docs_path = root.join("docs/VERIFICATION_LEDGER.md");
    let expected_readme = replace_block(
        &read_text(&readme_path)?,
        README_START,
        README_END,
        &readme_block,
    )?;
    let expected_docs = replace_block(
        &read_text(&docs_path)?,
        DOC_START,
        DOC_END,
        &docs_block,
    )?;

    match mode {
        Mode::Print => print!("{readme_block}"),
        Mode::Write => {
            fs::write(&readme_path, expected_readme)
                .map_err(|error| fail(format!("write {}: {error}", readme_path.display())))?;
            fs::write(&docs_path, expected_docs)
                .map_err(|error| fail(format!("write {}: {error}", docs_path.display())))?;
            println!("updated {}", readme_path.display());
            println!("updated {}", docs_path.display());
        }
        Mode::Check => {
            if read_text(&readme_path)? != expected_readme {
                return Err(fail(
                    "README.md verification ledger is stale; run `cargo run --release --bin verify-ledger -- --write`",
                ));
            }
            if read_text(&docs_path)? != expected_docs {
                return Err(fail(
                    "docs/VERIFICATION_LEDGER.md is stale; run `cargo run --release --bin verify-ledger -- --write`",
                ));
            }
            println!("verification ledger is up to date");
        }
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_test_detection_requires_marker_before_fn() {
        let source = "mod tests {\n    #[test]\n    fn alpha() {}\n    fn helper() {}\n}\n";
        assert!(contains_rust_test(source, "alpha"));
        assert!(!contains_rust_test(source, "helper"));
        assert!(!contains_rust_test(source, "missing"));
    }

    #[test]
    fn percentage_formats_two_decimals() {
        assert_eq!(percent(1, 3), "33.33%");
        assert_eq!(percent(0, 0), "0.00%");
    }

    #[test]
    fn coverage_adds_and_summary_renders_rows() {
        let mut total = Coverage {
            covered: 2,
            total: 3,
        };
        total.add(Coverage {
            covered: 1,
            total: 2,
        });
        assert_eq!(
            total,
            Coverage {
                covered: 3,
                total: 5
            }
        );
        let metrics = Metrics {
            formats: Coverage {
                covered: 4,
                total: 4,
            },
            headless: Coverage {
                covered: 3,
                total: 5,
            },
            live: Coverage {
                covered: 1,
                total: 4,
            },
            scenarios: Coverage {
                covered: 4,
                total: 9,
            },
            guardrails: vec![
                Guardrail {
                    name: "a".into(),
                    passed: true,
                    detail: "ok".into(),
                },
                Guardrail {
                    name: "b".into(),
                    passed: false,
                    detail: "gap".into(),
                },
            ],
            rust_tests: 7,
        };
        let table = render_summary(&metrics);
        assert!(table.contains("| Golden format / pipeline checks | 4 | 4 | 100.00% |"));
        assert!(table.contains("| All required scenarios | 4 | 9 | 44.44% |"));
        assert!(table.contains("| Engineering guardrails | 1 | 2 | 50.00% |"));
        let docs = render_docs(&metrics, &[], &[]);
        assert!(docs.contains("Detected Rust `#[test]` functions: 7."));
    }

    #[test]
    fn unsafe_evidence_paths_are_rejected() {
        assert!(!is_safe_relative("/etc/passwd"));
        assert!(!is_safe_relative("../outside.rs"));
        assert!(!is_safe_relative("src/../lib.rs"));
        assert!(is_safe_relative("src/lib.rs"));
        assert!(is_safe_relative("tools/cli.rs"));
    }

    #[test]
    fn evidence_validation_checks_test_markers_and_example_literals() {
        let dir = std::env::temp_dir().join(format!(
            "th10-verify-ledger-test-{}",
            std::process::id()
        ));
        assert!(fs::create_dir_all(&dir).is_ok());
        assert!(fs::write(
            dir.join("sample.rs"),
            "#[test]\nfn real_case() {}\nconst CASE: &str = \"boot_case\";\nfn helper() {}\n"
        )
        .is_ok());
        let mut row = Row {
            name: "sample".into(),
            group: "headless".into(),
            evidence: "test:sample.rs::real_case".into(),
            notes: String::new(),
            covered: false,
        };
        assert!(validate_evidence(&dir, &mut row).is_ok());
        assert!(row.covered);
        let mut missing = Row {
            name: "missing".into(),
            group: "headless".into(),
            evidence: "test:sample.rs::helper".into(),
            notes: String::new(),
            covered: false,
        };
        assert!(validate_evidence(&dir, &mut missing).is_err());
        let mut example = Row {
            name: "example".into(),
            group: "live-assets".into(),
            evidence: "example:sample.rs::boot_case".into(),
            notes: String::new(),
            covered: false,
        };
        assert!(validate_evidence(&dir, &mut example).is_ok());
        assert!(example.covered);
        let mut bad = Row {
            name: "bad".into(),
            group: "headless".into(),
            evidence: "example:sample.rs::real_case".into(),
            notes: String::new(),
            covered: false,
        };
        assert!(validate_evidence(&dir, &mut bad).is_err());
        let _ = fs::remove_dir_all(dir);
    }
}

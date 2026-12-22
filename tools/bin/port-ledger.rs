//! Translation ledger: computes C++ -> Rust coverage and verification metrics
//! from the bundled C++ authored-function snapshot and the Rust module ledger.
//!
//! Usage:
//!   port-ledger                  print the ledger summary
//!   port-ledger --write          regenerate README.md and docs/TRANSLATION_LEDGER.md
//!   port-ledger --check          verify those generated sections are up to date
//!   port-ledger --reference DIR  validate the snapshot against a th10 C++ checkout

use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const README_START: &str = "<!-- PORT-LEDGER:START -->";
const README_END: &str = "<!-- PORT-LEDGER:END -->";
const DOC_START: &str = "<!-- TRANSLATION-LEDGER:START -->";
const DOC_END: &str = "<!-- TRANSLATION-LEDGER:END -->";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Stat {
    functions: u64,
    bytes: u64,
}

impl Stat {
    fn add(&mut self, other: Stat) {
        self.functions += other.functions;
        self.bytes += other.bytes;
    }
}

#[derive(Clone, Debug)]
struct LedgerRow {
    cxx_module: String,
    rust_targets: Vec<String>,
    status: String,
    notes: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Print,
    Write,
    Check,
}

fn parse_csv(input: &str) -> Result<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' => in_quotes = true,
            ',' => {
                row.push(std::mem::take(&mut field));
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                if !row.iter().all(String::is_empty) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                if !row.iter().all(String::is_empty) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            _ => field.push(ch),
        }
    }
    if in_quotes {
        bail!("unterminated quoted CSV field");
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        if !row.iter().all(String::is_empty) {
            rows.push(row);
        }
    }
    Ok(rows)
}

fn parse_u64(text: &str) -> Result<u64> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Ok(u64::from_str_radix(hex, 16)?)
    } else {
        Ok(text.parse::<u64>()?)
    }
}

fn parse_snapshot(path: &Path) -> Result<BTreeMap<String, Stat>> {
    let raw = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let rows = parse_csv(&raw)?;
    let Some(header) = rows.first() else {
        bail!("{} is empty", path.display());
    };
    let module_col = header.iter().position(|h| h == "module").context("missing module column")?;
    let funcs_col = header.iter().position(|h| h == "functions").context("missing functions column")?;
    let bytes_col = header.iter().position(|h| h == "bytes").context("missing bytes column")?;
    let mut out = BTreeMap::new();
    for (index, row) in rows.iter().enumerate().skip(1) {
        let module = row.get(module_col).with_context(|| format!("row {} missing module", index + 1))?;
        let functions = parse_u64(
            row.get(funcs_col).with_context(|| format!("row {} missing functions", index + 1))?,
        )?;
        let bytes = parse_u64(
            row.get(bytes_col).with_context(|| format!("row {} missing bytes", index + 1))?,
        )?;
        if out.insert(module.clone(), Stat { functions, bytes }).is_some() {
            bail!("duplicate snapshot module {module}");
        }
    }
    Ok(out)
}

fn parse_ledger(path: &Path) -> Result<Vec<LedgerRow>> {
    let raw = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let mut lines = raw.lines();
    let header = lines.next().context("ledger is empty")?;
    if header != "cxx_module\trust_targets\tstatus\tnotes" {
        bail!("unexpected ledger header: {header}");
    }
    let mut rows = Vec::new();
    for (index, line) in lines.enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 4 {
            bail!("ledger line {}: expected 4 tab-separated fields", index + 2);
        }
        let rust_targets = if fields[1] == "-" {
            Vec::new()
        } else {
            fields[1].split(';').map(str::to_owned).collect()
        };
        rows.push(LedgerRow {
            cxx_module: fields[0].to_owned(),
            rust_targets,
            status: fields[2].to_owned(),
            notes: fields[3].to_owned(),
        });
    }
    Ok(rows)
}

fn validate_snapshot(snapshot: &BTreeMap<String, Stat>, ledger: &[LedgerRow]) -> Result<()> {
    let mut seen = BTreeMap::<String, ()>::new();
    for row in ledger {
        if seen.insert(row.cxx_module.clone(), ()).is_some() {
            bail!("duplicate ledger row for {}", row.cxx_module);
        }
        if !matches!(row.status.as_str(), "verified" | "ported" | "partial" | "excluded") {
            bail!("{}: unknown status {}", row.cxx_module, row.status);
        }
        if !snapshot.contains_key(&row.cxx_module) {
            bail!("ledger row {} is not in the C++ snapshot", row.cxx_module);
        }
        if row.status == "excluded" {
            if !row.rust_targets.is_empty() {
                bail!("{} is excluded but has Rust targets", row.cxx_module);
            }
        } else if row.rust_targets.is_empty() {
            bail!("{} has no Rust targets", row.cxx_module);
        }
    }
    for module in snapshot.keys() {
        if !seen.contains_key(module) {
            bail!("C++ module {module} is missing from the ledger");
        }
    }
    Ok(())
}

fn validate_targets(root: &Path, ledger: &[LedgerRow]) -> Result<()> {
    for row in ledger {
        if row.status == "excluded" {
            continue;
        }
        let mut has_test = false;
        for target in &row.rust_targets {
            let path = root.join(target);
            if !path.is_file() {
                bail!("{}: missing Rust target {}", row.cxx_module, target);
            }
            if let Ok(text) = fs::read_to_string(&path) {
                if text.contains("#[test]") || text.contains("#[cfg(test)]") {
                    has_test = true;
                }
            }
        }
        if row.status == "verified" && !has_test {
            bail!(
                "{}: status verified requires a Rust test in one of {:?}",
                row.cxx_module,
                row.rust_targets
            );
        }
    }
    Ok(())
}

fn compute_reference_snapshot(root: &Path) -> Result<BTreeMap<String, Stat>> {
    let config = root.join("config");
    let read_csv = |name: &str| -> Result<Vec<BTreeMap<String, String>>> {
        let path = config.join(name);
        let raw = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        let rows = parse_csv(&raw)?;
        let header = rows.first().with_context(|| format!("{} is empty", path.display()))?;
        let mut out = Vec::with_capacity(rows.len().saturating_sub(1));
        for row in rows.iter().skip(1) {
            let mut map = BTreeMap::new();
            for (col, name) in header.iter().enumerate() {
                map.insert(name.clone(), row.get(col).cloned().unwrap_or_default());
            }
            out.push(map);
        }
        Ok(out)
    };

    let origins = read_csv("function-origins.csv")?;
    let disposition: BTreeMap<u64, String> = origins
        .iter()
        .map(|row| {
            Ok((
                parse_u64(row.get("address").context("origin row missing address")?)?,
                row.get("disposition").cloned().unwrap_or_default(),
            ))
        })
        .collect::<Result<_>>()?;
    let functions = read_csv("functions.csv")?;
    let module_by_address: BTreeMap<u64, String> = functions
        .iter()
        .map(|row| {
            Ok((
                parse_u64(row.get("address").context("function row missing address")?)?,
                row.get("module")
                    .cloned()
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| "(none)".to_owned()),
            ))
        })
        .collect::<Result<_>>()?;
    let matches = read_csv("matches.csv")?;
    let mut computed = BTreeMap::<String, Stat>::new();
    for row in matches {
        let address = parse_u64(row.get("address").context("match row missing address")?)?;
        if disposition.get(&address).map(String::as_str) != Some("authored") {
            continue;
        }
        let module = module_by_address
            .get(&address)
            .cloned()
            .unwrap_or_else(|| "(none)".to_owned());
        let size = parse_u64(row.get("size").context("match row missing size")?)?;
        let entry = computed.entry(module).or_default();
        entry.functions += 1;
        entry.bytes += size;
    }
    Ok(computed)
}

fn validate_reference(root: &Path, snapshot: &BTreeMap<String, Stat>) -> Result<()> {
    let computed = compute_reference_snapshot(root)?;
    if &computed != snapshot {
        let keys: Vec<&String> = computed
            .keys()
            .chain(snapshot.keys())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .filter(|key| computed.get(*key) != snapshot.get(*key))
            .collect();
        bail!(
            "bundled C++ snapshot differs from reference for modules: {}",
            keys.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        );
    }
    Ok(())
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

fn render_snapshot(snapshot: &BTreeMap<String, Stat>) -> String {
    let mut rows: Vec<(&String, &Stat)> = snapshot.iter().collect();
    rows.sort_by(|(a_mod, a), (b_mod, b)| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| b.functions.cmp(&a.functions))
            .then_with(|| a_mod.cmp(b_mod))
    });
    let mut out = String::from("module,functions,bytes\n");
    for (module, stat) in rows {
        out.push_str(&format!(
            "{},{},{}\n",
            csv_field(module),
            stat.functions,
            stat.bytes
        ));
    }
    out
}

fn percent(part: u64, total: u64) -> String {
    if total == 0 {
        return "0.00%".to_owned();
    }
    format!("{:.2}%", part as f64 * 100.0 / total as f64)
}

fn count_cell(stat: Stat, total: Stat) -> String {
    format!(
        "{} / {} ({})",
        stat.functions,
        total.functions,
        percent(stat.functions, total.functions)
    )
}

fn byte_cell(stat: Stat, total: Stat) -> String {
    format!(
        "{} / {} ({})",
        format_u64(stat.bytes),
        format_u64(total.bytes),
        percent(stat.bytes, total.bytes)
    )
}

struct Totals {
    reference: Stat,
    verified: Stat,
    ported: Stat,
    partial: Stat,
    excluded: Stat,
    implemented: Stat,
}

fn compute_totals(
    snapshot: &BTreeMap<String, Stat>,
    ledger: &[LedgerRow],
) -> Totals {
    let mut totals = Totals {
        reference: Stat::default(),
        verified: Stat::default(),
        ported: Stat::default(),
        partial: Stat::default(),
        excluded: Stat::default(),
        implemented: Stat::default(),
    };
    for row in ledger {
        let stat = snapshot.get(&row.cxx_module).copied().unwrap_or_default();
        totals.reference.add(stat);
        match row.status.as_str() {
            "verified" => {
                totals.verified.add(stat);
                totals.implemented.add(stat);
            }
            "ported" => {
                totals.ported.add(stat);
                totals.implemented.add(stat);
            }
            "partial" => {
                totals.partial.add(stat);
                totals.implemented.add(stat);
            }
            "excluded" => totals.excluded.add(stat),
            _ => {}
        }
    }
    totals
}

fn format_u64(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn render_readme(totals: &Totals) -> String {
    format!(
        "| Measure | Functions | Authored C++ bytes |\n| :--- | ---: | ---: |\n| C++ reference authored functions exact | {} | {} |\n| Rust implementation present (verified + ported + partial) | {} | {} |\n| Rust verified by module tests | {} | {} |\n| Rust ported (not unit-verified per module) | {} | {} |\n| Rust partial / approximate | {} | {} |\n| Excluded (debug-only C++ code) | {} | {} |\n",
        count_cell(totals.reference, totals.reference),
        byte_cell(totals.reference, totals.reference),
        count_cell(totals.implemented, totals.reference),
        byte_cell(totals.implemented, totals.reference),
        count_cell(totals.verified, totals.reference),
        byte_cell(totals.verified, totals.reference),
        count_cell(totals.ported, totals.reference),
        byte_cell(totals.ported, totals.reference),
        count_cell(totals.partial, totals.reference),
        byte_cell(totals.partial, totals.reference),
        count_cell(totals.excluded, totals.reference),
        byte_cell(totals.excluded, totals.reference),
    )
}

fn render_docs(
    snapshot: &BTreeMap<String, Stat>,
    ledger: &[LedgerRow],
    totals: &Totals,
) -> String {
    let mut rows: Vec<&LedgerRow> = ledger.iter().collect();
    rows.sort_by(|a, b| {
        let sa = snapshot.get(&a.cxx_module).copied().unwrap_or_default();
        let sb = snapshot.get(&b.cxx_module).copied().unwrap_or_default();
        sb.bytes.cmp(&sa.bytes).then_with(|| a.cxx_module.cmp(&b.cxx_module))
    });
    let mut table = String::from(
        "| C++ module | Rust target(s) | Status | Functions | Bytes | Notes |\n| :--- | :--- | :--- | ---: | ---: | :--- |\n",
    );
    for row in rows {
        let stat = snapshot.get(&row.cxx_module).copied().unwrap_or_default();
        let targets = if row.rust_targets.is_empty() {
            "—".to_owned()
        } else {
            row.rust_targets
                .iter()
                .map(|target| format!("`{target}`"))
                .collect::<Vec<_>>()
                .join("<br>")
        };
        table.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} |\n",
            row.cxx_module,
            targets,
            row.status,
            stat.functions,
            format_u64(stat.bytes),
            row.notes
        ));
    }
    format!(
        "> Generated by `cargo run --release --bin port-ledger -- --write`. Do not edit the table manually.\n\n### Summary\n\n| Measure | Functions | Authored C++ bytes |\n| :--- | ---: | ---: |\n| C++ reference authored functions exact | {} | {} |\n| Rust implementation present (verified + ported + partial) | {} | {} |\n| Rust verified by module tests | {} | {} |\n| Rust ported (not unit-verified per module) | {} | {} |\n| Rust partial / approximate | {} | {} |\n| Excluded (debug-only C++ code) | {} | {} |\n\n### Per-module ledger\n\n{}\n",
        count_cell(totals.reference, totals.reference),
        byte_cell(totals.reference, totals.reference),
        count_cell(totals.implemented, totals.reference),
        byte_cell(totals.implemented, totals.reference),
        count_cell(totals.verified, totals.reference),
        byte_cell(totals.verified, totals.reference),
        count_cell(totals.ported, totals.reference),
        byte_cell(totals.ported, totals.reference),
        count_cell(totals.partial, totals.reference),
        byte_cell(totals.partial, totals.reference),
        count_cell(totals.excluded, totals.reference),
        byte_cell(totals.excluded, totals.reference),
        table
    )
}

fn replace_block(text: &str, start: &str, end: &str, body: &str) -> Result<String> {
    let start_at = text.find(start).with_context(|| format!("missing marker {start}"))?;
    let body_start = start_at + start.len();
    let end_rel = text[body_start..]
        .find(end)
        .with_context(|| format!("missing marker {end}"))?;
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
        if dir.join("tools/port-ledger/cxx-authored.csv").is_file() {
            return Ok(dir);
        }
        if !dir.pop() {
            bail!("could not locate repository root from {}", start.display());
        }
    }
}

fn parse_args() -> Result<(Mode, Option<PathBuf>, PathBuf, bool)> {
    let mut mode = Mode::Print;
    let mut reference = None;
    let mut root = None;
    let mut update_snapshot = false;
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--write" => {
                if mode == Mode::Check {
                    bail!("--write and --check are mutually exclusive");
                }
                mode = Mode::Write;
            }
            "--check" => {
                if mode == Mode::Write {
                    bail!("--write and --check are mutually exclusive");
                }
                mode = Mode::Check;
            }
            "--reference" => {
                reference = Some(PathBuf::from(iter.next().context("--reference needs a path")?));
            }
            "--update-snapshot" => {
                update_snapshot = true;
            }
            "--root" => {
                root = Some(PathBuf::from(iter.next().context("--root needs a path")?));
            }
            "-h" | "--help" => {
                println!(
                    "Usage: port-ledger [--write|--check] [--reference <th10-cxx-dir>] [--update-snapshot] [--root <repo-dir>]"
                );
                std::process::exit(0);
            }
            other => bail!("unknown argument {other}"),
        }
    }
    if update_snapshot && reference.is_none() {
        bail!("--update-snapshot requires --reference <th10-cxx-dir>");
    }
    let root = match root {
        Some(root) => root,
        None => find_root(&std::env::current_dir()?)?,
    };
    Ok((mode, reference, root, update_snapshot))
}

fn main() -> Result<()> {
    let (mode, reference, root, update_snapshot) = parse_args()?;
    let snapshot_path = root.join("tools/port-ledger/cxx-authored.csv");
    let snapshot = if update_snapshot {
        let reference = reference
            .as_ref()
            .context("--update-snapshot requires --reference")?;
        let computed = compute_reference_snapshot(reference)?;
        fs::write(&snapshot_path, render_snapshot(&computed))?;
        println!("updated {} from {}", snapshot_path.display(), reference.display());
        computed
    } else {
        parse_snapshot(&snapshot_path)?
    };
    let ledger = parse_ledger(&root.join("tools/port-ledger/ledger.tsv"))?;
    validate_snapshot(&snapshot, &ledger)?;
    validate_targets(&root, &ledger)?;
    if let Some(reference) = reference
        && !update_snapshot
    {
        validate_reference(&reference, &snapshot)?;
        println!("C++ reference snapshot matches {}", reference.display());
    }
    let totals = compute_totals(&snapshot, &ledger);
    let readme_block = render_readme(&totals);
    let docs_block = render_docs(&snapshot, &ledger, &totals);

    let readme_path = root.join("README.md");
    let docs_path = root.join("docs/TRANSLATION_LEDGER.md");
    let expected_readme = replace_block(
        &fs::read_to_string(&readme_path)?,
        README_START,
        README_END,
        &readme_block,
    )?;
    let expected_docs = replace_block(
        &fs::read_to_string(&docs_path)?,
        DOC_START,
        DOC_END,
        &docs_block,
    )?;

    match mode {
        Mode::Print => print!("{readme_block}"),
        Mode::Write => {
            fs::write(&readme_path, expected_readme)?;
            fs::write(&docs_path, expected_docs)?;
            println!("updated {}", readme_path.display());
            println!("updated {}", docs_path.display());
        }
        Mode::Check => {
            if fs::read_to_string(&readme_path)? != expected_readme {
                bail!("README.md ledger is stale; run `cargo run --release --bin port-ledger -- --write`");
            }
            if fs::read_to_string(&docs_path)? != expected_docs {
                bail!("docs/TRANSLATION_LEDGER.md is stale; run `cargo run --release --bin port-ledger -- --write`");
            }
            println!("translation ledger is up to date");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_parser_handles_quotes() {
        let rows = parse_csv("a,b\n1,\"x, y\"\n2,\"he said \"\"hi\"\"\"\n").expect("unexpected unwrap");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1][1], "x, y");
        assert_eq!(rows[2][1], "he said \"hi\"");
    }

    #[test]
    fn percentage_formats_two_decimals() {
        assert_eq!(percent(1, 3), "33.33%");
        assert_eq!(percent(0, 0), "0.00%");
    }

    #[test]
    fn snapshot_renderer_sorts_by_bytes_and_quotes_modules() {
        let mut snapshot = BTreeMap::new();
        snapshot.insert(
            "a,\"quoted\"".to_owned(),
            Stat {
                functions: 2,
                bytes: 40,
            },
        );
        snapshot.insert(
            "smaller".to_owned(),
            Stat {
                functions: 3,
                bytes: 10,
            },
        );
        let text = render_snapshot(&snapshot);
        let rows = parse_csv(&text).expect("unexpected unwrap");
        assert_eq!(rows[0], vec!["module", "functions", "bytes"]);
        assert_eq!(rows[1], vec!["a,\"quoted\"", "2", "40"]);
        assert_eq!(rows[2], vec!["smaller", "3", "10"]);
    }
}

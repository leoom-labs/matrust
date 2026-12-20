//! Cases pipeline (docs/ref/symbolic-engine.md "Cases files"): every `tests/cases/*.tsv` line
//! `input<TAB>expected` is evaluated with `eval_str` and printed with `array_rows`; rows of a
//! matrix are joined with `; `, errors print as `error: <message>`. A trailing `# nosympy` marker
//! on `expected` is only for tool/refs/symbolic/check_cases.py. All failing lines are reported.

use std::fs;
use std::path::Path;

use matsym::funcs::{self, Arg};
use matsym::{Context, array_rows, eval_str};

/// Top-level comma split of `name(a, b, ...)`.
fn call_args<'a>(input: &'a str, name: &str) -> Option<Vec<&'a str>> {
    let inner = input
        .trim()
        .strip_prefix(name)?
        .strip_prefix('(')?
        .strip_suffix(')')?;
    let (mut out, mut depth, mut start) = (Vec::new(), 0i32, 0);
    for (i, ch) in inner.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(inner[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(inner[start..].trim());
    Some(out)
}

/// r1 markers: `# residues` = third output R of `poles(...)`; `# full` = `partfrac(f, x)` with
/// 'FactorMode', 'full'.
fn render_marked(input: &str, marker: &str) -> String {
    let mut ctx = Context::default();
    let (name, extra, nargout, pick) = match marker {
        "residues" => ("poles", vec![], 3, 2),
        _ => ("partfrac", vec!["FactorMode", "full"], 1, 0),
    };
    let Some(parts) = call_args(input, name) else {
        return format!("error: marker {marker} needs {name}(...)");
    };
    let mut args = Vec::new();
    for p in parts {
        match eval_str(p, &mut ctx) {
            Ok(a) => args.push(Arg::Sym(a)),
            Err(e) => return format!("error: {e}"),
        }
    }
    args.extend(extra.into_iter().map(|t| Arg::Text(t.to_string())));
    match funcs::call(name, &args, nargout, &mut ctx) {
        Some(Ok(mut v)) if v.len() > pick => match v.swap_remove(pick) {
            Arg::Sym(a) => array_rows(&a).join("; "),
            other => format!("error: not sym {other:?}"),
        },
        Some(Err(e)) => format!("error: {e}"),
        _ => "error: no output".to_string(),
    }
}

fn marker(expected: &str) -> Option<&'static str> {
    let e = expected.trim_end();
    let e = e.strip_suffix("# set").map(str::trim_end).unwrap_or(e);
    ["residues", "full"]
        .into_iter()
        .find(|m| e.ends_with(&format!("# {m}")))
}

pub fn render(input: &str) -> String {
    let mut ctx = Context::default();
    // s2: a struct of solutions (`S = solve([eq1, eq2], [x, y])`) prints its unknown fields side
    // by side, one row per solution (`parameters` and `conditions` are left out).
    if let Ok(Arg::Struct(fields)) = matsym::eval_str_value(input, &mut ctx) {
        return render_struct(&fields);
    }
    let mut ctx = Context::default();
    match eval_str(input, &mut ctx) {
        Ok(a) => array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

fn render_struct(fields: &[(String, Arg)]) -> String {
    let cols: Vec<&matsym::SymArray> = fields
        .iter()
        .filter(|(n, _)| n != "parameters" && n != "conditions")
        .filter_map(|(_, a)| match a {
            Arg::Sym(s) => Some(s),
            _ => None,
        })
        .collect();
    let rows = cols.first().map(|c| c.data.len()).unwrap_or(0);
    if cols.iter().any(|c| c.data.len() != rows) {
        return "error: struct fields of different lengths".to_string();
    }
    let mut data = Vec::with_capacity(rows * cols.len());
    for c in &cols {
        data.extend(c.data.iter().cloned());
    }
    match matsym::SymArray::from_vec(data, &[rows, cols.len()]) {
        Ok(a) => array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

fn strip_marker(expected: &str) -> &str {
    let e = expected.trim_end();
    let e = e.strip_suffix("# nosympy").map(str::trim_end).unwrap_or(e);
    // r1: `# set` = check_cases.py compares the elements as multisets
    let e = e.strip_suffix("# set").map(str::trim_end).unwrap_or(e);
    let e = e.strip_suffix("# residues").map(str::trim_end).unwrap_or(e);
    e.strip_suffix("# full").map(str::trim_end).unwrap_or(e)
}

#[test]
fn cases_files() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases");
    let mut files: Vec<_> = fs::read_dir(&dir)
        .expect("cases dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "tsv"))
        .collect();
    files.sort();
    let mut failures = Vec::new();
    let mut count = 0;
    for f in &files {
        let text = fs::read_to_string(f).expect("read cases file");
        for (ln, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((input, expected)) = line.split_once('\t') else {
                failures.push(format!("{}:{}: no TAB in line", f.display(), ln + 1));
                continue;
            };
            count += 1;
            let got = match marker(expected) {
                Some(m) => render_marked(input, m),
                None => render(input),
            };
            if got != strip_marker(expected) {
                failures.push(format!(
                    "{}:{}: {input}\n    expected: {}\n    got:      {got}",
                    f.file_name().unwrap_or_default().to_string_lossy(),
                    ln + 1,
                    strip_marker(expected)
                ));
            }
        }
    }
    assert!(count >= 60, "only {count} case lines");
    assert!(
        failures.is_empty(),
        "{} of {count} case lines failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

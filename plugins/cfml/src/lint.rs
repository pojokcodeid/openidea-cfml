//! CFLint diagnostics, mirroring the Neovim `nvim-lint` setup this plugin follows.
//!
//! Every saved CFML file is linted and only `ERROR` issues become problems,
//! worded `detail (RULE)` with the rule as the diagnostic code — exactly what
//! the Neovim config shows. CFLint's own JAR (installed by CommandBox under
//! `~/.CommandBox`) runs first because it starts in about two seconds where
//! `box cflint` needs ten; without the JAR the CommandBox route runs instead.
//!
//! Suppressions honoured, as in Neovim:
//!   * `// CFLINT-DISABLE` or `// CFLINT-DISABLE RULE` on the line or above it,
//!   * `@cflint-ignore RULE` / `@cflint-disable RULE` in a function's DocBlock,
//!   * `excludes` in the nearest `.cflintrc`, read up to the project root.

use crate::{setting_bool, setting_str};
use openidea_plugin::host;
use openidea_plugin::{Diagnostic, Error, NotificationLevel, Position, Project, Range, Severity};
use std::collections::BTreeSet;

/// Where CommandBox installs the CFLint module: the folder the Neovim config globs.
const JAR_LIB_DIR: &str = "~/.CommandBox/cfml/modules/commandbox-cflint/lib";
/// The JAR tried first, exactly the path the Neovim config hard-codes.
const JAR_FIXED: &str =
    "~/.CommandBox/cfml/modules/commandbox-cflint/lib/CFLint-1.5.0-all/CFLint-1.5.0-all.jar";

/// One issue before suppressions, at the 1-based coordinates CFLint reports.
#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    rule: String,
    detail: String,
    line: u32,
    column: u32,
}

/// A function body an `@cflint-ignore` DocBlock annotation covers: 1-based,
/// both ends included, as `scan_function_ignores` found them.
#[derive(Debug, PartialEq)]
struct FnIgnore {
    start: u32,
    end: u32,
    rules: Vec<String>,
}

/// One-shot notification guards. Kept per plugin instance so a session only
/// explains a degraded lint setup once, and every test starts fresh.
#[derive(Default)]
pub struct LintState {
    slow: bool,
    unavailable: bool,
}

// ---------------------------------------------------------------------------
// Suppressions
// ---------------------------------------------------------------------------

/// The rules the nearest `.cflintrc` excludes, walking up from `path` to the
/// project root the way `vim.fs.find(..., upward)` does.
fn excluded_rules(project: &Project, path: &str) -> BTreeSet<String> {
    let root = project
        .root()
        .ok()
        .map(|r| r.replace('\\', "/").trim_end_matches('/').to_owned());
    let norm = path.replace('\\', "/");
    let Some(mut dir) = norm.rsplit_once('/').map(|(d, _)| d) else {
        return BTreeSet::new();
    };
    loop {
        if let Ok(text) = project.read_file(&format!("{dir}/.cflintrc"))
            && let excludes = parse_excludes(&text)
            && !excludes.is_empty()
        {
            return excludes;
        }
        if dir.is_empty() || root.as_deref() == Some(dir) {
            return BTreeSet::new();
        }
        if let Some(r) = root.as_deref()
            && !dir.starts_with(&format!("{r}/"))
        {
            return BTreeSet::new();
        }
        let Some(parent) = dir.rsplit_once('/').map(|(p, _)| p) else {
            return BTreeSet::new();
        };
        if parent == dir {
            return BTreeSet::new();
        }
        dir = parent;
    }
}

/// `{"excludes": [{ "name": "RULE" }]}` — the `.cflintrc` shape Neovim reads.
fn parse_excludes(text: &str) -> BTreeSet<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return BTreeSet::new();
    };
    value
        .get("excludes")
        .and_then(|e| e.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("name").and_then(|n| n.as_str()).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The rule named after an ignore annotation on `line`, `"ALL"` for a bare one:
/// `@cflint-ignore RULE`, `@cflint-disable RULE`, `cflint-ignore RULE`.
fn ignored_rule(line: &str) -> Option<&str> {
    for marker in ["@cflint-ignore", "@cflint-disable", "cflint-ignore"] {
        if let Some(rule) = rule_after(line, marker) {
            return Some(rule);
        }
    }
    if line.contains("@cflint-ignore")
        || line.contains("@cflint-disable")
        || line.contains("cflint-ignore")
    {
        return Some("ALL");
    }
    None
}

/// The word right after `marker` and at least one space, as Lua's
/// `marker%s+([%w_]+)` captures it.
fn rule_after<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let start = line.find(marker)? + marker.len();
    let rest = &line[start..];
    let trimmed = rest.trim_start();
    let spaces = rest.len() - trimmed.len();
    if spaces == 0 {
        return None;
    }
    let end = trimmed
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(trimmed.len());
    if end == 0 {
        return None;
    }
    Some(&trimmed[..end])
}

/// Whether `line` is a function declaration, matching the three patterns the
/// Neovim config looks for: `function(`, `function name(`, `function name type(`.
fn is_function_line(line: &str) -> bool {
    let mut from = 0;
    while let Some(at) = line[from..].find("function") {
        let after = from + at + "function".len();
        if function_opens(&line[after..]) {
            return true;
        }
        from = after;
    }
    false
}

/// What may follow `function` for it to declare one (Lua patterns `function%s*%(`,
/// `function%s+[%w_]+%s*%(` and `function%s+[%w_]+%s*[%w_]+%s*%(`).
fn function_opens(rest: &str) -> bool {
    let trimmed = rest.trim_start();
    if trimmed.starts_with('(') {
        return true;
    }
    if trimmed.len() == rest.len() {
        return false; // a name needs `%s+` first
    }
    let Some(name) = word(trimmed) else { return false };
    let after = trimmed[name.len()..].trim_start();
    if after.starts_with('(') {
        return true;
    }
    // A return type between the name and the parenthesis.
    let Some(second) = word(after) else { return false };
    after[second.len()..].trim_start().starts_with('(')
}

/// The leading `[A-Za-z0-9_]+` run of `text`.
fn word(text: &str) -> Option<&str> {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    if end == 0 {
        None
    } else {
        Some(&text[..end])
    }
}

/// Every function body in `lines`, with the ignore annotations collected before
/// (and inside) it — the Neovim config's `scan_function_ignores`.
fn scan_function_ignores(lines: &[&str]) -> Vec<FnIgnore> {
    let mut ranges = Vec::new();
    let mut rules: Vec<String> = Vec::new();
    let mut start: Option<u32> = None;
    let mut depth = 0i32;
    for (index, line) in lines.iter().enumerate() {
        let number = index as u32 + 1;
        if let Some(rule) = ignored_rule(line) {
            rules.push(rule.to_owned());
        }
        if is_function_line(line) {
            start = Some(number);
            depth = 0;
        }
        if let Some(from) = start {
            depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
            if depth <= 0 && line.contains('}') {
                ranges.push(FnIgnore {
                    start: from,
                    end: number,
                    rules: std::mem::take(&mut rules),
                });
                start = None;
            }
        }
    }
    ranges
}

/// Whether `line`'s `CFLINT-DISABLE` comment (this line or the one above) or an
/// `@cflint-ignore` DocBlock hides `rule`.
fn line_disabled(lines: &[&str], ranges: &[FnIgnore], line: u32, rule: &str) -> bool {
    let at = line.max(1) as usize;
    let current = lines.get(at - 1).copied().unwrap_or("");
    let above = at.checked_sub(2).and_then(|i| lines.get(i)).copied().unwrap_or("");
    disables(current, rule) || disables(above, rule) || in_function(ranges, line, rule)
}

/// `CFLINT-DISABLE` on `line`: with a rule it hides just that rule, bare it
/// hides everything (the Neovim config's `has_disable_comment`).
fn disables(line: &str, rule: &str) -> bool {
    if let Some(named) = rule_after(line, "CFLINT-DISABLE").or_else(|| rule_after(line, "cflint-disable")) {
        return named == rule || named == "ALL";
    }
    line.contains("CFLINT-DISABLE") || line.contains("cflint-disable")
}

/// Whether an `@cflint-ignore` DocBlock above `line` covers its function.
fn in_function(ranges: &[FnIgnore], line: u32, rule: &str) -> bool {
    ranges
        .iter()
        .filter(|r| line >= r.start && line <= r.end)
        .any(|r| r.rules.iter().any(|named| named == rule || named == "ALL"))
}

// ---------------------------------------------------------------------------
// CFLint's two output formats
// ---------------------------------------------------------------------------

/// CFLint's JSON (`java -jar CFLint -json -stdout -file …`) as an object, or
/// `None` when the output is not a report — the caller then tries `box`.
fn parse_json_report(raw: &str) -> Option<serde_json::Value> {
    serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .filter(|value| value.is_object())
}

/// The `ERROR` issues of a JSON report, message resolved the way Neovim does:
/// the issue's message unless it is empty or just the rule id, else the
/// location's message, else the `MISSING_VAR` wording.
fn json_candidates(report: &serde_json::Value, excludes: &BTreeSet<String>) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    let Some(issues) = report.get("issues").and_then(|v| v.as_array()) else {
        return candidates;
    };
    for issue in issues {
        let rule = issue.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if issue.get("severity").and_then(|v| v.as_str()) != Some("ERROR") || excludes.contains(rule) {
            continue;
        }
        let message = issue.get("message").and_then(|v| v.as_str());
        let expression = issue.get("expression").and_then(|v| v.as_str());
        let Some(locations) = issue.get("locations").and_then(|v| v.as_array()) else {
            continue;
        };
        for location in locations {
            candidates.push(Candidate {
                rule: rule.to_owned(),
                detail: detail_of(message, expression, location, rule),
                line: location.get("line").and_then(|v| v.as_u64()).unwrap_or(1) as u32,
                column: location.get("column").and_then(|v| v.as_u64()).unwrap_or(1) as u32,
            });
        }
    }
    candidates
}

fn detail_of(
    message: Option<&str>,
    expression: Option<&str>,
    location: &serde_json::Value,
    rule: &str,
) -> String {
    let mut detail = message.unwrap_or("").to_owned();
    if detail.is_empty() || detail == rule {
        let here = location.get("message").and_then(|v| v.as_str()).unwrap_or("");
        if !here.is_empty() {
            detail = here.to_owned();
        } else if let Some(expression) = expression.filter(|e| !e.is_empty()) {
            detail = format!("Variable {expression} is not declared with a var statement.");
        } else {
            detail = "Variable is not declared with a var statement.".to_owned();
        }
    }
    detail.trim().to_owned()
}

/// The `ERROR` issues of `box cflint`'s text, its ANSI colours stripped first.
fn text_candidates(raw: &str, excludes: &BTreeSet<String>) -> Vec<Candidate> {
    let clean = crate::format::strip_ansi(raw);
    clean
        .lines()
        .filter_map(parse_issue_line)
        .filter(|(severity, rule, _, _, _)| *severity == "ERROR" && !excludes.contains(*rule))
        .map(|(_, rule, detail, line, column)| Candidate {
            rule: rule.to_owned(),
            detail: detail.to_owned(),
            line,
            column,
        })
        .collect()
}

/// `ERROR: RULE, detail [line,col]` — the line `box cflint` prints, matching
/// the Neovim config's `LINT_LINE` pattern.
fn parse_issue_line(line: &str) -> Option<(&str, &str, &str, u32, u32)> {
    let rest = line.trim_start();
    let colon = rest.find(':')?;
    let severity = &rest[..colon];
    if severity.is_empty() || !severity.chars().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    let rest = rest[colon + 1..].trim_start();
    let comma = rest.find(',')?;
    let rule = &rest[..comma];
    if rule.is_empty() || !rule.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
        return None;
    }
    let rest = &rest[comma + 1..];
    let open = rest.rfind('[')?;
    let inner = &rest[open + 1..];
    let close = inner.find(']')?;
    if !inner[close + 1..].trim().is_empty() {
        return None;
    }
    let (line, column) = inner[..close].split_once(',')?;
    Some((
        severity,
        rule,
        rest[..open].trim(),
        line.trim().parse().ok()?,
        column.trim().parse().ok()?,
    ))
}

/// The problems to publish: suppressions applied, `ERROR` only, Neovim's
/// `detail (RULE)` message and one-character range at the issue.
fn to_diagnostics(candidates: Vec<Candidate>, lines: &[&str], ranges: &[FnIgnore]) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for candidate in candidates {
        if candidate.rule.is_empty() || line_disabled(lines, ranges, candidate.line, &candidate.rule) {
            continue;
        }
        let line = candidate.line.max(1) - 1;
        let column = candidate.column.max(1) - 1;
        let mut diagnostic = Diagnostic::new(
            Range::new(Position::new(line, column), Position::new(line, column + 1)),
            Severity::Error,
            format!("{} ({})", candidate.detail, candidate.rule),
        );
        diagnostic.code = Some(candidate.rule);
        diagnostic.source = Some("cflint".to_owned());
        diagnostics.push(diagnostic);
    }
    diagnostics
}

// ---------------------------------------------------------------------------
// Running CFLint
// ---------------------------------------------------------------------------

/// The CFLint JAR: the configured path, else the one CommandBox installed.
/// `Err` says what to grant or set when there is none.
fn resolve_jar() -> Result<String, String> {
    if let Some(configured) = setting_str("cflintJar") {
        return Ok(configured);
    }
    match host::fs::stat(JAR_FIXED) {
        Ok(_) => return Ok(JAR_FIXED.to_owned()),
        Err(Error::Denied(cap)) => return Err(jar_denied(&cap)),
        Err(_) => {}
    }
    match host::fs::read_dir(JAR_LIB_DIR) {
        Ok(entries) => {
            for entry in entries {
                let dir = format!("{JAR_LIB_DIR}/{}", entry.name);
                if let Ok(files) = host::fs::read_dir(&dir)
                    && let Some(jar) = files.iter().find(|f| f.name.starts_with("CFLint") && f.name.ends_with(".jar"))
                {
                    return Ok(format!("{dir}/{}", jar.name));
                }
            }
        }
        Err(Error::Denied(cap)) => return Err(jar_denied(&cap)),
        Err(_) => {}
    }
    Err(
        "no CFLint JAR under ~/.CommandBox (run `box install commandbox-cflint`), and none is set in \
         Settings › CFML › Linting"
            .to_owned(),
    )
}

fn jar_denied(cap: &str) -> String {
    format!(
        "the CFLint JAR is outside the project ({cap}); grant fs.read:~/.CommandBox for the CFML plugin in \
         Settings › Plugins, or set the JAR path in Settings › CFML › Linting"
    )
}

/// `java -jar CFLint -json -stdout -file <path>`, parsed. `Err` is a reason the
/// fast route cannot be used, for the caller to fall back to `box cflint`.
fn run_java(jar: &str, path: &str) -> Result<serde_json::Value, String> {
    let args: Vec<String> = ["-jar", jar, "-json", "-stdout", "-file", path]
        .iter()
        .map(|part| (*part).to_owned())
        .collect();
    let run = host::run_process("java", &args, None).map_err(|e| match e {
        Error::Denied(cap) => format!(
            "`java` is not allowed ({cap}); grant process:java for the CFML plugin in Settings › Plugins \
             (pick your JDK's java), or leave it off to lint through box cflint"
        ),
        Error::NotFound(_) => {
            "`java` was not found on PATH; grant process:java with a real JDK in Settings › Plugins — the \
             macOS /usr/bin/java stub cannot run CFLint"
                .to_owned()
        }
        other => format!("`java -jar CFLint` could not start: {other}"),
    })?;
    parse_json_report(&run.stdout).ok_or_else(|| {
        let said = first_line(&run.stderr).or_else(|| first_line(&run.stdout));
        format!(
            "`java -jar CFLint` did not return JSON{}",
            said.map(|line| format!(" ({line})")).unwrap_or_default()
        )
    })
}

/// `box cflint pattern=<file relative to the project root> reportLevel=ERROR`,
/// stdout and stderr together (the Neovim config reads both).
fn run_box(project: &Project, path: &str) -> Result<String, String> {
    let root = project.root().map_err(|e| format!("the project root is unavailable: {e}"))?;
    let relative = relative_to(&root, path)
        .ok_or_else(|| format!("{path} is outside the project root {root}"))?;
    let args = vec![
        "cflint".to_owned(),
        format!("pattern={relative}"),
        "reportLevel=ERROR".to_owned(),
    ];
    let run = project.run_process("box", &args, None).map_err(|e| match e {
        Error::Denied(cap) => format!(
            "`box` is not allowed ({cap}); grant process:box for the CFML plugin in Settings › Plugins, \
             then choose the box executable"
        ),
        Error::NotFound(_) => "`box` (CommandBox) was not found on PATH; install CommandBox to lint CFML".to_owned(),
        other => format!("`box cflint` could not start: {other}"),
    })?;
    Ok(format!("{}\n{}", run.stdout, run.stderr))
}

/// `path` relative to `root`, forward-slashed: `box` matches its `pattern`
/// against paths relative to the working directory it is given.
fn relative_to(root: &str, path: &str) -> Option<String> {
    let root = root.replace('\\', "/").trim_end_matches('/').to_owned();
    let path = path.replace('\\', "/");
    let relative = path.strip_prefix(&root)?.strip_prefix('/')?;
    (!relative.is_empty()).then(|| relative.to_owned())
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(300).collect())
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

/// CFLint only reads `.cfm` and `.cfc` — verified: a `.cfml` or `.cfs` file
/// comes back as `totalFiles: 0`, with or without `-extensions`.
fn lintable(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".cfm") || lower.ends_with(".cfc")
}

/// Lints `path` and publishes the problems. `announce` reports the outcome to
/// the user (the command) instead of only when linting had to degrade.
pub(crate) fn lint_path(state: &mut LintState, path: &str, announce: bool) -> Result<usize, Error> {
    let blocked = if !setting_bool("cflintEnabled", true) {
        Some("CFLint is turned off in Settings › CFML › Linting.")
    } else if !lintable(path) {
        Some("CFLint reads .cfm and .cfc files only: a .cfml or .cfs file comes back as 0 files scanned.")
    } else {
        None
    };
    if let Some(why) = blocked {
        // Publishing nothing is what turns a previously linted file clean again.
        let _ = host::publish_diagnostics(path, &[]);
        return if announce {
            Err(Error::Failed(why.into()))
        } else {
            Ok(0)
        };
    }
    let project = host::project_of(path)
        .ok_or_else(|| Error::NotFound(format!("{path} is not inside an open project")))?;
    let text = project.read_file(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let excludes = excluded_rules(&project, path);
    let ranges = scan_function_ignores(&lines);

    // CFLint takes seconds, and a plain host call only gets 5 of them: the task
    // stretches the budget to 60 s and shows what is running in the status bar.
    let _task = host::begin_task("Linting CFML", true);

    let mut candidates = None;
    let mut reason = None;
    match resolve_jar() {
        Ok(jar) => match run_java(&jar, path) {
            Ok(report) => candidates = Some(json_candidates(&report, &excludes)),
            Err(why) => reason = Some(why),
        },
        Err(why) => reason = Some(why),
    }
    let why = reason.unwrap_or_default();
    let degraded = candidates.is_none();
    let candidates = match candidates {
        Some(candidates) => candidates,
        None => match run_box(&project, path) {
            Ok(output) => text_candidates(&output, &excludes),
            Err(why_box) => {
                let detail = format!("CFLint could not run: {why}; {why_box}");
                if !announce && !state.unavailable {
                    state.unavailable = true;
                    host::notify(NotificationLevel::Warning, "CFML Lint", &detail);
                }
                return Err(Error::Failed(detail));
            }
        },
    };

    let diagnostics = to_diagnostics(candidates, &lines, &ranges);
    host::publish_diagnostics(path, &diagnostics)?;

    if degraded
        && (announce || !state.slow)
    {
        state.slow = true;
        host::notify(
            NotificationLevel::Info,
            "CFML Lint",
            &format!(
                "Linting through `box cflint` (about 10 s a file) because {why}. Grant process:java \
                 and fs.read:~/.CommandBox for the CFML plugin in Settings › Plugins, or set the JAR \
                 path in Settings › CFML › Linting, to lint in about 2 s."
            ),
        );
    }
    if announce {
        host::notify(
            NotificationLevel::Info,
            "CFML Lint",
            &format!(
                "{} CFLint error(s) in {} ({})",
                diagnostics.len(),
                path.rsplit(['/', '\\']).next().unwrap_or(path),
                if degraded { "box cflint" } else { "CFLint JAR" },
            ),
        );
    }
    Ok(diagnostics.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    const CFC: &str = "component {\n  function foo() {\n    x = 1;\n    return x;\n  }\n}\n";

    fn box_output() -> String {
        "\tTotal Files:\t1\n\tERRORS:\t\t1\n\n\t/proj/User.cfc   1\n\t\tERROR: MISSING_VAR, Variable x \
         is not declared with a var statement. [3,5]\n\nERROR (6.3.5+00887)\n"
            .to_owned()
    }

    fn json_output() -> String {
        r#"{
          "version": "1.5.0",
          "issues": [
            { "severity": "WARNING", "id": "COMPONENT_HINT_MISSING", "message": "COMPONENT_HINT_MISSING",
              "locations": [ { "line": 1, "column": 1, "message": "Component User is missing a hint." } ] },
            { "severity": "ERROR", "id": "MISSING_VAR", "message": "MISSING_VAR",
              "locations": [ { "line": 3, "column": 5, "message": "Variable x is not declared with a var statement." } ] },
            { "severity": "ERROR", "id": "MISSING_VAR", "message": "MISSING_VAR",
              "locations": [ { "line": 4, "column": 5, "message": "Variable x is not declared with a var statement." } ] }
          ]
        }"#
        .to_owned()
    }

    fn lines_of(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn a_box_error_line_becomes_one_problem_with_the_rule_as_its_code() {
        let excludes = BTreeSet::new();
        let candidates = text_candidates(&box_output(), &excludes);
        assert_eq!(
            candidates,
            vec![Candidate {
                rule: "MISSING_VAR".into(),
                detail: "Variable x is not declared with a var statement.".into(),
                line: 3,
                column: 5,
            }]
        );

        let text = CFC;
        let lines = lines_of(text);
        let diagnostics = to_diagnostics(candidates, &lines, &scan_function_ignores(&lines));
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].severity, Severity::Error);
        assert_eq!(diagnostics[0].code.as_deref(), Some("MISSING_VAR"));
        assert_eq!(diagnostics[0].source.as_deref(), Some("cflint"));
        assert_eq!(
            diagnostics[0].message,
            "Variable x is not declared with a var statement. (MISSING_VAR)"
        );
        // 1-based [3,5] is a one-character range at 0-based line 2, column 4.
        assert_eq!(diagnostics[0].range, Range::new(Position::new(2, 4), Position::new(2, 5)));
    }

    #[test]
    fn summary_and_coloured_lines_are_not_problems() {
        let output = "\u{1b}[32m\tERRORS:\t\t1\u{1b}[0m\n\tERRORS:\t\t1\n\tERROR (6.3.5)\n";
        assert!(text_candidates(output, &BTreeSet::new()).is_empty());
    }

    #[test]
    fn json_keeps_errors_only_and_resolves_the_message_like_neovim() {
        let report = parse_json_report(&json_output()).expect("a report");
        let candidates = json_candidates(&report, &BTreeSet::new());
        assert_eq!(candidates.len(), 2, "the WARNING issue is dropped");
        assert_eq!(candidates[0].detail, "Variable x is not declared with a var statement.");
        assert_eq!((candidates[0].line, candidates[0].column), (3, 5));
    }

    #[test]
    fn a_report_without_issues_is_still_a_report() {
        assert!(parse_json_report(r#"{"version":"1.5.0"}"#).is_some());
        assert!(parse_json_report("Unable to locate a Java Runtime.").is_none());
        assert!(parse_json_report("").is_none());
    }

    #[test]
    fn excluded_rules_come_from_the_nearest_cflintrc() {
        let host = MockHost::install().with_capabilities(&["project.read"]);
        host.set_project_root(Some("/proj"));
        host.add_file("/proj/.cflintrc", r#"{ "excludes": [ { "name": "MISSING_VAR" } ] }"#);
        host.add_file("/proj/models/.cflintrc", r#"{ "excludes": [ { "name": "GOTO" } ] }"#);

        let project = host::project_of("/proj/models/User.cfc").expect("project");
        assert_eq!(
            excluded_rules(&project, "/proj/models/User.cfc"),
            ["GOTO".to_owned()].into_iter().collect()
        );
        assert_eq!(
            excluded_rules(&project, "/proj/index.cfm"),
            ["MISSING_VAR".to_owned()].into_iter().collect()
        );
        assert!(excluded_rules(&project, "/elsewhere/User.cfc").is_empty());
    }

    #[test]
    fn an_excluded_rule_never_reaches_a_diagnostic() {
        let excludes = ["MISSING_VAR".to_owned()].into_iter().collect();
        assert!(text_candidates(&box_output(), &excludes).is_empty());
        let report = parse_json_report(&json_output()).expect("a report");
        assert!(json_candidates(&report, &excludes).is_empty());
    }

    #[test]
    fn a_disable_comment_on_the_line_or_above_hides_the_issue() {
        let mut candidate = Candidate {
            rule: "MISSING_VAR".into(),
            detail: "nope".into(),
            line: 3,
            column: 5,
        };
        let plain = lines_of(CFC);
        let ranges = scan_function_ignores(&plain);
        assert_eq!(to_diagnostics(vec![candidate.clone()], &plain, &ranges).len(), 1);

        let mut disabled = lines_of(CFC);
        disabled[2] = "    x = 1; // CFLINT-DISABLE MISSING_VAR";
        assert!(to_diagnostics(vec![candidate.clone()], &disabled, &ranges).is_empty());

        let mut above = lines_of(CFC);
        above[1] = "  // CFLINT-DISABLE";
        assert!(to_diagnostics(vec![candidate.clone()], &above, &ranges).is_empty());

        let mut other_rule = lines_of(CFC);
        other_rule[2] = "    x = 1; // CFLINT-DISABLE OTHER_RULE";
        assert_eq!(to_diagnostics(vec![candidate.clone()], &other_rule, &ranges).len(), 1);

        candidate.line = 99; // past the file: nothing above it to read
        assert_eq!(to_diagnostics(vec![candidate], &plain, &ranges).len(), 1);
    }

    #[test]
    fn an_ignore_docblock_covers_the_whole_function() {
        let text = "component {\n  /**\n   * @cflint-ignore MISSING_VAR\n   */\n  function foo() {\n    x = 1;\n    return x;\n  }\n}\n";
        let lines = lines_of(text);
        let ranges = scan_function_ignores(&lines);
        let candidate = || Candidate {
            rule: "MISSING_VAR".into(),
            detail: "nope".into(),
            line: 6,
            column: 5,
        };
        assert!(to_diagnostics(vec![candidate()], &lines, &ranges).is_empty());
        // The function starts on line 5, so the DocBlock lines are not covered.
        let mut in_docblock = candidate();
        in_docblock.line = 3;
        assert_eq!(to_diagnostics(vec![in_docblock], &lines, &ranges).len(), 1);
    }

    #[test]
    fn function_lines_the_neovim_config_recognises() {
        for line in [
            "function foo() {",
            "public function foo() {",
            "private any function foo(required string id) {",
            "function (",
            "function(){",
            "var handler = function () {",
        ] {
            assert!(is_function_line(line), "{line} should open a function");
        }
        for line in ["// see the function docs", "variables = {", "myfunction_call() {"] {
            assert!(!is_function_line(line), "{line} should not");
        }
    }

    #[test]
    fn the_jar_route_publishes_its_errors() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:java"]);
        host.set_project_root(Some("/proj"));
        host.add_file("/proj/User.cfc", CFC);
        host.set_setting("cflintJar", r#""/tools/CFLint-all.jar""#);
        host.on_process("java", |args, _| {
            assert_eq!(args[0], "-jar");
            assert_eq!(args[1], "/tools/CFLint-all.jar");
            assert!(args.contains(&"-json".to_owned()));
            assert_eq!(args.last().map(String::as_str), Some("/proj/User.cfc"));
            Ok(openidea_plugin::ProcessOutput {
                status: Some(0),
                stdout: json_output(),
                stderr: String::new(),
            })
        });

        let mut state = LintState::default();
        let count = lint_path(&mut state, "/proj/User.cfc", false).expect("linted");
        assert_eq!(count, 2);
        let published = host.diagnostics();
        assert_eq!(published["/proj/User.cfc"].len(), 2);
        assert_eq!(published["/proj/User.cfc"][0].code.as_deref(), Some("MISSING_VAR"));
        assert!(!state.slow, "the JAR route is the fast one");
    }

    #[test]
    fn without_java_it_lints_through_box_and_says_so_once() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:box"]);
        host.set_project_root(Some("/proj"));
        host.add_file("/proj/User.cfc", CFC);
        host.on_process("box", |args, _| {
            assert_eq!(args, ["cflint", "pattern=User.cfc", "reportLevel=ERROR"]);
            Ok(openidea_plugin::ProcessOutput {
                status: Some(1),
                stdout: box_output(),
                stderr: String::new(),
            })
        });

        let mut state = LintState::default();
        let count = lint_path(&mut state, "/proj/User.cfc", false).expect("linted");
        assert_eq!(count, 1);
        assert!(state.slow, "the JAR was unavailable");
        assert_eq!(host.notifications().len(), 1, "one explanation, not one per save");

        let count = lint_path(&mut state, "/proj/User.cfc", false).expect("linted again");
        assert_eq!(count, 1);
        assert_eq!(host.notifications().len(), 1, "still one");
    }

    #[test]
    fn neither_tool_available_is_reported_and_keeps_nothing_stale() {
        let host = MockHost::install().with_capabilities(&["project.read"]);
        host.set_project_root(Some("/proj"));
        host.add_file("/proj/User.cfc", CFC);

        let mut state = LintState::default();
        match lint_path(&mut state, "/proj/User.cfc", false) {
            Err(Error::Failed(message)) => assert!(message.contains("CFLint could not run"), "{message}"),
            other => panic!("expected a failure, got {other:?}"),
        }
        assert!(state.unavailable);
        assert_eq!(host.notifications().len(), 1);
    }

    #[test]
    fn turning_linting_off_publishes_nothing_at_all() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:java"]);
        host.set_project_root(Some("/proj"));
        host.add_file("/proj/User.cfc", CFC);
        host.set_setting("cflintEnabled", "true");
        host.set_setting("cflintJar", r#""/tools/CFLint-all.jar""#);
        host.on_process("java", |_, _| {
            Ok(openidea_plugin::ProcessOutput {
                status: Some(0),
                stdout: json_output(),
                stderr: String::new(),
            })
        });
        let mut state = LintState::default();
        lint_path(&mut state, "/proj/User.cfc", false).expect("linted");
        assert_eq!(host.diagnostics()["/proj/User.cfc"].len(), 2);

        host.set_setting("cflintEnabled", "false");
        assert_eq!(lint_path(&mut state, "/proj/User.cfc", false).expect("off"), 0);
        assert!(!host.diagnostics().contains_key("/proj/User.cfc"), "cleared");
        assert!(matches!(
            lint_path(&mut state, "/proj/User.cfc", true),
            Err(Error::Failed(_))
        ));
    }

    #[test]
    fn a_file_outside_the_project_is_not_linted() {
        let _host = MockHost::install().with_capabilities(&["project.read"]);
        let mut state = LintState::default();
        assert!(matches!(
            lint_path(&mut state, "/elsewhere/User.cfc", false),
            Err(Error::NotFound(_))
        ));
    }

    #[test]
    fn cfml_and_cfs_files_are_skipped_because_cflint_cannot_read_them() {
        let host = MockHost::install().with_capabilities(&["project.read"]);
        host.set_project_root(Some("/proj"));
        host.add_file("/proj/index.cfml", "<cfset x = 1>");
        host.set_setting("cflintJar", r#""/tools/CFLint-all.jar""#);

        let mut state = LintState::default();
        assert_eq!(lint_path(&mut state, "/proj/index.cfml", false).expect("skipped"), 0);
        assert!(host.process_runs().is_empty(), "no subprocess for a file CFLint skips");
        assert!(matches!(
            lint_path(&mut state, "/proj/index.cfml", true),
            Err(Error::Failed(_))
        ));
        assert!(lintable("/proj/User.cfc") && lintable("/proj/index.cfm"));
        assert!(!lintable("/proj/index.cfml") && !lintable("/proj/script.cfs"));
    }
}

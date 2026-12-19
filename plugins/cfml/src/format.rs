//! CFML formatting through CommandBox's `cfformat` module.
//!
//! `box cfformat run` only reads a file from disk, so the buffer is staged in
//! the plugin's own directory, formatted there in place, and the difference
//! comes back as a text edit. No file in the project is written by the plugin
//! and no `._*` / `.DS_Store` litter is left behind.

use crate::setting_bool;
use openidea_plugin::language_features::Document as LfDoc;
use openidea_plugin::{Error, Position, Range, TextEdit, host, text};

/// The extension `cfformat` accepts for `path`, or `None` when it cannot
/// format the file. `.cfs` holds bare CFScript without a `component` wrapper,
/// which cfformat leaves as it found it.
fn formattable_extension(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".cfc") {
        Some("cfc")
    } else if lower.ends_with(".cfm") {
        Some("cfm")
    } else {
        None
    }
}

/// A stable per-path stem (FNV-1a of the absolute path) so two documents
/// never share one staging file.
fn staging_stem(path: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in path.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("cfformat-{hash:016x}")
}

/// The staging file for `doc_path` inside the plugin's own directory: an
/// extension `cfformat` reads, a stem unique to the document.
pub(crate) fn staging_path(doc_path: &str) -> Result<String, Error> {
    let ext = formattable_extension(doc_path)
        .ok_or_else(|| Error::Invalid(format!("{doc_path} is not a .cfc or .cfm file")))?;
    let stem = staging_stem(doc_path);
    Ok(format!("{}/{stem}.{ext}", host::fs::plugin_dir()?))
}

/// Whether `path` exists and is readable: a project file through the project
/// (which `project.read` covers), anything else through `fs` (the plugin's own
/// directory needs no grant; outside paths usually report `denied`, which
/// simply means "not found" while walking up).
fn readable(path: &str) -> bool {
    match host::project_of(path) {
        Some(project) => project.read_file(path).is_ok(),
        None => host::fs::read_file(path).is_ok(),
    }
}

/// The `.cfformat.json` for `doc_path`: the configured path when one is set,
/// else the nearest one found walking up from the file's folder. `None` runs
/// `cfformat` with its own defaults.
pub(crate) fn settings_file(doc_path: &str) -> Option<String> {
    if let Some(configured) = crate::setting_str("cfformatConfig") {
        return Some(configured);
    }
    let mut dir = doc_path.rsplit_once(['/', '\\']).map(|(d, _)| d)?;
    loop {
        if dir.is_empty() {
            return None;
        }
        let candidate = format!("{dir}/.cfformat.json");
        if readable(&candidate) {
            return Some(candidate);
        }
        dir = dir.rsplit_once(['/', '\\']).map(|(parent, _)| parent)?;
    }
}

/// The whole-document range of `text`.
fn full_range(text: &str) -> Range {
    Range::new(Position::new(0, 0), text::position(text, text.len()))
}

/// The single edit turning `original` into `formatted`: the shared prefix and
/// suffix are left out, so the caret and history stay close to the change.
/// Returns no edit when the texts are equal.
pub(crate) fn edit_between(original: &str, formatted: &str) -> Vec<TextEdit> {
    if original == formatted {
        return Vec::new();
    }
    let (old, new) = (original.as_bytes(), formatted.as_bytes());
    let mut start = 0;
    while start < old.len() && start < new.len() && old[start] == new[start] {
        start += 1;
    }
    while start > 0 && start < old.len() && (old[start] & 0xc0) == 0x80 {
        start -= 1;
    }
    let mut shared_end = 0;
    while shared_end < old.len() - start
        && shared_end < new.len() - start
        && old[old.len() - 1 - shared_end] == new[new.len() - 1 - shared_end]
    {
        shared_end += 1;
    }
    while shared_end > 0 && (old[old.len() - 1 - shared_end] & 0xc0) == 0x80 {
        shared_end -= 1;
    }
    vec![TextEdit {
        range: Range::new(
            text::position(original, start),
            text::position(original, original.len() - shared_end),
        ),
        text: formatted[start..formatted.len() - shared_end].to_owned(),
    }]
}

/// Drops ANSI escape sequences (CommandBox colours its errors).
pub(crate) fn strip_ansi(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&next) {
                    break;
                }
            }
        }
    }
    out
}

/// The first line of `box`'s output worth showing the user.
fn failure_message(run: &openidea_plugin::ProcessOutput) -> String {
    let raw = if run.stdout.trim().is_empty() {
        &run.stderr
    } else {
        &run.stdout
    };
    let clean = strip_ansi(raw);
    let line = clean
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("ERROR ("))
        .unwrap_or("cfformat could not parse the file");
    line.chars().take(400).collect()
}

/// Formats `doc` with `box cfformat run`, returning the edits that turn the
/// buffer into its formatted form. Empty when the setting is off, the file is
/// not `.cfc`/`.cfm`, or a partial range was asked for: `cfformat` always
/// works on a whole file.
pub(crate) fn format_document(doc: &LfDoc, range: Option<Range>) -> Result<Vec<TextEdit>, Error> {
    if !setting_bool("cfformatEnabled", true) {
        return Ok(Vec::new());
    }
    if formattable_extension(&doc.path).is_none() {
        return Ok(Vec::new());
    }
    if let Some(asked) = range
        && asked != full_range(&doc.text)
    {
        return Ok(Vec::new());
    }
    if doc.text.trim().is_empty() {
        return Ok(Vec::new());
    }

    let staging = staging_path(&doc.path)?;
    host::fs::write_file(&staging, &doc.text)?;

    // Without `--overwrite` cfformat prints the formatted text and leaves the
    // file alone; `print.line` appends one newline, which is stripped here.
    let mut args = vec!["cfformat".to_owned(), "run".to_owned(), staging];
    if let Some(settings) = settings_file(&doc.path) {
        args.push(settings);
    }

    // `box` needs ~3.5 s to start, which is close to the 5 s wall clock a plain call gets.
    // The task stretches that to the 60 s background budget while the formatter runs (and
    // tells the user what is taking the moment).
    let task = host::begin_task("Formatting CFML", false);
    let run = host::run_process("box", &args, None).map_err(|e| match e {
        // Say what to do: the host would only hint that no formatter is available.
        Error::Denied(_) => Error::Failed(
            "CFML formatting needs the process:box permission: allow it for the CFML plugin in \
             Settings › Plugins, then choose the box executable"
                .into(),
        ),
        Error::NotFound(_) => Error::Failed(
            "box (CommandBox) was not found; install it and put it on PATH to format CFML".into(),
        ),
        other => Error::Failed(format!("box cfformat could not run: {other}")),
    })?;
    drop(task);
    if run.status != Some(0) {
        return Err(Error::Failed(format!("box cfformat: {}", failure_message(&run))));
    }
    let formatted = run.stdout.strip_suffix('\n').unwrap_or(&run.stdout);
    if formatted.is_empty() {
        return Err(Error::Failed("box cfformat produced no output".into()));
    }

    Ok(edit_between(&doc.text, formatted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::language_features::{FormatOptions, LanguageFeatures};
    use openidea_plugin::mock::MockHost;

    fn options() -> FormatOptions {
        FormatOptions { tab_size: 4, insert_spaces: true }
    }

    fn doc(path: &str, text: &str) -> LfDoc {
        LfDoc { path: path.into(), language: "cfml".into(), version: 1, text: text.into() }
    }

    #[test]
    fn equal_text_produces_no_edit() {
        assert!(edit_between("a\nb\n", "a\nb\n").is_empty());
    }

    #[test]
    fn the_edit_holds_only_the_difference() {
        let original = "component {\n    function f() {\n        var x=1;\n    }\n}\n";
        let formatted = "component {\n    function f() {\n        var x = 1;\n    }\n}\n";
        let edits = edit_between(original, formatted);
        assert_eq!(edits.len(), 1);
        // Only "=" is replaced; "var x" and "1;" are shared.
        assert_eq!(edits[0].text, " = ");
        assert_eq!(edits[0].range.start, Position::new(2, 13));
        assert_eq!(edits[0].range.end, Position::new(2, 14));
    }

    #[test]
    fn positions_count_utf16_units_after_a_wide_char() {
        // "é" is one UTF-16 unit (two bytes), so a byte count would drift by one.
        let original = "// héllo var x=1;\n";
        let formatted = "// héllo var x = 1;\n";
        let edits = edit_between(original, formatted);
        assert_eq!(edits[0].range.start, Position::new(0, 14));
        assert_eq!(edits[0].range.end, Position::new(0, 15));
        assert_eq!(edits[0].text, " = ");
    }

    #[test]
    fn a_missing_suffix_is_an_insertion_at_the_end() {
        let edits = edit_between("a\n", "a\nb\n");
        assert_eq!(edits[0].range.start, edits[0].range.end);
        assert_eq!(edits[0].text, "b\n");
    }

    #[test]
    fn staging_file_is_per_path_and_keeps_a_cfformat_extension() {
        let _host = MockHost::install();
        let a = staging_path("/proj/models/User.cfc").expect("staged");
        let b = staging_path("/proj/index.cfm").expect("staged");
        assert!(a.ends_with(".cfc") && b.ends_with(".cfm"));
        assert_ne!(a, b);
        assert!(a.starts_with(&format!("{}/", host::fs::plugin_dir().expect("dir"))));
        assert!(staging_path("/proj/notes.txt").is_err());
    }

    #[test]
    fn the_nearest_settings_file_wins_and_a_configured_path_overrides_it() {
        let host = MockHost::install();
        host.set_project_root(Some("/proj"));
        host.add_file("/proj/.cfformat.json", "{}");
        host.add_file("/proj/models/.cfformat.json", "{}");
        assert_eq!(
            settings_file("/proj/models/User.cfc").as_deref(),
            Some("/proj/models/.cfformat.json")
        );
        assert_eq!(settings_file("/proj/index.cfm").as_deref(), Some("/proj/.cfformat.json"));
        assert_eq!(settings_file("/elsewhere/User.cfc"), None);

        host.set_setting("cfformatConfig", r#""/proj/config/.cfformat.json""#);
        assert_eq!(
            settings_file("/proj/models/User.cfc").as_deref(),
            Some("/proj/config/.cfformat.json")
        );
    }

    #[test]
    fn formatting_runs_box_and_returns_the_difference() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:box"]);
        host.set_project_root(Some("/proj"));
        host.add_file("/proj/.cfformat.json", "{}");
        host.on_process("box", |args, _| {
            assert_eq!(args[0], "cfformat");
            assert_eq!(args[1], "run");
            assert!(args[2].ends_with(".cfc"), "staging file: {args:?}");
            assert_eq!(args[3], "/proj/.cfformat.json");
            // Without `--overwrite`, cfformat prints the result; `print.line`
            // appends the newline the plugin strips again.
            Ok(openidea_plugin::ProcessOutput {
                status: Some(0),
                stdout: "component {\n    function f() {\n        var x = 1;\n    }\n}\n\n".into(),
                stderr: String::new(),
            })
        });

        let mut plugin = crate::CfmlPlugin::default();
        let d = doc(
            "/proj/models/User.cfc",
            "component {\n    function f() {\n        var x=1;\n    }\n}\n",
        );
        let edits = plugin.format(&d, None, options()).expect("formatted");
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].text, " = ");
    }

    #[test]
    fn a_failed_run_reports_what_box_said() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:box"]);
        host.set_project_root(Some("/proj"));
        host.on_process("box", |_, _| {
            Ok(openidea_plugin::ProcessOutput {
                status: Some(1),
                stdout: "\u{1b}[38;5;9mERROR (6.3.5)\u{1b}[0m\nUnable to parse /tmp/x.cfc\n".into(),
                stderr: String::new(),
            })
        });

        let mut plugin = crate::CfmlPlugin::default();
        let d = doc("/proj/Broken.cfc", "component {");
        let err = plugin.format(&d, None, options()).expect_err("box failed");
        match err {
            Error::Failed(message) => assert!(message.contains("Unable to parse"), "{message}"),
            other => panic!("expected a failed run, got {other:?}"),
        }
    }

    #[test]
    fn a_missing_permission_says_where_to_allow_it() {
        // No `process:box` in the capabilities: the host refuses the run.
        let _host = MockHost::install().with_capabilities(&["project.read"]);
        let mut plugin = crate::CfmlPlugin::default();
        let d = doc("/proj/User.cfc", "component {}");
        match plugin.format(&d, None, options()) {
            Err(Error::Failed(message)) => {
                assert!(message.contains("process:box"), "{message}");
                assert!(message.contains("Settings"), "{message}");
            }
            other => panic!("expected the missing permission to be named, got {other:?}"),
        }
    }

    #[test]
    fn the_setting_and_unsupported_files_are_left_alone() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:box"]);
        host.set_setting("cfformatEnabled", "false");
        let mut plugin = crate::CfmlPlugin::default();
        let d = doc("/proj/User.cfc", "component {}");
        assert!(plugin.format(&d, None, options()).expect("off").is_empty());

        host.set_setting("cfformatEnabled", "true");
        let script = doc("/proj/script.cfs", "var x = 1;");
        assert!(plugin.format(&script, None, options()).expect("cfs skipped").is_empty());

        // cfformat only ever formats a whole file.
        let partial = doc("/proj/User.cfc", "component {}");
        let asked = Range::new(Position::new(0, 0), Position::new(0, 4));
        assert!(plugin.format(&partial, Some(asked), options()).expect("range skipped").is_empty());
    }
}

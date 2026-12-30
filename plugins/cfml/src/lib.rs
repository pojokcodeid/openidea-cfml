//! `cfmleditor.cfml` — CFML & CFScript support for OpenIDEA converted from cfmleditor.

mod commands;
mod editor;
mod format;
mod indexing;
mod lint;
mod mcp;
mod syntax;
mod views;

use cfml_core::catalog::CfmlEngine;
use cfml_core::features::{
    CompletionOptions, DiagnosticOptions, IncludeAttrsMode, QuoteType, WorkspaceCfc,
    build_workspace_cfc, parse_tag_patterns,
};
use cfml_core::lexer::{LexResult, lex};
use cfml_core::parser::{ParsedFile, parse};
use cfml_core::{DocCache, is_cfs_path};
use openidea_plugin::search::{SearchItem, SearchPage, SearchProvider, SearchTarget};
use openidea_plugin::{
    Context, Error, Event, EventKind, Invocation, Location, LogLevel, Plugin, host, register_plugin,
};
use std::collections::HashMap;

#[derive(Default)]
pub struct CfmlDocScan {
    pub lex: Option<LexResult>,
    pub parsed: Option<ParsedFile>,
}

#[derive(Default)]
pub struct CfmlPlugin {
    pub doc_cache: DocCache<CfmlDocScan>,
    /// Keyed by project root -> indexed CFC files.
    pub workspace_cfcs: HashMap<String, Vec<WorkspaceCfc>>,
    /// Keyed by project root -> cached project file list (for template completion).
    pub project_files: HashMap<String, Vec<String>>,
    /// One-shot lint notifications (why CFLint had to degrade, if it had to).
    pub lint: lint::LintState,
}

impl CfmlPlugin {
    pub fn scan<'a>(&'a mut self, path: &str, language: &str, version: u64, text: &str) -> (&'a LexResult, &'a ParsedFile) {
        let force_script = language == "cfs" || is_cfs_path(path);
        let entry = self.doc_cache.get_or_insert(path, version, text);
        let lex_ref = entry.lex.get_or_insert_with(|| lex(text, force_script));
        let parsed_ref = entry.parsed.get_or_insert_with(|| parse(text, lex_ref));
        (lex_ref, parsed_ref)
    }

    pub fn ensure_workspace_indexed(&mut self, doc_path: Option<&str>) -> Vec<WorkspaceCfc> {
        if !setting_bool("indexComponents", true) {
            return Vec::new();
        }
        let project = doc_path
            .and_then(host::project_of)
            .or_else(|| host::projects().ok().and_then(|mut p| p.pop()));
        let Some(project) = project else {
            return Vec::new();
        };
        let Ok(root) = project.root() else {
            return Vec::new();
        };
        if let Some(cached) = self.workspace_cfcs.get(&root) {
            return cached.clone();
        }
        self.reindex_project(&project, &root)
    }

    /// The indexed components of the document's project, without indexing anything.
    ///
    /// The host runs every call of a plugin through one queue with a 50 ms soft budget: a call
    /// that waits longer than that behind another one is dropped, and so is its answer. A
    /// rebuild costs half a second, so the calls the editor makes in a batch only ever read —
    /// [`Self::activate`] builds the index instead.
    pub fn workspace_cfcs_cached(&self, doc_path: Option<&str>) -> Vec<WorkspaceCfc> {
        let project = doc_path
            .and_then(host::project_of)
            .or_else(|| host::projects().ok().and_then(|mut p| p.pop()));
        let Some(root) = project.and_then(|p| p.root().ok()) else {
            return Vec::new();
        };
        self.workspace_cfcs.get(&root).cloned().unwrap_or_default()
    }

    /// Indexes every open project once, at activation.
    ///
    /// Activation finishes before the host queues the first provider call, while a provider call
    /// that indexes runs *in* that queue: everything waiting behind it passes the 50 ms soft
    /// budget and is dropped — injections among them, which is what leaves a query body without
    /// its SQL colours.
    pub fn warm_workspace_index(&mut self) {
        if !setting_bool("indexComponents", true) {
            return;
        }
        let Ok(projects) = host::projects() else {
            return;
        };
        for project in projects {
            let Ok(root) = project.root() else { continue };
            if self.workspace_cfcs.contains_key(&root) {
                continue;
            }
            self.reindex_project(&project, &root);
        }
    }

    pub fn reindex_project(
        &mut self,
        project: &openidea_plugin::Project,
        root: &str,
    ) -> Vec<WorkspaceCfc> {
        // The whole workspace is read, lexed and parsed inside *one* host call, and a plain
        // call only gets 5·10⁹ fuel — roughly half a second of wasm work, which a project of
        // this size sits right on top of (exhausting it disables the plugin, colours and all).
        // Opening a task is the host's own escape hatch: while one is open the call runs on
        // the background budget, twelve times the fuel and 60 s of wall clock instead of 5.
        // It also shows "Indexing CFML components" in the status bar, which is what is happening.
        let task = host::begin_task("Indexing CFML components", false);
        host::log(LogLevel::Info, "cfml: workspace index started");
        let webroot = setting_str("webroot").unwrap_or_default();
        let mut cfcs = Vec::new();
        let mut files_list = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let norm_root = root.trim_end_matches(['/', '\\']).replace('\\', "/");
        // Counted so `report` can renew the budget as the index progresses: the host refills
        // it on every report, so a long index is never cut off mid-way.
        let mut scanned = 0u32;
        for pattern in ["**/*.cfc", "**/*.cfm", "**/*.cfml", "**/*.cfs"] {
            if let Ok(paths) = project.find_files(pattern, 2000) {
                for found in paths {
                    let norm_found = found.replace('\\', "/");
                    let rel = norm_found
                        .strip_prefix(&norm_root)
                        .map(|s| s.trim_start_matches('/'))
                        .unwrap_or_else(|| norm_found.trim_start_matches('/'))
                        .to_owned();
                    if !seen.insert(rel.clone()) {
                        continue;
                    }
                    let abs = if norm_found.starts_with('/')
                        || norm_found.as_bytes().get(1) == Some(&b':')
                    {
                        norm_found
                    } else if norm_root.is_empty() {
                        format!("/{rel}")
                    } else {
                        format!("{norm_root}/{rel}")
                    };
                    files_list.push(rel.clone());
                    if rel.to_ascii_lowercase().ends_with(".cfc")
                        && let Ok(text) = project.read_file(&abs)
                        && let Some(cfc) = build_workspace_cfc(root, &abs, &rel, &text, &webroot)
                    {
                        cfcs.push(cfc);
                    }
                    scanned += 1;
                    if scanned.is_multiple_of(16) {
                        task.report(scanned, None, Some("CFML files"));
                    }
                }
            }
        }
        files_list.sort();
        cfcs.sort_by(|a, b| a.dotted_path.cmp(&b.dotted_path));
        host::log(
            LogLevel::Info,
            &format!("cfml: workspace index done: {} component(s), {} file(s)", cfcs.len(), files_list.len()),
        );
        drop(task);
        self.project_files.insert(root.to_owned(), files_list);
        self.workspace_cfcs.insert(root.to_owned(), cfcs.clone());
        cfcs
    }

    /// The project's file list, without indexing anything (see [`Self::workspace_cfcs_cached`]).
    pub fn project_files_for(&self, doc_path: &str) -> Vec<String> {
        let Some(project) = host::project_of(doc_path) else {
            return Vec::new();
        };
        let Ok(root) = project.root() else {
            return Vec::new();
        };
        self.project_files.get(&root).cloned().unwrap_or_default()
    }

    /// Refreshes `path`'s place in the index of `root` instead of rebuilding it.
    ///
    /// Dropping the whole index on a save would make the next provider call rebuild it, and a
    /// rebuild costs half a second — inside the 50 ms soft budget that drops every answer queued
    /// behind it.
    fn refresh_workspace_entry(&mut self, project: &openidea_plugin::Project, root: &str, path: &str) {
        let Some(cfcs) = self.workspace_cfcs.get_mut(root) else {
            return;
        };
        let norm_root = root.trim_end_matches(['/', '\\']).replace('\\', "/");
        let norm = path.replace('\\', "/");
        let rel = norm
            .strip_prefix(&norm_root)
            .map(|s| s.trim_start_matches('/'))
            .unwrap_or_else(|| norm.trim_start_matches('/'))
            .to_owned();
        let ext = norm.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        let rebuilt = ext
            .as_deref()
            .is_some_and(|e| matches!(e, "cfc" | "cfm" | "cfml" | "cfs"))
            .then(|| setting_str("webroot").unwrap_or_default())
            .and_then(|webroot| {
                project.read_file(&norm).ok().and_then(|text| build_workspace_cfc(root, &norm, &rel, &text, &webroot))
            });
        match rebuilt {
            Some(cfc) => match cfcs.iter().position(|c| c.abs_path == norm) {
                Some(at) => cfcs[at] = cfc,
                None => {
                    cfcs.push(cfc);
                    cfcs.sort_by(|a, b| a.dotted_path.cmp(&b.dotted_path));
                }
            },
            // Not a component, unparseable, or gone: it is out of the index either way.
            None => cfcs.retain(|c| c.abs_path != norm),
        }
        if let Some(files) = self.project_files.get_mut(root)
            && ext.is_some()
            && !files.contains(&rel)
        {
            files.push(rel);
            files.sort();
        }
    }

    pub fn invalidate_project(&mut self, path: &str) {
        self.doc_cache.invalidate(path);
        if let Some(project) = host::project_of(path)
            && let Ok(root) = project.root()
        {
            self.refresh_workspace_entry(&project, &root, path);
        }
    }

    /// Lints `path` with CFLint and publishes the problems (see [`lint`]).
    pub fn lint_file(&mut self, path: &str, announce: bool) -> Result<usize, Error> {
        lint::lint_path(&mut self.lint, path, announce)
    }
}

pub(crate) fn setting_bool(key: &str, default: bool) -> bool {
    host::setting(key)
        .and_then(|raw| serde_json::from_str::<bool>(&raw).ok())
        .unwrap_or(default)
}

pub(crate) fn setting_str(key: &str) -> Option<String> {
    host::setting(key)
        .and_then(|raw| serde_json::from_str::<String>(&raw).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub(crate) fn configured_engine() -> CfmlEngine {
    setting_str("engineName")
        .as_deref()
        .map(CfmlEngine::parse)
        .unwrap_or(CfmlEngine::All)
}

/// Custom-tag patterns plus the unknown-tag toggle for [`features::diagnostics_with_options`].
///
/// Clearing the pattern setting falls back to the built-in default rather than to "no patterns",
/// so an empty value can never switch every custom tag back into an error.
pub(crate) fn configured_diagnostic_options() -> DiagnosticOptions {
    DiagnosticOptions {
        custom_tag_patterns: setting_str("customTagPatterns")
            .map(|raw| parse_tag_patterns(&raw))
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| DiagnosticOptions::default().custom_tag_patterns),
        report_unknown_cf_tags: setting_bool("reportUnknownCfTags", false),
    }
}

pub(crate) fn configured_completion_opts() -> CompletionOptions {
    CompletionOptions {
        engine: configured_engine(),
        quote_type: setting_str("tagAttributeQuoteType")
            .as_deref()
            .map(QuoteType::parse)
            .unwrap_or(QuoteType::Double),
        include_attributes: setting_str("tagIncludeAttributes")
            .as_deref()
            .map(IncludeAttrsMode::parse)
            .unwrap_or(IncludeAttrsMode::Required),
        global_functions: setting_bool("suggestGlobalFunctions", true),
        global_tags: setting_bool("suggestGlobalTags", true),
        first_letter_upper: setting_bool("globalFunctionsFirstLetterUpper", false),
    }
}

impl Plugin for CfmlPlugin {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        let _ = host::subscribe(EventKind::FileSaved);
        host::log(LogLevel::Info, "cfml: activated");
        // Built here rather than in a provider call: activation completes before the host queues
        // the first provider call, while a provider call that indexes runs inside that queue and
        // costs every answer behind it the 50 ms soft budget — injections among them, which is
        // what leaves a query body without its SQL colours.
        self.warm_workspace_index();
        Ok(())
    }

    fn run_command(
        &mut self,
        id: &str,
        ctx: &Invocation,
        _arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            "open-cfdocs" => commands::open_cfdocs(ctx),
            "open-engine-docs" => commands::open_engine_docs(ctx),
            "open-application-file" => commands::open_application_file(ctx),
            "go-to-matching-tag" => commands::go_to_matching_tag(self, ctx),
            "copy-package" => commands::copy_package(ctx),
            "insert-cfdump" => commands::insert_cfdump(self, ctx),
            "toggle-cfml-comment" => commands::toggle_cfml_comment(self, ctx),
            "fold-all-functions" => commands::fold_all_functions(self, ctx),
            "reindex-workspace" => commands::reindex_workspace(self, ctx),
            "generate-code-map" => commands::generate_code_map(self, ctx),
            "show-code-map-stats" => commands::show_code_map_stats(self, ctx),
            "generate-docblock" => commands::generate_docblock(self, ctx),
            "run-cflint-now" => commands::run_cflint_now(self, ctx),
            _ => Err(Error::NotFound(format!("unknown CFML command {id}"))),
        }
    }

    fn handle_events(&mut self, events: &[Event], _ctx: &Invocation) {
        let mut saved: Vec<String> = Vec::new();
        for ev in events {
            if let Event::FileSaved(path) = ev
                && cfml_core::is_cfml_path(path)
            {
                self.invalidate_project(path);
                saved.push(path.clone());
            }
        }
        if !saved.is_empty() {
            host::refresh_view(views::CFML_EXPLORER_VIEW);
        }
        // Linting last: it runs a subprocess per save, and a broken tool must
        // never keep the index and the explorer from being refreshed.
        for path in &saved {
            if let Err(e) = self.lint_file(path, false) {
                host::log(LogLevel::Warn, &format!("cfml: lint of {path} failed: {e}"));
            }
        }
    }
}

impl SearchProvider for CfmlPlugin {
    fn search(
        &mut self,
        category: &str,
        query: &str,
        limit: u32,
        ctx: &Invocation,
    ) -> Result<SearchPage, Error> {
        if category != "cfml-symbols" {
            return Ok(SearchPage::default());
        }
        let needle = query.trim().to_ascii_lowercase();
        let max_items = limit.clamp(1, 200) as usize;
        let doc_path = ctx.editor().map(|e| e.path());
        // Search fires on every keystroke in the palette, so it reads the index [`Self::activate`]
        // built rather than rebuilding it here (see [`Self::workspace_cfcs_cached`]).
        let cfcs = self.workspace_cfcs_cached(doc_path.as_deref());

        let mut items = Vec::new();
        let mut has_more = false;
        'outer: for cfc in &cfcs {
            if needle.is_empty() || cfc.dotted_path.to_ascii_lowercase().contains(&needle) {
                if items.len() >= max_items {
                    has_more = true;
                    break;
                }
                let range = cfc
                    .parsed
                    .component
                    .as_ref()
                    .map(|c| editor::to_range(c.header_span))
                    .unwrap_or_default();
                items.push(SearchItem {
                    id: format!("cfc:{}", cfc.dotted_path),
                    title: cfc.dotted_path.clone(),
                    description: Some(cfc.rel_path.clone()),
                    target: SearchTarget::Location(Location {
                        path: cfc.abs_path.clone(),
                        range,
                    }),
                });
            }

            for f in &cfc.parsed.functions {
                if f.is_implicit {
                    continue;
                }
                let qname = format!("{}.{}", cfc.dotted_path, f.name);
                if needle.is_empty()
                    || f.name.to_ascii_lowercase().contains(&needle)
                    || qname.to_ascii_lowercase().contains(&needle)
                {
                    if items.len() >= max_items {
                        has_more = true;
                        break 'outer;
                    }
                    items.push(SearchItem {
                        id: format!("fn:{qname}"),
                        title: f.signature_label(),
                        description: Some(cfc.dotted_path.clone()),
                        target: SearchTarget::Location(Location {
                            path: cfc.abs_path.clone(),
                            range: editor::to_range(f.name_span),
                        }),
                    });
                }
            }

            for p in &cfc.parsed.properties {
                let qname = format!("{}.{}", cfc.dotted_path, p.name);
                if needle.is_empty()
                    || p.name.to_ascii_lowercase().contains(&needle)
                    || qname.to_ascii_lowercase().contains(&needle)
                {
                    if items.len() >= max_items {
                        has_more = true;
                        break 'outer;
                    }
                    items.push(SearchItem {
                        id: format!("prop:{qname}"),
                        title: format!("property {} {}", p.prop_type, p.name),
                        description: Some(cfc.dotted_path.clone()),
                        target: SearchTarget::Location(Location {
                            path: cfc.abs_path.clone(),
                            range: editor::to_range(p.name_span),
                        }),
                    });
                }
            }
        }

        Ok(SearchPage { items, has_more })
    }
}

register_plugin!(
    CfmlPlugin,
    syntax,
    providers,
    hover,
    inlay_hints,
    semantic_tokens,
    diagnostics,
    language_features,
    injections,
    indexing,
    views,
    search,
    mcp
);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::diagnostics::DiagnosticsProvider;
    use openidea_plugin::hover::HoverProvider;
    use openidea_plugin::inlay_hints::InlayHints;
    use openidea_plugin::language_features::{Document as LfDoc, Injections};
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::providers::{Document, Providers};
    use openidea_plugin::syntax::SyntaxProvider;
    use openidea_plugin::views::{ViewEvent, Views};
    use openidea_plugin::{McpProvider, Position, Range};

    #[test]
    fn full_plugin_lifecycle_and_providers() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "editor.read",
            "editor.write",
            "events",
        ]);
        host.set_project_root(Some("/proj"));
        let cfc_text = "component accessors=\"true\" {\n  property string name;\n  public struct function getUser(required numeric id) {\n    return {};\n  }\n}\n".to_owned();
        host.add_file("/proj/models/UserService.cfc", &cfc_text);
        let cfm_text = "<cfset svc = new models.UserService()>\n<cfset res = svc.getUser(10)>\n<cfquery name=\"q\">\nSELECT * FROM users\n</cfquery>\n".to_owned();
        host.add_file("/proj/index.cfm", &cfm_text);

        let mut plugin = CfmlPlugin::default();
        plugin.activate(&Context::default()).unwrap();
        assert!(host.subscriptions().contains(&EventKind::FileSaved));
        let hl = plugin.highlights("cfm", &cfm_text);
        assert!(!hl.is_empty());

        let inj = plugin.injections(&LfDoc {
            path: "/proj/index.cfm".into(),
            language: "cfm".into(),
            version: 1,
            text: cfm_text.clone(),
        });
        // The `<cfquery>` body is recognised as SQL by the lexer, but SQL regions are
        // never handed to the host grammar: it would draw them at the highest decoration
        // precedence and hide the colours `highlights` gives them.
        assert!(!inj.iter().any(|i| i.language == "sql"));
        let sql_keyword = plugin
            .highlights("cfm", &cfm_text)
            .iter()
            .any(|t| t.kind == openidea_plugin::syntax::Highlight::Keyword);
        assert!(sql_keyword, "SELECT must still be lexed as a keyword");

        let h = plugin
            .hover(
                &Document {
                    path: "/proj/index.cfm".into(),
                    language: "cfm".into(),
                    version: 1,
                    text: cfm_text.clone(),
                },
                Position::new(1, 18),
            )
            .expect("hover on getUser");
        assert!(h.markdown.contains("models.UserService"));

        let defs = plugin.definition(
            &Document {
                path: "/proj/index.cfm".into(),
                language: "cfm".into(),
                version: 1,
                text: cfm_text.clone(),
            },
            Position::new(1, 18),
        );
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].path, "/proj/models/UserService.cfc");
        assert_eq!(defs[0].range.start.line, 2);

        let hints = plugin.inlay_hints(
            &Document {
                path: "/proj/index.cfm".into(),
                language: "cfm".into(),
                version: 1,
                text: cfm_text.clone(),
            },
            Range::new(Position::new(0, 0), Position::new(10, 0)),
        );
        assert!(hints.iter().any(|x| x.label == "id:"));

        let view = plugin.render(views::CFML_EXPLORER_VIEW, None, &host.invocation()).unwrap();
        let _ = view;
        plugin
            .handle(
                views::CFML_EXPLORER_VIEW,
                ViewEvent::Button("refresh".into()),
                &host.invocation(),
            )
            .unwrap();

        let mcp_docs = plugin
            .call("cfml_lookup_docs", r#"{"name":"cfquery"}"#, &host.invocation())
            .unwrap();
        assert!(mcp_docs.contains("cfquery"));

        let mcp_cfcs = plugin
            .call("cfml_workspace_components", r#"{}"#, &host.invocation())
            .unwrap();
        assert!(mcp_cfcs.contains("models.UserService"));

        let search_page = plugin
            .search("cfml-symbols", "getUser", 50, &host.invocation())
            .unwrap();
        assert!(search_page.items.iter().any(|item| item.title.contains("getUser")));

        let stats_out = plugin
            .run_command("show-code-map-stats", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert!(stats_out.contains("Components: 1"));

        let actions = plugin.code_actions(
            &Document {
                path: "/proj/models/UserService.cfc".into(),
                language: "cfm".into(),
                version: 1,
                text: cfc_text.clone(),
            },
            Range::new(Position::new(2, 5), Position::new(2, 5)),
        );
        assert!(actions.iter().any(|a| a.title.contains("Generate DocBlock")));

        host.open_editor("/proj/models/UserService.cfc", "cfm", &cfc_text, &[(2, 5, 2, 5)]);
        plugin
            .run_command("generate-docblock", &host.invocation(), None)
            .unwrap();
        assert!(host.editor_text().contains("@param id numeric"));

        host.open_editor("/proj/index.cfm", "cfm", &cfm_text, &[(0, 0, 0, 0)]);
        plugin
            .run_command("toggle-cfml-comment", &host.invocation(), None)
            .unwrap();
        assert!(host.editor_text().starts_with("<!---"));

        plugin
            .handle_events(&[Event::FileSaved("/proj/index.cfm".into())], &host.invocation());

        let diags = plugin.diagnostics(&Document {
            path: "/proj/bad.cfm".into(),
            language: "cfm".into(),
            version: 1,
            text: "<cfif true>oops".into(),
        });
        assert!(!diags.is_empty());
    }
}

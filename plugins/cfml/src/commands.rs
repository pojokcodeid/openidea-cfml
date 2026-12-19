use crate::{configured_engine, setting_str};
use cfml_core::catalog::catalog;
use cfml_core::features::{
    build_docblock_for_line, compute_code_map_stats, find_application_file_candidates,
    find_matching_tag, path_to_cfc_package, toggle_comment_edit, word_span_at,
};
use cfml_core::{LineIndex, TextPos};
use openidea_plugin::{Error, Invocation, NotificationLevel, Position, Range, TextEdit, host};

fn current_word(ctx: &Invocation) -> Result<String, Error> {
    let editor = ctx.editor().ok_or("Open a CFML file first.")?;
    let doc = editor.document()?;
    let sel = editor.selections()?;
    let pos = sel.first().map(|r| r.start).unwrap_or_default();
    let lines = LineIndex::new(&doc.text);
    let offset = lines.byte_at(&doc.text, TextPos::new(pos.line, pos.character));
    word_span_at(&doc.text, offset)
        .map(|(_, _, w)| w.to_owned())
        .ok_or_else(|| Error::Failed("Place cursor on a CFML tag or function.".into()))
}

pub fn open_cfdocs(ctx: &Invocation) -> Result<Option<String>, Error> {
    let word = current_word(ctx)?;
    let cat = catalog();
    let url = if let Some(entry) = cat.get_any(&word) {
        entry.cfdocs_url()
    } else {
        format!("https://cfdocs.org/{}", word.to_ascii_lowercase())
    };
    host::open_url(&url)?;
    Ok(None)
}

pub fn open_engine_docs(ctx: &Invocation) -> Result<Option<String>, Error> {
    let word = current_word(ctx)?;
    let cat = catalog();
    let engine = configured_engine();
    let url = cat
        .get_any(&word)
        .and_then(|e| e.engine_docs_url(engine).map(str::to_owned))
        .unwrap_or_else(|| format!("https://cfdocs.org/{}", word.to_ascii_lowercase()));
    host::open_url(&url)?;
    Ok(None)
}

pub fn open_application_file(ctx: &Invocation) -> Result<Option<String>, Error> {
    let editor = ctx.editor().ok_or("Open a CFML file first.")?;
    let doc_path = editor.path();
    let project = ctx
        .project()
        .or_else(|| host::project_of(&doc_path))
        .ok_or("No project is open.")?;
    let root = project.root()?;
    for rel in find_application_file_candidates(&doc_path, &root) {
        if project.exists(&rel).unwrap_or(false) {
            let abs = format!("{}/{}", root.trim_end_matches(['/', '\\']), rel);
            host::open_editor(&abs, None)?;
            return Ok(None);
        }
    }
    Err(Error::NotFound(
        "No Application.cfc or Application.cfm found for the active file.".into(),
    ))
}

pub fn go_to_matching_tag(
    plugin: &mut crate::CfmlPlugin,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let editor = ctx.editor().ok_or("Open a CFML file first.")?;
    let doc = editor.document()?;
    let path = editor.path();
    let lang = editor.language();
    let sel = editor.selections()?;
    let pos = sel.first().map(|r| r.start).unwrap_or_default();
    let lines = LineIndex::new(&doc.text);
    let offset = lines.byte_at(&doc.text, TextPos::new(pos.line, pos.character));
    let (lex_res, _) = plugin.scan(&path, &lang, doc.version, &doc.text);
    let target_byte = find_matching_tag(lex_res, offset)
        .ok_or_else(|| Error::NotFound("No matching CFML/HTML tag at cursor.".into()))?;
    let target_pos = lines.pos_at(&doc.text, target_byte);
    let r = Range::new(
        Position::new(target_pos.line, target_pos.character),
        Position::new(target_pos.line, target_pos.character),
    );
    editor.set_selections(&[r])?;
    editor.reveal(r)?;
    Ok(None)
}

pub fn copy_package(ctx: &Invocation) -> Result<Option<String>, Error> {
    let target_path = ctx
        .selected_paths()
        .into_iter()
        .next()
        .or_else(|| ctx.editor().map(|e| e.path()))
        .ok_or("Select or open a .cfc file first.")?;
    let project = ctx
        .project()
        .or_else(|| host::project_of(&target_path))
        .ok_or("No project is open.")?;
    let root = project.root()?;
    let webroot = setting_str("webroot").unwrap_or_default();
    let pkg = path_to_cfc_package(&root, &target_path, &webroot)
        .ok_or("Target file is not a .cfc component.")?;
    host::copy_to_clipboard(&pkg)?;
    host::notify(
        NotificationLevel::Info,
        "CFML Package Path",
        &format!("Copied `{pkg}` to clipboard."),
    );
    Ok(None)
}

pub fn insert_cfdump(
    plugin: &mut crate::CfmlPlugin,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let editor = ctx.editor().ok_or("Open a CFML file first.")?;
    let doc = editor.document()?;
    let path = editor.path();
    let lang = editor.language();
    let sel = editor.selections()?;
    let r = sel.first().copied().unwrap_or_default();
    let lines = LineIndex::new(&doc.text);
    let offset = lines.byte_at(&doc.text, TextPos::new(r.start.line, r.start.character));
    let in_script = {
        let (lex_res, _) = plugin.scan(&path, &lang, doc.version, &doc.text);
        lex_res.is_in_script(offset)
    };
    let selected = doc.text_in(r).unwrap_or("").trim();
    let replacement = if in_script {
        if selected.is_empty() {
            "writeDump();".to_owned()
        } else {
            format!("writeDump({selected});")
        }
    } else if selected.is_empty() {
        "<cfdump var=\"##\">".to_owned()
    } else {
        format!("<cfdump var=\"#{selected}#\">")
    };
    editor.apply_edits(
        doc.version,
        &[TextEdit {
            range: r,
            text: replacement,
        }],
    )?;
    Ok(None)
}

pub fn toggle_cfml_comment(
    plugin: &mut crate::CfmlPlugin,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let editor = ctx.editor().ok_or("Open a CFML file first.")?;
    let doc = editor.document()?;
    let path = editor.path();
    let lang = editor.language();
    let sel = editor.selections()?;
    let r = sel.first().copied().unwrap_or_default();
    let (span, replacement) = {
        let (lex_res, _) = plugin.scan(&path, &lang, doc.version, &doc.text);
        toggle_comment_edit(&doc.text, lex_res, r.start.line, r.end.line)
            .ok_or("Nothing to comment.")?
    };
    editor.apply_edits(
        doc.version,
        &[TextEdit {
            range: Range::new(
                Position::new(span.start.line, span.start.character),
                Position::new(span.end.line, span.end.character),
            ),
            text: replacement,
        }],
    )?;
    Ok(None)
}

pub fn fold_all_functions(
    plugin: &mut crate::CfmlPlugin,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let editor = ctx.editor().ok_or("Open a CFML file first.")?;
    let doc = editor.document()?;
    let path = editor.path();
    let lang = editor.language();
    let (_, parsed) = plugin.scan(&path, &lang, doc.version, &doc.text);
    let funcs: Vec<String> = parsed
        .functions
        .iter()
        .filter(|f| !f.is_implicit)
        .map(|f| format!("- {}", f.signature_label()))
        .collect();
    if funcs.is_empty() {
        Ok(Some("No functions found in active file.".into()))
    } else {
        Ok(Some(format!("Functions in {}:\n{}", path, funcs.join("\n"))))
    }
}

pub fn reindex_workspace(
    plugin: &mut crate::CfmlPlugin,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let project = ctx
        .project()
        .or_else(|| host::projects().ok().and_then(|mut p| p.pop()))
        .ok_or("Open a CFML project first.")?;
    let root = project.root()?;
    let cfcs = plugin.reindex_project(&project, &root);
    host::refresh_view(crate::views::CFML_EXPLORER_VIEW);
    host::notify(
        NotificationLevel::Info,
        "CFML Index",
        &format!("Indexed {} CFC component(s).", cfcs.len()),
    );
    Ok(None)
}

/// Lints the open file with CFLint now and reports the count, whatever the
/// save-time linting does (it is the way to check the tool is wired up).
pub fn run_cflint_now(
    plugin: &mut crate::CfmlPlugin,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let path = ctx.editor().map(|e| e.path()).ok_or("Open a CFML file first.")?;
    let count = plugin.lint_file(&path, true)?;
    let name = path.rsplit(['/', '\\']).next().unwrap_or(&path);
    Ok(Some(format!("CFLint reported {count} error(s) in {name}.")))
}

pub fn generate_code_map(
    plugin: &mut crate::CfmlPlugin,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let doc_path = ctx.editor().map(|e| e.path());
    let cfcs = plugin.ensure_workspace_indexed(doc_path.as_deref());
    let _ = host::output_clear("CFML Code Map");
    let _ = host::output_append(
        "CFML Code Map",
        &format!("CFML Workspace Code Map ({} components)\n====================================\n", cfcs.len()),
    );
    for cfc in &cfcs {
        let ext = cfc
            .parsed
            .component
            .as_ref()
            .and_then(|c| c.extends.as_deref())
            .map(|e| format!(" extends {e}"))
            .unwrap_or_default();
        let _ = host::output_append(
            "CFML Code Map",
            &format!("\n{}{} ({})\n", cfc.dotted_path, ext, cfc.rel_path),
        );
        for p in &cfc.parsed.properties {
            let _ = host::output_append(
                "CFML Code Map",
                &format!("  property {} {}\n", p.prop_type, p.name),
            );
        }
        for f in &cfc.parsed.functions {
            if !f.is_implicit {
                let _ = host::output_append(
                    "CFML Code Map",
                    &format!("  {} {}\n", f.access, f.signature_label()),
                );
            }
        }
    }
    let _ = host::output_reveal("CFML Code Map");
    Ok(Some(format!("Generated code map for {} component(s) in Output: CFML Code Map.", cfcs.len())))
}

pub fn generate_docblock(
    plugin: &mut crate::CfmlPlugin,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let editor = ctx.editor().ok_or("Open a CFML file first.")?;
    let doc = editor.document()?;
    let path = editor.path();
    let lang = editor.language();
    let sel = editor.selections()?;
    let line = sel.first().map(|r| r.start.line).unwrap_or(0);
    let (_, span, block) = {
        let (lex_res, parsed) = plugin.scan(&path, &lang, doc.version, &doc.text);
        build_docblock_for_line(&doc.text, lex_res, parsed, line)
            .ok_or("Place cursor on a component, property, or function without a DocBlock.")?
    };
    editor.apply_edits(
        doc.version,
        &[TextEdit {
            range: Range::new(
                Position::new(span.start.line, span.start.character),
                Position::new(span.end.line, span.end.character),
            ),
            text: block,
        }],
    )?;
    Ok(None)
}

pub fn show_code_map_stats(
    plugin: &mut crate::CfmlPlugin,
    ctx: &Invocation,
) -> Result<Option<String>, Error> {
    let doc_path = ctx.editor().map(|e| e.path());
    let cfcs = plugin.ensure_workspace_indexed(doc_path.as_deref());
    let files = doc_path
        .as_deref()
        .map(|p| plugin.project_files_for(p))
        .unwrap_or_default();
    let stats = compute_code_map_stats(&cfcs, &files);
    let summary = format!(
        "CFML Workspace Statistics:\n- Total CFML files: {}\n- Components: {} | Interfaces: {}\n- Templates (.cfm/.cfml): {} | Scripts (.cfs): {}\n- Functions: {} explicit, {} implicit accessors\n- Properties: {}",
        stats.total_files,
        stats.components,
        stats.interfaces,
        stats.templates,
        stats.scripts,
        stats.explicit_functions,
        stats.implicit_functions,
        stats.properties
    );
    let _ = host::output_clear("CFML Code Map");
    let _ = host::output_append("CFML Code Map", &format!("{summary}\n"));
    let _ = host::output_reveal("CFML Code Map");
    Ok(Some(summary))
}

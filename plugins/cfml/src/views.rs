use openidea_plugin::views::{Body, Button, TreeItem, View, ViewEvent, Viewport, Views};
use openidea_plugin::{Error, Invocation, host};

pub const CFML_EXPLORER_VIEW: &str = "cfml-explorer";

impl Views for crate::CfmlPlugin {
    fn render(
        &mut self,
        view: &str,
        _viewport: Option<Viewport>,
        ctx: &Invocation,
    ) -> Result<View, Error> {
        if view != CFML_EXPLORER_VIEW {
            return Err(Error::NotFound(format!("unknown view {view}")));
        }

        let project = ctx
            .project()
            .or_else(|| host::projects().ok().and_then(|mut p| p.pop()));
        let Some(project) = project else {
            return Ok(View::message("Open a CFML project to inspect .cfc components."));
        };

        let root = project.root().unwrap_or_default();
        // Reads what [`crate::CfmlPlugin::activate`] indexed: a render also runs on the plugin's
        // single call queue, and a rebuild here would cost every answer behind it the soft budget.
        let cfcs = self.workspace_cfcs_cached(ctx.editor().map(|e| e.path()).as_deref());
        if cfcs.is_empty() {
            return Ok(View::message("No .cfc components indexed in this project.")
                .button(Button::new("refresh", "Refresh").icon("refresh")));
        }

        let mut items = Vec::new();
        for (idx, cfc) in cfcs.iter().enumerate() {
            let comp_key = format!("cfc:{idx}:{}", cfc.abs_path);
            let ext = cfc
                .parsed
                .component
                .as_ref()
                .and_then(|c| c.extends.as_deref())
                .map(|e| format!("extends {e}"))
                .unwrap_or_else(|| cfc.rel_path.clone());
            let has_children =
                !cfc.parsed.properties.is_empty() || cfc.parsed.functions.iter().any(|f| !f.is_implicit);
            let mut item = TreeItem::new(&comp_key, &cfc.dotted_path)
                .icon("class")
                .detail(&ext);
            if has_children {
                item = item.expandable(false);
            }
            items.push(item);

            for (p_idx, prop) in cfc.parsed.properties.iter().enumerate() {
                items.push(
                    TreeItem::new(&format!("prop:{idx}:{p_idx}:{}", cfc.abs_path), &prop.name)
                        .parent(&comp_key)
                        .icon("property")
                        .detail(&prop.prop_type),
                );
            }

            for (f_idx, func) in cfc.parsed.functions.iter().enumerate() {
                if func.is_implicit {
                    continue;
                }
                items.push(
                    TreeItem::new(&format!("fn:{idx}:{f_idx}:{}", cfc.abs_path), &func.name)
                        .parent(&comp_key)
                        .icon("method")
                        .detail(&format!("{} -> {}", func.access, func.return_type)),
                );
            }
        }

        Ok(View::new(Body::Tree(items))
            .button(Button::new("refresh", "Refresh").icon("refresh"))
            .button(Button::new("codemap", "Code Map").icon("list"))
            .status(&format!("{} • {} component(s)", root, cfcs.len())))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        if view != CFML_EXPLORER_VIEW {
            return Ok(());
        }
        match event {
            ViewEvent::Button(id) => match id.as_str() {
                "refresh" => {
                    crate::commands::reindex_workspace(self, ctx)?;
                }
                "codemap" => {
                    crate::commands::generate_code_map(self, ctx)?;
                }
                _ => {}
            },
            ViewEvent::Activate(key) => {
                let doc_path = ctx.editor().map(|e| e.path());
                let cfcs = self.workspace_cfcs_cached(doc_path.as_deref());
                if let Some(rest) = key.strip_prefix("cfc:")
                    && let Some((idx_str, abs_path)) = rest.split_once(':')
                {
                    let range = idx_str
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| cfcs.get(i))
                        .and_then(|c| c.parsed.component.as_ref())
                        .map(|comp| crate::editor::to_range(comp.header_span));
                    let _ = host::open_editor(abs_path, range);
                } else if let Some(rest) = key.strip_prefix("prop:")
                    && let Some((idx_str, rest2)) = rest.split_once(':')
                    && let Some((p_str, abs_path)) = rest2.split_once(':')
                {
                    let range = idx_str
                        .parse::<usize>()
                        .ok()
                        .zip(p_str.parse::<usize>().ok())
                        .and_then(|(ci, pi)| cfcs.get(ci)?.parsed.properties.get(pi))
                        .map(|p| crate::editor::to_range(p.name_span));
                    let _ = host::open_editor(abs_path, range);
                } else if let Some(rest) = key.strip_prefix("fn:")
                    && let Some((idx_str, rest2)) = rest.split_once(':')
                    && let Some((f_str, abs_path)) = rest2.split_once(':')
                {
                    let range = idx_str
                        .parse::<usize>()
                        .ok()
                        .zip(f_str.parse::<usize>().ok())
                        .and_then(|(ci, fi)| cfcs.get(ci)?.parsed.functions.get(fi))
                        .map(|f| crate::editor::to_range(f.name_span));
                    let _ = host::open_editor(abs_path, range);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

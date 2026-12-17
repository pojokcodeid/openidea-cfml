use cfml_core::LineIndex;
use cfml_core::features::path_to_cfc_package;
use cfml_core::lexer::lex;
use cfml_core::parser::{ReferenceKind, parse};
use openidea_plugin::indexing::{Alias, Anchor, Document, DocumentIndexer, Edges};
use openidea_plugin::{Position, Range, host};

impl DocumentIndexer for crate::CfmlPlugin {
    fn index(&mut self, doc: &Document) -> Edges {
        let mut edges = Edges::default();
        let force_script = doc.path.to_ascii_lowercase().ends_with(".cfs");
        let lex_res = lex(&doc.text, force_script);
        let parsed = parse(&doc.text, &lex_res);
        let lines = LineIndex::new(&doc.text);

        let webroot = crate::setting_str("webroot").unwrap_or_default();
        let project_root = host::project_of(&doc.path)
            .and_then(|p| p.root().ok())
            .unwrap_or_default();

        // Component dotted path definition & inheritance alias
        let pkg = path_to_cfc_package(&project_root, &doc.path, &webroot);
        if let (Some(pkg_name), Some(comp)) = (&pkg, &parsed.component) {
            let pkg_key = pkg_name.to_ascii_lowercase();
            let sp = lines.span_at(&doc.text, comp.header_start, comp.header_end);
            edges.definitions.push(Anchor {
                key: format!("cfc:{pkg_key}"),
                range: Range::new(
                    Position::new(sp.start.line, sp.start.character),
                    Position::new(sp.end.line, sp.end.character),
                ),
            });
            if let Some(ext) = &comp.extends {
                edges.aliases.push(Alias {
                    prefix: format!("cfc:{pkg_key}#"),
                    target: format!("cfc:{}#", ext.to_ascii_lowercase()),
                });
            }
            for func in &parsed.functions {
                if func.is_implicit {
                    continue;
                }
                let fsp = lines.span_at(&doc.text, func.name_start, func.name_end);
                edges.definitions.push(Anchor {
                    key: format!("cfc:{pkg_key}#{}", func.name.to_ascii_lowercase()),
                    range: Range::new(
                        Position::new(fsp.start.line, fsp.start.character),
                        Position::new(fsp.end.line, fsp.end.character),
                    ),
                });
            }
            for prop in &parsed.properties {
                let psp = lines.span_at(&doc.text, prop.name_start, prop.name_end);
                edges.definitions.push(Anchor {
                    key: format!("cfc:{pkg_key}.{}", prop.name.to_ascii_lowercase()),
                    range: Range::new(
                        Position::new(psp.start.line, psp.start.character),
                        Position::new(psp.end.line, psp.end.character),
                    ),
                });
            }
        }

        // Cross-file references (`extends`, `implements`, `new`, `createObject`)
        for r in &parsed.references {
            let sp = lines.span_at(&doc.text, r.start, r.end);
            let range = Range::new(
                Position::new(sp.start.line, sp.start.character),
                Position::new(sp.end.line, sp.end.character),
            );
            match r.kind {
                ReferenceKind::Extends
                | ReferenceKind::Implements
                | ReferenceKind::ComponentNew
                | ReferenceKind::CreateObject => {
                    edges.references.push(Anchor {
                        key: format!("cfc:{}", r.target.to_ascii_lowercase()),
                        range,
                    });
                }
                ReferenceKind::Include => {}
            }
        }

        edges
    }
}

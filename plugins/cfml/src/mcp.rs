use cfml_core::catalog::{CfmlEngine, catalog};
use openidea_plugin::{Error, Invocation, McpProvider};
use serde_json::{Value, json};

impl McpProvider for crate::CfmlPlugin {
    fn call(&mut self, tool: &str, arguments: &str, ctx: &Invocation) -> Result<String, Error> {
        let args: Value = serde_json::from_str(arguments).unwrap_or_else(|_| json!({}));

        match tool {
            "cfml_lookup_docs" => {
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| Error::Invalid("Missing 'name' parameter".into()))?;
                let engine = args
                    .get("engine")
                    .and_then(Value::as_str)
                    .map(CfmlEngine::parse)
                    .unwrap_or_else(crate::configured_engine);
                let cat = catalog();
                let Some(entry) = cat.get_any(name) else {
                    return Ok(json!({ "found": false, "name": name }).to_string());
                };
                let payload = json!({
                    "found": true,
                    "name": entry.name,
                    "type": entry.entry_type,
                    "syntax": entry.syntax,
                    "script": entry.script,
                    "member": entry.member,
                    "returns": entry.returns,
                    "description": entry.description,
                    "discouraged": entry.discouraged,
                    "cfdocsUrl": entry.cfdocs_url(),
                    "engineDocsUrl": entry.engine_docs_url(engine),
                    "params": entry.params.iter().map(|p| json!({
                        "name": p.name,
                        "type": p.param_type,
                        "required": p.required,
                        "default": p.default_value,
                        "values": p.values,
                        "description": p.description,
                    })).collect::<Vec<_>>(),
                });
                Ok(payload.to_string())
            }
            "cfml_workspace_components" => {
                let doc_path = ctx.editor().map(|e| e.path());
                let cfcs = self.ensure_workspace_indexed(doc_path.as_deref());
                let filter = args
                    .get("filter")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let list: Vec<_> = cfcs
                    .into_iter()
                    .filter(|c| {
                        filter.is_empty()
                            || c.dotted_path.to_ascii_lowercase().contains(&filter)
                    })
                    .map(|c| {
                        json!({
                            "dottedPath": c.dotted_path,
                            "file": c.rel_path,
                            "extends": c.parsed.component.as_ref().and_then(|comp| comp.extends.clone()),
                            "properties": c.parsed.properties.iter().map(|p| json!({
                                "name": p.name,
                                "type": p.prop_type,
                            })).collect::<Vec<_>>(),
                            "methods": c.parsed.functions.iter().filter(|f| !f.is_implicit).map(|f| json!({
                                "name": f.name,
                                "access": f.access,
                                "returnType": f.return_type,
                                "signature": f.signature_label(),
                            })).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                Ok(json!({ "count": list.len(), "components": list }).to_string())
            }
            _ => Err(Error::NotFound(format!("unknown MCP tool {tool}"))),
        }
    }
}

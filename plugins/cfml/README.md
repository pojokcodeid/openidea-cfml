# CFML (`cfmleditor.cfml`) for OpenIDEA

CFML & CFScript IDE support converted from [`cfmleditor/cfmleditor`](https://github.com/cfmleditor/cfmleditor) for [OpenIDEA](https://openidea.sh), modeled after [`xirf/openidea-flutter`](https://github.com/xirf/openidea-flutter).

## Features

- **Languages (`cfml` & `cfs`)**: Supports `.cfm`, `.cfml`, `.cfc` (`cfml`) and `.cfs` (`cfs`) with comment rules, indentation, scratch templates, file icons, and optional [`clif`](https://github.com/cfmleditor/clif) LSP/DAP integration.
- **Embedded CFDocs Catalog**: Bundles 972 CFML tags and built-in functions with engine filtering (`all`, `coldfusion`, `lucee`, `railo`, `openbd`).
- **Editor Intelligence**: Syntax highlighting, semantic tokens, structure outline, folding, SQL/JS/CSS embedded injections, context-aware completion (including inside `<cfset>`/`<cfif>`/`<cfreturn>`, `#...#`, DocBlocks, scopes, CGI, and workspace CFC inheritance chains), hover, signature help, parameter/component-path inlay hints, Go to Definition / Type Definition, code actions (Generate DocBlock, Toggle Comment, Wrap in `cfdump`/`writeDump`), color swatches, and tag diagnostics.
- **Navigation, Tool Window & MCP**: Cross-file `DocumentIndexer`, `CFML Symbols` Search Everywhere category, **CFML Components** tool window (`cfml-explorer`) with jump-to-symbol activation, snippets, file templates, and MCP tools (`cfml_lookup_docs`, `cfml_workspace_components`).

## Capabilities & Why Each Is Requested

- `project.read` *(required)*: Index `.cfc`, `.cfm`, `.cfml`, and `.cfs` files inside the project for CFC resolution, Search Everywhere, and the CFML Components explorer.
- `editor.read` *(required)*: Read the active editor buffer for DocBlock generation, matching tag lookup, and comment/dump helpers.
- `editor.write` *(required)*: Apply edits for Toggle CFML Comment, Insert `cfdump` / `writeDump`, and Generate DocBlock Comment.
- `events` *(required)*: Subscribe to `file-saved` events to refresh the workspace CFC cache and explorer view.
- `project.write` *(optional)*: Reserved for future CFML refactoring and scaffolding actions.
- `process:clif` *(optional)*: Launch the external `clif` LSP server and DAP debugger when installed.

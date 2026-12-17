# OpenIDEA CFML Plugin (`cfmleditor.cfml`)

Standalone [OpenIDEA](https://openidea.sh) WebAssembly component plugin (`wasm32-wasip2`, OpenIDEA Plugin API `^1.22`, built against `v0.1.60`) converting the VS Code [`cfmleditor/cfmleditor`](https://github.com/cfmleditor/cfmleditor) extension for OpenIDEA, modeled after [`xirf/openidea-flutter`](https://github.com/xirf/openidea-flutter).

## Features

- **Languages (`cfml` & `cfs`)**: Registers `.cfml`, `.cfm`, `.cfc` (`cfml`) and `.cfs` (`cfs`) with comment rules, indentation, scratch templates, file icons, and optional [`clif`](https://github.com/cfmleditor/clif) LSP + DAP integration.
- **Syntax, Outline, Folding & Injections**:
  - Fast pure-Rust CFML & CFScript lexer (`SyntaxProvider`) supporting tag mode (`.cfm`, `.cfml`, tag `.cfc`) and script mode (`.cfs`, script `.cfc`, `<cfscript>`).
  - Structure view (`outline` + `document-symbols`) for components, interfaces, properties, implicit getters/setters, and functions.
  - Folding for `<cf...>` / HTML tag blocks, `{ ... }` script blocks, multi-line comments, and `#region` / `#endregion`.
  - Embedded language injections (`sql` inside `<cfquery>`, `javascript` inside `<script>`, `css` inside `<style>`).
- **Embedded CFDocs Knowledge Base**:
  - Bundles 972 CFDocs tags and functions converted from `cfmleditor/resources/schemas/en/`.
  - Engine filtering (`all`, `coldfusion`, `lucee`, `railo`, `openbd`).
- **Editor Intelligence**:
  - **Completion**: CFML tags, tag attributes & enum values, expression tags (`<cfset>`, `<cfif>`, `<cfreturn>`), global & member functions, scopes (`cgi.*`, `variables.*`, `arguments.*`, `local.*`, `this.*`, `super.*`), workspace CFC dotted paths & inherited typed CFC members (`extends` chain), and DocBlock `@` tags.
  - **Hover**: CFDocs tag/attribute/function documentation with clickable CFDocs & engine doc links, scopes, CGI variables, and user/inherited CFC functions & properties.
  - **Signature Help & Inlay Hints**: Active parameter highlighting plus inline parameter name hints and CFC dotted component path hints (resolving across `extends` chains).
  - **Navigation, Search & Indexing**: `DocumentIndexer`, `CFML Symbols` Search Everywhere category, and exact-span Go to Definition / Type Definition / Document Links for `extends`, `implements`, `new ...`, `createObject("component", ...)`, `<cfobject>`, `<cfinvoke>`, `cfinclude`, `cfmodule`, and inherited CFC method calls.
  - **Code Actions, Colors & Diagnostics**: Quick actions (`Generate DocBlock`, `Toggle CFML comment`, `Wrap selection in cfdump / writeDump`), CSS hex color swatches in `<style>` and `style="..."`, plus structural diagnostics for unclosed/mismatched/discouraged CFML tags.
- **Commands, Tool Window, Snippets, Templates & MCP Tools**:
  - Commands: `Open CFDocs`, `Open Engine Docs`, `Open Active Application File`, `Go to Matching Tag`, `Copy CFC Package Path`, `Insert cfdump / writeDump` (`Ctrl+Shift+D`), `Toggle CFML Comment`, `Generate DocBlock Comment`, `Refresh Workspace Component Cache`, `Generate Code Map`, `Show Code Map Statistics`.
  - **CFML Components** tool window (`cfml-explorer`) with click-to-jump to component/property/method definitions.
  - Snippets (`snippets/cfml.json`, `snippets/cfs.json`) and 5 file templates (`component.cfc`, `interface.cfc`, `template.cfm`, `script.cfs`, `Application.cfc`).
  - MCP tools: `cfml_lookup_docs`, `cfml_workspace_components`.

## Build, Test & Link in OpenIDEA

```sh
# Run unit & MockHost integration tests
cargo test --workspace

# Build wasm32-wasip2 component into plugins/cfml/dist/plugin.wasm
./scripts/build.sh

# Link locally for development in OpenIDEA
openidea-plugin link plugins/cfml
```

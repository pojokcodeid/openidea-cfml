# CFML (`cfmleditor.cfml`) for OpenIDEA

CFML & CFScript IDE support converted from [`cfmleditor/cfmleditor`](https://github.com/cfmleditor/cfmleditor) for [OpenIDEA](https://openidea.sh), modeled after [`xirf/openidea-flutter`](https://github.com/xirf/openidea-flutter).

## Features

- **Languages (`cfml` & `cfs`)**: Supports `.cfm`, `.cfml`, `.cfc` (`cfml`) and `.cfs` (`cfs`) with comment rules, indentation, scratch templates, file icons, and optional [`clif`](https://github.com/cfmleditor/clif) LSP/DAP integration.
- **Embedded CFDocs Catalog**: Bundles 972 CFML tags and built-in functions with engine filtering (`all`, `coldfusion`, `lucee`, `railo`, `openbd`).
- **Editor Intelligence**: Syntax highlighting, semantic tokens, structure outline, folding, SQL/JS/CSS embedded injections, context-aware completion (including inside `<cfset>`/`<cfif>`/`<cfreturn>`, `#...#`, DocBlocks, scopes, CGI, and workspace CFC inheritance chains), hover, signature help, parameter/component-path inlay hints, Go to Definition / Type Definition, code actions (Generate DocBlock, Toggle Comment, Wrap in `cfdump`/`writeDump`), color swatches, and tag diagnostics.
- **Navigation, Tool Window & MCP**: Cross-file `DocumentIndexer`, `CFML Symbols` Search Everywhere category, **CFML Components** tool window (`cfml-explorer`) with jump-to-symbol activation, snippets, file templates, and MCP tools (`cfml_lookup_docs`, `cfml_workspace_components`).
- **Linting**: [CFLint](https://cflint.github.io/) diagnostics on save — `ERROR` issues only, worded `detail (RULE)`, run from the CFLint JAR when available (~2 s) with a `box cflint` fallback (~10 s), honouring `// CFLINT-DISABLE`, `@cflint-ignore` DocBlocks and `.cflintrc` `excludes`. Plus *CFML: Run CFLint on Current File*.

## Capabilities & Why Each Is Requested

- `project.read` *(required)*: Index `.cfc`, `.cfm`, `.cfml`, and `.cfs` files inside the project for CFC resolution, Search Everywhere, and the CFML Components explorer.
- `editor.read` *(required)*: Read the active editor buffer for DocBlock generation, matching tag lookup, and comment/dump helpers.
- `editor.write` *(required)*: Apply edits for Toggle CFML Comment, Insert `cfdump` / `writeDump`, and Generate DocBlock Comment.
- `events` *(required)*: Subscribe to `file-saved` events to refresh the workspace CFC cache and explorer view, and to lint the saved file.
- `project.write` *(optional)*: Reserved for future CFML refactoring and scaffolding actions.
- `process:clif` *(optional)*: Launch the external `clif` LSP server and DAP debugger when installed.
- `process:box` *(optional)*: Run `box cfformat` for Reformat Code / format-on-save, and `box cflint` as the lint fallback.
- `process:java` *(optional)*: Run the CFLint JAR directly, linting a saved file in about 2 seconds instead of 10.
- `fs.read:~/.CommandBox` *(optional)*: Find the CFLint JAR CommandBox installed under `~/.CommandBox`; without it set *CFLint JAR path* in Settings → CFML → Linting, or lint through `box cflint`.

## Settings

| Page (Settings → CFML) | Keys |
| --- | --- |
| General & Engine | `engineName`, `webroot`, `indexComponents`, `enableDiagnostics`, `customTagPatterns`, `reportUnknownCfTags` |
| Editor & Completion | `suggestGlobalFunctions`, `suggestGlobalTags`, `tagAttributeQuoteType`, `tagIncludeAttributes`, `globalFunctionsFirstLetterUpper`, `parameterNameInlayHints`, `componentPathInlayHint`, `showImplicitFunctions`, `semanticHighlighting`, `cfformatEnabled`, `cfformatConfig` |
| Linting (CFLint) | `cflintEnabled`, `cflintJar` |

## Configuring CFLint (quick guide)

1. `box install commandbox-cflint` and install a real JDK (not the macOS `/usr/bin/java` stub).
2. **Settings → Plugins → CFML → Permissions**: tick **`process:java`** and **Choose executable…** your JDK's
   `java`; tick **`fs.read:~/.CommandBox`** (finds the JAR); keep **`process:box`** granted as the fallback.
3. Save a `.cfm`/`.cfc` file — `ERROR` issues become problems after a second (JAR) or ~10 s (`box cflint`).
4. Verify with **Tools → CFML: Run CFLint on Current File** (or editor right-click → CFML); the notification
   names the route used.

Steps 1–2 are optional: without them linting runs through `box cflint` and a notification explains the
slower route once per session. Suppress issues with `// CFLINT-DISABLE [RULE]` on the line above, an
`@cflint-ignore RULE` DocBlock on the function, or `excludes` in the nearest `.cflintrc`.


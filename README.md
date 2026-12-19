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
- **Formatter**: `box cfformat` integration with configurable settings file, Reformat Code and format-on-save — see [Setup Guide §5](#5-formatting-with-cfformat).

---

## Setup Guide

From a fresh checkout to a working formatter, in order.

### 1. Install the plugin

The plugin is not on the OpenIDEA marketplace yet, so it is built and installed from source.

**Requirements**

- Rust with the `wasm32-wasip2` target (`./scripts/build.sh` installs it automatically).
- OpenIDEA desktop (this guide uses the macOS app-data path; on Windows it is under `%APPDATA%\ai.l0ng.openidea`).

**Build**

```sh
cargo test --workspace   # unit + MockHost integration tests
./scripts/build.sh       # → plugins/cfml/dist/plugin.wasm
```

**Install or update the package**

The installed copy lives under OpenIDEA's app-data directory. The tiny file `active` names the current version directory — read it instead of hard-coding a name, because the host may suffix it (e.g. `0.1.0` or `0.1.0~18f23beb16734298-28573`):

```sh
P="$HOME/Library/Application Support/ai.l0ng.openidea/plugins/cfmleditor.cfml"
ACTIVE="$(cat "$P/active")"        # e.g. 0.1.0
D="$P/$ACTIVE"

cp plugins/cfml/dist/plugin.wasm "$D/dist/plugin.wasm"
cp plugins/cfml/plugin.toml      "$D/plugin.toml"
cp -R plugins/cfml/settings/.    "$D/settings/"
cp -R plugins/cfml/snippets/.    "$D/snippets/"
cp -R plugins/cfml/templates/.   "$D/templates/"
rm -f "$D/.package-hash"         # let the host re-hash (see below)
```

Restart OpenIDEA afterwards.

> **Always delete `.package-hash` after replacing files.** Contribution caches are keyed by the package hash, so a stale hash makes the host keep reading the old manifest — for example the `formatting` provider never appears in the formatter settings. The host rewrites the file on the next start.

For day-to-day development you can skip the copy entirely and use the plugin tool instead:

```sh
openidea-plugin link plugins/cfml
```

### 2. Grant permissions

The first install shows a consent dialog listing every permission — accept it.

Later, when a new optional capability is added (as with `process:box` for the formatter), grant it by hand:

1. **Settings → Plugins** and switch to the **Installed** tab (the *Marketplace* tab is shown first).
2. Click **CFML** in the list — the details pane opens on the right.
3. Scroll to the **Permissions** section and check **`process:box`**.
4. On the same row click **Choose executable…** and select your `box` binary, for example `/Users/you/Office/dataon_code/box`.

Step 4 is not optional: `box` is usually **not** on the application's own `PATH`, so the automatic resolution fails. The permission alone then stays unusable.

### 3. Snippets & Live Templates

CFML/CFScript snippets appear in the completion popup; the whole set can be browsed under **Settings → Editor → Live Templates**.

#### First install: import the template pack

The plugin's own snippet contributions are hit by the known issue below, so on a fresh install import the
bundled pack instead — it lands as regular live templates and needs no plugin contribution:

1. **File → Manage IDE Settings → Import Settings…**
2. Pick `cfml-template-v3.zip` (repository root — 32 CFML/CFScript templates: `component`, `function`,
   `cfquery`, `cfloop`, `foreach`, …).
3. The summary reads **Live templates: 32 imported** → click **Import**.
4. **Restart OpenIDEA.** Settings opens in a separate window by default, and the project window only
   learns about the import from that window afterwards; until it reloads the editor still offers the old
   list, which looks exactly like "the snippets are not there".

Check it in a `.cfc`/`.cfm`: type `cfq` and press **⌃Space** (`cfquery` is offered), or press **⌘J** to
browse every template. The same 32 are listed under **Settings → Editor → Live Templates**, group
**CFML**.

**Known issue** — [l0ng-ai/openidea#10917](https://github.com/l0ng-ai/openidea/issues/10917): snippets contributed by a plugin are not registered while Settings opens in a separate window. If no CFML snippets show up:

1. **Settings → Appearance & Behavior → Appearance** → turn **off** *Open Settings in a separate window* (Settings then opens as a dialog in the project window).
2. Close and reopen Settings — the snippets are registered on the next load.

Press **⌃Space** in a `.cfc`/`.cfm` to check; **⌘J** inserts a live template by name.

### 4. SQL highlighting

Nothing to configure: colours always come from the **active colour scheme** (no hardcoded values).

- Bare identifiers inside SQL — table names after `FROM`/`JOIN`/…, column names, aliases and `:bind`/`@bind`/`$bind` parameters — are coloured by the plugin instead of rendering white.
- Keywords, numbers, strings, comments and operators keep the colours of OpenIDEA's built-in SQL injection.
- Works in script mode (`queryExecute("SELECT …")` inside `.cfc`/`.cfs`, `#…#` slices) and for `<cfquery>` bodies alike.

### 5. Formatting with cfformat

The formatter shells out to [commandbox-cfformat](https://github.com/jcberquist/commandbox-cfformat) through CommandBox.

#### Prerequisites

```sh
box version                        # CommandBox 6.x must be installed
box install commandbox-cfformat    # the cfformat module
box help cfformat                  # lists: check, run, stats, tag-check, watch
```

Sanity check — this prints the formatted file to stdout:

```sh
box cfformat run path/to/Component.cfc
```

#### Enable it (four steps)

1. **Grant `process:box` and choose the `box` executable** — [Setup Guide §2](#2-grant-permissions).
2. **Settings → Editor → Code Style → Formatter** (the *Formatter* tab, not *General*) — set *CFML* and *CFScript* to `cfmleditor.cfml`. The **Plugin Formatters** section only appears once an enabled plugin contributes a formatter, so restart OpenIDEA first if it is missing.
3. **Run it**: *Reformat Code* from the **Code** menu (⌘⌥L), or Find Action (⌘⇧A) → “Reformat Code”.
4. **Optionally on every save**: **Settings → Tools → Actions on Save** → turn on **Reformat code** (the `editor.formatOnSave` setting, off by default).

#### Settings (Settings → CFML → Editor & Completion → *Formatting*)

| Setting | Default | Meaning |
| --- | --- | --- |
| **Format CFML with cfformat** (`cfformatEnabled`) | on | Master switch for the formatter. |
| **cfformat settings file** (`cfformatConfig`) | empty | Absolute path (or `~/…`) to a `.cfformat.json`. When empty, the nearest `.cfformat.json` walking **up from the formatted file's folder** is used; with none found, cfformat's own defaults apply. |

#### What actually happens

- The buffer is copied to a staging file inside the plugin's private directory, `box cfformat run <staging> [<config>]` runs **without** `--overwrite`, and the printed result comes back as a single text edit.
- **Files in the project are never written by the plugin** — no `._*` / `.DS_Store` litter is left behind, and undo stays one step.
- If `box` or the permission is missing, Reformat Code shows the reason as a hint at the caret instead of failing silently.

#### Limitations

- **~3 seconds per run** — that is CommandBox start-up time alone (`box version` takes as long); noticeable when format-on-save is on.
- **`.cfc` and `.cfm` only.** `.cfs` files are skipped: cfformat does not read bare CFScript outside a `component { }` wrapper (verified: it returns such files unchanged).
- **Whole files only** — Reformat Selection is ignored, because cfformat always formats an entire file.

### 6. Troubleshooting

| Symptom | Cause | Fix |
| --- | --- | --- |
| Hint: *“CFML formatting needs the process:box permission…”* | `process:box` was declined or never granted. | Settings → Plugins → CFML → Permissions → check `process:box` ([§2](#2-grant-permissions)). |
| Hint: *“box (CommandBox) was not found…”* | The executable is not on the app's `PATH`, or was never chosen. | Install CommandBox, then **Choose executable…** in the same permission row. |
| Hint: *“box cfformat: Unable to parse …”* | The file has a CFML syntax error cfformat cannot recover from. | Fix the file; the buffer is left untouched. |
| No CFML snippets in completion | [Issue #10917](https://github.com/l0ng-ai/openidea/issues/10917): Settings in a separate window skips plugin snippets. | Settings → Appearance & Behavior → Appearance → *Open Settings in a separate window* **off**, reopen Settings ([§3](#3-snippets--live-templates)). |
| No *Plugin Formatters* entry for CFML | The host still reads the old manifest. | Replace the files and delete `.package-hash` ([§1](#1-install-the-plugin)), then restart. |
| Reformat Code does nothing and shows nothing | `process:box` was declined, or `box` was never chosen — the host swallows it into “no formatter”. | Settings → Plugins → CFML → Permissions → check `process:box` **and** pick the executable ([§2](#2-grant-permissions)). |
| Colour of SQL identifiers is wrong | Another theme overrides the `--syn-*` variables. | Pick the theme under Settings → Appearance & Behavior → Appearance; the plugin reads its colours only. |

---

## Development: Build, Test & Link

```sh
# Run unit & MockHost integration tests
cargo test --workspace

# Lint (CI runs it with -D warnings)
cargo clippy --workspace --all-targets

# Build wasm32-wasip2 component into plugins/cfml/dist/plugin.wasm
./scripts/build.sh

# Link locally for development in OpenIDEA
openidea-plugin link plugins/cfml
```

Repository layout:

```
crates/cfml-core/    pure-Rust lexer, parser, features (no plugin host)
plugins/cfml/        the plugin: manifest, providers, settings schemas, snippets
plugins/cfml/src/format.rs   box cfformat integration (Setup Guide §5)
scripts/build.sh     wasm build entry point
```

CI (`.github/workflows/ci.yml`) runs `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and `./scripts/build.sh` on every push and pull request.

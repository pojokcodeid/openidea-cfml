# OpenIDEA CFML Plugin (`cfmleditor.cfml`)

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
  - Commands: `Open CFDocs`, `Open Engine Docs`, `Open Active Application File`, `Go to Matching Tag`, `Copy CFC Package Path`, `Insert cfdump / writeDump` (`Ctrl+Shift+D`), `Toggle CFML Comment`, `Generate DocBlock Comment`, `Refresh Workspace Component Cache`, `Generate Code Map`, `Show Code Map Statistics`, `Run CFLint on Current File`.
  - **CFML Components** tool window (`cfml-explorer`) with click-to-jump to component/property/method definitions.
  - Snippets (`snippets/cfml.json`, `snippets/cfs.json`) and 5 file templates (`component.cfc`, `interface.cfc`, `template.cfm`, `script.cfs`, `Application.cfc`).
  - MCP tools: `cfml_lookup_docs`, `cfml_workspace_components`.
- **Formatter**: `box cfformat` integration with configurable settings file, Reformat Code and format-on-save — see [Setup Guide §5](#5-formatting-with-cfformat).
- **Linter**: [CFLint](https://cflint.github.io/) diagnostics on save (`ERROR` only, JAR first for speed with a `box cflint` fallback), with `CFLINT-DISABLE` / `@cflint-ignore` / `.cflintrc` suppressions — see [Setup Guide §6](#6-linting-with-cflint).

---

## Setup Guide

From a fresh checkout to a working formatter, in order.

### 1. Install the plugin

The plugin is available on the [OpenIDEA marketplace](https://openidea.sh) as **CFML** (`cfmleditor.cfml`) — install it from **Settings → Plugins → Marketplace**. To build from source instead, follow the steps below.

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
cp -R plugins/cfml/languages/.   "$D/languages/"
rm -f "$D/languages/cfml.toml"   # superseded by languages/cfm.toml (unreferenced, but keep the folder honest)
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

1. **Settings → Plugins** and switch to the **Installed** tab (the _Marketplace_ tab is shown first).
2. Click **CFML** in the list — the details pane opens on the right.
3. Scroll to the **Permissions** section and check **`process:box`**.
4. On the same row click **Choose executable…** and select your `box` binary, for example `/Users/you/Office/dataon_code/box`.

Step 4 is not optional: `box` is usually **not** on the application's own `PATH`, so the automatic resolution fails. The permission alone then stays unusable.

Two further permissions are optional and belong to the linter ([§6](#6-linting-with-cflint)): **`process:java`** (run the CFLint JAR directly) and **`fs.read:~/.CommandBox`** (find that JAR). Without them CFLint still runs through `box cflint`, just about eight seconds slower per file, and says so once in a notification.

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

1. **Settings → Appearance & Behavior → Appearance** → turn **off** _Open Settings in a separate window_ (Settings then opens as a dialog in the project window).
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
2. **Settings → Editor → Code Style → Formatter** (the _Formatter_ tab, not _General_) — set _CFML_ and _CFScript_ to `cfmleditor.cfml`. The **Plugin Formatters** section only appears once an enabled plugin contributes a formatter, so restart OpenIDEA first if it is missing.
3. **Run it**: _Reformat Code_ from the **Code** menu (⌘⌥L), or Find Action (⌘⇧A) → “Reformat Code”.
4. **Optionally on every save**: **Settings → Tools → Actions on Save** → turn on **Reformat code** (the `editor.formatOnSave` setting, off by default).

#### Settings (Settings → CFML → Editor & Completion → _Formatting_)

| Setting                                           | Default | Meaning                                                                                                                                                                                           |
| ------------------------------------------------- | ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Format CFML with cfformat** (`cfformatEnabled`) | on      | Master switch for the formatter.                                                                                                                                                                  |
| **cfformat settings file** (`cfformatConfig`)     | empty   | Absolute path (or `~/…`) to a `.cfformat.json`. When empty, the nearest `.cfformat.json` walking **up from the formatted file's folder** is used; with none found, cfformat's own defaults apply. |

#### What actually happens

- The buffer is copied to a staging file inside the plugin's private directory, `box cfformat run <staging> [<config>]` runs **without** `--overwrite`, and the printed result comes back as a single text edit.
- **Files in the project are never written by the plugin** — no `._*` / `.DS_Store` litter is left behind, and undo stays one step.
- If `box` or the permission is missing, Reformat Code shows the reason as a hint at the caret instead of failing silently.

#### Limitations

- **~3 seconds per run** — that is CommandBox start-up time alone (`box version` takes as long); noticeable when format-on-save is on.
- **`.cfc` and `.cfm` only.** `.cfs` files are skipped: cfformat does not read bare CFScript outside a `component { }` wrapper (verified: it returns such files unchanged).
- **Whole files only** — Reformat Selection is ignored, because cfformat always formats an entire file.

### 6. Linting with CFLint

Saved CFML files are linted with [CFLint](https://cflint.github.io/): its `ERROR` issues become problems
(squiggles and the Problems view), worded `detail (RULE)` with the rule as the diagnostic code — the same
setup the plugin mirrors from its author's Neovim `nvim-lint` configuration.

#### Prerequisites

```sh
box install commandbox-cflint   # installs CFLint and its JAR under ~/.CommandBox
java -version                   # a real JDK (Temurin, OpenJDK, …)
```

The JDK matters only for the fast route: on macOS `/usr/bin/java` is a stub that prints _Unable to locate a
Java Runtime_ unless a JDK is installed where it looks, and CFLint then runs through `box cflint` instead.

#### Configure it (five steps)

1. **Grant `process:java` and pick a real JDK** — Settings → Plugins → CFML → Permissions → tick
   `process:java`, then **Choose executable…** on that row and select your JDK's `java`, for example
   `/Users/you/Office/dataon_code/jdk-21/Contents/Home/bin/java`. Do **not** pick `/usr/bin/java`: that is
   the macOS stub, and CFLint cannot run through it.
2. **Grant `fs.read:~/.CommandBox`** on the same page, so the plugin can find the JAR CommandBox installed
   (`~/.CommandBox/cfml/modules/commandbox-cflint/lib/CFLint-1.5.0-all/CFLint-1.5.0-all.jar`).
3. **Keep `process:box` granted and its executable chosen** — it is the fallback route and is shared with
   the formatter ([§2](#2-grant-permissions)).
4. **Open a `.cfm` or `.cfc` file and save** (⌘S). Squiggles and Problems view entries appear a couple of
   seconds later through the JAR, or about 10 s later through `box cflint`.
5. **Check the wiring** with _CFML: Run CFLint on Current File_ — **Tools** menu, editor right-click →
   **CFML** submenu, or Find Action (⌘⇧A). The notification names the route used:
   `… (CFLint JAR)` for the fast path, `… (box cflint)` when it had to degrade.

Steps 1–2 are optional: without them linting still works through `box cflint`, and one notification per
session explains the slower route and exactly which permission to grant. Skip them entirely if ~10 s per
file is acceptable.

#### Permissions (Settings → Plugins → CFML → Permissions)

| Permission              | Needed for                                                                                | Without it                                                     |
| ----------------------- | ----------------------------------------------------------------------------------------- | -------------------------------------------------------------- |
| `process:java`          | Running the CFLint JAR directly (**~2 s** a file).                                        | Falls back to `box cflint` (**~10 s** a file).                 |
| `fs.read:~/.CommandBox` | Finding the JAR CommandBox installed.                                                     | Set **CFLint JAR path** instead, or fall back to `box cflint`. |
| `process:box`           | The `box cflint` fallback (shared with the formatter, [§5](#5-formatting-with-cfformat)). | No linting at all.                                             |

The first two are optional — CFLint keeps working without them, and a notification explains the slower route
once per session.

#### Settings (Settings → CFML → Linting (CFLint))

| Setting                                     | Default | Meaning                                                                               |
| ------------------------------------------- | ------- | ------------------------------------------------------------------------------------- |
| **Lint CFML with CFLint** (`cflintEnabled`) | on      | Master switch; turning it off clears the published problems.                          |
| **CFLint JAR path** (`cflintJar`)           | empty   | Explicit path to `CFLint-…-all.jar`. Empty means "use the JAR under `~/.CommandBox`". |

#### What actually happens

- On every save of a `.cfm` or `.cfc` file: `java -jar <CFLint> -json -stdout -file <path>` first,
  else `box cflint pattern=<path relative to the project root> reportLevel=ERROR`.
- **`.cfml` and `.cfs` files are skipped** — CFLint 1.5.0 only reads `.cfm` and `.cfc` (a `.cfml` file comes
  back as _0 files scanned_, with or without `-extensions`), so there is nothing to publish for them.
- Only `ERROR` issues are published; CFLint's `WARNING` and `INFO` issues are dropped, and each problem is a
  one-character range at the reported line and column.
- The run happens inside a host task ("Linting CFML" in the status bar, 60 s budget), so a slow file cannot
  exhaust the plugin's CPU budget and disable it.
- Nothing is written to disk: CFLint reads the saved file and the plugin only publishes diagnostics.

#### Suppressions (identical to the Neovim config)

| How                                                            | Effect                                        |
| -------------------------------------------------------------- | --------------------------------------------- |
| `// CFLINT-DISABLE` on the line or the line above it           | hides every issue on that line                |
| `// CFLINT-DISABLE MISSING_VAR`                                | hides just that rule on that line             |
| `/** * @cflint-ignore MISSING_VAR */` in a function's DocBlock | hides the rule anywhere in that function body |
| `.cflintrc` → `{ "excludes": [ { "name": "MISSING_VAR" } ] }`  | hides the rule project-wide                   |

`.cflintrc` is read from the file's folder upward to the project root — CFLint itself only applies it to
folder scans, so the plugin applies the `excludes` list to single-file runs.

### 7. Troubleshooting

| Symptom                                                                       | Cause                                                                                                                                              | Fix                                                                                                                                                |
| ----------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- |
| Hint: _“CFML formatting needs the process:box permission…”_                   | `process:box` was declined or never granted.                                                                                                       | Settings → Plugins → CFML → Permissions → check `process:box` ([§2](#2-grant-permissions)).                                                        |
| Hint: _“box (CommandBox) was not found…”_                                     | The executable is not on the app's `PATH`, or was never chosen.                                                                                    | Install CommandBox, then **Choose executable…** in the same permission row.                                                                        |
| Hint: _“box cfformat: Unable to parse …”_                                     | The file has a CFML syntax error cfformat cannot recover from.                                                                                     | Fix the file; the buffer is left untouched.                                                                                                        |
| No CFML snippets in completion                                                | [Issue #10917](https://github.com/l0ng-ai/openidea/issues/10917): Settings in a separate window skips plugin snippets.                             | Settings → Appearance & Behavior → Appearance → _Open Settings in a separate window_ **off**, reopen Settings ([§3](#3-snippets--live-templates)). |
| No _Plugin Formatters_ entry for CFML                                         | The host still reads the old manifest.                                                                                                             | Replace the files and delete `.package-hash` ([§1](#1-install-the-plugin)), then restart.                                                          |
| Reformat Code does nothing and shows nothing                                  | `process:box` was declined, or `box` was never chosen — the host swallows it into “no formatter”.                                                  | Settings → Plugins → CFML → Permissions → check `process:box` **and** pick the executable ([§2](#2-grant-permissions)).                            |
| No CFLint problems, and a notification says linting runs through `box cflint` | `process:java` / `fs.read:~/.CommandBox` were not granted, or `java` is the macOS `/usr/bin/java` stub.                                            | Settings → Plugins → CFML → Permissions → check both and **Choose executable…** a real JDK ([§6](#6-linting-with-cflint)).                         |
| Notification: _“CFLint could not run: …”_                                     | Neither route could start: the JAR is missing and `box` is unavailable or ungranted.                                                               | `box install commandbox-cflint`, then grant `process:box` and pick the executable ([§2](#2-grant-permissions)).                                    |
| A problem you expect is not shown                                             | It is suppressed — a `CFLINT-DISABLE` comment, an `@cflint-ignore` DocBlock, an `excludes` entry in `.cflintrc`, or the issue is only a `WARNING`. | Remove the suppression, or run _CFML: Run CFLint on Current File_ to see the count ([§6](#6-linting-with-cflint)).                                 |
| Nothing is ever linted in a `.cfml` / `.cfs` file                             | CFLint 1.5.0 reads `.cfm` and `.cfc` only.                                                                                                         | Lint the same content in its `.cfm`/`.cfc` form ([§6](#6-linting-with-cflint)).                                                                    |
| _CFML: Run CFLint on Current File_ is greyed out                              | No `.cfm`/`.cfc` tab is focused, or the installed manifest is an older copy whose `when` gate never matches.                                       | Focus a CFML editor tab; if it stays grey, replace the plugin files and delete `.package-hash` ([§1](#1-install-the-plugin)), then restart.        |
| Colour of SQL identifiers is wrong                                            | Another theme overrides the `--syn-*` variables.                                                                                                   | Pick the theme under Settings → Appearance & Behavior → Appearance; the plugin reads its colours only.                                             |

---

## Tutorial Config

https://youtu.be/Eelx_BRKd9I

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

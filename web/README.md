# MatRust in the browser

The engine compiled to WebAssembly: a MATLAB console with text output and SVG
figures, for the website's "Try online". The page runs it in a Web Worker.

## Build

Needs the Rust target `wasm32-unknown-unknown` (`rustup target add wasm32-unknown-unknown`)
and Node for the smoke test.

```
bash web/build.sh      # release build -> web/pkg, prints raw and gzipped .wasm size
node web/smoke.mjs     # checks web/pkg in Node; exits nonzero on a miss
node --test web/worker.test.mjs  # client and worker integration (Node 22.23+)
node web/probe.mjs "x = 1:3" "plot(x)"   # runs snippets, prints a summary of each result
node web/bench.mjs     # median run time of a few kernels (optional pkg dir to compare builds)
```

`build.sh` installs `wasm-bindgen-cli` at the version pinned in `web/Cargo.toml`
if the one on PATH differs, and runs `wasm-opt -Oz` only when it is on PATH.
`web/pkg/` holds `matrust_web.js`, `matrust_web_bg.wasm`, `worker.js` and
TypeScript declarations. Serve these files together; `.wasm` as `application/wasm`.

`web/` is its own crate (`matrust-web`) with its own `Cargo.lock` and
`web/target`. It uses MatRust without default features, so MAT-file v7.3
(HDF5, a C library) is left out.

The default build omits the optional WebAssembly name section to reduce the
download. Use `MATRUST_WASM_DEBUG_NAMES=1 bash web/build.sh` to include Rust
function names when debugging browser stack traces.

## API

`matrust_web.js` (wasm-bindgen `--target web`):

```
init(): Promise<void>               // default export; loads the .wasm
new Session()                       // fresh engine
session.run(code: string): string   // JSON {"output", "error", "figures", "ms"}
session.runPreview(code: string): string  // same fields with bounded figure previews
session.reset(): void               // clear workspace, figures and state
session.workspace(): string         // JSON [{"name", "class", "size", "value"}]
session.workspacePage(query: string, start: number): string  // JSON {"start", "total", "matches", "items"}
version(): string                   // MatRust version
```

- `output`: the Command Window text of the run, in order, including `ans = ...`.
  When a statement fails, the output of the statements before it is kept.
- `error`: the error message, or `null`.
- `run()` returns `figures` as `[{"id", "svg"}]`, every open figure after the run (figures stay open
  across runs, as in MATLAB), as light-theme SVG, sorted by id.
- `ms`: run time in milliseconds.
- `workspace()`: rows sorted by name; `size` is `"3x3"`, `value` is the desktop
  Workspace VALUE text (a scalar, a short vector, or `"3x3 double"`).

### Figure previews

`runPreview()` executes the script and lists every open figure in ID order.
Apply each response to the previous previews from the same session.

| Row | Action |
| --- | --- |
| `{id, svg}` | Replace the preview with the supplied SVG. |
| `{id, unchanged: true}` | Keep the previous SVG for this ID. |
| `{id, skipped: true}` | Discard the previous SVG. The figure is still open. |

Remove previews for IDs missing from the response. Only eligible 2D plots can
report `unchanged`, so the same plot may send its SVG again. A full `run()`
clears preview history. Discard all previews on reset or worker replacement.
For eligible plots with numeric axes, the cache can hold up to 128 custom
tick labels totaling at most 8 KiB of UTF-8 per figure. Changing a label
invalidates that figure. Larger label sets still render on each run.

### Workspace pages

`workspacePage()` trims the query and matches a case-insensitive substring of
the variable name or class. A blank query includes every variable. `total`
counts the whole workspace and `matches` counts the filtered rows. `items`
contains the same rows in the same name order as `workspace()`. Only the
requested page is formatted.

Pass a nonnegative integer offset into the filtered results. The returned
`start` is the zero-based offset rounded down to a multiple of 50 and clamped
to the last page. No matches gives `start: 0` and `items: []`.

### Worker

`worker.js` (`new Worker(url, { type: "module" })`) answers
`{type: "run" | "reset" | "workspace" | "version", id, code?, wasm?, previewFigures?, page?, recycle?}`
with `{id, result}`. For runs and workspace requests, parse `result` as JSON.
By default both requests return full snapshots. Set `previewFigures: true`
on a run to call `runPreview()`, or include `page: {query, start}` on a
workspace request to call `workspacePage()`. If the loaded module lacks the
requested method, the worker returns the full snapshot. Check
`Array.isArray(JSON.parse(result))` to detect a full workspace and filter
and paginate it locally.

Clients that have downloaded the module can transfer its `ArrayBuffer` as `wasm`
on the first message. A compiled `WebAssembly.Module` can also be sent as
`wasm` by structured clone. Otherwise the worker loads the adjacent module
itself.

A `reset` normally returns `null`. Clients may pass `recycle: true` to receive
the compiled module when the worker has one and Wasm memory has reached
128 MiB. With no outstanding requests, the client can terminate the cleared
worker and pass that module to a fresh worker. This releases the previous
linear memory without another Wasm download. If cloning is unavailable, the
worker still clears the session and returns `null`.

A load failure adds `error` to the reply. Script errors stay inside the run
result and leave the session usable. To stop a running script, terminate the
worker. Start a fresh worker on the next run.

## Limits

- The engine's own per-run limits apply (steps, output size and lines, figures).
  The returned text is also capped at 1 MB with a note at the end.
- `runPreview()` skips empty SVGs, SVGs longer than 4,194,304 UTF-16 code
  units (JavaScript `String.length`), and figures after the first 16 in ID order.
- `workspacePage()` returns at most 50 rows.
- No file system: `save`, `load`, `fopen`, `readmatrix`, `writematrix`, `cd`,
  `dir`, `pwd`, `exist(name, 'file')`, `run`, figure export and the other file
  commands fail with "Files are not available in the browser version."
- One thread: kernels that use several cores on the desktop run serially.
- `clock`, `now` and `date` use the browser's local time; `cputime` counts
  wall time since its first use; `pause` waits by polling the clock.
- A Rust panic aborts the call; `worker.js` rethrows it, so the page's `worker.onerror` ends the worker and the next run starts a new one.

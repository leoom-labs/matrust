# MatRust website

Static Astro site for https://matrust.dev. Requires Node >=22.23.4 (Node 26 recommended).
The site uses self-hosted fonts and no runtime UI framework. Set
`PUBLIC_CF_BEACON_TOKEN` at build time to enable Cloudflare Web Analytics
outside the console. The console never includes the beacon.

```sh
npm ci
npm run dev
```

The production acceptance sequence is `npm run check && npm run build && npm test`.
Playwright is pinned to 1.63.0 (Chromium revision 1243): `npx playwright install chromium`
fetches that build if the default cache lacks it. The browser suite renders the six
static pages and six sample function pages (linspace, norm, containers.Map, annotation,
isequalwithequalnans, plot) at both viewport sizes and themes, with screenshots in
`test-results/screenshots/`; a cheap check reads every built function page (heading
present, no double-escaped text). Two workers bound concurrency. Tests use the built
site through `astro preview` on `SITE_TEST_PORT` or a free port; no real screen is
used. To run the same tests in Firefox or WebKit, install those browsers with
`npx playwright install firefox webkit` and run `SITE_TEST_BROWSER=firefox npm test`
or `SITE_TEST_BROWSER=webkit npm test`. The clipboard test captures the copied
URL in memory on browsers without clipboard permissions. `npm run proof` runs focused source checks without building the site.

npm scripts run Astro through `scripts/astro.mjs`, which turns Astro's telemetry off.
Astro 7 moves `astro preview` to the background when it detects an AI agent; pass
`--ignore-lock` to keep it in the foreground (the test server does).

## Engine integration

`npm run build` calls `scripts/copy-engine.mjs`. If `../web/pkg/` exists, its files
are copied into `public/engine/`; otherwise any engine files supplied there are kept.
The bundle must contain `worker.js`, `matrust_web.js`, and `matrust_web_bg.wasm`.
The console sends `{type,id,code?,wasm?,previewFigures?,page?,recycle?}` and receives `{id,result,error?}`.
The `run` and `workspace` results are JSON strings. Script errors appear inside
the run result and preserve the session. No browser filesystem is needed.

The first Run checks for the worker. A 404 or an HTML fallback selects the bundled
mock worker and displays **Preview engine: results are canned**. Other download
failures remain errors. The preview never evaluates code.

The worker loads its imports while the Wasm file downloads. A transfer
that makes no progress for 30 seconds times out and can be retried.
The page measures the Wasm download using `engine/size.json`, response headers or
the received bytes. It transfers that buffer to the worker with the initial
`version` request so a cold start needs only one Wasm download. The worker has
60 seconds to initialize and 10 seconds per script. Stop, a timeout or a worker
crash clears the session. The next Run starts a new worker. Reset before the
first run does not download the engine. After a session has grown to 128 MiB
of Wasm memory, Reset can retire the worker and reuse the compiled module on
the next Run. The new worker still loads its JavaScript files.

In the editor, Tab indents selected nonempty lines. Press Escape then Tab
to leave the editor. Chromium and WebKit can insert a large block in one
native edit. The editor checks the result against the expected plain text.
In Chromium, a large paste ending in a newline at the end of a script uses
one text block to keep Select All and Copy responsive. During IME composition,
draft recovery keeps the last committed text and selection.
Browsers that disallow native editing commands use a range replacement
that may lack an undo step.

The workspace requests 50 variables per page. With ten or more variables you
can filter by name or class. The console reuses unchanged plot previews and
defers loading distant thumbnails until you approach them.
[Worker options](../web/README.md#worker) describe the incremental figure
responses and the fallback for earlier bundles.

The Command Window opens on the last output page so the latest lines and
diagnostics are visible. Use the arrows or page selector to read earlier
output. With the Command Window focused, Ctrl+A (⌘A on Mac) selects the
displayed page. **Save output** downloads all returned pages and the diagnostic
as a text file. The engine returns at most 1 MiB of UTF-8 text plus a truncation
notice. The browser also limits the transcript to 1,048,576 UTF-16 code units
and preserves surrogate pairs at the cutoff. Saving cannot recover omitted text.

Share links use `#code=v1.<base64url UTF-8>` or `#code=v1z.<base64url deflate>`.
CompressionStream is used when present and smaller. Decode has a 64 KiB expansion
limit. The fragment stays in the browser. The separate opt-in issue report action
can include code and output in a GitHub URL. The console can keep one recovery
draft in the tab's session storage. An unchanged shared preview gives priority
to your local edits. Returning to an older cached page keeps its workspace
and makes a newer saved draft available through **Restore previous script**.
SVG results are rendered as blob-backed
images and downloaded as the original SVG. Code that produces figures should only be
shared with people who expect the generated SVG files.

## Reference generation

`src/lib/functions.ts` reads `../assets/help/functions.md` at build time. It splits at
literal level-two headings, takes the first nonblank line as the summary, extracts the
first browser-compatible `Example:` for **Try it** and escapes help text before
formatting inline code. Examples requiring local features show instructions
for the desktop. The summary appears
once in the page heading. Consecutive syntax forms and examples share a heading
and a code block. Indented listings retain their relative indentation. Source evidence and compatibility
limitations are retained. The help source contains 2,710 distinct headings. Dotted names such as
`containers.Map` keep their spelling in the URL. The full HTML list works without
JavaScript. The search field filters those same entries locally and shows 60 at a
time. Exact spelling ranks first, including capital letters. Press Enter in the search field to open the first match. A standalone JSON index is also generated for consumers.

## Release data and assets

`npm run refresh-release [tag]` refreshes the pinned fallback (default: the version in
`src/data/release.json`) from the public release
API and each archive's `.sha256` file. It validates the checksum filename and format.
Browser refresh tries `/releases/latest`, then `/releases?per_page=1`, and caches valid
complete release data for ten minutes. Live assets need a GitHub SHA-256 `digest`, or
an exact match to the bundled checksum. Incomplete releases retain the bundled
cards. Selecting a download or copying its checksum keeps those cards stable
until reload. Home page verification links specify the bundled version to
keep direct downloads paired with their checksums. The release check only requests GitHub's release API and self-hosted files.

The browser loads small WOFF2 subsets for common text and the bundled full fonts
on demand for additional characters in scripts and results. The full TrueType
files and the OFL licenses in `public/fonts/` are also the source for the subsets.
To regenerate them from this directory, run `uv run scripts/subset-fonts.py`.
The generated files are checked in so normal builds need only Node.

`scripts/render-social.mjs` uses bundled Inter and headless Chromium to reproduce the committed 1200×630 social
card (`node scripts/render-social.mjs`). No external images or SolidCraft assets are used. `node scripts/render-logo.mjs` extracts
the M outline directly from the bundled Inter SemiBold font for the logo and favicon.
The favicon and logo use MatRust's accent square and white M.

Hosting, DNS and copying the real engine bundle are handled by the orchestrator.

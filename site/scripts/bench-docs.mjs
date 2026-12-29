// node site/scripts/bench-docs.mjs BEFORE_DIST [AFTER_DIST] [ROUNDS] > docs-search.csv
// Use two saved static builds. All responses come from memory, including fonts.
// Chromium offline mode, interception and a disabled resolver keep this local.
// Interleave runs in one warmed browser. FCP includes Playwright delivery and
// scheduling. CDP ThreadTime measures renderer main-thread CPU, in milliseconds.
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { cpus, loadavg } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';
import { chromium } from 'playwright';

const [before, after = fileURLToPath(new URL('../dist/', import.meta.url)), n = '9'] = process.argv.slice(2);
const rounds = Number(n);
assert(before && Number.isSafeInteger(rounds) && rounds > 0,
  'Usage: node site/scripts/bench-docs.mjs BEFORE_DIST [AFTER_DIST] [ROUNDS]');
const origin = 'https://bench.invalid';
const queries = ['plot', 'table', 'Table', 'linspace', 'zeros', 'figure', 'Figure', 'readtable',
  'reshape', 'fft', 'containers.Map', 'matlab.io.text.DelimitedTextImportOptions'];
const repeats = 5;
const viewport = { width: 1440, height: 900 };

function loadBuild(label, dir) {
  const html = readFileSync(join(dir, 'docs/index.html'));
  const assets = new Map([['/docs/', { body: html, contentType: 'text/html; charset=utf-8' }]]);
  const types = { js: 'text/javascript', css: 'text/css', ttf: 'font/ttf', woff2: 'font/woff2' };
  for (const folder of ['_astro', 'fonts']) {
    for (const file of readdirSync(join(dir, folder))) {
      const contentType = types[file.split('.').pop()];
      if (contentType) assets.set('/' + folder + '/' + file, { body: readFileSync(join(dir, folder, file)), contentType });
    }
  }
  assets.set('/favicon.svg', { body: readFileSync(join(dir, 'favicon.svg')), contentType: 'image/svg+xml' });
  return { label, assets, bytes: html.length, gzip: gzipSync(html).length,
    initialRows: (html.toString().match(/<li data-name=/g) ?? []).length };
}

const builds = [loadBuild('before', before), loadBuild('after', after)];
const browser = await chromium.launch({ args: ['--host-resolver-rules=MAP * ~NOTFOUND'] });
const csv = [];
try {
  const context = await browser.newContext({ offline: true, serviceWorkers: 'block', viewport, colorScheme: 'light' });
  const errors = [];
  let current;
  await context.route('**/*', route => {
    const url = new URL(route.request().url());
    const asset = url.origin === origin && current.assets.get(url.pathname);
    if (asset) return route.fulfill(asset);
    errors.push('Unexpected request ' + url);
    return route.abort();
  });
  async function measure(build, round) {
    current = build;
    // A new page per load also avoids crossing a renderer process swap
    // between successive navigations when sampling the CDP CPU counters.
    const page = await context.newPage();
    page.on('pageerror', error => errors.push(error.message));
    const session = await context.newCDPSession(page);
    await session.send('Performance.enable', { timeDomain: 'threadTicks' });
    async function threadMs() {
      const { metrics } = await session.send('Performance.getMetrics');
      return metrics.find(m => m.name === 'ThreadTime').value * 1000;
    }
    const start = await threadMs();
    await page.goto(origin + '/docs/');
    await page.waitForFunction(() => performance.getEntriesByName('first-contentful-paint').length > 0);
    const ready = await page.evaluate(async () => {
      await document.fonts.ready;
      return { paint: performance.getEntriesByName('first-contentful-paint')[0].startTime,
        rows: document.querySelector('#functions-list').childElementCount,
        total: document.querySelector('#search-count').textContent };
    });
    const renderCpu = await threadMs() - start;
    assert.equal(ready.rows, 60);
    assert.match(ready.total, /Showing 60 of \d+ functions/);
    assert(renderCpu > 0);
    const queryStart = await threadMs();
    const result = await page.evaluate(({ queries, repeats }) => {
      const list = document.querySelector('#functions-list');
      const input = document.querySelector('#function-search');
      const ranks = [];
      const wall = [];
      // Replacing the entire query exercises one input event per exact name.
      // Include synchronous layout, exclude rank checks and browser paint.
      for (let i = 0; i < repeats; i++) {
        for (const query of queries) {
          const start = performance.now();
          input.value = query;
          input.dispatchEvent(new Event('input', { bubbles: true }));
          if (!list.offsetHeight) throw new Error('Empty result for ' + query);
          wall.push(performance.now() - start);
          if (i === 0) ranks.push([...list.children].findIndex(row => row.dataset.name === query) + 1);
        }
      }
      return { ranks, wall };
    }, { queries, repeats });
    const queryCpu = (await threadMs() - queryStart) / result.wall.length;
    // Measure both the first usable page and the full list. Deferring work
    // can improve the former even when the latter takes longer.
    const expansion = await page.evaluate(async () => {
      const button = document.querySelector('#function-all');
      if (!button) return null;
      const input = document.querySelector('#function-search');
      const list = document.querySelector('#functions-list');
      input.value = '';
      input.dispatchEvent(new Event('input', { bubbles: true }));
      const firstNew = list.childElementCount;
      const total = Number(document.querySelector('#search-count').textContent.match(/of (\d+)/)?.[1]);
      if (!(total > firstNew)) throw new Error('Missing expansion count');
      const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
      button.scrollIntoView();
      await frame();
      const start = performance.now();
      button.click();
      const link = list.children[firstNew]?.querySelector('a');
      if (!link?.offsetHeight || document.activeElement !== link) throw new Error('Missing focused result');
      const first = performance.now() - start;
      for (let i = 0; i < 120 && list.childElementCount < total; i++) await frame();
      if (list.childElementCount !== total || !list.lastElementChild.offsetHeight) {
        throw new Error('Incomplete expansion');
      }
      return { first, full: performance.now() - start };
    });
    await page.close();
    assert(queryCpu > 0);
    assert.deepEqual(errors, []);
    if (build.label === 'after') assert.deepEqual(result.ranks, queries.map(() => 1));
    result.wall.sort((a, b) => a - b);
    const mid = Math.floor(result.wall.length / 2);
    const median = (result.wall[mid] + result.wall[result.wall.length - 1 - mid]) / 2;
    return { build: build.label, round, html_bytes: build.bytes, html_gzip_bytes: build.gzip,
      initial_rows: build.initialRows, fcp_ms: ready.paint.toFixed(1), render_cpu_ms: renderCpu.toFixed(3),
      queries: result.wall.length, query_cpu_mean_ms: queryCpu.toFixed(3), query_wall_median_ms: median.toFixed(3),
      show_first_layout_ms: expansion?.first.toFixed(2) ?? '', show_full_layout_ms: expansion?.full.toFixed(2) ?? '',
      exact_first: result.ranks.filter(rank => rank === 1).length, distinct_queries: queries.length,
      plot_rank: result.ranks[0], table_rank: result.ranks[1], Table_rank: result.ranks[2],
      chromium: browser.version(), viewport: viewport.width + 'x' + viewport.height,
      cpu: cpus()[0].model.replaceAll(',', ' '), logical_cpus: cpus().length, load_1m: loadavg()[0].toFixed(2) };
  }

  for (let round = 0; round <= rounds; round++) {
    for (const build of round % 2 ? builds : [...builds].reverse()) {
      const sample = await measure(build, round);
      if (round) csv.push(sample); // Drop one warmup for each build.
    }
  }
  console.log(Object.keys(csv[0]).join(','));
  for (const row of csv) console.log(Object.values(row).join(','));
} finally {
  await browser.close();
}

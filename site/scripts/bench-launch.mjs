// node site/scripts/bench-launch.mjs BEFORE_DIST [AFTER_DIST] > launch.csv
// Measure first Run in fresh Chromium contexts with a real module worker and
// a gzip-compressed Wasm response. No live release or remote engine requests.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { loadavg } from 'node:os';
import { resolve, sep } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';

const [before, after = fileURLToPath(new URL('../dist/', import.meta.url))] = process.argv.slice(2);
assert(before, 'Pass the earlier static site directory');
const types = {html:'text/html; charset=utf-8', css:'text/css', js:'text/javascript', json:'application/json', woff2:'font/woff2'};
const builds = [before, after].map(folder => {
  const root = resolve(folder);
  const wasm = gzipSync(readFileSync(resolve(root, 'engine/matrust_web_bg.wasm')), { level: 3 });
  return { root, wasm };
});
const browser = await chromium.launch({args: ['--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1']});
async function measure({root, wasm}, latency) {
  const context = await browser.newContext({ serviceWorkers: 'block' });
  let transfers = 0;
  const server = createServer(async (request, response) => {
    const { pathname } = new URL(request.url, 'http://127.0.0.1');
    const path = resolve(root, '.' + (pathname === '/try/' ? '/try/index.html' : pathname));
    if (!path.startsWith(root + sep)) return response.writeHead(403).end();
    if (latency && pathname.startsWith('/engine/')) await delay(latency);
    if (pathname === '/engine/matrust_web_bg.wasm') {
      transfers++;
      return response.writeHead(200, {'Content-Type':'application/wasm', 'Content-Encoding':'gzip'}).end(wasm);
    }
    try {
      response.setHeader('Content-Type', types[path.split('.').pop()] || 'application/octet-stream');
      response.end(readFileSync(path));
    } catch {
      response.writeHead(404).end();
    }
  });
  try {
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    const origin = 'http://127.0.0.1:' + server.address().port;
    const page = await context.newPage();
    await page.goto(origin + '/try/');
    await page.locator('#editor').fill('disp(6*7)');
    const result = await page.evaluate(() => new Promise((resolve, reject) => {
      const output = document.querySelector('#command-output');
      const timeout = setTimeout(() => reject(new Error('First Run timed out')), 15000);
      const observer = new MutationObserver(() => {
        const text = output.textContent.trim();
        if (!text) return;
        observer.disconnect();
        clearTimeout(timeout);
        resolve({ms:performance.now() - start, text});
      });
      observer.observe(output, {childList:true, subtree:true, characterData:true});
      const start = performance.now();
      document.querySelector('#run').click();
    }));
    assert.equal(result.text, '42');
    assert.equal(transfers, 1);
    return result.ms.toFixed(1);
  } finally {
    server.close();
    await context.close();
  }
}
try {
  console.log('latency_ms,pair,build,run_to_output_ms,wasm_gzip_bytes,chromium,load_1m');
  for (const latency of [0, 60]) {
    for (let pair = 1; pair <= 10; pair++) {
      for (const index of pair % 2 ? [0,1] : [1,0]) {
        const ms = await measure(builds[index], latency);
        console.log([latency,pair,index ? 'after' : 'before',ms,builds[index].wasm.length,browser.version(),loadavg()[0]].join(','));
      }
    }
  }
} finally {
  await browser.close();
}

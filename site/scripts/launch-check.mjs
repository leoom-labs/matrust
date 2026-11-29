// Launch-kit checklist items 1 (browser part), 2 and 4 on the live site: engine version, /try/ output follows a changed input, demo video plays.
// node scripts/launch-check.mjs [base] [version]   (default https://matrust.dev 0.1.3)
import { chromium } from 'playwright';
import assert from 'node:assert/strict';

const base = process.argv[2] ?? 'https://matrust.dev';
const want = process.argv[3] ?? '0.1.3';
const browser = await chromium.launch();
const page = await browser.newPage();
const errors = [];
page.on('pageerror', error => errors.push(error.message));
await page.goto(base + '/try/');
for (const [n, sum] of [[10, '17'], [50, '328']]) {
  await page.locator('#editor').fill(`disp(sum(primes(${n})) * 1000 + ${n})`);
  await page.locator('#run').click();
  const expect = String(Number(sum) * 1000 + n);
  await page.waitForFunction(e => document.querySelector('#command-output').textContent.includes(e), expect, { timeout: 60000 });
}
// `version` prints a MATLAB-style string, so read the engine's own version from the deployed wasm.
const wasm = Buffer.from(await (await fetch(base + '/engine/matrust_web_bg.wasm')).arrayBuffer());
assert.ok(wasm.includes(`MatRust/${want}`), `deployed engine is not ${want}`);
assert.equal(await page.locator('#preview-banner').isVisible(), false, 'mock preview banner shown');
await page.goto(base + '/');
const t = await page.locator('video').first().evaluate(async v => {
  v.muted = true; await v.play(); await new Promise(r => setTimeout(r, 3000)); return v.currentTime;
});
assert.ok(t > 1, `demo video did not play (currentTime ${t})`);
assert.deepEqual(errors, []);
console.log(`launch check ok: ${base} try=${want} demo played ${t.toFixed(1)}s`);
await browser.close();

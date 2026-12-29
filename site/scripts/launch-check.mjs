// Launch-kit checklist items 1 (browser part), 2 and 4 on the live site: engine version, /try/ output follows a changed input, demo video plays.
// node scripts/launch-check.mjs [base] [version]   (default https://matrust.dev and the version in src/data/release.json)
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import release from '../src/data/release.json' with { type:'json' };

const base = process.argv[2] ?? 'https://matrust.dev';
const want = process.argv[3] ?? release.version.slice(1);
const browser = await chromium.launch();
const page = await browser.newPage();
const errors = [];
page.on('pageerror', error => errors.push(error.message));
// Observe the engine's version handshake without downloading Wasm again.
await page.addInitScript(() => {
  window.Worker = class extends Worker {
    postMessage(message, ...args) {
      if (message?.type === 'version') {
        this.addEventListener('message', ({ data }) => {
          if (data.id === message.id) window.engineVersion = data.result;
        }, { once: true });
      }
      super.postMessage(message, ...args);
    }
  };
});
await page.goto(base + '/try/');
for (const [n, sum] of [[10, '17'], [50, '328']]) {
  await page.locator('#editor').fill(`disp(sum(primes(${n})) * 1000 + ${n})`);
  await page.locator('#run').click();
  const expect = String(Number(sum) * 1000 + n);
  await page.waitForFunction(e => document.querySelector('#command-output').textContent.includes(e), expect, { timeout: 60000 });
}
assert.equal(await page.evaluate(() => window.engineVersion), want, 'unexpected worker version');
assert.equal(await page.locator('#preview-banner').isVisible(), false, 'mock preview banner shown');
await page.goto(base + '/');
const t = await page.locator('video').first().evaluate(async v => {
  v.muted = true; await v.play(); await new Promise(r => setTimeout(r, 3000)); return v.currentTime;
});
assert.ok(t > 1, `demo video did not play (currentTime ${t})`);
assert.deepEqual(errors, []);
console.log(`launch check ok: ${base} try=${want} demo played ${t.toFixed(1)}s`);
await browser.close();

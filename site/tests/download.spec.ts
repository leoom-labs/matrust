import { expect, test } from 'playwright/test';
import release from '../src/data/release.json' with { type: 'json' };

const api = 'https://api.github.com/repos/leoom-labs/matrust/releases';
const cacheKey = 'matrust-release-v1';
function metadata(tag: string) {
  return {
    tag_name: tag,
    assets: release.assets.map((asset, i) => ({
      name: asset.name.replace(release.version.slice(1), tag.slice(1)),
      browser_download_url: asset.url.replaceAll(release.version.slice(1), tag.slice(1)),
      size: asset.size,
      digest: 'sha256:' + String(i + 1).repeat(64),
    })),
  };
}

test.beforeEach(async ({ page }) => {
  await page.route('https://**', route => route.abort());
});

test('a saved verification link requests only its exact tag and keeps the current release cache', async ({ page }) => {
  const requested = metadata('v0.0.1');
  const current = metadata('v99.0.0');
  await page.addInitScript(({ key, saved }) => {
    localStorage.setItem(key, JSON.stringify({ timestamp: Date.now(), release: saved }));
  }, { key: cacheKey, saved: current });
  const calls: string[] = [];
  await page.route('https://api.github.com/**', route => {
    calls.push(route.request().url());
    return route.fulfill({ json: requested });
  });
  await page.goto('/download/?version=' + requested.tag_name);
  await expect(page.locator('#release-tag')).toHaveText(requested.tag_name);
  expect(calls).toEqual([api + '/tags/' + requested.tag_name]);
  for (const [i, { os }] of release.assets.entries()) {
    const card = page.locator('[data-os="' + os + '"]');
    const file = requested.assets[i];
    await expect(card.locator('[data-asset-download]')).toHaveAttribute('href', file.browser_download_url);
    await expect(card.locator('[data-size]')).toContainText((file.size / 1048576).toFixed(1) + ' MiB');
    await expect(card.locator('[data-sha256]')).toHaveText(file.digest.slice(7));
    await expect(page.locator('[data-verify="' + os + '"]')).toContainText(file.name);
  }
  expect(await page.evaluate(key => localStorage.getItem(key), cacheKey)).toContain(current.tag_name);
});

test('an unavailable verification link never presents a different checksum', async ({ page }) => {
  await page.route('https://api.github.com/**', route => route.fulfill({ json: metadata('v99.0.0') }));
  await page.goto('/download/?version=v0.0.1');
  await expect(page.locator('#release-status')).toContainText('unavailable for v0.0.1');
  await expect(page.locator('[data-sha256]:visible')).toHaveCount(0);
  await page.locator('#verify-bundled').click();
  await expect(page.locator('[data-sha256]:visible')).toHaveCount(3);
  await expect(page.locator('#release-tag')).toHaveText(release.version);
});

test('an older cache and API response cannot displace a newer bundled release', async ({ page }) => {
  const stale = metadata('v0.0.1');
  await page.addInitScript(({ key, saved }) => {
    localStorage.setItem(key, JSON.stringify({ timestamp: Date.now(), release: saved }));
  }, { key: cacheKey, saved: stale });
  const calls: string[] = [];
  await page.route('https://api.github.com/**', route => {
    calls.push(route.request().url());
    return route.fulfill({ json: calls.length === 1 ? stale : [stale] });
  });
  await page.goto('/download/');
  await expect.poll(() => calls.length).toBe(2);
  await expect(page.locator('#release-tag')).toHaveText(release.version);
  await expect(page.locator('[data-os="windows"] [data-sha256]')).toHaveText(release.assets[0].sha256);
});

test('a conflicting live checksum for the bundled archive is rejected', async ({ page }) => {
  const conflict = metadata(release.version);
  const calls: string[] = [];
  await page.route('https://api.github.com/**', route => {
    calls.push(route.request().url());
    return route.fulfill({ json: calls.length === 1 ? conflict : [] });
  });
  await page.goto('/download/');
  await expect.poll(() => calls.length).toBe(2);
  await expect(page.locator('[data-os="linux"] [data-sha256]')).toHaveText(release.assets[2].sha256);
  expect(await page.evaluate(key => localStorage.getItem(key), cacheKey)).toBeNull();
});

test('keyboard copy selects the complete matching checksum when the clipboard is denied', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', { value: {
      writeText: async () => { throw new Error('Clipboard disabled'); },
    } });
  });
  await page.goto('/download/?version=' + release.version);
  const button = page.locator('[data-os="linux"] .copy-checksum');
  await button.press('Enter');
  await expect(page.locator('#toast')).toContainText('selected');
  expect(await page.evaluate(() => window.getSelection()?.toString())).toBe(release.assets[2].sha256);
  await page.keyboard.press('Tab');
  await expect(button).toBeFocused();
});

test('an invalid release query makes no requests and offers the bundled release', async ({ page }) => {
  const requests: string[] = [];
  await page.route('https://api.github.com/**', route => {
    requests.push(route.request().url());
    return route.abort();
  });
  await page.goto('/download/?version=v1.0.0%2Fanything');
  await expect(page.locator('#release-status')).toContainText('Invalid release version');
  await expect(page.locator('#verify-bundled')).toBeVisible();
  await expect(page.locator('[data-sha256]:visible')).toHaveCount(0);
  expect(requests).toEqual([]);
});

test('the static download page identifies the only version available without scripts', async ({ browser }) => {
  const page = await browser.newPage({ javaScriptEnabled: false });
  await page.route('https://**', route => route.abort());
  await page.goto('/download/?version=v0.0.1');
  const notice = page.locator('noscript p');
  await expect(notice).toBeVisible();
  await expect(notice).toContainText('checksums apply only to ' + release.version);
  await expect(page.locator('[data-sha256]:visible')).toHaveCount(3);
  await expect(page.locator('[data-size]').first()).toContainText('MiB');
  await page.close();
});

test('an older verification link hides bundled checksums before the download module loads', async ({ page }) => {
  await page.route('**/_astro/download*.js', route => route.abort());
  await page.goto('/download/?version=v0.0.1');
  await expect(page.locator('[data-sha256]:visible')).toHaveCount(0);
  await expect(page.locator('#verify-bundled')).toBeVisible();
  await page.locator('#verify-bundled').click();
  await expect(page.locator('[data-sha256]:visible')).toHaveCount(3);
});

test('conflicting version parameters cannot show checksums for the first version', async ({ page }) => {
  await page.goto('/download/?version=' + release.version + '&version=v0.0.1');
  await expect(page.locator('#release-status')).toContainText('Invalid release version');
  await expect(page.locator('[data-sha256]:visible')).toHaveCount(0);
});

test.describe('concurrent release refreshes', () => {
  test.use({ locale: 'tr-TR' });
  for (const [slow, otherTab, newer] of [
    ['v9.0.0-rc.2', 'v9.0.0-rc.10', 'v9.0.0-rc.10'],
    ['v9.0.0-rc10', 'v9.0.0-rc2', 'v9.0.0-rc2'],
    ['v9.0.0-Z', 'v9.0.0-a', 'v9.0.0-a'],
    ['v9.0.0-rc.1', 'v9.0.0', 'v9.0.0'],
    ['v9.0.0-rc.3', 'v9.0.0-rc', 'v9.0.0-rc.3'],
  ]) {
    test('keeps the newer of ' + slow + ' and ' + otherTab + ' cached by another tab', async ({ page }) => {
      await page.route(api + '/latest', async route => {
        await page.evaluate(({ key, saved }) => {
          localStorage.setItem(key, JSON.stringify({ timestamp: Date.now(), release: saved }));
        }, { key: cacheKey, saved: metadata(otherTab) });
        await route.fulfill({ json: metadata(slow) });
      });
      await page.goto('/download/');
      await expect(page.locator('#release-tag')).toHaveText(newer);
      const cached = await page.evaluate(key => JSON.parse(localStorage.getItem(key)!), cacheKey);
      expect(cached.release.tag_name).toBe(newer);
      await expect(page.locator('[data-verify="linux"]')).toContainText(metadata(newer).assets[2].name);
    });
  }
});

test('a matching fresh cache can verify its exact release offline', async ({ page }) => {
  const saved = metadata('v9.0.0-rc.3');
  await page.addInitScript(({ key, saved }) => {
    localStorage.setItem(key, JSON.stringify({ timestamp: Date.now(), release: saved }));
  }, { key: cacheKey, saved });
  await page.goto('/download/?version=' + saved.tag_name);
  await expect(page.locator('#release-tag')).toHaveText(saved.tag_name);
  await expect(page.locator('[data-os="linux"] [data-sha256]')).toHaveText(saved.assets[2].digest.slice(7));
});

test('an expired cache cannot verify a saved tag when the connection fails', async ({ page }) => {
  const saved = metadata('v9.0.0-rc.3');
  await page.addInitScript(({ key, saved }) => {
    localStorage.setItem(key, JSON.stringify({ timestamp: Date.now() - 600_001, release: saved }));
  }, { key: cacheKey, saved });
  await page.goto('/download/?version=' + saved.tag_name);
  await expect(page.locator('#release-status')).toContainText('unavailable');
  await expect(page.locator('[data-sha256]:visible')).toHaveCount(0);
});

test('a delayed clipboard denial cannot select a previously requested checksum', async ({ page }) => {
  await page.addInitScript(() => {
    let pending = true;
    Object.defineProperty(navigator, 'clipboard', { value: {
      writeText: async () => {
        if (!pending) return;
        pending = false;
        await new Promise((_, reject) => window.addEventListener('deny-first-copy', () => reject(), { once: true }));
      },
    } });
  });
  await page.goto('/download/?version=' + release.version);
  await page.locator('[data-os="windows"] .copy-checksum').press('Enter');
  await page.locator('[data-os="linux"] .copy-checksum').press('Enter');
  await expect(page.locator('#toast')).toContainText('copied');
  await page.evaluate(() => {
    (document.activeElement as HTMLElement).blur();
    window.dispatchEvent(new Event('deny-first-copy'));
  });
  expect(await page.evaluate(() => window.getSelection()?.toString())).toBe('');
  await expect(page.locator('#toast')).toContainText('copied');
});

test('a draft or ambiguous archive list cannot displace the bundled release', async ({ page }) => {
  const draft = { ...metadata('v9.0.0'), draft: true };
  const ambiguous = metadata('v9.0.1');
  ambiguous.assets.push({ ...ambiguous.assets[0], digest: 'sha256:' + 'b'.repeat(64) });
  await page.route(api + '/latest', route => route.fulfill({ json: draft }));
  await page.route(api + '?per_page=5', route => route.fulfill({ json: [ambiguous] }));
  const response = page.waitForResponse(api + '?per_page=5');
  await page.goto('/download/');
  await (await response).finished();
  await expect(page.locator('#release-tag')).toHaveText(release.version);
});

test('Space pins a checksum before the button activates on keyup', async ({ page }) => {
  const newer = metadata('v9.1.0');
  let finish!: () => void;
  const waiting = new Promise<void>(resolve => { finish = resolve; });
  await page.route(api + '/latest', async route => {
    await waiting;
    await route.fulfill({ json: newer });
  });
  await page.addInitScript(() => {
    let value = '';
    Object.defineProperty(navigator, 'clipboard', { value: {
      writeText: async (text: string) => { value = text; },
      readText: async () => value,
    } });
  });
  await page.goto('/download/');
  await page.locator('[data-os="windows"] .copy-checksum').focus();
  await page.keyboard.down('Space');
  finish();
  await expect.poll(() => page.evaluate(key => localStorage.getItem(key), cacheKey)).toContain(newer.tag_name);
  await page.keyboard.up('Space');
  await expect(page.locator('#toast')).toContainText('copied');
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(release.assets[0].sha256);
  await expect(page.locator('#release-tag')).toHaveText(release.version);
});

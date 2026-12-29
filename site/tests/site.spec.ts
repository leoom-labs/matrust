import { test, expect } from 'playwright/test';
import AxeBuilder from '@axe-core/playwright';
import { readFileSync, mkdirSync } from 'node:fs';
import { detectPlatform } from '../src/lib/platform';
const bundled = JSON.parse(readFileSync(new URL('../src/data/release.json', import.meta.url), 'utf8'));
const ver = bundled.version.slice(1); // bundled release, e.g. 0.1.1
const help = readFileSync(new URL('../../assets/help/functions.md', import.meta.url), 'utf8');
const functions = [...new Set([...help.matchAll(/^## ([^\r\n]+)\r?$/gm)].map(match => match[1].trim()))];
// Rendered in every theme and viewport: plain, duplicate, dotted, apostrophe, longest and plotting help.
const sampleFunctions = ['linspace', 'norm', 'containers.Map', 'annotation', 'isequalwithequalnans', 'plot'];
const routes = ['/', '/download/', '/try/', '/docs/', '/privacy/', '/404.html', '/course/', '/course/101-first-commands/', ...sampleFunctions.map(name => `/docs/functions/${name}/`)];
const viewports = [{ name:'desktop', width:1440, height:900 }, { name:'mobile', width:390, height:844 }];
mkdirSync(new URL('../test-results/screenshots/', import.meta.url), { recursive:true });
for (const colorScheme of ['light','dark'] as const) {
  for (const viewport of viewports) {
    test.describe(`${colorScheme} ${viewport.name}`, () => {
      test.use({ colorScheme, viewport: { width:viewport.width, height:viewport.height } });
      for (const path of routes) {
        test(`renders ${path} without overflow or serious accessibility issues`, async ({ page }) => {
          await page.route('https://api.github.com/**', route => route.abort());
          await page.goto(path);
          await page.evaluate(() => document.fonts.ready);
          await expect(page.locator('h1')).toBeVisible();
          expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
          const results = await new AxeBuilder({ page }).analyze();
          expect(results.violations.filter(issue => issue.impact === 'serious' || issue.impact === 'critical')).toEqual([]);
          const slug = path === '/' ? 'home' : path.replace(/[^a-zA-Z0-9-]/g,'_');
          await page.screenshot({ path: `test-results/screenshots/${slug}-${colorScheme}-${viewport.name}.png`, fullPage: true });
        });
      }
    });
  }
}
test('the console loads compact fonts first and still renders other scripts', async ({ page }) => {
  const files: string[] = [];
  page.on('response', response => {
    const path = new URL(response.url()).pathname;
    if (response.ok() && path.startsWith('/fonts/')) files.push(path);
  });
  await page.goto('/try/');
  await page.evaluate(() => document.fonts.ready);
  expect(files.sort()).toEqual([
    '/fonts/Inter-Regular.woff2',
    '/fonts/Inter-SemiBold.woff2',
    '/fonts/JetBrainsMono-Regular.woff2',
  ]);
  const editor = page.locator('#editor');
  await editor.fill('% Пример скрипта');
  await expect.poll(() => files.includes('/fonts/JetBrainsMono-Regular.ttf')).toBe(true);
  await page.evaluate(() => document.fonts.ready);
  await expect(editor).toHaveValue('% Пример скрипта');
  expect(await page.evaluate(() => [...document.fonts].some(face => face.status === 'error'))).toBe(false);
});

test('every function page is built with a heading and no double-escaped text', () => {
  expect(functions.length).toBeGreaterThan(750);
  for (const name of [...sampleFunctions, ...functions]) {
    const html = readFileSync(new URL(`../dist/docs/functions/${name}/index.html`, import.meta.url), 'utf8');
    expect(html, name).toMatch(/<h1[\s>]/);
    expect(html, name).not.toMatch(/&amp;(#\d+|[a-z]+);/);
  }
});
test('header shows Download once, as the primary button', async ({ page }) => {
  await page.setViewportSize({ width:1440, height:900 });
  await page.goto('/');
  await expect(page.locator('.header-nav a', { hasText:'Download' })).toHaveCount(0);
  await expect(page.locator('.header-download')).toBeVisible();
  expect(await page.locator('.brand').evaluate(el => el.getBoundingClientRect().height)).toBeGreaterThanOrEqual(44);
});
for (const width of [1440, 900]) test(`download buttons line up across platform cards at ${width} px`, async ({ page }) => {
  await page.setViewportSize({ width, height:900 });
  await page.route('https://api.github.com/**', route => route.abort());
  await page.goto('/download/');
  await expect(page.locator('.release-card.recommended [data-recommended]')).toBeVisible();
  for (const selector of ['.release-card h2', '[data-asset-download]']) {
    const tops = await page.locator(selector).evaluateAll(items => items.map(item => Math.round(item.getBoundingClientRect().top)));
    expect(tops).toHaveLength(3);
    expect(new Set(tops).size, selector).toBe(1);
  }
});
test('bundled release renders all assets with API blocked', async ({ page }) => {
  await page.route('https://api.github.com/**', route => route.abort());
  await page.goto('/download/');
  await expect(page.locator('.release-card')).toHaveCount(3);
  for (const os of ['windows','macos','linux']) {
    await expect(page.locator(`[data-os="${os}"] [data-sha256]`)).toHaveText(/^[a-f0-9]{64}$/);
    await expect(page.locator(`[data-os="${os}"] [data-asset-download]`)).toHaveAttribute('href', new RegExp(`v${ver}/MatRust-${ver}-${os}`));
  }
});
const agents = [
 ['windows','Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/130.0.0.0 Safari/537.36'],
 ['macos','Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0) AppleWebKit/537.36 Chrome/130.0.0.0 Safari/537.36'],
 ['linux','Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/130.0.0.0 Safari/537.36'],
];
for (const [os,userAgent] of agents) test(`detects ${os} download`, async ({ browser }) => {
  expect(detectPlatform(userAgent)).toBe(os);
  const context = await browser.newContext({ userAgent });
  // Use the supplied UA rather than the host's client hints.
  await context.addInitScript(() => { Object.defineProperty(navigator, 'userAgentData', { value: undefined }); });
  const page = await context.newPage();
  await page.route('https://api.github.com/**', route => route.abort());
  await page.goto('/download/');
  await expect(page.locator('.release-card').first()).toHaveAttribute('data-os',os);
  await expect(page.locator('.recommended')).toHaveAttribute('data-os',os);
  await page.goto('/');
  await expect(page.locator('[data-os-download]').first()).toHaveAttribute('href',new RegExp(`-${os}-`));
  await context.close();
});
test.describe('console with mock transport', () => {
  test.beforeEach(async ({ page }) => {
    await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'Not found' }));
  });
  test('narrow editor keeps all actions in one row below the example picker', async ({ page }) => {
    await page.goto('/try/');
    await page.evaluate(() => document.fonts.ready);
    for (const width of [320, 390, 900]) {
      await page.setViewportSize({ width, height:844 });
      const picker = await page.locator('#example-picker').boundingBox();
      const boxes = await page.locator('.editor-toolbar button').evaluateAll(buttons =>
        buttons.map(button => button.getBoundingClientRect().toJSON()));
      expect(boxes).toHaveLength(4);
      expect(new Set(boxes.map(box => box.y)).size).toBe(1);
      expect(boxes[0].y).toBeGreaterThan(picker!.y + picker!.height);
      expect(boxes[3].right).toBeLessThanOrEqual(picker!.x + picker!.width + 1);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    }
  });
  test('only the explicit GitHub action includes script and output', async ({ page, context }) => {
    const forms: URL[] = [];
    await context.route('https://github.com/**', route => {
      if (route.request().isNavigationRequest()) forms.push(new URL(route.request().url()));
      return route.fulfill({ contentType:'text/html', body:'Local issue form' });
    });
    await page.goto('/try/?private=example');
    await page.locator('#run').click();
    await expect(page.locator('#command-output')).toContainText('55');
    await page.locator('.report-options summary').click();
    await page.getByRole('link', { name:'Open a blank report' }).click();
    await expect.poll(() => forms.length).toBe(1);
    expect(forms[0].searchParams.has('script')).toBe(false);
    expect(forms[0].searchParams.has('got')).toBe(false);
    await page.getByRole('button', { name:'Send script and output to GitHub' }).click();
    await expect.poll(() => forms.length).toBe(2);
    const script = new URL(forms[1].searchParams.get('script')!);
    expect(script.hash).toMatch(/^#code=v1z?\./);
    expect(script.search).toBe('');
    expect(forms[1].searchParams.get('got')).toContain('55');
  });
  test('loads lazily, runs, shows a figure and workspace', async ({ page }) => {
    let engineRequests = 0;
    page.on('request', request => { if (request.url().includes('/engine/')) engineRequests++; });
    await page.goto('/try/');
    await expect(page.locator('#editor')).toHaveValue(/x = 1:5/);
    expect(engineRequests).toBe(0);
    await page.getByRole('button', { name:'Run', exact:true }).click();
    await expect(page.locator('#preview-banner')).toHaveText('Preview engine: results are canned');
    await expect(page.locator('#command-output')).toContainText('55');
    await expect(page.locator('.figure-card')).toHaveCount(1);
    await expect(page.locator('#workspace')).toContainText('double');
    await expect(page.getByRole('link', { name:'Download SVG for figure 1' })).toBeVisible();
    const output = page.getByRole('log', { name:'Command Window' });
    const workspace = page.getByRole('region', { name:'Workspace' });
    await output.focus();
    await expect(output).toBeFocused();
    await workspace.focus();
    await expect(workspace).toBeFocused();
    await page.getByRole('button', { name:'Enlarge figure 1' }).click();
    await expect(page.getByRole('dialog')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.locator('#figure-dialog')).not.toBeVisible();
  });
  test('shares Unicode code and restores it on reload', async ({ page, context, browserName }) => {
    if (browserName === 'chromium') await context.grantPermissions(['clipboard-read','clipboard-write']);
    else await interceptClipboard(page);
    await page.goto('/try/');
    const code = "label = 'שלום π';\ndisp(label)";
    await page.locator('#editor').fill(code);
    await page.getByRole('button', { name:'Share', exact:true }).click();
    await expect(page).toHaveURL(/#code=v1z?\./);
    await expect(page.locator('#toast')).toHaveText('Link copied');
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(page.url());
    await page.reload();
    await expect(page.locator('#editor')).toHaveValue(code);
    await expect(page.locator('#command-output')).toContainText('55');
  });
  test('keyboard run, Tab indentation, Stop and recovery', async ({ page }) => {
    // Keep the second request pending until Stop terminates this worker.
    // A fixed delay races the click on slow or heavily loaded runners.
    await page.unroute('**/engine/worker.js');
    await page.route('**/engine/worker.js', route => route.fulfill({
      contentType:'text/javascript', body: `
        self.onmessage = ({data}) => {
          if (data.code === 'hold') return;
          const output = data.code === 'disp(3)' ? 'Recovered' : '55';
          const result = data.type === 'workspace' ? [] : {output,error:null,figures:[],ms:1};
          self.postMessage({id:data.id,result:JSON.stringify(result)});
        };`
    }));
    await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({
      contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0])
    }));
    await page.goto('/try/');
    await page.locator('#editor').fill('disp(2)');
    await page.locator('#editor').press('Control+Enter');
    await expect(page.locator('#command-output')).toContainText('55');
    await expect(page.locator('#run')).toBeEnabled();
    await page.locator('#editor').focus();
    await page.keyboard.press('Home');
    await page.keyboard.press('Tab');
    await expect(page.locator('#editor')).toHaveValue('    disp(2)');
    await page.locator('#editor').fill('hold');
    await page.getByRole('button', { name:'Run', exact:true }).click();
    await page.getByRole('button', { name:'Stop', exact:true }).click();
    await expect(page.locator('#command-output')).toContainText('Execution stopped');
    await expect(page.locator('#workspace')).toContainText('Workspace is empty');
    await page.locator('#editor').fill('disp(3)');
    await page.getByRole('button', { name:'Run', exact:true }).click();
    await expect(page.locator('#command-output')).toContainText('Recovered');
  });
  test('Esc then Tab moves focus out of the editor', async ({ page }) => {
    await page.goto('/try/');
    const editor = page.locator('#editor');
    await expect(page.locator('#editor-keys')).toContainText('Esc then Tab leaves the editor');
    await editor.fill('x = 1;');
    await editor.press('Tab');
    await expect(editor).toBeFocused();
    await expect(editor).toHaveValue('x = 1;    ');
    await editor.press('Escape');
    await page.keyboard.press('Tab');
    await expect(editor).not.toBeFocused();
    await expect(editor).toHaveValue('x = 1;    ');
    await editor.focus();
    await page.keyboard.press('Tab');
    await expect(editor).toHaveValue('x = 1;        ');
  });
  test('an engine crash during a run clears the workspace and recovers on the next Run', async ({ page }) => {
    await page.unroute('**/engine/worker.js');
    await page.route('**/engine/worker.js', route => route.fulfill({ contentType:'text/javascript', body: `self.onmessage = ({data}) => { if (data.code === 'crash') throw new Error('engine crash'); self.postMessage({id:data.id,result:JSON.stringify(data.type==='workspace'?[]:{output:'Recovered',error:null,figures:[],ms:1})}); };` }));
    await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0]) }));
    await page.goto('/try/');
    await page.locator('#editor').fill('crash');
    await page.getByRole('button', { name:'Run', exact:true }).click();
    await expect(page.locator('#command-output')).toContainText('The engine stopped. The workspace was cleared.');
    await expect(page.locator('#run-status')).toHaveText('Error');
    await expect(page.locator('#command-output')).not.toContainText('could not load');
    await expect(page.locator('#workspace')).toContainText('Workspace is empty');
    await page.locator('#editor').fill('disp(1)');
    await page.getByRole('button', { name:'Run', exact:true }).click();
    await expect(page.locator('#command-output')).toContainText('Recovered');
  });
  test('a worker that fails to load says so and loads again on the next Run', async ({ page }) => {
    await page.unroute('**/engine/worker.js');
    let broken = true;
    await page.route('**/engine/worker.js', route => route.fulfill({ contentType:'text/javascript', body: broken ? 'self.onmessage = (' : `self.onmessage = ({data}) => self.postMessage({id:data.id,result:JSON.stringify(data.type==='workspace'?[]:{output:'Loaded',error:null,figures:[],ms:1})});` }));
    await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0]) }));
    await page.goto('/try/');
    await page.getByRole('button', { name:'Run', exact:true }).click();
    await expect(page.locator('#command-output')).toContainText('The engine worker could not load. Try Run again.');
    broken = false;
    await page.getByRole('button', { name:'Run', exact:true }).click();
    await expect(page.locator('#command-output')).toContainText('Loaded');
  });
  test('a slow first engine load (over 10 s) still runs', async ({ page }) => {
    test.setTimeout(60000);
    await page.unroute('**/engine/worker.js');
    await page.route('**/engine/worker.js', route => route.fulfill({ contentType:'text/javascript', body: `self.onmessage = ({data}) => setTimeout(() => self.postMessage({id:data.id,result:JSON.stringify(data.type==='workspace'?[]:{output:'Slow start ok',error:null,figures:[],ms:1})}), data.type === 'version' ? 12000 : 0);` }));
    await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0]) }));
    await page.goto('/try/');
    await page.getByRole('button', { name:'Run', exact:true }).click();
    await expect(page.locator('#command-output')).toContainText('Slow start ok', { timeout:30000 });
    await expect(page.locator('#command-output')).not.toContainText('Stopped after');
  });
  test('automatically stops a runaway worker and recovers', async ({ page }) => {
    await page.unroute('**/engine/worker.js');
    await page.route('**/engine/worker.js', route => route.fulfill({ contentType:'text/javascript', body: `self.onmessage = ({data}) => { if (data.code === 'hang') return; self.postMessage({id:data.id,result:JSON.stringify(data.type==='workspace'?[]:{output:'Recovered',error:null,figures:[],ms:1})}); };` }));
    await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0]) }));
    await page.goto('/try/');
    await page.locator('#editor').fill('hang');
    await page.getByRole('button', { name:'Run', exact:true }).click();
    await expect(page.locator('#command-output')).toContainText('Stopped after 10 seconds', { timeout:15000 });
    await page.locator('#editor').fill('disp(1)');
    await page.getByRole('button', { name:'Run', exact:true }).click();
    await expect(page.locator('#command-output')).toContainText('Recovered');
  });
});
test('mobile reference can show every entry and wrap the longest name', async ({ page }) => {
  await page.setViewportSize({ width:390, height:844 });
  await page.goto('/docs/');
  await page.locator('#function-all').click();
  await expect(page.locator('#functions-list li')).toHaveCount(functions.length);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  const longest = functions.reduce((a,b) => a.length >= b.length ? a : b);
  await page.locator('#function-search').fill(longest);
  await expect(page.getByText(longest, { exact:true })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});
test('function search, page and encoded example', async ({ page }) => {
  await page.goto('/docs/');
  const entries = page.locator('#functions-list li');
  await expect(entries).toHaveCount(60);
  await page.locator('#function-more').click();
  await expect(entries).toHaveCount(120);
  await expect(entries.nth(60).locator('a')).toBeFocused();
  await page.keyboard.press('/');
  await expect(page.locator('#function-search')).toBeFocused();
  await page.locator('#function-search').fill('zzNoSuchFunction');
  await expect(entries).toHaveCount(0);
  await expect(page.locator('#function-actions')).toBeHidden();
  await page.locator('#function-search').fill('linspace');
  await expect(page.locator('li[data-name="linspace"]')).toBeVisible();
  await page.locator('li[data-name="linspace"] a').click();
  await expect(page.locator('h1')).toHaveText('linspace');
  await expect(page.locator('.function-help')).toContainText('Syntax');
  await expect(page.getByRole('link', { name:'Try it', exact:true })).toHaveAttribute('href',/^\/try\/#code=v1\./);
});
test('theme persists and mobile menu works by keyboard', async ({ page }) => {
  await page.setViewportSize({ width:390, height:844 });
  await page.emulateMedia({ colorScheme:'light' });
  await page.goto('/');
  await page.getByRole('button', { name:'Switch to dark theme' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-theme','dark');
  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('data-theme','dark');
  await expect(page.locator('[data-dark-source]')).toHaveAttribute('media','all');
  await page.getByRole('button', { name:'Menu', exact:true }).focus();
  await page.keyboard.press('Enter');
  await expect(page.locator('#mobile-menu')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('#mobile-menu')).not.toBeVisible();
  await expect(page.getByRole('button', { name:'Menu', exact:true })).toBeFocused();
});

async function interceptClipboard(page: import('playwright/test').Page) {
  // Firefox and WebKit do not expose Playwright clipboard permissions.
  await page.addInitScript(() => {
    let text = '';
    Object.defineProperty(navigator, 'clipboard', { value: {
      writeText: async (value: string) => { text = value; },
      readText: async () => text,
    } });
  });
}
function previewRelease() {
  const version = '9.9.9-preview';
  return { tag_name: 'v' + version, assets: bundled.assets.map((file: {name:string; size:number; url:string}) => ({
    name: file.name.replace(ver, version), size: file.size,
    browser_download_url: file.url.replaceAll(ver, version), digest: 'sha256:' + 'a'.repeat(64),
  })) };
}

for (const action of ['download', 'copy']) test(`a late release response keeps the selected checksum after ${action}`, async ({ page }) => {
  const release = previewRelease();
  let finish!: () => void;
  const gate = new Promise<void>(resolve => { finish = resolve; });
  await page.route('https://api.github.com/**', async route => {
    await gate;
    await route.fulfill({ json: release });
  });
  await interceptClipboard(page);
  const file = bundled.assets.find((item: {os:string}) => item.os === 'linux');
  await page.route(file.url, route => route.fulfill({ status: 204 }));
  await page.goto('/download/');
  const card = page.locator('[data-os="linux"]');
  const download = card.locator('[data-asset-download]');
  if (action === 'download') {
    const request = page.waitForRequest(file.url);
    await download.press('Enter');
    await request;
  } else {
    await card.locator('.copy-checksum').press('Enter');
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(file.sha256);
  }
  finish();
  await expect.poll(() => page.evaluate(() => localStorage.getItem('matrust-release-v1'))).toContain(release.tag_name);
  await expect(download).toHaveAttribute('href', file.url);
  await expect(card.locator('[data-sha256]')).toHaveText(file.sha256);
  await expect(page.locator('[data-verify="linux"]')).toHaveText('sha256sum ' + file.name);
  await page.reload();
  await expect(card.locator('[data-sha256]')).toHaveText('a'.repeat(64));
  await expect(page.locator('#release-tag')).toHaveText(release.tag_name);
  await expect(page.locator(`a[href="https://github.com/leoom-labs/matrust/releases/tag/${release.tag_name}"]`)).toHaveCount(2);
});

test('prerelease API fallback skips the course films, is cached and checksum matches the live asset', async ({ page }) => {
  let latestCalls=0, listCalls=0;
  const release = previewRelease();
  const films = { tag_name: 'training-1', prerelease: true, assets: [{ name: '101-first-commands.mp4', size: 1912451, browser_download_url: 'https://github.com/leoom-labs/matrust/releases/download/training-1/101-first-commands.mp4', digest: 'sha256:' + 'b'.repeat(64) }] };
  await page.route('https://api.github.com/repos/leoom-labs/matrust/releases/latest', route=>{latestCalls++;return route.fulfill({status:404,json:{message:'Not found'}});});
  await page.route('https://api.github.com/repos/leoom-labs/matrust/releases?per_page=5',route=>{listCalls++;return route.fulfill({json:[films,release]});});
  await page.goto('/download/');
  await expect(page.locator('#release-status')).toContainText('9.9.9-preview');
  await expect(page.locator('[data-filename]').first()).toContainText('9.9.9');
  await page.reload();
  await expect(page.locator('#release-status')).toContainText('9.9.9-preview');
  expect(latestCalls).toBe(1);expect(listCalls).toBe(1);
});

test('home verification keeps the bundled version even with a newer release cached', async ({ page }) => {
  let requests = 0;
  await page.route('https://api.github.com/**', route => {
    requests++;
    return route.fulfill({ json: previewRelease() });
  });
  await page.goto('/download/');
  await expect(page.locator('#verify-bundled')).toBeVisible();
  await page.goto('/');
  await page.getByRole('link', { name: 'Verify version ' + ver }).click();
  await expect(page.locator('#release-status')).toContainText('bundled');
  for (const file of bundled.assets) {
    const card = page.locator(`[data-os="${file.os}"]`);
    await expect(card.locator('[data-asset-download]')).toHaveAttribute('href', file.url);
    await expect(card.locator('[data-sha256]')).toHaveText(file.sha256);
  }
  expect(requests).toBe(1);
});

test('missing live checksums keep complete bundled download cards', async ({ page }) => {
  const release = previewRelease();
  delete release.assets.at(-1).digest;
  await page.route('https://api.github.com/**', route => route.fulfill({json:route.request().url().endsWith('latest') ? release : [release]}));
  const retry = page.waitForResponse(response => response.url().includes('releases?per_page=5'));
  await page.goto('/download/');
  await (await retry).finished();
  await expect(page.locator('.release-card')).toHaveCount(3);
  await expect(page.locator('[data-filename]').first()).toContainText(ver);
  await expect(page.locator('#release-status')).toContainText('bundled');
});

test('Back restores the function search, loaded rows and keyboard position', async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 700 });
  await page.goto('/docs/');
  const input = page.locator('#function-search');
  const links = page.locator('#functions-list li a');
  const firstPage = await links.count();
  for (const query of ['plot', '']) {
    await input.fill(query);
    if (!query) await page.locator('#function-more').click();
    const link = links.nth(query ? 4 : firstPage + 5);
    const href = await link.getAttribute('href');
    const shown = await links.count();
    await link.focus();
    await link.press('Enter');
    await expect(page).toHaveURL(href!);
    await page.goBack();
    await expect(page).toHaveURL('/docs/');
    await expect(input).toHaveValue(query);
    await expect(links).toHaveCount(shown);
    await expect(link).toHaveAttribute('href', href!);
    await expect(link).toBeFocused();
    await expect(link).toBeInViewport();
  }
});

test('function search prioritizes the exact case and Enter opens that page', async ({ page }) => {
  await page.goto('/docs/');
  const input = page.locator('#function-search');
  const names = page.locator('#functions-list .function-name');
  await input.fill('Table');
  await expect(names.first()).toHaveText('Table');
  await expect(names.nth(1)).toHaveText('table');
  await input.press('Enter');
  await expect(page).toHaveURL(/\/docs\/functions\/Table\/$/);
});

test('function search avoids cross-boundary matches, hides empty list and handles Escape and /', async ({ page }) => {
  await page.goto('/docs/');
  const input = page.locator('#function-search');
  const entries = page.locator('#functions-list li');
  await input.fill('n c');
  await expect(page.locator('li[data-name="union"]')).toHaveCount(0);
  await input.fill('zzNoSuchFunction');
  await expect(entries).toHaveCount(0);
  await expect(page.locator('#functions-list')).toBeHidden();
  await input.press('Escape');
  await expect(input).toHaveValue('');
  await expect(entries).toHaveCount(60);
  await expect(page.locator('#functions-list')).toBeVisible();
  await input.fill('plot');
  await entries.first().locator('a').focus();
  await page.keyboard.press('/');
  await expect(input).toBeFocused();
  expect(await input.evaluate((el: HTMLInputElement) => [el.selectionStart, el.selectionEnd])).toEqual([0, 4]);
});

test('a page cached during Show all retains usable reference navigation', async ({ page }) => {
  await page.goto('/docs/');
  const all = page.locator('#function-all');
  await expect(all).toBeVisible();
  // Freeze before the second animation frame regardless of the speed of the host.
  await all.evaluate(button => {
    (button as HTMLButtonElement).click();
    for (const type of ['pagehide', 'pageshow']) {
      window.dispatchEvent(new PageTransitionEvent(type, { persisted: true }));
    }
  });
  await expect(page.locator('#functions-list li')).toHaveCount(120);
  await expect(page.locator('#search-count')).toHaveText(`Showing 120 of ${functions.length.toLocaleString('en-US')} functions`);
  await expect(all).toBeVisible();
  await page.locator('#function-more').click();
  await expect(page.locator('#functions-list li')).toHaveCount(180);
  await expect(page.locator('#functions-list a').nth(120)).toBeFocused();
});

test('searching during Show all cancels the deferred expansion', async ({ page }) => {
  await page.goto('/docs/');
  await page.locator('#function-all').evaluate(button => {
    (button as HTMLButtonElement).click();
    const input = document.querySelector<HTMLInputElement>('#function-search')!;
    input.value = 'linspace';
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await expect(page.locator('#functions-list li')).toHaveCount(1);
  await expect(page.locator('#search-count')).toHaveText('1 function');
});

test('Back restores deep expanded rows and search Enter focus even without BFCache', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.route('**/docs/', async route => {
    const response = await route.fetch();
    await route.fulfill({ response, headers: { ...response.headers(), 'cache-control': 'no-store' } });
  });
  await page.goto('/docs/');
  const input = page.locator('#function-search');
  const links = page.locator('#functions-list li a');
  await page.locator('#function-all').click();
  await expect(links).toHaveCount(functions.length);
  await links.nth(59).focus();
  await page.keyboard.press('Tab');
  await expect(links.nth(60)).toBeFocused();
  const deepLink = links.nth(2000);
  const deepHref = await deepLink.getAttribute('href');
  await deepLink.focus();
  await deepLink.press('Enter');
  await expect(page).toHaveURL(deepHref!);
  await page.goBack();
  await expect(page).toHaveURL('/docs/');
  await expect(links).toHaveCount(functions.length);
  await expect(deepLink).toHaveAttribute('href', deepHref!);
  await expect(deepLink).toBeFocused();
  await expect(deepLink).toBeInViewport();
  const clickedLink = links.nth(2200);
  const clickedHref = await clickedLink.getAttribute('href');
  await clickedLink.click();
  await expect(page).toHaveURL(clickedHref!);
  await page.goBack();
  await expect(page).toHaveURL('/docs/');
  await expect(links).toHaveCount(functions.length);
  await expect(clickedLink).toBeFocused();
  await expect(clickedLink).toBeInViewport();
  await expect.poll(() => clickedLink.evaluate(el => {
    const saved = history.state?.reference?.top;
    return typeof saved === 'number' ? Math.abs(Math.round(el.getBoundingClientRect().top) - saved) : 999;
  })).toBeLessThanOrEqual(8);
  await page.keyboard.press('/');
  await input.fill('Table');
  await input.press('Enter');
  await expect(page).toHaveURL(/\/docs\/functions\/Table\/$/);
  await page.goBack();
  await expect(page).toHaveURL('/docs/');
  await expect(input).toHaveValue('Table');
  await expect(input).toBeFocused();
});

test('following Docs after Back does not revive a previous search', async ({ page }) => {
  await page.goto('/docs/');
  const input = page.locator('#function-search');
  await input.fill('sin');
  await input.press('Enter');
  await expect(page).toHaveURL('/docs/functions/sin/');
  await page.goBack();
  await expect(input).toHaveValue('sin');
  await input.fill('cos');
  await page.getByRole('navigation', { name: 'Main navigation' }).getByRole('link', { name: 'Docs' }).click();
  await expect(input).toHaveValue('');
  await expect(page.locator('#search-count')).toHaveText(`Showing 60 of ${functions.length.toLocaleString('en-US')} functions`);
});

test('Back reveals the focused search and reload discards stale history', async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 625 });
  await page.goto('/docs/');
  const input = page.locator('#function-search');
  await input.fill('a');
  const first = await page.locator('#functions-list a').first().getAttribute('href');
  await page.evaluate(() => window.scrollTo(0, 4000));
  await expect(input).not.toBeInViewport();
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(first!);
  await page.goBack();
  await expect(input).toBeFocused();
  await expect(input).toBeInViewport({ ratio: 1 });
  await input.fill('linspace');
  await expect(page.locator('#search-count')).toHaveText('1 function');
  await page.reload();
  await expect(input).toHaveValue('');
  await expect(page.locator('#search-count')).toHaveText(`Showing 60 of ${functions.length.toLocaleString('en-US')} functions`);
});

test.describe('reference without JavaScript', () => {
  test.use({ javaScriptEnabled:false, viewport:{width:320, height:844} });
  test('every help page remains linked on mobile', async ({ page }) => {
    await page.goto('/docs/');
    const links = page.locator('#functions a[href^="/docs/functions/"]');
    await expect(links).toHaveCount(functions.length);
    const hrefs = await links.evaluateAll(nodes => nodes.map(node => node.getAttribute('href')));
    expect(new Set(hrefs)).toEqual(new Set(functions.map(name => `/docs/functions/${name}/`)));
    await expect(page.locator('#function-search')).toBeHidden();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  });
});

test('function search keeps names, links and summaries aligned when reusing rows', async ({ page }) => {
  await page.goto('/docs/');
  const input = page.locator('#function-search');
  await expect(input).toBeVisible();
  const rows = page.locator('#functions-list li');
  const entries = () => rows.evaluateAll(items => items.map(row => [
    row.getAttribute('data-name'), row.querySelector('.function-name')?.textContent,
    row.querySelector('a')?.getAttribute('href'), row.querySelector('.function-summary')?.textContent,
  ]));
  const initial = await entries();
  expect(initial).toHaveLength(60);
  await input.fill('table');
  const table = await entries();
  for (const [name, label, href, summary] of table) {
    expect(label).toBe(name);
    expect(href).toBe(`/docs/functions/${name}/`);
    expect(summary).toBeTruthy();
  }
  await input.fill('linspace');
  await expect(rows).toHaveCount(1);
  await input.fill('zzzz-no-matching-functions');
  await expect(rows).toHaveCount(0);
  await input.fill('table');
  expect(await entries()).toEqual(table);
  await input.clear();
  expect(await entries()).toEqual(initial);
});

test('long reference headings wrap and the help outline groups signatures', async ({ page }) => {
  const name = 'images.geotrans.LocalWeightedMeanTransformation2D';
  await page.goto('/docs/functions/' + name + '/');
  await page.evaluate(() => document.fonts.ready);
  await expect(page.getByRole('heading', {level:1})).toHaveText(name);
  await expect(page.getByRole('navigation', {name:'Breadcrumb'}).getByRole('link')).toHaveCount(2);
  for (const width of [320, 360, 640, 800, 1280]) {
    await page.setViewportSize({width, height:800});
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(width);
  }
  await page.goto('/docs/functions/plot/');
  const body = page.locator('.function-help');
  const description = await page.locator('.reference-heading p:last-child').innerText();
  expect(description.length).toBeGreaterThan(0);
  await expect(body).not.toContainText(description);
  await expect(body.getByRole('heading', { name:'Syntax', level:2, exact:true })).toHaveCount(1);
  await expect(body.getByRole('heading', { name:'Example', level:2, exact:true }).first()).toBeVisible();
  const syntax = help.split(/^## plot\r?$/m)[1].split(/^## /m)[0].split(/\r?\n/)
    .filter(line => line.startsWith('Syntax:')).map(line => line.slice(7).trim());
  expect(syntax.length).toBeGreaterThan(1);
  expect(await body.locator('pre').first().innerText()).toEqual(syntax.join('\n'));
});

test('resizing a mobile menu restores the same header destination', async ({ page }) => {
  await page.route('https://api.github.com/**', route => route.abort());
  for (const [path, href, current] of [
    ['/download/', '/download/', 'page'],
    ['/docs/functions/plot/', '/docs/', 'location'],
  ]) {
    await page.setViewportSize({width:360, height:667});
    await page.goto(path);
    await page.locator('#menu-toggle').press('Enter');
    const mobile = page.locator('#mobile-menu a[aria-current]');
    await expect(mobile).toHaveAttribute('href', href);
    await expect(mobile).toHaveAttribute('aria-current', current);
    await mobile.focus();
    await page.setViewportSize({width:1024, height:800});
    await expect(page.locator('#mobile-menu')).not.toBeVisible();
    const desktop = page.locator('.header-inner a[aria-current]');
    await expect(desktop).toHaveAttribute('href',href);
    await expect(desktop).toBeFocused();
    await page.setViewportSize({width:800, height:600});
    await page.locator('#menu-toggle').press('Enter');
    await expect(page.locator('#menu-close')).toBeFocused();
    await page.setViewportSize({width:801, height:600});
    await expect(page.locator('#theme-toggle')).toBeFocused();
  }
});

test.describe('navigation without scripting', () => {
  test.use({ javaScriptEnabled:false, viewport:{ width:320, height:480 } });

  test('mobile header and download links work without inactive buttons', async ({ page }) => {
    await page.goto('/');
    await expect(page.locator('#theme-toggle')).toBeHidden();
    await expect(page.locator('#menu-toggle')).toBeHidden();
    await expect(page.locator('.header-nav a:visible')).toHaveCount(5);
    await page.locator('.header-download').click();
    await expect(page).toHaveURL(/\/download\/$/);
    await expect(page.locator('[data-asset-download]:visible')).toHaveCount(3);
    await expect(page.locator('[data-sha256]:visible')).toHaveCount(3);
    await expect(page.locator('.copy-checksum:visible')).toHaveCount(0);
    await page.locator('.header-nav a[href="/try/"]').click();
    await expect(page.getByRole('heading', { name:'Browser console' })).toBeVisible();
    await expect(page.getByText(/Enable JavaScript to run scripts/)).toBeVisible();
    await expect(page.locator('#run')).toBeHidden();
    await expect(page.locator('main a[href="/download/"]')).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(320);
  });
});

test('short screens fit the navigation and video controls with visible focus', async ({ page }) => {
  await page.goto('/');
  await page.evaluate(() => document.fonts.ready);
  for (const [width,height] of [[320,256],[640,360],[667,375],[1024,450]]) {
    await page.setViewportSize({width,height});
    if (width <= 800) {
      await page.locator('#menu-toggle').press('Enter');
      const menu = page.locator('#mobile-menu');
      await expect(menu).toBeVisible();
      const last = menu.locator('a').last();
      await last.focus();
      await expect(last).toBeInViewport({ ratio:1 });
      expect(await menu.evaluate(el => el.scrollHeight <= el.clientHeight)).toBe(true);
      expect(await last.evaluate(el => parseFloat(getComputedStyle(el).outlineOffset))).toBeLessThan(0);
      await page.keyboard.press('Escape');
    }
    const video = page.locator('.demo-shot video');
    const box = await video.boundingBox();
    expect(box!.height).toBeLessThan(height);
    await page.keyboard.press('Tab');
    await video.focus();
    expect(await video.evaluate(el => parseFloat(getComputedStyle(el).outlineOffset))).toBeLessThan(0);
  }
});

test('large browser text scales without widening the page or clipping toolbar actions', async ({ page }) => {
  await page.route('https://api.github.com/**', route => route.abort());
  await page.setViewportSize({width:320,height:720});
  for (const route of ['/', '/download/', '/docs/', '/try/']) {
    await page.goto(route);
    await page.addStyleTag({ content:'html { font-size: 32px; }' });
    await page.evaluate(() => document.fonts.ready);
    await expect(page.locator('body')).toHaveCSS('font-size', '32px');
    expect(await page.evaluate(() => document.documentElement.scrollWidth),route).toBe(320);
  }
  await expect(page.locator('#editor')).toHaveCSS('font-size','32px');
  await expect(page.locator('#editor')).toHaveCSS('line-height','48px');
  await expect(page.locator('#line-numbers')).toHaveCSS('line-height','48px');
  expect(await page.locator('.editor-toolbar button').evaluateAll(buttons =>
    buttons.every(b => b.scrollWidth <= b.clientWidth))).toBe(true);
});

test('benchmark command copies exactly and stays available when the clipboard fails', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', {
      value: {
        async writeText(value: string) {
          if (document.body.dataset.copied) throw new Error('denied');
          document.body.dataset.copied = value;
        },
      },
    });
  });
  await page.goto('/');
  const copy = page.getByRole('button', { name: 'Copy command' });
  await copy.click();
  await expect(page.locator('#toast')).toHaveText('Command copied');
  await expect(page.locator('body')).toHaveAttribute('data-copied', 'matrust bench');
  await copy.click();
  await expect(page.locator('#toast')).toContainText('Select and copy');
  await expect(page.locator('#benchmark-command')).toHaveText('matrust bench');
});

test('function pages distinguish local scripts from working browser alternatives', async ({ page }) => {
  await page.goto('/docs/functions/fscanf/');
  await expect(page.getByRole('link', { name: 'Try it', exact: true })).toHaveCount(0);
  await expect(page.locator('.local-run-note')).toContainText('local files');
  await expect(page.locator('article').getByRole('link', { name: 'Download MatRust' })).toHaveAttribute('href', '/download/');
  await expect(page.locator('.function-help')).toContainText('fid=fopen');
  await page.goto('/docs/functions/Tiff/');
  await page.getByRole('link', { name: 'Try it', exact: true }).click();
  await expect(page.locator('#editor')).toHaveValue(/Tiff\.TagID\.ImageWidth/);
  await expect(page.locator('#run-status')).toContainText('Done');
  await page.goto('/docs/functions/arguments/');
  await expect(page.locator('.function-help p code').filter({ hasText: 'opts.Name' }).first()).toBeVisible();
});

import { existsSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { expect, test, type Page } from 'playwright/test';

const wasmPath = '/engine/matrust_web_bg.wasm';
const files = ['/engine/worker.js', '/engine/matrust_web.js', wasmPath];
// A preview build ships no engine. An incomplete bundle should fail these tests.
test.skip(!files.some(path => existsSync(new URL(`../dist${path}`, import.meta.url))), 'Preview-only build');

test.beforeEach(async ({ context, baseURL }) => {
  test.setTimeout(90000);
  // Routing disables the browser cache, including for the worker. Only allow
  // traffic to the local Astro preview server.
  const origin = new URL(baseURL!).origin;
  await context.route('**/*', route =>
    new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
});

async function run(page: Page, code: string) {
  await page.locator('#editor').fill(code);
  const button = page.locator('#run');
  await button.click();
  // Compilation has a separate 60 s allowance. Wait for the workspace update too.
  await expect(button).toBeEnabled({ timeout: 75000 });
  await expect(page.locator('#engine-loading')).toBeHidden();
}

test('an unavailable size estimate cannot hold up Wasm or outlive the download', async ({ page }) => {
  await page.addInitScript(path => {
    const get = window.fetch.bind(window);
    window.fetch = async (input, options) => {
      if (input === '/engine/size.json') {
        document.documentElement.dataset.estimate = 'pending';
        return new Promise<Response>((_, reject) => {
          options?.signal?.addEventListener('abort', () => {
            document.documentElement.dataset.estimate = 'cancelled';
            reject(options.signal?.reason);
          });
        });
      }
      const response = await get(input, options);
      // Simulate a successful streaming response with no Content-Length.
      return input === path ? new Response(response.body, { headers: { 'Content-Type': 'application/wasm' } }) : response;
    };
  }, wasmPath);
  await page.goto('/try/');
  await run(page, 'disp(6*7)');
  await expect(page.locator('#command-output')).toHaveText('42');
  await expect(page.locator('html')).toHaveAttribute('data-estimate', 'cancelled');
});

test('one uncached Wasm download serves multiple scripts and preserves variables after errors', async ({ page, context }) => {
  let downloads = 0;
  context.on('request', request => {
    if (new URL(request.url()).pathname === wasmPath) downloads++;
  });
  await page.goto('/try/');
  expect(downloads).toBe(0);
  await run(page, 'saved = 6 * 7;');
  await expect(page.locator('#preview-banner')).toBeHidden();
  await expect(page.locator('#workspace')).toContainText('saved');
  await run(page, "error('Intentional script error')");
  await expect(page.locator('#command-output .error')).toContainText('Intentional script error');
  await expect(page.locator('#workspace')).toContainText('saved');
  await run(page, 'disp(saved + 1)');
  await expect(page.locator('#command-output')).toHaveText('43');
  await run(page, "cs = single([1+2i 2+3i 3+4i]); emoji = '1234567890123456789012345678901😀x';");
  await expect(page.locator('#workspace')).toContainText('1x3 single (complex)');
  await expect(page.locator('#workspace')).toContainText("😀...'");
  expect(downloads).toBe(1);
});

test('Reset releases a large Wasm heap and the next Run reuses the compiled module', async ({ page, context }) => {
  let downloads = 0;
  let workers = 0;
  page.on('worker', () => workers++);
  context.on('request', request => {
    if (new URL(request.url()).pathname === wasmPath) downloads++;
  });
  await page.goto('/try/');
  await run(page, 'A=zeros(3072); B=ones(3072); disp(numel(A));');
  await expect(page.locator('#command-output')).toHaveText('9437184');
  await page.locator('#reset').click();
  await expect(page.locator('#command-output')).toHaveText('Session reset.');
  await run(page, "disp(exist('A','var'));");
  await expect(page.locator('#command-output')).toHaveText('0');
  expect(workers).toBe(2);
  expect(downloads).toBe(1);
});

for (const failure of ['construct', 'clone']) {
  test(`Run can retry after a synchronous worker ${failure} failure following a large Reset`, async ({ page }) => {
    await page.goto('/try/');
    await run(page, 'A=zeros(3072); B=ones(3072);');
    await page.locator('#reset').click();
    await expect(page.locator('#command-output')).toHaveText('Session reset.');
    await page.evaluate(failure => {
      const Original = window.Worker;
      window.Worker = class extends Original {
        constructor(url: string | URL, options?: WorkerOptions) {
          window.Worker = Original;
          if (failure === 'construct') throw new DOMException('Worker unavailable', 'SecurityError');
          super(url, options);
          this.postMessage = message => {
            if (message.wasm instanceof WebAssembly.Module) throw new DOMException('Cannot clone', 'DataCloneError');
            super.postMessage(message);
          };
        }
      };
    }, failure);
    await run(page, 'disp(42)');
    await expect(page.locator('#command-output .error')).toHaveText('The engine worker could not load. Try Run again.');
    await run(page, "disp(exist('A','var'));");
    await expect(page.locator('#command-output')).toHaveText('0');
  });
}

test('a network failure explains how to retry and the next Run downloads again', async ({ page, context }) => {
  await context.route(`**${wasmPath}`, route => route.abort(), { times: 1 });
  await page.goto('/try/');
  await run(page, 'disp(42)');
  await expect(page.locator('#command-output .error')).toHaveText('Engine download failed. Check your connection and try Run again.');
  await run(page, 'disp(42)');
  await expect(page.locator('#command-output')).toHaveText('42');
});

test('an idle worker crash clears stale results before the next Run', async ({ page }) => {
  await page.goto('/try/');
  await run(page, 'saved = 7;');
  await expect(page.locator('#workspace')).toContainText('saved');
  await page.workers()[0].evaluate(() => { setTimeout(() => { throw new Error('idle crash'); }, 0); });
  await expect(page.locator('#command-output .error')).toHaveText('The engine stopped. The workspace was cleared.');
  await expect(page.locator('#workspace')).toContainText('Workspace is empty');
  await expect(page.locator('#run-status')).toHaveText('Error');
  await run(page, 'disp(123)');
  await expect(page.locator('#command-output')).toHaveText('123');
});

test('the real worker reports invalid Wasm during startup and retries on Run', async ({ page, context }) => {
  await context.route(`**${wasmPath}`, route => route.fulfill({
    contentType: 'application/wasm', body: Buffer.from('invalid Wasm')
  }), { times: 1 });
  await page.goto('/try/');
  await run(page, 'disp(123)');
  await expect(page.locator('#command-output .error')).toHaveText('The engine worker could not load. Try Run again.');
  await expect(page.locator('#workspace')).toContainText('Workspace is empty');
  await run(page, 'disp(123)');
  await expect(page.locator('#command-output')).toHaveText('123');
});

test('a Wasm trap in the real worker reports a crash and clears the session before retry', async ({ page, context }) => {
  // Replace only the glue and payload. The shipped worker must propagate the
  // exception out of its async message handler and trigger worker.onerror.
  await context.route(`**${wasmPath}`, route => route.fulfill({
    contentType: 'application/wasm', body: Buffer.from([0, 97, 115, 109, 1, 0, 0, 0])
  }));
  await context.route('**/engine/matrust_web.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: `
      export default async function init({ module_or_path }) { await WebAssembly.instantiate(module_or_path); }
      export function version() { return 'test'; }
      export class Session {
        rows = [];
        workspace() { return JSON.stringify(this.rows); }
        run(code) {
          if (code === 'panic') throw new WebAssembly.RuntimeError('unreachable');
          if (code === 'save') this.rows.push({ name:'saved', class:'double', size:'1x1', value:'7' });
          return JSON.stringify({ output: String(this.rows.length), error:null, figures:[], ms:0 });
        }
      }`
  }));
  await page.goto('/try/');
  await run(page, 'save');
  await expect(page.locator('#workspace')).toContainText('saved');
  await run(page, 'panic');
  await expect(page.locator('#command-output .error')).toHaveText('The engine stopped. The workspace was cleared.');
  await expect(page.locator('#workspace')).toContainText('Workspace is empty');
  await run(page, 'count');
  await expect(page.locator('#command-output')).toHaveText('0');
});

test('worker imports overlap the transfer and a failed download retries from scratch', async ({ page, context }) => {
  const glue = context.waitForEvent('request', request => request.url().endsWith('/engine/matrust_web.js'));
  await context.route(`**${wasmPath}`, async route => {
    await glue;
    await route.fulfill({ status: 503, body: 'Unavailable' });
  }, { times: 1 });
  await page.goto('/try/');
  await run(page, 'disp(42)');
  await expect(page.locator('#command-output .error')).toContainText('Engine files are incomplete');
  const retry = page.waitForEvent('worker', { timeout: 10000 });
  await run(page, 'disp(42)');
  await retry;
  await expect(page.locator('#command-output')).toHaveText('42');
});

test('a stalled worker probe times out and Run retries', async ({ page }) => {
  await page.clock.install();
  await page.addInitScript(() => {
    const get = window.fetch.bind(window);
    window.fetch = (input, options) => {
      if (input !== '/engine/worker.js') return get(input, options);
      window.fetch = get;
      return new Promise<Response>((_, reject) => {
        options?.signal?.addEventListener('abort', () => reject(options.signal?.reason));
      });
    };
  });
  await page.goto('/try/');
  await page.locator('#run').click();
  await page.clock.fastForward(31000);
  await expect(page.locator('#command-output .error')).toContainText('Engine download stalled for 30 seconds. Try Run again.');
  await run(page, 'disp(42)');
  await expect(page.locator('#command-output')).toHaveText('42');
});

test('download progress extends the idle deadline and Stop cancels the next transfer', async ({ page }) => {
  await page.clock.install();
  await page.addInitScript(path => {
    const get = window.fetch.bind(window);
    let attempts = 0;
    window.fetch = async (input, options) => {
      if (input !== path || ++attempts > 2) return get(input, options);
      return new Response(new ReadableStream({
        start(controller) {
          controller.enqueue(new Uint8Array([0]));
          setTimeout(() => controller.enqueue(new Uint8Array([97])), 20000);
        },
        cancel() { document.documentElement.dataset.cancelled = String(attempts); },
      }), { headers: { 'Content-Length': '8' } });
    };
  }, wasmPath);
  await page.goto('/try/');
  for (const attempt of [1, 2]) {
    await page.locator('#run').click();
    await expect(page.locator('#engine-progress')).toHaveAttribute('value', '1');
    await page.clock.fastForward(21000);
    await expect(page.locator('#engine-progress')).toHaveAttribute('value', '2');
    await page.clock.fastForward(15000);
    await expect(page.locator('#engine-loading')).toBeVisible();
    if (attempt === 1) {
      await page.clock.fastForward(16000);
      await expect(page.locator('#command-output .error')).toContainText('Engine download stalled');
    } else {
      await page.locator('#stop').click();
      await expect(page.locator('#command-output .error')).toContainText('Execution stopped');
    }
    await expect(page.locator('html')).toHaveAttribute('data-cancelled', String(attempt));
  }
  await run(page, 'saved = 42;');
  await page.clock.fastForward(31000);
  await run(page, 'disp(saved)');
  await expect(page.locator('#command-output')).toHaveText('42');
});

test('closely spaced ticks at a large offset remain readable in an exported figure', async ({ page }) => {
  await page.goto('/try/');
  await run(page, 'x=1e9+(0:5)*0.01; plot(x,x);');
  const labels = await page.locator('.figure-open img').evaluate(async (img: HTMLImageElement) => {
    const source = await (await fetch(img.src)).text();
    const svg = new DOMParser().parseFromString(source, 'image/svg+xml').documentElement;
    document.body.append(svg);
    try {
      const bounds = svg.getBoundingClientRect();
      return Array.from(svg.querySelectorAll('text'), node => {
        const box = node.getBoundingClientRect();
        return {
          value: Number(node.textContent), x: box.left - bounds.left,
          y: box.top - bounds.top, right: box.right - bounds.left, bottom: box.bottom - bounds.top,
          inside: box.left >= bounds.left && box.right <= bounds.right &&
            box.top >= bounds.top && box.bottom <= bounds.bottom,
        };
      }).filter(label => label.value >= 1e9);
    } finally {
      svg.remove();
    }
  });
  // An axis with room for more numbers may put some between these.
  expect(labels.length).toBeGreaterThanOrEqual(12);
  for (let i = 0; i < 6; i++) {
    expect(labels.filter(label => label.value === 1e9 + i * 0.01)).toHaveLength(2);
  }
  for (const [index, label] of labels.entries()) {
    expect(label.inside).toBe(true);
    for (const other of labels.slice(index + 1)) {
      expect(label.right <= other.x || other.right <= label.x ||
        label.bottom <= other.y || other.bottom <= label.y).toBe(true);
    }
  }
});

test('short screens show the full figure with navigation, download and close controls', async ({ page }) => {
  await page.setViewportSize({ width: 640, height: 360 });
  await page.goto('/try/');
  await run(page, 'figure(1);plot(1:9);figure(3);plot([9 7 4]);');
  const card = page.locator('.figure-open').first();
  await expect(card).toBeInViewport();
  await expect(page.locator('#run-status')).toContainText('2 figures open');
  await card.press('Enter');
  const dialog = page.locator('#figure-dialog');
  const large = page.locator('#figure-large');
  await expect(dialog).toHaveAccessibleName('Figure 1');
  await large.evaluate((image: HTMLImageElement) => image.decode());
  for (const [width,height] of [[1024,600],[853,480],[667,375],[640,360],[320,256],[390,844]]) {
    await page.setViewportSize({ width, height });
    await expect(page.locator('#figure-close')).toBeInViewport({ ratio:1 });
    await expect(large).toBeInViewport({ ratio:0.99 });
    expect(await dialog.evaluate(el => el.scrollHeight <= el.clientHeight + 1 && el.scrollWidth <= el.clientWidth + 1)).toBe(true);
    await expect(large).toHaveCSS('object-fit','contain');
  }
  await page.keyboard.press('ArrowRight');
  await expect(dialog).toHaveAccessibleName('Figure 3');
  const link = dialog.getByRole('link', { name: 'Download SVG for figure 3' });
  await expect(link).toHaveAttribute('download', 'matrust-figure-3.svg');
  const src = await page.locator('.figure-open img').last().getAttribute('src');
  await expect(link).toHaveAttribute('href', src!);
  await expect(large).toHaveAttribute('src', src!);
  const expected = await large.evaluate(async (img: HTMLImageElement) => (await fetch(img.src)).text());
  const downloading = page.waitForEvent('download');
  await link.click();
  const download = await downloading;
  expect(download.suggestedFilename()).toBe('matrust-figure-3.svg');
  expect(await readFile(await download.path(), 'utf8')).toBe(expected);
  await page.locator('#figure-next').click();
  await expect(dialog).toHaveAccessibleName('Figure 1');
  await page.locator('#figure-previous').click();
  await expect(dialog).toHaveAccessibleName('Figure 3');
  await page.keyboard.press('ArrowLeft');
  await expect(dialog).toHaveAccessibleName('Figure 1');
  await page.mouse.click(2,2);
  await expect(dialog).toBeHidden();
  await expect(card).toBeFocused();
  await card.press('Enter');
  await expect(dialog).toBeVisible();
  await page.evaluate(() => { location.hash = 'code=v1.' + btoa('disp(123)').replace(/=+$/,''); });
  await expect(dialog).toBeHidden();
  await expect(page.locator('#command-output')).toHaveText('123');
  await expect(page.locator('#run-status')).toContainText('2 figures open');
  await expect(page.locator('.figure-card')).toHaveCount(2);
});

test('figure controls leave space for the plot at double text size on short screens', async ({ page }) => {
  await page.setViewportSize({ width:320, height:256 });
  await page.goto('/try/');
  await run(page, 'figure(1);plot(1:9);figure(1000);plot([9 7 4]);');
  await page.locator('.figure-open').last().click();
  const image = page.locator('#figure-large');
  await image.evaluate((img: HTMLImageElement) => img.decode());
  // Changing text size with the viewer open must also reflow the toolbar.
  await page.evaluate(() => { document.documentElement.style.fontSize = '32px'; });
  await expect(page.locator('#figure-dialog')).toHaveAccessibleName('Figure 1000');
  await expect(page.locator('#figure-close')).toBeInViewport({ ratio:1 });
  expect(await image.evaluate(el => el.clientHeight)).toBeGreaterThan(80);
  await expect(image).toBeInViewport({ ratio:0.99 });
});

test('scrolling the enlarged plot keeps the console in place until dismissal', async ({ page }) => {
  await page.setViewportSize({ width:375, height:600 });
  await page.goto('/try/');
  await run(page, 'figure(1);plot(1:9);figure(3);plot([9 7 4]);');
  const card = page.locator('.figure-open').first();
  await card.click();
  const from = await page.evaluate(() => scrollY);
  await page.locator('#figure-large').hover();
  await page.mouse.wheel(0, 600);
  await page.keyboard.press('PageDown');
  await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  await expect(page.locator('html')).toHaveCSS('overflow-y', 'hidden');
  expect(await page.evaluate(() => scrollY)).toBe(from);
  await page.keyboard.press('Escape');
  await expect(card).toBeFocused();
  await expect(page.locator('html')).not.toHaveCSS('overflow-y', 'hidden');
});

test('figure navigation retains focus when a pending run replaces or removes the opener', async ({ page }) => {
  await page.goto('/try/');
  await run(page, 'figure(1);plot(1:9);figure(3);plot([9 7 4]);');
  // Deliver the next real run only after the user has switched plots.
  await page.evaluate(() => {
    const post = Worker.prototype.postMessage;
    Worker.prototype.postMessage = function (...args: unknown[]) {
      const send = () => Reflect.apply(post, this, args);
      if ((args[0] as { type: string }).type === 'run') window.addEventListener('resumeRun', send, { once:true });
      else send();
    };
  });
  for (const code of ['figure(1);plot(1:4);', 'close(1);']) {
    await page.locator('#editor').fill(code);
    await page.locator('#run').click();
    await page.locator('.figure-open').first().click();
    await page.locator('#figure-next').press('Enter');
    const dialog = page.locator('#figure-dialog');
    await expect(dialog).toHaveAccessibleName('Figure 3');
    await page.evaluate(() => window.dispatchEvent(new Event('resumeRun')));
    await expect(page.locator('#run')).toBeEnabled();
    await expect(dialog).toBeVisible();
    if (code === 'close(1);') {
      await expect(page.locator('#figure-next')).toBeHidden();
      await expect(page.locator('#figure-close')).toBeFocused();
    }
    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(page.locator('.figure-open').first()).toBeFocused();
  }
});

test('phone plot reruns reveal a reused image without jumping to unrelated open figures', async ({ page }) => {
  await page.setViewportSize({ width:375, height:620 });
  await page.goto('/try/');
  const code = 'close all;figure(1);plot(1:2);';
  const card = page.locator('.figure-open');
  await run(page, code);
  await expect(card).toBeFocused();
  const url = await card.locator('img').getAttribute('src');
  await run(page, code);
  await expect(card).toBeInViewport();
  await expect(card).toBeFocused();
  await expect(card.locator('img')).toHaveAttribute('src', url!);
  await run(page, 'x=1;');
  await expect(page.locator('#command-output')).toBeInViewport();
  await expect(card).not.toBeFocused();
});

test('figure deltas preserve previews and report all open figures, including skipped plots', async ({ page }) => {
  await page.setViewportSize({ width:375, height:620 });
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({
    contentType: 'application/wasm', body: Buffer.from([0,97,115,109,1,0,0,0]),
  }));
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: `
      const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="960" height="560"/>';
      const runs = {
        initial: [{id:1,svg}, {id:3,svg}],
        delta: [{id:1,unchanged:true}, {id:3,skipped:true}],
        skipped: [{id:1,skipped:true}, {id:3,skipped:true}],
        restored: [{id:3,svg}],
      };
      self.onmessage = ({data}) => {
        const result = data.type === 'workspace' ? [] : {output:'', error:null, ms:1, figures:runs[data.code]};
        self.postMessage({id:data.id, result:JSON.stringify(result)});
      };
    `,
  }));
  await page.goto('/try/');
  const images = page.locator('.figure-open img');
  const status = page.locator('#run-status');
  const note = page.locator('#figure-note');
  await run(page, 'initial');
  await expect(images).toHaveCount(2);
  const first = await images.first().elementHandle();
  const url = await images.first().getAttribute('src');
  await run(page, 'delta');
  await expect(status).toContainText('2 figures open');
  await expect(status).toContainText('1 preview skipped');
  await expect(note).toContainText('1 of 2');
  await expect(note).toBeInViewport();
  await expect(images).toHaveCount(1);
  await expect(images).toHaveAttribute('src', url!);
  expect(await images.evaluate((img, original) => img === original, first)).toBe(true);
  await page.locator('.figure-open').click();
  await expect(page.locator('#figure-previous')).toBeHidden();
  await page.keyboard.press('Escape');
  await run(page, 'skipped');
  await expect(status).toContainText('2 figures open');
  await expect(status).toContainText('2 previews skipped');
  await expect(note).toContainText('0 of 2');
  // WebKit rounds fractional line boxes in IntersectionObserver. Verify
  // the actual edges too, so no line of the explanation can be offscreen.
  await expect(note).toBeInViewport({ ratio: 0.99 });
  expect(await note.evaluate(el => {
    const box = el.getBoundingClientRect();
    return box.top >= -1 && box.bottom <= innerHeight + 1;
  })).toBe(true);
  await expect(note).toBeFocused();
  await expect(images).toHaveCount(0);
  await run(page, 'restored');
  await expect(status).toContainText('1 figure open');
  await expect(status).not.toContainText('skipped');
  await expect(note).toBeHidden();
  await expect(images).toHaveAttribute('alt', 'Figure 3 from the script');
});

test('the real engine returns bounded pages after huge output and valid SVG after an XML control', async ({ page }) => {
  await page.goto('/try/');
  await run(page, "disp((1:100000)');error('After the rows');");
  const output = page.locator('#command-output');
  await expect(output.locator('.error')).toContainText('After the rows');
  expect(await output.evaluate(el => el.scrollHeight)).toBeLessThan(20000);
  await expect(output).toContainText('Output truncated');
  const picker = page.getByRole('combobox', { name: 'Output page' });
  await picker.selectOption('1');
  expect((await output.textContent())?.trimStart().startsWith('1\n')).toBeTruthy();
  await run(page, "plot([1 2]);title(['a' char(1) 'b']);");
  const img = page.locator('.figure-open img');
  await expect.poll(() => img.evaluate((el: HTMLImageElement) => el.naturalWidth)).toBeGreaterThan(0);
  const svg = await img.evaluate(async (el: HTMLImageElement) => (await fetch(el.src)).text());
  expect(svg).toContain('a�b');
  await expect(picker).toBeHidden();
});

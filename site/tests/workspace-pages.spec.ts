import { test, expect, type Page } from 'playwright/test';

async function openWorkspace(page: Page) {
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({
    contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0])
  }));
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: String.raw`
      let runs = 0, total = 120;
      self.requests = [];
      self.onmessage = ({data}) => {
        function reply(value) { self.postMessage({id:data.id,result:JSON.stringify(value)}); }
        if (data.type === 'run') {
          runs++;
          total = data.code === 'short' ? 55 : data.code === 'small' ? 5 : data.code === 'empty' ? 0 : 120;
          const finish = () => reply({output:'ok',error:null,figures:[],ms:1});
          if (data.code === 'hold') self.finishRun = finish;
          else finish();
          return;
        }
        if (data.type !== 'workspace') return reply('ok');
        if (!data.page) return reply([]);
        const {query,start} = data.page;
        self.requests.push([query,start]);
        if (query === 'crash') throw new Error('lost worker');
        const rows = Array.from({length:total}, (_, i) => ({
          name:'v'+String(i).padStart(3,'0'), size:[1,1], class:i===119?'uint8':'double',
          value:runs + '  values\n  in columns'
        })).filter(item => [item.name,item.class].some(v => v.includes(query.toLowerCase())));
        const from = Math.min(start, Math.max(0, Math.ceil(rows.length / 50) - 1) * 50);
        const page = {total, start:from, matches:rows.length, items:rows.slice(from,from+50)};
        if (self.holdNext) {
          self.holdNext = false;
          self.finishPage = () => reply(page);
        } else reply(page);
      };
    `
  }));
  await page.goto('/try/');
  await page.locator('#run').click();
  await expect(page.locator('#workspace-count')).toHaveText('1–50 of 120 variables');
  return page.workers()[0];
}

test('clearing a filter after a smaller run keeps the search field ready for typing', async ({ page }) => {
  await openWorkspace(page);
  const filter = page.locator('#workspace-filter');
  const count = page.locator('#workspace-count');
  await filter.fill('v0');
  await expect(count).toHaveText('1–50 of 100 matches (120 variables)');
  await page.locator('#editor').fill('small');
  await filter.press('Control+Enter');
  await expect(count).toHaveText('5 of 5 variables');
  await filter.fill('');
  await expect(count).toHaveText('5 variables');
  await expect(filter).toBeFocused();
  await page.keyboard.type('v003');
  await expect(count).toHaveText('1 of 5 variables');
  await expect(page.locator('#workspace')).toContainText('v003');
});

test('Page Down keeps consecutive workspace rows visible below the sticky header at high zoom', async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 256 });
  await openWorkspace(page);
  await page.evaluate(() => { document.documentElement.style.fontSize = '32px'; });
  const viewport = page.locator('.table-scroll');
  await viewport.evaluate(el => el.scrollIntoView({ block: 'start' }));
  await viewport.focus();
  const visible = await viewport.evaluate(el => {
    const bottom = Math.min(innerHeight, el.getBoundingClientRect().bottom);
    return bottom - el.querySelector('th')!.getBoundingClientRect().bottom;
  });
  const position = () => viewport.evaluate(el => el.scrollTop);
  await viewport.press('PageDown');
  await expect.poll(position).toBeGreaterThan(0);
  // Keyboard scrolling may animate across several frames.
  await viewport.evaluate(el => new Promise<void>(resolve => {
    let previous = -1;
    function check() {
      if (el.scrollTop === previous) return resolve();
      previous = el.scrollTop;
      requestAnimationFrame(check);
    }
    requestAnimationFrame(check);
  }));
  expect(await position()).toBeLessThanOrEqual(Math.ceil(visible));
  await viewport.press('PageUp');
  await expect.poll(position).toBe(0);
});

test('worker pages preserve focus, clamp shrinking results and keep column spacing', async ({ page }) => {
  const worker = await openWorkspace(page);
  const first = page.locator('#workspace tr').first();
  const next = page.locator('#workspace-next');
  const previous = page.locator('#workspace-previous');
  const count = page.locator('#workspace-count');
  const viewport = page.locator('.table-scroll');
  const filter = page.locator('#workspace-filter');
  await expect(page.locator('#workspace tr')).toHaveCount(50);
  await expect(first.locator('td').last()).toHaveCSS('white-space','pre-wrap');
  await next.press('Enter');
  await expect(first).toContainText('v050');
  await viewport.evaluate(el => { el.scrollTop = 200; });
  await next.press('Enter');
  await expect(count).toHaveText('101–120 of 120 variables');
  await expect(previous).toBeFocused();
  expect(await viewport.evaluate(el => el.scrollTop)).toBe(0);
  await page.locator('#editor').fill('short');
  await previous.press('Control+Enter');
  await expect(count).toHaveText('51–55 of 55 variables');
  await expect(first).toContainText('v050');
  await filter.fill('  V052  ');
  await expect(count).toHaveText('1 of 55 variables');
  await expect(first).toContainText('v052');
  await filter.fill('missing');
  await expect(first).toHaveText('No matching variables.');
  expect(await worker.evaluate(() => (self as any).requests)).toEqual([
    ['',0], ['',50], ['',100], ['',100], ['V052',0], ['missing',0]
  ]);
  await page.locator('#editor').fill('empty');
  await filter.press('Control+Enter');
  await expect(count).toHaveText('0 variables');
  await expect(viewport).toBeFocused();
  await expect(filter).toHaveValue('');
});

test('stale workspace pages cannot override a new filter or a rerun', async ({ page }) => {
  const worker = await openWorkspace(page);
  const requests = () => worker.evaluate(() => (self as any).requests);
  const first = page.locator('#workspace tr').first();
  const filter = page.locator('#workspace-filter');
  const count = page.locator('#workspace-count');
  await worker.evaluate(() => { (self as any).holdNext = true; });
  await filter.fill('v10');
  await expect.poll(requests).toEqual([['',0],['v10',0]]);
  await filter.fill('UINT8');
  await expect(first).toContainText('v119');
  await worker.evaluate(() => (self as any).finishPage());
  await expect(count).toHaveText('1 of 120 variables');

  await worker.evaluate(() => { (self as any).holdNext = true; });
  await filter.fill('v02');
  await expect.poll(requests).toHaveLength(4);
  await page.locator('#editor').fill('hold');
  await page.locator('#run').click();
  await expect.poll(() => worker.evaluate(() => typeof (self as any).finishRun)).toBe('function');
  await filter.fill('v03');
  await worker.evaluate(() => (self as any).finishRun());
  await expect(first).toContainText('v030');
  await expect(first).toContainText('2 values');
  await worker.evaluate(() => (self as any).finishPage());
  await expect(page.locator('#run-status')).toContainText('Done');
  await expect(first).toContainText('v030');
  expect(await requests()).toEqual([['',0],['v10',0],['UINT8',0],['v02',0],['v03',0]]);
});

test('workspace request errors clear the session and no stale event restarts it', async ({ page }) => {
  let workers = 0;
  page.on('worker', () => workers++);
  await openWorkspace(page);
  const filter = page.locator('#workspace-filter');
  await filter.fill('crash');
  await expect(page.locator('#run-status')).toHaveText('Error');
  await expect(page.locator('#workspace')).toHaveText('Workspace is empty.');
  await expect(filter).toBeHidden();
  await filter.dispatchEvent('input');
  await page.locator('#reset').click();
  await expect(page.locator('#run-status')).toHaveText('Ready');
  expect(workers).toBe(1);
  await page.locator('#run').click();
  await expect(page.locator('#workspace-count')).toHaveText('1–50 of 120 variables');
  expect(workers).toBe(2);
});

test('the first page after a run uses the latest filter and can be stopped', async ({ page }) => {
  const worker = await openWorkspace(page);
  const requests = () => worker.evaluate(() => (self as any).requests);
  const filter = page.locator('#workspace-filter');
  const status = page.locator('#run-status');
  await worker.evaluate(() => { (self as any).holdNext = true; });
  await page.locator('#run').click();
  await expect.poll(requests).toHaveLength(2);
  await filter.fill('v047');
  await worker.evaluate(() => (self as any).finishPage());
  await expect(status).toContainText('Done');
  await expect(page.locator('#workspace-count')).toHaveText('1 of 120 variables');
  await expect(page.locator('#workspace')).toContainText('v047');
  expect(await requests()).toEqual([['',0],['',0],['v047',0]]);

  await worker.evaluate(() => { (self as any).holdNext = true; });
  await page.locator('#run').click();
  await expect.poll(requests).toHaveLength(4);
  await filter.fill('v05');
  await page.locator('#stop').click();
  await expect(status).toHaveText('Stopped');
  await expect(page.locator('#workspace')).toHaveText('Workspace is empty.');
  await expect(filter).toHaveValue('');
  await expect.poll(() => page.workers().length).toBe(0);
});

test('a missing superseded reply cannot time out the current session', async ({ page }) => {
  await page.clock.install();
  const worker = await openWorkspace(page);
  const filter = page.locator('#workspace-filter');
  await worker.evaluate(() => { (self as any).holdNext = true; });
  await filter.fill('v02');
  await expect.poll(() => worker.evaluate(() => (self as any).requests)).toHaveLength(2);
  await filter.fill('v030');
  await expect(page.locator('#workspace-count')).toHaveText('1 of 120 variables');
  await expect(page.locator('#workspace')).toContainText('v030');
  await page.clock.fastForward(11000);
  await page.locator('#run').click();
  await expect(page.locator('#workspace')).toContainText('2 values');
});

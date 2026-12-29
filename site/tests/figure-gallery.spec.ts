import { test, expect } from 'playwright/test';

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 568 });
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ body: 'stub' }));
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: `
      const svg = n => '<svg width="960" height="560" xmlns="http://www.w3.org/2000/svg"><title>'+n+'</title></svg>';
      self.onmessage = ({data:{id,type,code}}) => {
        const figures = Array.from({length:16}, (_,i) => ({id:i+1,svg:svg(i+1)}));
        if (code === 'replace') {
          figures[0].svg = svg(99);
          figures.pop();
        }
        const result = type === 'workspace' ? [] : {output:code, figures, ms:1};
        self.postMessage({id,result:JSON.stringify(result)});
      } `
  }));
  await page.goto('/try/');
  await page.locator('#editor').fill('initial');
  await page.locator('#editor').press('Control+Enter');
  await expect(page.locator('.figure-open')).toHaveCount(16);
  await expect(page.locator('#run')).toBeEnabled();
});

test('gallery defers distant thumbnails while navigation and downloads use every plot', async ({ page }) => {
  const cards = page.locator('.figure-open');
  const last = cards.last().locator('img');
  const download = page.locator('.figure-card a').last();
  const url = await download.getAttribute('href');
  expect(url).toMatch(/^blob:/);
  await expect(last).not.toBeInViewport();
  expect(await last.getAttribute('src')).toBeNull();
  await cards.first().press('Enter');
  await page.keyboard.press('ArrowLeft');
  await expect(page.locator('#figure-dialog')).toHaveAccessibleName('Figure 16');
  await expect(page.locator('#figure-download')).toHaveAttribute('href', url!);
  await expect(page.locator('#figure-large')).toHaveAttribute('src', url!);
  await page.keyboard.press('Escape');
  await cards.last().scrollIntoViewIfNeeded();
  await expect(last).toHaveAttribute('src', url!);
  await expect(last).toBeVisible();
  await expect.poll(() => last.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(960);
  await page.locator('#reset').click();
  await expect(cards).toHaveCount(0);
  expect(await page.evaluate(url => fetch(url).then(() => true, () => false), url!)).toBe(false);
});

test('gallery restores focus to a replaced opener when the enlarged plot closes in the same run', async ({ page }) => {
  await page.evaluate(() => {
    const post = Worker.prototype.postMessage;
    Worker.prototype.postMessage = function (...args: unknown[]) {
      const send = () => Reflect.apply(post, this, args);
      if ((args[0] as {type: string}).type === 'run') window.addEventListener('resumeRun', send, { once:true });
      else send();
    };
  });
  await page.locator('#editor').fill('replace');
  await page.locator('#editor').press('Control+Enter');
  const first = page.locator('.figure-open').first();
  await first.click();
  await page.keyboard.press('ArrowLeft');
  await expect(page.locator('#figure-dialog')).toHaveAccessibleName('Figure 16');
  await page.evaluate(() => window.dispatchEvent(new Event('resumeRun')));
  await expect(page.locator('.figure-open')).toHaveCount(15);
  await expect(page.locator('#figure-dialog')).toBeHidden();
  await expect(first).toBeFocused();
});

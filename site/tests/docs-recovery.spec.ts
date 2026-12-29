import { expect, test, type Page } from 'playwright/test';

test.use({ viewport: { width: 390, height: 680 } });

async function settle(page: Page) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    for (let i = 0; i < 4; i++) await new Promise(resolve => requestAnimationFrame(resolve));
  });
}

for (const focus of ['result', 'search']) {
  test('Forward preserves the viewed row with an offscreen ' + focus + ' focused', async ({ page }) => {
    await page.goto('/');
    await page.goto('/docs/');
    const links = page.locator('#functions-list a');
    await page.locator('#function-all').click();
    const anchor = links.nth(2000);
    await expect(anchor).toBeAttached();
    const previous = focus === 'search' ? page.locator('#function-search') : links.nth(60);
    if (focus === 'search') await previous.focus();
    await anchor.evaluate(el => el.scrollIntoView({ block: 'center' }));
    await settle(page);
    await expect(previous).toBeFocused();
    await expect(previous).not.toBeInViewport();
    const top = await anchor.evaluate(el => el.getBoundingClientRect().top);
    await page.goBack();
    await expect(page).toHaveURL('/');
    await page.goForward();
    await expect(page).toHaveURL('/docs/');
    await expect(anchor).toBeAttached();
    await settle(page);
    await expect(anchor).toBeInViewport();
    expect(Math.abs(await anchor.evaluate(el => el.getBoundingClientRect().top) - top)).toBeLessThanOrEqual(8);
    await expect(previous).not.toBeFocused();
  });
}

test('Back restores a clicked result even if search kept focus during the click', async ({ page }) => {
  await page.goto('/docs/');
  const search = page.locator('#function-search');
  await search.fill('plot');
  const result = page.locator('#functions-list a').nth(4);
  const href = await result.getAttribute('href');
  // Reproduce a browser that doesn't transfer focus on pointer activation.
  await result.evaluate(link => link.addEventListener('mousedown', e => e.preventDefault()));
  await result.click();
  await expect(page).toHaveURL(href!);
  await page.goBack();
  await expect(search).toHaveValue('plot');
  await expect(result).toBeFocused();
  await expect(result).toBeInViewport();
});

for (const action of ['Escape', 'reload']) {
  test(action + ' discards the previous query across a same-page fragment and history jump', async ({ page }) => {
    await page.goto('/docs/');
    const input = page.locator('#function-search');
    await input.fill('sin');
    await input.press('Enter');
    await expect(page).toHaveURL('/docs/functions/sin/');
    await page.goBack();
    await expect(input).toHaveValue('sin');
    if (action === 'Escape') await input.press('Escape');
    else await page.reload();
    await expect(input).toHaveValue('');
    await page.locator('footer a[href="/docs/#functions"]').click();
    await expect(page).toHaveURL('/docs/#functions');
    await page.locator('#functions-list a').first().click();
    await expect(page).toHaveURL(/\/docs\/functions\//);
    // Let evaluate return before navigation destroys the old document.
    await Promise.all([
      page.waitForURL('/docs/'),
      page.evaluate(() => { setTimeout(() => history.go(-2), 0); }),
    ]);
    await expect(input).toBeVisible();
    await settle(page);
    await expect(input).toHaveValue('');
    await expect(page.locator('#functions-list li')).toHaveCount(60);
  });
}

test('Show all reports the first added page while the remaining rows are pending', async ({ page }) => {
  await page.goto('/docs/');
  const counts = await page.locator('#function-all').evaluate(button => {
    (button as HTMLButtonElement).click();
    return {
      rows: document.getElementById('functions-list')!.childElementCount,
      label: document.getElementById('search-count')!.textContent,
      hidden: document.getElementById('function-actions')!.hidden,
    };
  });
  expect(counts.rows).toBe(120);
  expect(counts.label).toContain('Showing ' + counts.rows + ' of ');
  expect(counts.hidden).toBe(true);
  await expect(page.locator('#search-count')).toHaveText(/^\d{1,3}(,\d{3})* functions$/);
});

test('search shortcut and reverse Tab keep the search label and focus outline visible', async ({ page }) => {
  await page.goto('/docs/');
  const search = page.locator('#function-search');
  const first = page.locator('#functions-list a').first();
  const label = page.locator('label[for="function-search"]');
  for (const key of ['/', 'Shift+Tab']) {
    await first.focus();
    await search.evaluate(el => window.scrollBy(0, el.getBoundingClientRect().top - 2));
    await page.keyboard.press(key);
    await expect(search).toBeFocused();
    await settle(page);
    await expect(label).toBeInViewport({ ratio: 1 });
    expect(await search.evaluate(el => el.getBoundingClientRect().top)).toBeGreaterThanOrEqual(6);
  }
});

test('Show all yields between batches and leaves native Find access to the whole directory', async ({ page }) => {
  await page.goto('/docs/');
  const state = await page.locator('#function-all').evaluate(async button => {
    const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
    const list = document.getElementById('functions-list')!;
    const status = document.getElementById('search-count')!;
    const total = Number(status.textContent!.replaceAll(',', '').match(/of (\d+)/)![1]);
    button.scrollIntoView({ block: 'center' });
    await frame();
    (button as HTMLButtonElement).click();
    const start = list.childElementCount;
    const first = document.activeElement!;
    const top = first.getBoundingClientRect().top;
    await frame();
    await frame();
    const middle = list.childElementCount;
    const nativeFind = first.dispatchEvent(new KeyboardEvent('keydown', {
      bubbles: true, cancelable: true, key: 'f', ctrlKey: true,
    }));
    await frame();
    const links = [...list.querySelectorAll('a')];
    return {
      total, start, middle, nativeFind, final: links.length,
      unique: new Set(links.map(a => a.href)).size, busy: status.hasAttribute('aria-busy'),
      drift: Math.abs(first.getBoundingClientRect().top - top), focused: first === document.activeElement,
      last: links.at(-1)!.innerText.split('\n'),
    };
  });
  expect(state.middle).toBeGreaterThan(state.start);
  expect(state.middle).toBeLessThan(state.total);
  expect(state.nativeFind).toBe(true);
  expect(state.final).toBe(state.total);
  expect(state.unique).toBe(state.total);
  expect(state.busy).toBe(false);
  expect(state.focused).toBe(true);
  expect(state.drift).toBeLessThanOrEqual(1);
  expect(state.last.filter(Boolean)).toHaveLength(2);
});

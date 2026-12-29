import { test, expect } from 'playwright/test';
import { readFile } from 'node:fs/promises';

test('the console labels binary sizes and submillisecond runs accurately', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: `onmessage=({data:{id,type,code}})=>postMessage({id,result:JSON.stringify(
      type==="run"?{output:"ok",ms:Number(code)}:[])})`,
  }));
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ body: Buffer.alloc(1048576) }));
  await page.goto('/try/');
  await expect.soft(page.locator('#editor-note')).toContainText('64 KiB');
  for (const [elapsed, label] of [['0', '<1 ms'], ['0.75', '<1 ms'], ['1', '1 ms'], ['2.7', '3 ms']]) {
    await page.locator('#editor').fill(elapsed);
    await page.locator('#run').click();
    await expect(page.locator('#run-status')).toHaveText('Done · ' + label);
  }
  await expect(page.locator('#loading-label')).toContainText('1.0 MiB');
});

test('large output pages preserve the exact text, final error, keyboard focus and Reset', async ({ page, browserName }) => {
  await page.setViewportSize({ width: 320, height: 568 });
  const text = Array.from({ length: 1401 }, (_, i) => 'row ' + i + '    😀').join('\n');
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: 'onmessage=({data:{id,type,code}})=>postMessage({id,result:JSON.stringify(type==="run"?{output:code==="short"?"ok":' +
      JSON.stringify(text) + ',error:code==="short"?null:"Last diagnostic",ms:1}:[])})'
  }));
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ body: 'stub' }));
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const output = page.locator('#command-output');
  const picker = page.getByRole('combobox', { name: 'Output page' });
  const back = page.getByRole('button', { name: 'Previous output page' });
  const forward = page.getByRole('button', { name: 'Next output page' });
  await editor.fill('long');
  await page.locator('#run').click();
  await expect(output.locator('.error')).toHaveText('Last diagnostic');
  expect(await output.locator('pre').first().evaluate(el => el.textContent!.split('\n').length)).toBeLessThan(520);
  await expect(picker).toHaveValue('3');
  await expect(output.locator('.error')).toBeInViewport();
  await page.setViewportSize({ width: 640, height: 320 });
  await expect.poll(() => output.evaluate(el => el.scrollHeight - el.clientHeight - el.scrollTop)).toBeLessThan(2);
  await page.evaluate(() => { document.documentElement.style.fontSize = '32px'; });
  await expect.poll(() => output.evaluate(el => el.scrollHeight - el.clientHeight - el.scrollTop)).toBeLessThan(2);
  await page.evaluate(() => { document.documentElement.style.fontSize = ''; });
  await page.setViewportSize({ width: 320, height: 568 });
  await expect(forward).toBeDisabled();
  await back.press('Enter');
  await expect(picker).toHaveValue('2');
  await back.press('Enter');
  await expect(forward).toBeFocused();
  await expect(back).toBeDisabled();
  await expect(output.locator('.error')).toHaveCount(0);
  expect(await output.evaluate(el => el.scrollTop)).toBe(0);
  const parts = [await output.locator('pre').textContent()];
  if (browserName === 'chromium') {
    await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
    await output.press('ControlOrMeta+a');
    await output.press('ControlOrMeta+c');
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(parts[0]);
  }
  for (const n of [2, 3]) {
    await forward.press('Enter');
    await expect(picker).toHaveValue(String(n));
    parts.push(await output.locator('pre').first().textContent());
  }
  expect(parts.join('')).toBe(text);
  await expect(back).toBeFocused();
  const [download] = await Promise.all([
    page.waitForEvent('download'), page.getByRole('link', { name: 'Save output' }).click(),
  ]);
  expect(await readFile(await download.path(), 'utf8')).toBe(text + '\nLast diagnostic');
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(320);
  await picker.selectOption('1');
  await editor.fill('short');
  await picker.press('Control+Enter');
  await expect(output).toHaveText('ok');
  await expect(output).toBeFocused();
  await expect(picker).toBeHidden();
  await editor.fill('long');
  await page.locator('#run').click();
  await expect(picker).toBeVisible();
  await page.locator('#reset').click();
  await expect(picker).toBeHidden();
  await expect(output).toHaveText('Session reset.');
});

test('wide output pages keep Unicode and carriage-return line breaks intact', async ({ page }) => {
  const wide = 'w'.repeat(65535) + '😀';
  const rest = ('r\r').repeat(511) + 'pair\r\n';
  const text = wide + rest + 'last';
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: 'onmessage=({data:{id,type}})=>postMessage({id,result:JSON.stringify(type==="run"?{output:' +
      JSON.stringify(text) + ',ms:1}:[])})'
  }));
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ body: 'stub' }));
  await page.goto('/try/');
  await page.locator('#run').click();
  const picker = page.getByRole('combobox', { name: 'Output page' });
  const output = page.locator('#command-output');
  await expect(picker).toHaveValue('3');
  expect(await output.textContent()).toBe('last');
  await picker.selectOption('1');
  expect(await output.textContent()).toBe(wide);
  await picker.selectOption('2');
  expect(await output.textContent()).toBe(rest);
  // A lone CR in a DOM text node doesn't create a visible line break.
  expect(await output.evaluate(el => el.scrollHeight)).toBeGreaterThan(8000);
  await output.press('ControlOrMeta+a');
  expect(await output.evaluate(el => {
    const selection = window.getSelection();
    return selection && el.contains(selection.anchorNode) && el.contains(selection.focusNode) &&
      selection.getRangeAt(0).cloneContents().textContent;
  })).toBe(rest);
  // A resize while reading an earlier page must not jump back to the end.
  await page.setViewportSize({ width: 620, height: 320 });
  await expect.poll(() => output.evaluate(el => el.scrollTop)).toBe(0);
});

test('large page numbers fit at 200% text size and holding Enter cannot reverse direction', async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 568 });
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: `onmessage=({data:{id,type}})=>postMessage({id,result:JSON.stringify(
      type==="run"?{output:"\\n".repeat(1048576),ms:1}:[])})`,
  }));
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ body: 'stub' }));
  await page.goto('/try/');
  await page.evaluate(() => { document.documentElement.style.fontSize = '32px'; });
  const editor = page.locator('#editor');
  expect.soft(await editor.evaluate(el => el.getBoundingClientRect().height)).toBeGreaterThanOrEqual(8.5 * 32);
  await page.locator('#run').click();
  const picker = page.getByRole('combobox', { name: 'Output page' });
  await expect(picker).toHaveValue('2048');
  const heights = await page.locator('#output-pages :is(button, select)').evaluateAll(
    controls => controls.map(control => control.getBoundingClientRect().height)
  );
  expect.soft(heights).toHaveLength(3);
  expect.soft(Math.max(...heights) - Math.min(...heights)).toBeLessThanOrEqual(1);
  await expect(picker).toBeInViewport({ ratio: 1 });
  await expect(page.locator('#back-to-editor')).toBeInViewport({ ratio: 1 });
  const fits = await picker.evaluate((select: HTMLSelectElement) => {
    const context = document.createElement('canvas').getContext('2d')!;
    context.font = getComputedStyle(select).font;
    return context.measureText(select.selectedOptions[0].text).width + 24 <= select.clientWidth;
  });
  expect(fits).toBe(true);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(320);
  const output = page.locator('#command-output');
  await expect(output).toHaveAttribute('aria-live', 'off');
  await expect(output).toHaveAccessibleDescription(/Page 2048 of 2048/);
  await picker.selectOption('2');
  await page.locator('#output-previous').focus();
  await page.keyboard.down('Enter');
  await page.keyboard.down('Enter');
  await page.keyboard.up('Enter');
  await expect(page.locator('#output-next')).toBeFocused();
  await expect(picker).toHaveValue('1');
  await expect(output).toHaveAccessibleDescription(/Page 1 of 2048/);
  await page.locator('#reset').click();
  await expect(output).toHaveAttribute('aria-live', 'polite');
  await expect(output).toHaveAccessibleDescription('Ready');
});

test('opt-in report excerpts separate diagnostics and preserve Unicode at the length limit', async ({ page, context }) => {
  const excerpts: string[] = [];
  await context.route('https://github.com/**', route => {
    if (route.request().isNavigationRequest()) excerpts.push(new URL(route.request().url()).searchParams.get('got')!);
    return route.fulfill({ contentType: 'text/html', body: 'Local issue form' });
  });
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: `onmessage=({data:{id,type,code}})=>postMessage({id,result:JSON.stringify(
      type==="run"?{output:code==="short"?"before":"x".repeat(1482)+"😀more",error:"Last diagnostic",ms:1}:[])})`,
  }));
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ body: 'stub' }));
  await page.goto('/try/');
  await page.locator('.report-options summary').click();
  for (const code of ['short', 'long']) {
    await page.locator('#editor').fill(code);
    await page.locator('#run').click();
    await expect(page.locator('#run-status')).toHaveText('Error');
    const count = excerpts.length;
    await page.locator('#report-with-code').click();
    await expect.poll(() => excerpts.length).toBe(count + 1);
  }
  expect(excerpts[0]).toBe('before\nLast diagnostic');
  expect(excerpts[1].length).toBeLessThanOrEqual(1500);
  expect(excerpts[1]).toMatch(/^x+…\nLast diagnostic$/);
});

test('a worker failure stays visible and downloadable after a full diagnostic', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: `onmessage=({data:{id,type}})=>postMessage({id,result:JSON.stringify(
      type==="run"?{output:"r\\n".repeat(550),error:"a".repeat(8300),ms:1}:[])})`,
  }));
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ body: 'stub' }));
  await page.goto('/try/');
  await page.locator('#run').click();
  const diagnostic = page.locator('#command-output .error');
  await expect(diagnostic).toContainText('[Error message truncated]');
  await expect(page.locator('#run')).toBeEnabled();
  await page.workers()[0].evaluate(() => { setTimeout(() => { throw new Error('idle crash'); }, 0); });
  await expect(diagnostic).toContainText('The workspace was cleared.');
  const [download] = await Promise.all([
    page.waitForEvent('download'), page.getByRole('link', { name: 'Save output' }).click(),
  ]);
  const saved = await readFile(await download.path(), 'utf8');
  expect(saved.startsWith('r\n'.repeat(550))).toBe(true);
  expect(saved.endsWith(await diagnostic.innerText())).toBe(true);
});

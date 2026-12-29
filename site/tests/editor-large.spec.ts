import { expect, test, type Page } from 'playwright/test';

async function checkNumbers(page: Page, lines: number) {
  await expect.poll(() => page.evaluate(total => {
    const editor = document.querySelector<HTMLTextAreaElement>('#editor')!;
    const gutter = document.querySelector<HTMLElement>('#line-numbers')!;
    const labels = gutter.textContent!.split('\n').map(Number);
    if (labels.length > 128) return 'too many labels';
    if (Math.abs(gutter.scrollTop - editor.scrollTop) > 1) return 'scroll offsets differ';
    const stride = (editor.scrollHeight - 32) / total;
    // Test a line in the middle of the visible area against the actual
    // rendered number, including any rounding at fractional zoom.
    const index = Math.floor((editor.scrollTop + editor.clientHeight / 2 - 16) / stride);
    const position = labels.indexOf(index + 1);
    if (position < 0) return 'missing label';
    const range = document.createRange();
    const offset = labels.slice(0,position).reduce((n,x) => n + String(x).length + 1, 0);
    range.setStart(gutter.firstChild!, offset);
    range.setEnd(gutter.firstChild!, offset + 1);
    const label = range.getBoundingClientRect();
    const box = editor.getBoundingClientRect();
    const zoom = box.height / editor.offsetHeight;
    const center = (label.top + label.height / 2 - box.top) / zoom;
    const target = 16 + (index + 0.5) * stride - editor.scrollTop;
    if (Math.abs(target - center) > 4) return 'vertical drift ' + (target - center);
    if (labels.some((n, i) => n !== labels[0] + i || n > total)) return 'incorrect sequence';
    return 'aligned';
  }, lines)).toBe('aligned');
}

test('large scripts keep a bounded, aligned gutter through zoom, edits and replacement', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.getByRole('textbox', { name: 'Script', exact: true });
  const gutter = page.locator('#line-numbers');
  await expect(gutter).toHaveAttribute('aria-hidden', 'true');
  const script = 'x=1;\n' + '\n'.repeat(59999) + 'y=2;';
  // Playwright fill inserts one line at a time on some browsers.
  // Load the large document as one update, then use a real Enter below.
  await editor.evaluate((el: HTMLTextAreaElement, text) => {
    el.value = text;
    el.dispatchEvent(new InputEvent('input', { bubbles: true }));
  }, script);
  await editor.evaluate(el => { el.scrollTop = 0; });
  await checkNumbers(page, 60001);
  const width = await gutter.evaluate(el => el.clientWidth);
  await editor.evaluate(el => { el.scrollTop = el.scrollHeight / 2; });
  await checkNumbers(page, 60001);
  expect(await gutter.evaluate(el => el.clientWidth)).toBe(width);
  await page.evaluate(() => { document.body.style.zoom = '1.1'; });
  await editor.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await checkNumbers(page, 60001);
  await expect(gutter).toHaveText(/\n60001$/);
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(el.value.length, el.value.length));
  await editor.press('Enter');
  await checkNumbers(page, 60002);
  await expect(gutter).toHaveText(/\n60002$/);
  await expect(editor).toHaveValue(script + '\n');
  await page.locator('#example-picker').selectOption('1');
  await expect(gutter).toHaveText('1\n2\n3\n4\n5\n6');
  await expect(editor).toHaveValue(/linspace/);
  expect(await gutter.evaluate(el => el.scrollTop)).toBe(0);
});

test('a wide script keeps its full selectable text and independent horizontal scrolling', async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 640 });
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const script = '% ' + 'A'.repeat(60000) + '\n' + '\n'.repeat(500) + 'disp("😀")';
  await editor.fill(script);
  await editor.evaluate(el => { el.scrollLeft = el.scrollWidth; el.scrollTop = el.scrollHeight; });
  await checkNumbers(page, 502);
  expect(await editor.evaluate(el => el.scrollLeft)).toBeGreaterThan(100000);
  expect(await page.locator('#line-numbers').evaluate(el => el.scrollLeft)).toBe(0);
  await editor.press('ControlOrMeta+a');
  expect(await editor.evaluate((el: HTMLTextAreaElement) => el.value.slice(el.selectionStart, el.selectionEnd))).toBe(script);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(360);
});

test('Select All after a large paste preserves exact copy, reselect, Undo and Redo', async ({ page, context, browserName }) => {
  test.skip(browserName !== 'chromium', 'Clipboard permissions and the selection workaround are Chromium-specific.');
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const original = await editor.inputValue();
  const code = 'a = 1;\n' + '\n'.repeat(1500) + "disp('🦋')";
  await page.evaluate(text => navigator.clipboard.writeText(text), code);
  await editor.selectText();
  await editor.press('ControlOrMeta+v');
  await expect(editor).toHaveValue(code);
  for (let i = 0; i < 2; i++) {
    await page.evaluate(() => navigator.clipboard.writeText(''));
    await editor.press('ControlOrMeta+a');
    expect(await editor.evaluate((el: HTMLTextAreaElement) => [el.selectionStart, el.selectionEnd])).toEqual([0, code.length]);
    await editor.press('ControlOrMeta+c');
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(code);
    await editor.press('ArrowLeft');
  }
  await editor.press('ControlOrMeta+z');
  await expect(editor).toHaveValue(original);
  await editor.press('ControlOrMeta+Shift+z');
  await expect(editor).toHaveValue(code);
});

test('Select All uses the native shortcut when extending the selection is unsupported or incomplete', async ({ page, browserName }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const code = '\n'.repeat(1100) + 'x=1;';
  await editor.evaluate((el: HTMLTextAreaElement, script) => {
    el.value = script;
    el.dispatchEvent(new InputEvent('input', { bubbles: true }));
    el.addEventListener('keydown', event => {
      if (event.key === 'a') el.dataset.handled = String(event.defaultPrevented);
    });
  }, code);
  // Let the OS handle the other modifier, including Ctrl+A on macOS.
  await editor.press(process.platform === 'darwin' ? 'Control+a' : 'Meta+a');
  await expect(editor).toHaveAttribute('data-handled', 'false');
  await editor.press('ControlOrMeta+a');
  await expect(editor).toHaveAttribute('data-handled', String(browserName === 'chromium'));
  for (const incomplete of [true, false]) {
    await editor.press('ArrowLeft');
    await page.evaluate(incomplete => {
      Object.defineProperty(Selection.prototype, 'modify', {
        configurable: true,
        value: incomplete ? () => {} : undefined,
      });
    }, incomplete);
    await editor.press('ControlOrMeta+a');
    await expect(editor).toHaveAttribute('data-handled', 'false');
    expect(await editor.evaluate((el: HTMLTextAreaElement) => [el.selectionStart, el.selectionEnd])).toEqual([0, code.length]);
  }
});

test('Redo keeps the entire indented paste after starting with an empty editor', async ({ page, context, browserName }) => {
  test.skip(browserName !== 'chromium', 'Requires native browser clipboard permissions.');
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto('/try/');
  const editor = page.locator('#editor');
  for (const code of ['a=1;\nb=2;', 'x=1;\n'.repeat(1023) + 'y=2;', '😀\n'.repeat(135) + '\n']) {
    await editor.fill('');
    await page.evaluate(text => navigator.clipboard.writeText(text), code);
    await editor.press('Control+v');
    await editor.press('Control+a');
    await editor.press('Tab');
    const expected = code.replace(/^(?=.)/gm, '    ');
    expect(await editor.inputValue()).toBe(expected);
    expect(await editor.evaluate((el: HTMLTextAreaElement) =>
      [el.selectionStart, el.selectionEnd, el.selectionDirection])).toEqual([4, expected.length, 'forward']);
    await editor.press('Control+z');
    expect(await editor.inputValue()).toBe(code);
    await editor.press('Control+Shift+z');
    expect(await editor.inputValue()).toBe(expected);
    await editor.press('Control+z');
    await editor.press('Control+z');
    expect(await editor.inputValue()).toBe('');
  }
});

test('a final newline survives large clipboard replacements, selection, Undo and Redo', async ({ page, context, browserName }) => {
  test.skip(browserName !== 'chromium', 'Uses Chromium clipboard permissions.');
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto('/try/');
  const editor = page.locator('#editor');
  // A native replacement over the final newline can lose the entire script on Redo.
  const source = '% <img src=x> &amp;\t🐣\n'.repeat(1100) + '\n';
  for (const original of ['', 'existing\nscript\n']) {
    await editor.fill(original);
    await editor.selectText();
    await page.evaluate(text => navigator.clipboard.writeText(text), source.replaceAll('\n', '\r\n'));
    await editor.press('Control+v');
    expect(await editor.inputValue()).toBe(source);
    expect(await editor.evaluate((el: HTMLTextAreaElement) =>
      [el.selectionStart, el.selectionEnd, Math.abs(el.scrollHeight - el.clientHeight - el.scrollTop) < 2]
    )).toEqual([source.length, source.length, true]);
    await checkNumbers(page, 1102);
    await editor.press('Control+a');
    await page.evaluate(() => navigator.clipboard.writeText(''));
    await editor.press('Control+c');
    expect((await page.evaluate(() => navigator.clipboard.readText())).replaceAll('\r\n', '\n')).toBe(source);
    await editor.press('Control+z');
    expect(await editor.inputValue()).toBe(original);
    await editor.press('Control+Shift+z');
    expect(await editor.inputValue()).toBe(source);
  }
  await editor.press('Control+a');
  await page.evaluate(() => navigator.clipboard.writeText('界\n'.repeat(16385)));
  await editor.press('Control+v');
  await expect(page.locator('#toast')).toContainText('64 KiB');
  expect(await editor.inputValue()).toBe(source);
  expect(await editor.evaluate((el: HTMLTextAreaElement) => [el.selectionStart, el.selectionEnd]))
    .toEqual([0, source.length]);
});

test('rejecting an oversized composition leaves the previous paste undoable', async ({ page, context, browserName }) => {
  test.skip(browserName !== 'chromium', 'Uses Chromium IME and clipboard support.');
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto('/try/');
  const editor = page.locator('#editor');
  await editor.fill('disp(42);');
  await editor.press('Control+a');
  const text = '%' + 'a'.repeat(65534);
  await page.evaluate(code => navigator.clipboard.writeText(code), text);
  await editor.press('Control+v');
  const session = await context.newCDPSession(page);
  await session.send('Input.imeSetComposition', { text:'界', selectionStart:1, selectionEnd:1 });
  await session.send('Input.insertText', { text:'界' });
  await expect(page.locator('#toast')).toContainText('64 KiB');
  expect(await editor.inputValue()).toBe(text);
  await editor.press('Control+Shift+z');
  expect(await editor.inputValue()).toBe(text);
  await editor.press('Control+z');
  expect(await editor.inputValue()).toBe('disp(42);');
  await editor.press('Control+Shift+z');
  expect(await editor.inputValue()).toBe(text);
});

test('Cut after an empty-editor paste keeps both Undo steps and the earlier draft', async ({ page, context, browserName }) => {
  test.skip(browserName !== 'chromium', 'Uses Chromium clipboard permissions.');
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const undo = 'Control+z', redo = 'Control+Shift+z';
  for (const [key, text] of [['Control+x', 'x=1;\n'.repeat(150)], ['Backspace', '🐣\n% text'], ['Delete', 'short'], ['Control+x', '\nleading line']]) {
    await editor.fill('earlier draft');
    await editor.press('Control+a');
    await editor.press('Backspace');
    await page.evaluate(code => navigator.clipboard.writeText(code), text);
    const check = async (key: string, expected: string) => {
      await editor.press(key);
      expect(await editor.inputValue()).toBe(expected);
    };
    await check('Control+v', text);
    await editor.press('Control+a');
    await check(key, '');
    if (key === 'Control+x') expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(text);
    await check(undo, text);
    await check(undo, '');
    await check(undo, 'earlier draft');
    await check(redo, '');
    await check(redo, text);
    await check(redo, '');
    await check(undo, text);
    await check(undo, '');
    await check(redo, text);
    await check('k', text + 'k');
    await check(undo, text);
    await check(undo, '');
    await check(redo, text);
    await check(redo, text + 'k');
  }
});

import { test, expect } from 'playwright/test';
import { plainCodeHash } from '../src/lib/share';

test('Tab is a single undoable edit with a fallback for restricted browsers', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  await editor.fill('');
  await page.keyboard.type('abc');
  await editor.press('Tab');
  await expect(editor).toHaveValue('abc    ');
  await editor.press('Control+z');
  await expect(editor).toHaveValue('abc');
  await editor.press('Control+Shift+z');
  await expect(editor).toHaveValue('abc    ');
  await editor.fill('first\nsecond');
  await editor.selectText();
  await editor.press('Tab');
  await expect(editor).toHaveValue('    first\n    second');
  await editor.press('Control+z');
  await expect(editor).toHaveValue('first\nsecond');
  await page.evaluate(() => Object.defineProperty(document, 'execCommand', { value: undefined }));
  await editor.selectText();
  await editor.press('Tab');
  await expect(editor).toHaveValue('    first\n    second');
});

test('Tab indents selected lines without losing code or touching the next line', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  await editor.fill('abc\ndef\nghi');
  await editor.evaluate((control: HTMLTextAreaElement) => control.setSelectionRange(1, 8, 'backward'));
  await editor.press('Tab');
  await expect(editor).toHaveValue('    abc\n    def\nghi');
  expect(await editor.evaluate((control: HTMLTextAreaElement) =>
    [control.selectionStart, control.selectionEnd, control.selectionDirection])).toEqual([5, 16, 'backward']);
  await expect(page.locator('#line-numbers')).toHaveText('1\n2\n3');
  await editor.evaluate((control: HTMLTextAreaElement) => {
    control.maxLength = control.value.length;
    control.select();
  });
  await editor.press('Tab');
  await expect(editor).toHaveValue('    abc\n    def\nghi');
});

test('large workspace stays searchable and reruns preserve unchanged previews', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: `
      let runs = 0, visible = 1205;
      const rows = Array.from({length:1205}, (_, i) => ({
        name:'v'+String(i).padStart(4,'0'), size:[1,1], class:i===1204?'uint8':'double',
        value:i===1204?'a'.repeat(4094)+'😀x':String(i)
      }));
      self.onmessage = ({data}) => {
        if (data.type==='run') {
          rows[0].value = String(++runs);
          visible = data.code==='empty' ? 0 : data.code==='short' ? 14 : rows.length;
        }
        const long = data.code==='long';
        const svg = '<svg xmlns="http://www.w3.org/2000/svg"><title>'+ (long?'new':'old') +'</title></svg>';
        const result = data.type==='workspace' ? rows.slice(0,visible) : {
          output:long?'a'.repeat(1048575)+'😀x':'ok', error:long?'Line 42 failed':null,
          figures:Array.from({length:long?17:1},(_,id)=>({id:id+1,svg})),ms:2
        };
        self.postMessage({id:data.id,result:JSON.stringify(result)});
      };`
  }));
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({
    contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0])
  }));
  await page.goto('/try/');
  const run = page.locator('#run');
  const first = page.locator('#workspace tr').first();
  const filter = page.locator('#workspace-filter');
  const count = page.locator('#workspace-count');
  const image = page.locator('.figure-card img').first();
  await run.click();
  await expect(count).toHaveText('1–50 of 1205 variables');
  await expect(page.locator('#workspace tr')).toHaveCount(50);
  await expect(first.locator('td').last()).toHaveText('1');
  const row = await first.elementHandle();
  const url = await image.getAttribute('src');
  expect(url).toMatch(/^blob:/);
  await run.click();
  await expect(first.locator('td').last()).toHaveText('2');
  expect(await first.evaluate((current, original) => current === original, row)).toBe(true);
  await expect(image).toHaveAttribute('src', url!);
  await page.setViewportSize({ width:320, height:844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await page.locator('.figure-open').click();
  const enlarged = page.locator('#figure-large');
  await expect(enlarged).toBeVisible();
  expect((await enlarged.boundingBox())!.width).toBeGreaterThan((await image.boundingBox())!.width);
  await page.keyboard.press('Escape');
  const viewport = page.locator('.table-scroll');
  await viewport.evaluate(el => { el.scrollTop = 500; el.scrollLeft = el.scrollWidth; });
  expect(await viewport.evaluate(el => el.scrollLeft)).toBeGreaterThan(0);
  await page.locator('#workspace-next').click();
  await expect(first).toContainText('v0050');
  expect(await viewport.evaluate(el => [el.scrollTop, el.scrollLeft])).toEqual([0, 0]);
  await page.locator('#workspace-previous').press('Enter');
  await expect(first).toContainText('v0000');
  const next = page.locator('#workspace-next');
  await expect(next).toBeFocused();
  expect(await next.evaluate(button => button.dispatchEvent(new KeyboardEvent('keydown', {
    key: 'Enter', repeat: true, bubbles: true, cancelable: true
  })))).toBe(false);
  await page.evaluate(() => { document.documentElement.style.fontSize = '32px'; });
  for (const element of await page.locator('.table-scroll th, #workspace-pages button').all()) {
    expect(await element.evaluate(el => {
      const range = document.createRange();
      range.selectNodeContents(el);
      return range.getClientRects().length;
    })).toBe(1);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await page.evaluate(() => { document.documentElement.style.removeProperty('font-size'); });
  // After inspecting a wide value, a new search should reveal the name again.
  await viewport.evaluate(el => { el.scrollLeft = el.scrollWidth; });
  expect(await viewport.evaluate(el => el.scrollLeft)).toBeGreaterThan(0);
  for (const query of ['v1204', 'UINT8']) {
    await filter.fill(query);
    expect(await viewport.evaluate(el => el.scrollLeft)).toBe(0);
    await expect(count).toHaveText('1 of 1205 variables');
    await expect(first).toContainText('v1204');
    expect(await first.locator('td').last().evaluate(el => el.textContent?.slice(-2))).toBe('a…');
    await expect(page.locator('#workspace-pages')).toBeHidden();
  }
  await filter.fill('nothing');
  await expect(first).toHaveText('No matching variables.');
  await filter.fill('');
  await expect(first).toContainText('v0000');
  await page.locator('#editor').fill('short');
  await page.locator('#workspace-next').press('Control+Enter');
  await expect(filter).toBeFocused();
  await page.locator('#editor').fill('empty');
  await filter.press('Control+Enter');
  await expect(page.locator('.table-scroll')).toBeFocused();
  await expect(count).toHaveText('0 variables');
  await page.locator('#editor').fill('long');
  await page.locator('.figure-open').press('Control+Enter');
  await expect(page.locator('#command-output .error')).toHaveText('Line 42 failed');
  expect(await page.locator('#command-output pre').first().evaluate(el => el.textContent?.slice(-64)))
    .toMatch(/a+\n\[Output truncated at 1,048,576 UTF-16 code units\]$/);
  await expect(image).not.toHaveAttribute('src', url!);
  await expect(page.locator('.figure-open').first()).toBeFocused();
  await expect(page.locator('#figure-note')).toContainText('16 of 17');
  await page.locator('#reset').click();
  await expect(first).toHaveText('Workspace is empty.');
  await expect(filter).toBeHidden();
  await expect(page.locator('.figure-card')).toHaveCount(0);
  await expect(page.locator('#figure-note')).toBeHidden();
});

test('browsing shared scripts preserves the local draft and identifies previous output', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'' }));
  await page.setViewportSize({ width:320, height:640 });
  await page.goto('/try/?keep=1');
  const editor = page.locator('#editor');
  const status = page.locator('#run-status');
  const restore = page.locator('#restore-script');
  const results = page.getByRole('button', { name:'View results' });
  const output = page.locator('#command-output');
  await editor.fill('disp(123)');
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(5, 8, 'backward'));
  await expect(results).toBeHidden();
  for (const code of ['disp(42)', 'disp(55)']) {
    await page.evaluate(hash => { location.hash = hash; }, plainCodeHash(code));
    await expect(editor).toHaveValue(code);
    await expect(status).toHaveText(/Done .*1 figure .*preview/);
  }
  await expect(results).toBeInViewport();
  await expect(output).not.toBeInViewport();
  await results.press('Enter');
  await expect(output).toBeFocused();
  await expect(output).toBeInViewport();
  await expect(page).toHaveURL(/#code=/);
  await restore.press('Enter');
  await expect(editor).toHaveValue('disp(123)');
  expect(await editor.evaluate((el: HTMLTextAreaElement) =>
    [el.selectionStart, el.selectionEnd, el.selectionDirection])).toEqual([5, 8, 'backward']);
  await expect(page).toHaveURL('/try/?keep=1');
  await expect(status).toHaveText('Previous run');
  await expect(results).toHaveAccessibleDescription('Previous run');
  await restore.press('Enter');
  await expect(editor).toHaveValue('disp(55)');
  await expect(status).toContainText('Done');
  await editor.press('Tab');
  await expect(status).toHaveText('Previous run');
  await editor.press('Control+z');
  await expect(status).toContainText('Done');
  for (const control of [restore, page.locator('#example-picker')]) {
    await control.press('Control+Enter');
    await expect(page.locator('#run')).toBeEnabled();
    await expect(control).toBeFocused();
  }
});

test('phone links reveal text, plot-only output and errors without taking focus', async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 600 });
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript', body: `
      self.onmessage = ({ data: { type, code, id } }) => {
        const plot = code === 'plot(1:3)';
        const result = type === 'workspace' ? [] : {
          output: plot ? '' : '42', ms: 2,
          figures: plot ? [{id: 1, svg: '<svg xmlns="http://www.w3.org/2000/svg"/>'}] : []
        };
        self.postMessage({ id, result: JSON.stringify(result) });
      } `
  }));
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({ body: 'stub' }));
  await page.goto('/try/' + plainCodeHash('disp(42)'));
  const output = page.locator('#command-output');
  await expect(output).toHaveText('42');
  await expect(output).toBeInViewport();
  expect(await page.evaluate(() => document.activeElement === document.body)).toBe(true);
  await page.locator('#back-to-editor').click();
  await expect(page.locator('#editor')).toBeFocused();

  await page.goto('/try/?example=plot' + plainCodeHash('plot(1:3)'));
  await expect(page.locator('.figure-open')).toBeInViewport();
  expect(await page.evaluate(() => document.activeElement === document.body)).toBe(true);
  await page.goto('/try/?example=invalid#code=bad');
  await expect(output.locator('.error')).toContainText('Invalid share link');
  await expect(output.locator('.error')).toBeInViewport();
});

test('phone auto-runs respect scrolling and edits during the download', async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 600 });
  await page.route('**/engine/worker.js', route => route.fulfill({ status: 404, body: '' }));
  for (const edit of [false, true]) {
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    await page.route('**/engine/worker.js', async route => {
      await gate;
      await route.fallback();
    }, { times: 1 });
    await page.goto('/try/?edit=' + edit + plainCodeHash('disp(42)'));
    await expect(page.locator('#stop')).toBeEnabled();
    const editor = page.locator('#editor');
    if (edit) await editor.fill('disp(7)');
    else await page.evaluate(() => window.scrollTo(0, 90));
    release();
    await expect(page.locator('#run-status')).toHaveText(edit ? 'Previous run' : /Done/);
    await expect(page.locator('#command-output')).not.toBeInViewport();
    if (edit) {
      await expect(editor).toBeFocused();
      await expect(editor).toHaveValue('disp(7)');
    } else expect(await page.evaluate(() => window.scrollY)).toBe(90);
  }
});

test('an edit during loading keeps earlier output out of a report for the new script', async ({ page, context }) => {
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  await page.route('**/engine/worker.js', async route => {
    await gate;
    await route.fulfill({ status:404, body:'' });
  });
  await context.route('https://github.com/**', route => route.abort());
  await page.goto('/try/');
  await page.locator('#run').click();
  await page.locator('#editor').fill('disp(7)');
  release();
  await expect(page.locator('#command-output')).toContainText('55');
  await expect(page.locator('#run-status')).toHaveText('Previous run');
  await page.locator('.report-options summary').click();
  const request = context.waitForEvent('request', req => req.url().startsWith('https://github.com/'));
  await page.locator('#report-with-code').click();
  const form = new URL((await request).url());
  expect(form.searchParams.get('script')).toContain(plainCodeHash('disp(7)'));
  expect(form.searchParams.get('got')).toBe('');
});

test('navigation during a run keeps the latest link, respects Stop and preserves later edits', async ({ page }) => {
  // Hold the initial download until both same-document navigations have fired.
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType:'text/javascript', body:`
      self.onmessage = ({data}) => {
        if (data.code === 'hold') return;
        const result = data.type === 'workspace' ? [] : { output:data.code, error:null, figures:[], ms:1 };
        self.postMessage({id:data.id, result:JSON.stringify(result)});
      } `
  }));
  await page.route('**/engine/matrust_web_bg.wasm', async route => {
    await gate;
    await route.fulfill({ contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0]) });
  });
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const stop = page.locator('#stop');
  const navigate = (script: string) => page.evaluate(hash => new Promise<void>(resolve => {
    window.addEventListener('hashchange', () => resolve(), { once:true });
    location.hash = hash;
  }), plainCodeHash(script));
  await editor.fill('original');
  await editor.press('Control+Enter');
  await expect(stop).toBeEnabled();
  await navigate('intermediate');
  await navigate('latest');
  release();
  await expect(page.locator('#command-output')).toHaveText('latest');
  await expect(editor).toHaveValue('latest');
  await expect(stop).toBeDisabled();
  await editor.fill('hold');
  await editor.press('Control+Enter');
  await navigate('load only');
  await stop.click();
  await expect(editor).toHaveValue('load only');
  await expect(page.locator('#run-status')).toHaveText('Stopped');
  await editor.fill('hold');
  await editor.press('Control+Enter');
  await navigate('another script');
  await editor.fill('keep my edit');
  await stop.click();
  await expect(page.locator('#toast')).toHaveText('Kept your edits. Reload the page to load the shared script.');
  await expect(editor).toHaveValue('keep my edit');
  // The advice must work: the link loads, and the edit stays recoverable.
  await page.reload();
  await expect(editor).toHaveValue('another script');
  await expect(stop).toBeDisabled();
  await page.locator('#restore-script').click();
  await expect(editor).toHaveValue('keep my edit');
});

test('phone layout reveals results, keeps matrix rows whole and workspace cells readable', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType:'text/javascript', body:`
      const row = '    3.5017    0.1001    0.6003    2.6013    1.9009    2.4012';
      self.onmessage = ({data}) => {
        const result = data.type === 'workspace'
          ? [{name:'flag',class:'logical',size:'1x1',value:'true'}]
          : {output:[row,row,row].join('\\n'),error:'Long diagnostic '.repeat(20),ms:1,
             figures:[{id:1,svg:'<svg xmlns="http://www.w3.org/2000/svg"/>'}]};
        self.postMessage({id:data.id,result:JSON.stringify(result)});
      };`
  }));
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({
    contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0])
  }));
  await page.setViewportSize({ width:320, height:640 });
  await page.goto('/try/');
  const output = page.locator('#command-output');
  // A keyboard run from the editor must not move the page away from the caret.
  await page.locator('#editor').press('Control+Enter');
  await expect(output.locator('pre')).toHaveCount(2);
  await expect(page.locator('#run')).toBeEnabled();
  await expect(output).not.toBeInViewport();
  await page.locator('#run').click();
  await expect(output).toBeInViewport();
  expect(await output.locator('pre').first().evaluate(el => el.getBoundingClientRect().height)).toBeLessThan(80);
  expect(await output.evaluate(el => el.scrollWidth > el.clientWidth)).toBe(true);
  expect(await output.locator('.error').evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  expect(await page.locator('#workspace td').nth(1).evaluate(el => el.getBoundingClientRect().height)).toBeLessThan(50);
  for (const target of ['.report-options summary', '.figure-card figcaption a']) {
    expect((await page.locator(target).boundingBox())!.height).toBeGreaterThanOrEqual(44);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});

test('reset and example changes keep one recoverable script on the page', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const picker = page.locator('#example-picker');
  const restore = page.getByRole('button', { name: 'Restore previous script' });
  await expect(restore).toBeHidden();
  const code = 'values = [1 2 3];\nsum(values)';
  await editor.fill(code);
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(2, 5));
  await picker.selectOption({ index: 1 });
  await picker.selectOption({ index: 2 });
  await restore.click();
  await expect(editor).toBeFocused();
  await expect(editor).toHaveValue(code);
  await expect(picker).toHaveValue('0');
  expect(await editor.evaluate((el: HTMLTextAreaElement) => [el.selectionStart, el.selectionEnd])).toEqual([2, 5]);
  await page.locator('#reset').click();
  await expect(editor).not.toHaveValue(code);
  await editor.fill('x = 4;');
  await restore.click();
  await expect(editor).toHaveValue(code);
  await restore.click();
  await expect(editor).toHaveValue('x = 4;');
  await page.reload();
  await expect(restore).toBeHidden();
});

test('phone keyboard flow keeps focus visible when revealing results or hiding controls', async ({ page }) => {
  const gate = () => {
    let release!: () => void;
    const wait = new Promise<void>(resolve => { release = resolve; });
    return { wait, release };
  };
  const resetGate = gate();
  const slowGate = gate();
  const menuGate = gate();
  let holdWasm: Promise<void> | undefined;
  await page.route('**/gate/reset', async route => { await resetGate.wait; await route.fulfill({ body:'' }); });
  await page.route('**/gate/slow', async route => { await slowGate.wait; await route.fulfill({ body:'' }); });
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: `
      self.onmessage = ({data}) => {
        if (data.type === 'reset') {
          fetch('/gate/reset').then(() => self.postMessage({id:data.id,result:'ok'}));
          return;
        }
        const finish = () => {
          const output = data.code === 'tall'
            ? Array.from({length:25}, (_, i) => 'row ' + i).join('\\n')
            : 'ok';
          const result = data.type === 'workspace' ? [] : {output, error:null, figures:[], ms:1};
          self.postMessage({id:data.id,result:JSON.stringify(result)});
        };
        if (data.code === 'slow') fetch('/gate/slow').then(finish);
        else finish();
      };`
  }));
  await page.route('**/engine/matrust_web_bg.wasm', async route => {
    if (holdWasm) await holdWasm;
    await route.fulfill({ contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0]) });
  });
  await page.setViewportSize({ width:320, height:640 });
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const run = page.locator('#run');
  const output = page.locator('#command-output');
  const results = page.locator('#view-results');
  const restore = page.locator('#restore-script');

  // Modifier+Tab shortcuts must not insert spaces into the editor.
  await editor.fill('abc');
  await editor.press('Alt+Tab');
  await editor.press('Meta+Tab');
  await expect(editor).toHaveValue('abc');

  // Tall output on a phone scrolls #run above the viewport; focus follows to #command-output.
  await editor.fill('tall');
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(1, 3, 'backward'));
  await run.press('Enter');
  await expect(output).toContainText('row 24');
  await expect(run).toBeEnabled();
  await expect(output).toBeInViewport();
  await expect(output).toBeFocused();
  const back = page.getByRole('button', { name:'Back to editor' });
  await expect(back).toBeInViewport({ ratio:1 });
  await page.keyboard.press('Tab');
  await expect(back).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(editor).toBeFocused();
  await expect(editor).toBeInViewport({ ratio:1 });
  await expect(run).toBeInViewport({ ratio:1 });
  expect(await editor.evaluate((el: HTMLTextAreaElement) =>
    [el.selectionStart, el.selectionEnd, el.selectionDirection])).toEqual([1, 3, 'backward']);

  // On a tablet the first few rows may already be visible. Reveal the last
  // rows as well, then keep the toolbar in reach after rotating the phone.
  for (const [width, height] of [[768, 1024], [640, 320]]) {
    await page.setViewportSize({ width, height });
    await page.evaluate(() => window.scrollTo(0, 0));
    await run.click();
    await expect(output).toBeInViewport({ ratio:1 });
    await expect(back).toBeInViewport({ ratio:1 });
    await back.click();
    await expect(editor).toBeFocused();
    await expect(editor).toBeInViewport({ ratio:1 });
    await expect(run).toBeInViewport({ ratio:1 });
  }
  await page.setViewportSize({ width:320, height:640 });

  // Hiding a focused #view-results button on Reset keeps focus in the editor.
  await page.locator('#reset').click();
  await expect(page.locator('#reset')).toBeDisabled();
  await results.focus();
  resetGate.release();
  await expect(page.locator('#reset')).toBeEnabled();
  await expect(results).toBeHidden();
  await expect(back).toBeHidden();
  await expect(editor).toBeFocused();

  // Hiding a focused #restore-script button via hashchange keeps focus in the editor.
  await editor.fill('my draft');
  await page.locator('#example-picker').selectOption({ index:1 });
  await restore.focus();
  await page.evaluate(hash => { location.hash = hash; }, plainCodeHash('my draft'));
  await expect(restore).toBeHidden();
  await expect(editor).toBeFocused();

  // Moving focus to another control or opening a dialog while running suppresses auto-scroll.
  await page.evaluate(() => window.scrollTo(0, 0));
  await editor.fill('slow');
  await run.click();
  await expect(run).toBeDisabled();
  await page.locator('#share').focus();
  slowGate.release();
  await expect(run).toBeEnabled();
  expect(await page.evaluate(() => window.scrollY)).toBe(0);
  await expect(page.locator('#share')).toBeFocused();

  holdWasm = menuGate.wait;
  await page.goto('/try/');
  await run.click();
  await expect(run).toBeDisabled();
  await page.locator('#menu-toggle').click();
  await expect(page.locator('#mobile-menu')).toBeVisible();
  menuGate.release();
  await expect(run).toBeEnabled();
  expect(await page.evaluate(() => window.scrollY)).toBe(0);
  await expect(page.locator('#menu-close')).toBeFocused();
});

test('a link matching a local edit preserves that draft and its selection on the next navigation', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'' }));
  await page.goto('/try/');
  const editor = page.locator('#editor');
  await editor.fill('older');
  await page.locator('#reset').click();
  await editor.fill('disp(123)');
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(5, 8, 'backward'));
  for (const code of ['disp(123)', 'disp(456)']) {
    await page.evaluate(hash => new Promise<void>(resolve => {
      window.addEventListener('hashchange', () => resolve(), { once:true });
      location.hash = hash;
    }), plainCodeHash(code));
    await expect(editor).toHaveValue(code);
    await expect(page.locator('#run-status')).toContainText('Done');
  }
  await page.locator('#restore-script').click();
  await expect(editor).toHaveValue('disp(123)');
  expect(await editor.evaluate((el: HTMLTextAreaElement) =>
    [el.selectionStart, el.selectionEnd, el.selectionDirection])).toEqual([5, 8, 'backward']);
});

test('Reset supersedes unfinished sharing and older link loads; Stop prevents a late auto-run', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const reset = page.locator('#reset');
  const initial = await editor.inputValue();
  // Pass bytes through unchanged and hold the final read until the next action.
  await page.evaluate(() => {
    class HeldStream extends TransformStream {
      constructor() {
        super({ flush: () => new Promise<void>(resolve => {
          document.documentElement.dataset.waiting = 'yes';
          window.addEventListener('release-code', () => resolve(), { once:true });
        }) });
      }
    }
    for (const name of ['CompressionStream', 'DecompressionStream']) {
      Object.defineProperty(window, name, { value:HeldStream });
    }
  });
  const release = () => page.evaluate(() => {
    delete document.documentElement.dataset.waiting;
    window.dispatchEvent(new Event('release-code'));
    return new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
  });
  const load = async (code: string) => {
    await page.evaluate(hash => { location.hash = hash; }, plainCodeHash(code).replace('v1.', 'v1z.'));
    await expect(page.locator('html')).toHaveAttribute('data-waiting', 'yes');
  };
  await editor.fill('local');
  await page.locator('#share').click();
  await expect(page.locator('html')).toHaveAttribute('data-waiting', 'yes');
  await reset.click();
  await release();
  await expect(page).toHaveURL('/try/');
  await expect(editor).toHaveValue(initial);
  await editor.fill('second');
  await load('older link');
  await reset.click();
  await release();
  await expect(editor).toHaveValue(initial);
  await expect(page).toHaveURL('/try/');
  await page.locator('#restore-script').click();
  await expect(editor).toHaveValue('second');
  await load('load only');
  await page.route('**/engine/worker.js', route => route.abort());
  await page.evaluate(() => {
    document.querySelector<HTMLButtonElement>('#run')!.click();
    document.querySelector<HTMLButtonElement>('#stop')!.click();
  });
  await release();
  await expect(editor).toHaveValue('load only');
  await expect(page.locator('#run-status')).toHaveText('Stopped');
  await expect(page.locator('#command-output')).toContainText('Execution stopped');
});

test('a second Enter on Run cannot trigger Stop and discard workspace variables', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType:'text/javascript', body:`
    self.onmessage = ({ data }) => {
      if (data.code === 'hold') return;
      const result = data.type === 'workspace' ? [] : {output:'ok', error:null, figures:[], ms:1};
      self.postMessage({ id:data.id, result:JSON.stringify(result) });
    } `
  }));
  await page.route('**/engine/matrust_web_bg.wasm', route => route.fulfill({
    contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0])
  }));
  await page.goto('/try/');
  const run = page.locator('#run');
  const stop = page.locator('#stop');
  await page.locator('#editor').fill('hold');
  await run.press('Enter');
  await expect(stop).toBeEnabled();
  await page.keyboard.press('Enter');
  await page.keyboard.down('Enter');
  await page.keyboard.down('Enter');
  await page.keyboard.up('Enter');
  await expect(run).toBeFocused();
  await expect(run).toBeDisabled();
  await expect(stop).toBeEnabled();
  await expect(page.locator('#command-output')).not.toContainText('Workspace cleared');
  await page.keyboard.press('Tab');
  await expect(stop).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.locator('#command-output')).toContainText('Execution stopped');
  await expect(run).toBeFocused();
});

test('Back and reload recover the selected example and local edits without running them', async ({ page }) => {
  let requests = 0;
  await page.route('**/engine/**', route => { requests++; return route.abort(); });
  await page.goto('/try/');
  const picker = page.locator('#example-picker');
  const editor = page.locator('#editor');
  await picker.selectOption({ index:3 });
  const example = await editor.inputValue();
  await page.goto('/docs/');
  await page.goBack();
  await expect(picker).toHaveValue('3');
  await expect(editor).toHaveValue(example);
  const draft = '% edited locally\nanswer=42;';
  await editor.fill(draft);
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(2, 7, 'backward'));
  await page.reload();
  await expect(picker).toHaveValue('3');
  await expect(editor).toHaveValue(draft);
  expect(await editor.evaluate((el: HTMLTextAreaElement) =>
    [el.selectionStart, el.selectionEnd, el.selectionDirection])).toEqual([2, 7, 'backward']);
  await expect(page.locator('#run-status')).toHaveText('Ready');
  expect(requests).toBe(0);
});

test('shared code stays separate from local edits after reload', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'' }));
  const code = 'disp(7)';
  await page.goto('/try/' + plainCodeHash(code));
  const editor = page.locator('#editor');
  await expect(editor).toHaveValue(code);
  await expect(page.locator('#run-status')).toContainText('Done');
  await editor.fill('myLocalEdit=42;');
  await page.reload();
  await expect(editor).toHaveValue(code);
  await expect(page.locator('#run-status')).toContainText('Done');
  await page.locator('#restore-script').click();
  await expect(editor).toHaveValue('myLocalEdit=42;');
  await expect(page).toHaveURL('/try/');
});

test('restricted session storage still allows in-page script recovery', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, 'sessionStorage', { get() { throw new Error('Disabled'); } });
  });
  await page.goto('/try/');
  const editor = page.locator('#editor');
  await editor.fill('disp(3)');
  await page.locator('#example-picker').selectOption({ index:1 });
  await page.locator('#restore-script').click();
  await expect(editor).toHaveValue('disp(3)');
  await page.reload();
  await expect(page.locator('#run')).toBeEnabled();
});

const storedDraft = 'matrust.try.draft.v1';

test('reload during IME composition recovers the last committed script and selection', async ({ page, browserName }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const code = '%' + 'a'.repeat(65535);
  await editor.fill(code);
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(65534, 65536, 'backward'));
  const text = '日本語入力';
  if (browserName === 'chromium') {
    const session = await page.context().newCDPSession(page);
    await session.send('Input.imeSetComposition', { text, selectionStart:text.length, selectionEnd:text.length });
  } else {
    await editor.evaluate((el: HTMLTextAreaElement, text) => {
      el.dispatchEvent(new CompositionEvent('compositionstart'));
      el.setRangeText(text, el.selectionStart, el.selectionEnd, 'end');
      el.dispatchEvent(new InputEvent('input', { inputType:'insertCompositionText', isComposing:true }));
    }, text);
  }
  expect((await editor.inputValue()).endsWith(text)).toBe(true);
  // A save scheduled by the previous edit may fire while composing.
  await expect.poll(() => page.evaluate(key =>
    JSON.parse(sessionStorage.getItem(key) ?? 'null')?.script?.code.length, storedDraft)).toBe(code.length);
  await page.reload();
  expect(await editor.inputValue()).toBe(code);
  expect(await editor.evaluate((el: HTMLTextAreaElement) =>
    [el.selectionStart, el.selectionEnd, el.selectionDirection])).toEqual([65534, 65536, 'backward']);
});

test('a stored draft must fit the UTF-8 budget before Restore offers it', async ({ page }) => {
  await page.addInitScript(key => {
    const script = { code:'界'.repeat(22000), example:0, start:0, end:0, direction:'none' };
    sessionStorage.setItem(key, JSON.stringify({example:0, edited:true, script}));
  }, storedDraft);
  await page.goto('/try/');
  await expect(page.locator('#run')).toBeEnabled();
  await expect(page.locator('#restore-script')).toBeHidden();
  await page.reload();
  expect(await page.locator('#editor').inputValue()).not.toContain('界');
});

test('edits survive a tab that ends without pagehide, and discarded edits stay gone', async ({ page }) => {
  // A discarded tab gets no unload events. Hide them from the page.
  await page.addInitScript(() => {
    for (const type of ['pagehide', 'visibilitychange']) {
      window.addEventListener(type, event => event.stopImmediatePropagation(), true);
    }
  });
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const picker = page.locator('#example-picker');
  const restore = page.locator('#restore-script');
  const stored = () => page.evaluate(key => sessionStorage.getItem(key), storedDraft);
  const initial = await editor.inputValue();
  await editor.fill('kept = 1;');
  await expect.poll(stored).toContain('kept = 1;');
  await page.reload();
  await expect(editor).toHaveValue('kept = 1;');
  // Replacing the script must update the slot too, not resume the old edit.
  await picker.selectOption({ index:1 });
  const example = await editor.inputValue();
  await expect.poll(stored).toContain('"edited":false');
  await page.reload();
  await expect(picker).toHaveValue('1');
  await expect(editor).toHaveValue(example);
  await restore.click();
  await expect(editor).toHaveValue('kept = 1;');
  await editor.fill(initial);
  await expect.poll(stored).toBeNull();
  await page.reload();
  await expect(editor).toHaveValue(initial);
  await expect(restore).toBeHidden();
});

test('hiding the tab saves at once and cancels the pending save', async ({ page }) => {
  await page.goto('/try/');
  const result = await page.evaluate(async key => {
    const editor = document.querySelector<HTMLTextAreaElement>('#editor')!;
    const edit = (code: string) => {
      editor.value = code;
      editor.dispatchEvent(new Event('input', { bubbles:true }));
    };
    Object.defineProperty(document, 'visibilityState', { value:'hidden', configurable:true });
    edit('hidden = 1;');
    document.dispatchEvent(new Event('visibilitychange'));
    const hidden = sessionStorage.getItem(key);
    edit('left = 1;');
    window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted:true }));
    const left = sessionStorage.getItem(key);
    sessionStorage.removeItem(key);
    await new Promise(resolve => setTimeout(resolve, 1000));
    return { hidden, left, late:sessionStorage.getItem(key) };
  }, storedDraft);
  expect(result.hidden).toContain('hidden = 1;');
  expect(result.left).toContain('left = 1;');
  expect(result.late).toBeNull();
});

test('Skip to content keeps the shared link for a reload', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'' }));
  await page.setViewportSize({ width:320, height:640 });
  const hash = plainCodeHash('disp(7)');
  await page.goto('/try/' + hash);
  const editor = page.locator('#editor');
  const main = page.locator('#main');
  const skip = page.locator('.skip-link');
  await expect(page.locator('#run-status')).toContainText('Done');
  await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
  await expect(editor).not.toBeInViewport();
  await skip.focus();
  await page.keyboard.press('Enter');
  await expect(main).toBeFocused();
  await expect(page.getByRole('heading', { level:1 })).toBeInViewport();
  await expect(page).toHaveURL('/try/' + hash);
  await page.reload();
  await expect(editor).toHaveValue('disp(7)');
  // Modified clicks keep their browser meaning.
  expect(await skip.evaluate(link => {
    let prevented = true;
    window.addEventListener('click', event => { prevented = event.defaultPrevented; event.preventDefault(); }, { once:true });
    link.dispatchEvent(new MouseEvent('click', { bubbles:true, cancelable:true, ctrlKey:true }));
    return prevented;
  })).toBe(false);
});

test('Back starts with an empty workspace filter', async ({ page }) => {
  await page.goto('/try/');
  const filter = page.locator('#workspace-filter');
  await filter.evaluate((control: HTMLInputElement) => { control.hidden = false; });
  await filter.fill('stale');
  await page.goto('/docs/');
  await page.goBack();
  await expect(page.locator('#run')).toBeEnabled();
  await expect(filter).toHaveValue('');
});

test('Ctrl or Command Enter on a link does not run the script', async ({ page }) => {
  let requests = 0;
  await page.route('**/engine/**', route => { requests++; return route.abort(); });
  await page.goto('/try/');
  // Record the console's decision, then keep the browser from opening a tab.
  await page.evaluate(() => {
    window.addEventListener('keydown', event => {
      if (event.key !== 'Enter') return;
      document.documentElement.dataset.prevented = String(event.defaultPrevented);
      event.preventDefault();
    });
  });
  for (const shortcut of ['Control+Enter', 'Meta+Enter']) {
    await page.evaluate(() => { delete document.documentElement.dataset.prevented; });
    await page.locator('.skip-link').press(shortcut);
    await expect(page.locator('html')).toHaveAttribute('data-prevented', 'false');
  }
  await expect(page.locator('#run-status')).toHaveText('Ready');
  expect(requests).toBe(0);
});

test('the picker names a shared script so that any example can replace it', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'' }));
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const picker = page.locator('#example-picker');
  const restore = page.locator('#restore-script');
  const selected = () => picker.evaluate((el: HTMLSelectElement) => el.selectedOptions[0]?.text);
  const basics = await editor.inputValue();
  expect(await selected()).toBe('Basics');
  await page.evaluate(hash => { location.hash = hash; }, plainCodeHash('disp(7)'));
  await expect(editor).toHaveValue('disp(7)');
  await expect(page.locator('#run-status')).toContainText('Done');
  expect(await selected()).toBe('Shared script');
  await editor.fill('a=42;');
  expect(await selected()).toBe('Edited script');
  await editor.fill('disp(7)');
  expect(await selected()).toBe('Shared script');
  await picker.selectOption({ index:0 });
  await expect(editor).toHaveValue(basics);
  await expect(page).toHaveURL('/try/');
  expect(await selected()).toBe('Basics');
  await restore.click();
  await expect(editor).toHaveValue('disp(7)');
  expect(await selected()).toBe('Shared script');
  await page.reload();
  await expect(editor).toHaveValue('disp(7)');
  expect(await selected()).toBe('Shared script');
  await editor.fill('a=42;');
  expect(await selected()).toBe('Edited script');
  await picker.selectOption({ index:0 });
  await restore.click();
  await expect(editor).toHaveValue('a=42;');
  expect(await selected()).toBe('Edited script');
  await page.reload();
  await expect(editor).toHaveValue('a=42;');
  expect(await selected()).toBe('Edited script');
  await page.locator('#reset').click();
  await expect(editor).toHaveValue(basics);
  expect(await selected()).toBe('Basics');
});

test('result shortcuts keep focus when rotating and keyboard runs report offscreen results', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'' }));
  await page.setViewportSize({ width:375, height:380 });
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const results = page.locator('#view-results');
  const restore = page.locator('#restore-script');
  await editor.fill('disp(7)');
  await page.locator('#example-picker').selectOption('1');
  await editor.focus();
  await editor.press('Control+Enter');
  await expect(page.locator('#toast')).toContainText('Done');
  await expect(editor).toBeFocused();
  await expect(results).toBeVisible();
  await expect(restore).toBeVisible();
  const a = (await results.boundingBox())!, b = (await restore.boundingBox())!;
  expect(b.x - (a.x + a.width) >= 8 || b.y - (a.y + a.height) >= 8).toBe(true);
  await results.focus();
  await page.setViewportSize({ width:1024, height:720 });
  await expect(results).toBeHidden();
  await expect(page.locator('#command-output')).toBeFocused();
  await page.setViewportSize({ width:375, height:380 });
  const back = page.locator('#back-to-editor');
  await expect(back).toBeVisible();
  await back.focus();
  await page.setViewportSize({ width:1024, height:720 });
  await expect(back).toBeHidden();
  await expect(editor).toBeFocused();
});

test('sharing an edit keeps a subsequent undo recoverable on reload', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'' }));
  const original = 'alpha=11;', updated = 'beta=22;';
  await page.goto('/try/' + plainCodeHash(original));
  const editor = page.locator('#editor');
  await expect(page.locator('#run-status')).toContainText('Done');
  await editor.fill(updated);
  await page.locator('#share').click();
  await expect(page).toHaveURL('/try/' + plainCodeHash(updated));
  // Returning to the original text is now an edit relative to the new URL.
  await editor.fill(original);
  await page.reload();
  await expect(editor).toHaveValue(updated);
  await expect(page.locator('#run-status')).toContainText('Done');
  await page.locator('#restore-script').click();
  await expect(editor).toHaveValue(original);
});

test('Back to a plain URL retains an open shared script without running it on reload', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'' }));
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const code = 'alpha=11;';
  await page.evaluate(hash => { location.hash = hash; }, plainCodeHash(code));
  await expect(page.locator('#run-status')).toContainText('Done');
  await page.goBack();
  await expect(page).toHaveURL('/try/');
  await expect(editor).toHaveValue(code);
  await page.reload();
  await expect(editor).toHaveValue(code);
  await expect(page.locator('#run-status')).toHaveText('Ready');
});

test('reloading the URL of the saved draft keeps its selection and example', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'' }));
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const picker = page.locator('#example-picker');
  await picker.selectOption('3');
  const code = 'beta=13;';
  await editor.fill(code);
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(1, 4, 'backward'));
  await page.locator('#share').click();
  await expect(page).toHaveURL('/try/' + plainCodeHash(code));
  await page.reload();
  await expect(page.locator('#run-status')).toContainText('Done');
  await expect(editor).toHaveValue(code);
  expect(await editor.evaluate((el: HTMLTextAreaElement) =>
    [el.selectionStart, el.selectionEnd, el.selectionDirection])).toEqual([1, 4, 'backward']);
  await page.locator('#reset').click();
  await expect(picker).toHaveValue('3');
});

test('over-budget paste keeps the previous selection and script recoverable', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  // Copy inside the browser so the native paste goes through its normal edit path.
  await editor.fill('abcde');
  await editor.selectText();
  await editor.press('Control+c');
  const code = 'x'.repeat(65536 - 4) + 'end';
  await editor.fill(code);
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(0, 2, 'backward'));
  await editor.press('Control+v');
  await expect(page.locator('#toast')).toContainText('64 KiB');
  await page.reload();
  expect(await editor.evaluate((el: HTMLTextAreaElement) => [
    el.value === 'x'.repeat(65536 - 4) + 'end', el.selectionStart, el.selectionEnd, el.selectionDirection
  ])).toEqual([true, 0, 2, 'backward']);
  // Replacing four characters leaves exactly enough space.
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(0, 4));
  await editor.press('Control+v');
  expect(await editor.inputValue()).toBe('abcde' + code.slice(4));
});

test('UTF-8 limits cover single and multi-line Tab edits with and without native insertion', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  for (const fallback of [false, true]) {
    if (fallback) await page.evaluate(() => Object.defineProperty(document, 'execCommand', { value: undefined }));
    for (const selected of [false, true]) {
      const added = selected ? 8 : 4;
      const atLimit = '😀'.repeat(16380) + 'x'.repeat(14 - added) + '\ny';
      await editor.fill(atLimit + 'z');
      if (selected) await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(0, el.value.length, 'backward'));
      await editor.press('Tab');
      await expect(page.locator('#toast')).toContainText('64 KiB');
      expect(await editor.inputValue()).toBe(atLimit + 'z');
      if (selected) expect(await editor.evaluate((el: HTMLTextAreaElement) => el.selectionDirection)).toBe('backward');
      await editor.fill(atLimit);
      if (selected) await editor.selectText();
      await editor.press('Tab');
      expect(await editor.inputValue()).toBe(selected ? '    ' + atLimit.replace('\n', '\n    ') : atLimit + '    ');
    }
  }
});

test('an oversized text insertion cannot leave a runnable prefix', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  await editor.fill('disp(1)');
  await editor.selectText();
  await page.keyboard.insertText('x'.repeat(65537));
  await expect(page.locator('#toast')).toContainText('64 KiB');
  await expect(editor).toHaveValue('disp(1)');
  await editor.selectText();
  await page.keyboard.insertText('😀'.repeat(16384));
  await editor.press('a');
  expect(await editor.inputValue()).toBe('😀'.repeat(16384));
});

test('restoring an unedited preview twice keeps the local draft across links and reload', async ({ page }) => {
  await page.route('**/engine/worker.js', route => route.fulfill({ status:404, body:'' }));
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const restore = page.locator('#restore-script');
  const local = 'local = 12;';
  await editor.fill(local);
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(1, 5, 'backward'));
  for (const code of ['x=22;', 'y=33;']) {
    await page.evaluate(hash => { location.hash = hash; }, plainCodeHash(code));
    await expect(editor).toHaveValue(code);
    await expect(page.locator('#run-status')).toContainText('Done');
    await restore.click();
    await expect(editor).toHaveValue(local);
    await restore.click();
    await expect(editor).toHaveValue(code);
  }
  await page.reload();
  await restore.click();
  await expect(editor).toHaveValue(local);
  expect(await editor.evaluate((el: HTMLTextAreaElement) =>
    [el.selectionStart, el.selectionEnd, el.selectionDirection])).toEqual([1, 5, 'backward']);
});

test('resuming a cached console cannot overwrite a newer draft from this tab', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  await editor.fill('old=1;');
  // Playwright normally disables the back/forward cache. Model the real
  // lifecycle with a different console saving a script between the events.
  const code = 'newer=2;';
  await page.evaluate(({key, code}) => {
    window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true }));
    sessionStorage.setItem(key, JSON.stringify({example: 0, edited: true,
      script: {code, start: 2, end: 4, direction: 'forward', example: 0}}));
    window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }));
  }, { key: storedDraft, code });
  await expect(editor).toHaveValue('old=1;');
  await expect(page.locator('#restore-script')).toBeVisible();
  await page.reload();
  await expect(editor).toHaveValue(code);
  await editor.fill('newest=3;');
  await page.reload();
  await expect(editor).toHaveValue('newest=3;');
});

test('an abandoned beforeinput cannot roll back a later script or composition', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  await editor.evaluate(el => el.dispatchEvent(new InputEvent('beforeinput', { inputType: 'insertReplacementText' })));
  await page.locator('#example-picker').selectOption('1');
  const code = await editor.inputValue();
  for (const composition of [false, true]) {
    const result = await editor.evaluate((el: HTMLTextAreaElement, composition) => {
      el.setSelectionRange(2, 5, 'backward');
      if (composition) el.dispatchEvent(new CompositionEvent('compositionstart'));
      el.dispatchEvent(new InputEvent('beforeinput', { inputType: 'insertReplacementText', isComposing: composition }));
      el.setRangeText('界'.repeat(22000), 2, 5, 'end');
      el.dispatchEvent(new InputEvent('input', { isComposing: composition }));
      if (composition) el.dispatchEvent(new CompositionEvent('compositionend'));
      return [el.value, el.selectionStart, el.selectionEnd, el.selectionDirection];
    }, composition);
    expect(result).toEqual([code, 2, 5, 'backward']);
    await expect(page.locator('#toast')).toContainText('64 KiB');
  }
});

test('block indentation skips blank lines and keeps markup, tabs and Unicode literal through Undo', async ({ page }) => {
  await page.goto('/try/');
  const editor = page.locator('#editor');
  const line = '% <img src=x onerror=alert(1)> &amp;\t😀';
  const code = '\n' + (line + '\n\n').repeat(70) + 'tail';
  const edited = '\n' + ('    ' + line + '\n\n').repeat(70) + 'tail';
  await editor.evaluate((el: HTMLTextAreaElement, text) => {
    el.value = text;
    el.dispatchEvent(new Event('input'));
    el.focus();
    el.setSelectionRange(0, text.length - 4, 'backward');
  }, code);
  await editor.press('Tab');
  expect(await editor.inputValue()).toBe(edited);
  expect(await editor.evaluate((el: HTMLTextAreaElement) =>
    [el.selectionStart, el.selectionEnd, el.selectionDirection])).toEqual([0, edited.length - 4, 'backward']);
  await editor.press('Control+z');
  expect(await editor.inputValue()).toBe(code);
  await editor.press('Control+Shift+z');
  expect(await editor.inputValue()).toBe(edited);
});

test('short screens keep Stop in place through loading, running and cancellation', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', { value: undefined });
  });
  await page.route('**/engine/worker.js', route => route.fulfill({
    contentType: 'text/javascript', body: "self.onmessage = ({data}) => { if (data.type === 'version') postMessage({id:data.id,result:'test'}); };"
  }));
  let release!: () => void;
  const ready = new Promise<void>(resolve => { release = resolve; });
  await page.route('**/engine/matrust_web_bg.wasm', async route => {
    await ready;
    await route.fulfill({contentType:'application/wasm', body:Buffer.from([0,97,115,109,1,0,0,0])});
  });
  await page.setViewportSize({width:320,height:256});
  await page.goto('/try/');
  const run = page.locator('#run');
  const stop = page.locator('#stop');
  await page.evaluate(async () => {
    await document.fonts.ready;
    document.querySelector('#run')!.scrollIntoView({block:'center'});
  });
  const before = (await stop.boundingBox())!;
  try {
    await run.click();
    await expect(page.locator('#engine-loading')).toBeVisible();
    await expect(stop).toBeInViewport({ratio:1});
    expect((await stop.boundingBox())!.y).toBeCloseTo(before.y, 0);
  } finally { release(); }
  await expect(page.locator('#editor-status')).toBeVisible();
  await expect(page.locator('#editor-status')).toHaveText('Running…');
  await stop.click();
  await expect(page.locator('#toast')).toHaveText('Stopped. Workspace cleared.');
  await page.locator('#share').click();
  await expect(page.locator('#toast')).toContainText('address bar');
  expect((await page.locator('#toast').boundingBox())!.height).toBeLessThan(90);
  for (const width of [320, 820, 1280]) {
    await page.setViewportSize({ width, height: width === 320 ? 256 : 360 });
    expect((await page.locator('.editor-shell').boundingBox())!.height).toBeLessThanOrEqual(width === 320 ? 256 : 360);
  }
});

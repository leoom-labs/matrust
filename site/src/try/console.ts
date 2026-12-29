import { trackEmptyPaste } from './paste-history';
import { appendOutput, clearOutput, output, outputExcerpt } from './output';
import { EngineClient } from './engine-client';
import { clearFigures, renderFigures, closeFigure } from './figures';
import { createWorkspace } from './workspace';
import { examples } from './examples';
import { encodeCode, decodeCode, MAX_CODE_BYTES } from '../lib/share';
import { copyText, toast } from '../lib/ui';
import { visitorPlatform } from '../lib/platform';
const editor = document.querySelector<HTMLTextAreaElement>('#editor')!;
const encoder = new TextEncoder();
// At most three UTF-8 bytes per UTF-16 unit. Most edits need no encoding.
function fitsScript(code: string) {
  return code.length * 3 <= MAX_CODE_BYTES ||
    (code.length <= MAX_CODE_BYTES && encoder.encode(code).length <= MAX_CODE_BYTES);
}
const picker = document.querySelector<HTMLSelectElement>('#example-picker')!;
const runButton = document.querySelector<HTMLButtonElement>('#run')!;
const stopButton = document.querySelector<HTMLButtonElement>('#stop')!;
const resetButton = document.querySelector<HTMLButtonElement>('#reset')!;
const restoreButton = document.querySelector<HTMLButtonElement>('#restore-script')!;
const viewResults = document.querySelector<HTMLButtonElement>('#view-results')!;
const backToEditor = document.querySelector<HTMLButtonElement>('#back-to-editor')!;
const status = document.querySelector<HTMLElement>('#run-status')!;
const gutter = document.querySelector<HTMLElement>('#line-numbers')!;
const editorStatus = document.querySelector<HTMLElement>('#editor-status')!;
const loading = document.querySelector<HTMLElement>('#engine-loading')!;
const progress = document.querySelector<HTMLProgressElement>('#engine-progress')!;
const label = document.querySelector<HTMLElement>('#loading-label')!;
const preview = document.querySelector<HTMLElement>('#preview-banner')!;
let busy = false;
let action = 0;
const client = new EngineClient(value => {
  loading.hidden = !value;
  if (!value) return;
  const text = value.preview ? 'Loading preview engine…' : value.total ? `Loading MatRust (about ${(value.total/1048576).toFixed(1)} MiB, once)` : 'Loading MatRust (measuring download size, once)…';
  // Progress arrives per chunk. Do not make screen readers repeat the label.
  if (label.textContent !== text) label.textContent = text;
  if (value.total) { progress.max = value.total; progress.value = Math.min(value.loaded, value.total); }
  else progress.removeAttribute('value');
}, value => { preview.hidden = !value; }, sessionFailed);
const workspace = createWorkspace(client, sessionFailed);
function sessionFailed(message: string) {
  lastRun = undefined;
  appendOutput('', message);
  workspace.clear();
  clearFigures();
  setBusy(false, 'Error');
}
let lineCount = 1;
let drawnFirst = 0, drawnEnd = 1;
function syncGutter() {
  const top = editor.scrollTop;
  let first = 0, end = lineCount;
  if (lineCount > 128) {
    if (!editor.clientHeight) return; // ResizeObserver will retry when visible.
    // Fractional zoom rounds each line in layout units. Even 0.01px per
    // row would put the last label hundreds of pixels away from the caret.
    const style = getComputedStyle(editor);
    const height = editor.scrollHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
    const stride = height / lineCount;
    // Move in blocks, keeping spare lines above and below the viewport.
    first = Math.max(0, Math.floor(top / stride / 32) * 32 - 16);
    end = Math.min(lineCount, first + 64 + Math.ceil(editor.clientHeight / stride));
    gutter.style.setProperty('--before-lines', first * stride + 'px');
    gutter.style.setProperty('--after-lines', (lineCount - end) * stride + 'px');
  }
  if (first !== drawnFirst || end !== drawnEnd) {
    gutter.textContent = Array.from({ length: end - first }, (_, i) => String(first + i + 1)).join('\n');
    drawnFirst = first;
    drawnEnd = end;
  }
  gutter.scrollTop = top;
}
function lineNumbers() {
  const code = editor.value;
  let lines = 1;
  for (let i = code.indexOf('\n'); i >= 0; i = code.indexOf('\n', i + 1)) lines++;
  if (lines !== lineCount) {
    if (lines > 128) {
      gutter.style.setProperty('--digits', String(lines).length + 'ch');
    } else if (lineCount > 128) {
      gutter.style.removeProperty('--digits');
      gutter.style.removeProperty('--before-lines');
      gutter.style.removeProperty('--after-lines');
    }
    lineCount = lines;
  }
  syncGutter();
}
new ResizeObserver(syncGutter).observe(editor);
let returnFocus: HTMLElement = runButton;
let lastRun: { code: string; message: string } | undefined;
function updateResultStatus() {
  if (linkedSource) {
    const option = picker.options[examples.length];
    const label = editor.value !== linkedSource.original ? 'Edited script' : 'Shared script';
    if (option.text !== label) option.text = label;
  }
  if (!lastRun) return;
  const message = editor.value === lastRun.code ? lastRun.message : 'Previous run';
  if (status.textContent !== message) status.textContent = message;
}
const stacked = matchMedia('(max-width: 50em)');
let hasResults = false;
function resultActions() {
  const hide = !stacked.matches || !hasResults;
  if (hide && document.activeElement === viewResults && hasResults) output.focus();
  else if (hide && (document.activeElement === backToEditor || document.activeElement === viewResults)) focusEditor();
  backToEditor.hidden = viewResults.hidden = hide;
}
stacked.addEventListener('change', resultActions);
function setBusy(value: boolean, message = value ? 'Running…' : 'Ready', autoRunLink = true) {
  const focused = document.activeElement;
  busy = value;
  editorStatus.textContent = value ? message : '';
  // Keep the activating button focused. Moving to Stop would turn a second
  // Enter into a destructive cancellation. Both handlers also check busy.
  runButton.setAttribute('aria-disabled', String(value));
  resetButton.setAttribute('aria-disabled', String(value));
  stopButton.disabled = !value;
  picker.disabled = value;
  restoreButton.disabled = value;
  if (value) {
    workspace.pause();
    lastRun = undefined;
  }
  if (lastRun) updateResultStatus();
  else status.textContent = message;
  if (!value) { hasResults = message !== 'Ready'; resultActions(); }
  // Disabling or hiding a focused button otherwise drops keyboard focus onto the page.
  if (value) {
    returnFocus = [resetButton, picker, restoreButton].find(control => control === focused) ?? runButton;
    if (focused === picker || focused === restoreButton) runButton.focus({ preventScroll: true });
  } else if (focused === stopButton || (focused === runButton && (returnFocus === picker || returnFocus === restoreButton))) {
    (returnFocus.hidden ? runButton : returnFocus).focus({ preventScroll: true });
  }
  if (!busy && pendingLink) void restore(pendingLink, autoRunLink);
}
// Results sit below the editor on narrow screens. Don't move the page if
// the reader has scrolled or moved on while the script ran.
function revealResults(from: number, plot?: HTMLElement) {
  const active = document.activeElement;
  if (window.scrollY !== from || document.querySelector('dialog[open]') || (active && active !== document.body && active !== runButton)) return;
  if (plot && stacked.matches) {
    plot.scrollIntoView({ block: 'center' });
    if (active === runButton) plot.focus({ preventScroll: true });
    return;
  }
  const panel = output.parentElement!;
  const bounds = output.getBoundingClientRect();
  if (bounds.top >= window.innerHeight - 48 || (viewResults.offsetWidth && bounds.bottom > window.innerHeight)) {
    panel.scrollIntoView({ block: panel.offsetHeight > window.innerHeight ? 'end' : 'nearest' });
    if (active === runButton) {
      const box = runButton.getBoundingClientRect();
      if (box.top < 0 || box.bottom > window.innerHeight) output.focus({ preventScroll: true });
    }
  }
}
viewResults.addEventListener('click', () => {
  output.focus({ preventScroll: true });
  const panel = output.parentElement!;
  panel.scrollIntoView({ block: panel.offsetHeight > window.innerHeight ? 'end' : 'start' });
});
function focusEditor() {
  editor.focus({ preventScroll: true });
  editor.closest('.editor-shell')!.scrollIntoView({ block: 'nearest' });
}
backToEditor.addEventListener('click', focusEditor);
async function run(trigger?: 'button' | SharedLink) {
  if (busy) return;
  const code = editor.value;
  if (!fitsScript(code)) { toast('Code exceeds the 64 KiB limit.'); return; }
  const current = ++action;
  // WebKit can finish scrolling a focused keyboard shortcut target after
  // click. Reveal Run before recording the user's starting scroll position.
  if (trigger === 'button' && document.activeElement === runButton && stacked.matches) {
    const rect = runButton.getBoundingClientRect();
    if (rect.top < 0 || rect.bottom > window.innerHeight) {
      runButton.scrollIntoView({ block: 'center', behavior: 'instant' });
    }
  }
  const from = window.scrollY;
  function reveal(plot?: HTMLElement) {
    if (trigger === 'button') revealResults(from, plot);
    else if (trigger) revealSharedResults(trigger, code, plot);
  }
  setBusy(true); clearOutput();
  try {
    const result = await client.run(code, true);
    if (current !== action) return;
    appendOutput(result.output || (result.error ? '' : 'Done.'), result.error);
    const { count, skipped, revealTarget } = renderFigures(result.figures ?? []);
    await workspace.refresh();
    if (current !== action) return;
    const plots = count ? ` · ${count} figure${count === 1 ? '' : 's'} open` : '';
    const omitted = skipped ? ` · ${skipped} preview${skipped === 1 ? '' : 's'} skipped` : '';
    const elapsed = result.ms < 1 ? '<1 ms' : `${Math.round(result.ms)} ms`;
    const message = result.error ? 'Error' : `Done · ${elapsed}${plots}${omitted}${preview.hidden ? '' : ' · preview'}`;
    lastRun = { code, message };
    setBusy(false, message);
    reveal(!result.error && !result.output?.trim() ? revealTarget : undefined);
  } catch (error) {
    if (current !== action) return;
    appendOutput('', error instanceof Error ? error.message : 'The engine could not run this script.');
    lastRun = { code, message: 'Error' };
    workspace.clear(); clearFigures(); setBusy(false, 'Error');
    reveal();
  }
}
for (const button of [runButton, resetButton, stopButton]) {
  button.addEventListener('keydown', event => {
    if (event.key === 'Enter' && event.repeat) event.preventDefault();
  });
}
runButton.addEventListener('click', () => { void run('button'); });
stopButton.addEventListener('click', () => {
  action++; client.stop(); setBusy(false, 'Stopped', false);
  appendOutput('', 'Execution stopped. Workspace cleared.'); workspace.clear(); clearFigures();
  const bounds = status.getBoundingClientRect();
  if (bounds.top >= innerHeight || bounds.bottom <= 0) toast('Stopped. Workspace cleared.');
});
type Draft = { code: string; example: number; start: number; end: number; direction: HTMLTextAreaElement['selectionDirection']; shared?: boolean; modified?: boolean };
let example = picker.selectedIndex;
// The extra last option names a script from a link, so that every example,
// including the first, is a real change in the picker.
// A restored script has no URL to recover from. Keep the picker state
// separate from sharedPreview, which controls whether a draft needs saving.
let linkedSource: { original?: string } | undefined;
function selectExample(index: number, shared: boolean, modified = false) {
  example = index;
  linkedSource = shared ? { original: modified ? undefined : editor.value } : undefined;
  picker.selectedIndex = shared ? examples.length : index;
}
let draft: Draft | undefined;
let sharedPreview: { code: string; hash: string } | undefined;
let shareAction = 0;
function currentScript(): Draft {
  return {
    code: editor.value, example, shared: !!linkedSource,
    modified: !!linkedSource && editor.value !== linkedSource.original,
    start: editor.selectionStart, end: editor.selectionEnd, direction: editor.selectionDirection,
  };
}

// One tab-local recovery slot. Only URL code may auto-run. An edited copy
// stays available via Restore when opening a link, even after a full reload.
const recoveryKey = 'matrust.try.draft.v1';
let saveTimer: number | undefined;
let storedOnLeave: string | null | undefined;
let staleScript: string | undefined;
function protectsDraft(code = editor.value) {
  // Restore can bring an unedited shared script back without its URL.
  // Browsing it again must not displace the local edit we just left.
  return !!draft && (code === linkedSource?.original || code === staleScript);
}
function saveScript() {
  clearTimeout(saveTimer);
  // A timer or pagehide can run during IME composition. The textarea
  // contains provisional text that may even exceed its native maxlength.
  const current = composing ? pendingEdit ?? currentScript() : currentScript();
  const { code, example } = current;
  if (code === staleScript || !fitsScript(code)) return;
  // Back or a malformed link can leave the previous preview open without
  // its URL. Keep it when there is no local draft to protect.
  const preview = sharedPreview && code === sharedPreview.code &&
    (location.hash === sharedPreview.hash || !!draft);
  const edited = code !== examples[example].code && !preview && !protectsDraft(code);
  const script = edited ? current : draft;
  try {
    if (!script && example === 0) sessionStorage.removeItem(recoveryKey);
    else sessionStorage.setItem(recoveryKey, JSON.stringify({ example, edited, script }));
  } catch { /* Storage may be disabled or full. In-page Restore still works. */ }
}
// A discarded or crashed tab never fires pagehide. The callback reads the state
// when it fires, so it cannot bring back a script that has since been replaced.
function scheduleSave() {
  clearTimeout(saveTimer);
  saveTimer = window.setTimeout(saveScript, 400);
}
function recoverScript(fromCache = false) {
  try {
    const raw = sessionStorage.getItem(recoveryKey);
    if (fromCache) {
      if (raw === storedOnLeave) return;
      // Another console in this tab saved a newer draft. Keep this page's
      // workspace and text, but only resume saving after a deliberate edit.
      staleScript = editor.value;
      draft = undefined;
      restoreButton.hidden = true;
    }
    if (!raw) return;
    const saved = JSON.parse(raw);
    const validExample = (i: number) => Number.isInteger(i) && i >= 0 && i < examples.length;
    if (!validExample(saved?.example)) return;
    const script = saved.script as Draft | undefined;
    if (script && (!validExample(script.example) || typeof script.code !== 'string' ||
        !fitsScript(script.code) || !Number.isInteger(script.start) ||
        !Number.isInteger(script.end) || !['forward', 'backward', 'none'].includes(script.direction))) return;
    const navigation = performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined;
    const resume = !fromCache && (navigation?.type === 'reload' || navigation?.type === 'back_forward') &&
      !new URLSearchParams(location.hash.slice(1)).has('code');
    if (resume) {
      const edited = script && saved.edited === true;
      if (edited) {
        editor.value = script.code;
        selectExample(saved.example, script.shared === true, script.modified === true);
        editor.setSelectionRange(script.start, script.end, script.direction);
        updateResultStatus();
        return;
      }
      selectExample(saved.example, false);
      editor.value = examples[example].code;
    }
    draft = script;
    restoreButton.hidden = !draft || draft.code === editor.value;
  } catch { /* An unreadable recovery slot must not block startup. */ }
}
function replaceScript(code: string, shared = false, nextExample = example, restored?: Draft) {
  shareAction++;
  pasteHistory?.reset();
  pendingEdit = undefined;
  rejectedEdit = undefined;
  composing = undefined;
  const changed = editor.value !== code;
  // Browsing unedited links must not evict an existing local draft.
  if (changed && editor.value !== examples[example].code && !protectsDraft() && (!draft || editor.value !== sharedPreview?.code)) {
    draft = currentScript();
  }
  if (changed || restored) staleScript = undefined;
  // A link to the current local script must not turn it into a disposable
  // shared preview or move its selection.
  if (changed) editor.value = code;
  if (!shared || changed) {
    sharedPreview = shared ? { code: editor.value, hash: location.hash } : undefined;
    selectExample(nextExample, shared || restored?.shared === true, restored?.modified === true);
  }
  if (!shared && new URLSearchParams(location.hash.slice(1)).has('code')) {
    pendingLink = undefined;
    history.replaceState(null, '', location.pathname + location.search);
  }
  const restoreFocused = document.activeElement === restoreButton;
  restoreButton.hidden = !draft || draft.code === code;
  if (restoreFocused && restoreButton.hidden) editor.focus({ preventScroll: true });
  lineNumbers();
  updateResultStatus();
  scheduleSave();
}
restoreButton.addEventListener('click', () => {
  if (!draft || busy) return;
  const previous = draft;
  draft = undefined;
  replaceScript(previous.code, false, previous.example, previous);
  editor.focus();
  editor.setSelectionRange(previous.start, previous.end, previous.direction);
});
resetButton.addEventListener('click', () => {
  void (async () => {
    if (busy) return;
    const current = ++action;
    // Reset supersedes older links. Navigation during reset still wins.
    pendingLink = undefined;
    shareAction++;
    const original = editor.value;
    setBusy(true, 'Resetting…');
    clearOutput();
    try {
      // Clearing an unused console never downloads the engine.
      await client.reset();
      if (current !== action) return;
      if (!pendingLink) {
        if (editor.value === original) replaceScript(examples[example].code);
        if (location.hash) history.replaceState(null, '', location.pathname + location.search);
      }
      appendOutput('Session reset.');
      workspace.clear(); clearFigures(); lineNumbers();
      if (stacked.matches && !pendingLink) toast('Session reset.');
      setBusy(false);
    } catch (error) {
      if (current !== action) return;
      appendOutput('', error instanceof Error ? error.message : 'Reset failed.');
      workspace.clear(); clearFigures();
      setBusy(false, 'Error');
    }
  })();
});
picker.addEventListener('change', () => {
  const index = picker.selectedIndex;
  if (examples[index]) replaceScript(examples[index].code, false, index);
});
// Native maxlength counts UTF-16 units. Reject oversized edits atomically
// so pasting never leaves just the runnable prefix of a different script.
const editLimit = 'Edit exceeds the 64 KiB limit. Script unchanged.';
function canInsert(text: string, from: number, end: number) {
  const code = editor.value;
  const length = code.length - (end - from) + text.length;
  if (length <= editor.maxLength && length <= MAX_CODE_BYTES &&
      (length * 3 <= MAX_CODE_BYTES || fitsScript(code.slice(0, from) + text + code.slice(end)))) return true;
  toast(editLimit);
  return false;
}
// IME composition and some replacement events cannot be canceled in advance.
// Validate once the browser commits the text, retaining the original selection.
const chromiumEditor = navigator.userAgent.includes('Chrome/');
const pasteHistory = chromiumEditor ? trackEmptyPaste(editor) : undefined;
let pendingEdit: Draft | undefined;
let rejectedEdit: Draft | undefined;
let composing: 'native' | 'synthetic' | undefined;
function finishEdit(redo = false) {
  const original = pendingEdit ?? (redo ? rejectedEdit : undefined);
  const undoable = chromiumEditor && (composing === 'native' || redo);
  composing = undefined;
  pendingEdit = undefined;
  if (original && !fitsScript(editor.value)) {
    // Assigning .value clears the browser's undo history. Revert only the
    // isolated composition, and verify the text before trusting the result.
    if (undoable && document.activeElement === editor) {
      rejectedEdit = original;
      try { document.execCommand?.('undo'); } catch { /* Restore the snapshot below. */ }
    }
    if (editor.value !== original.code) editor.value = original.code;
    editor.setSelectionRange(original.start, original.end, original.direction);
    toast(editLimit);
  } else staleScript = undefined;
  lineNumbers(); updateResultStatus(); scheduleSave();
}
editor.addEventListener('compositionstart', event => {
  pendingEdit = currentScript();
  composing = event.isTrusted ? 'native' : 'synthetic';
  // Without a selection boundary Chromium can merge the last typed
  // characters and the composition into a single undo step.
  if (composing === 'native' && chromiumEditor) {
    editor.setSelectionRange(pendingEdit.start, pendingEdit.end, pendingEdit.direction);
  }
});
editor.addEventListener('compositionend', () => finishEdit());
editor.addEventListener('beforeinput', event => {
  if (event.inputType === 'historyRedo' && !event.isComposing) pendingEdit = currentScript();
  if (event.isComposing || !event.inputType.startsWith('insert')) return;
  const text = event.inputType === 'insertLineBreak' ? '\n' : event.data;
  if (!event.cancelable || text === null) { pendingEdit = currentScript(); return; }
  // A textarea normalizes CRLF to one LF. Avoid copying an enormous paste.
  if (text.length > 2 * MAX_CODE_BYTES) {
    event.preventDefault();
    toast(editLimit);
  } else if (!canInsert(text.replace(/\r\n?/g, '\n'), editor.selectionStart, editor.selectionEnd)) {
    event.preventDefault();
  }
});
editor.addEventListener('input', event => {
  if (!event.isComposing) finishEdit(event.inputType === 'historyRedo' && event.isTrusted);
});
editor.addEventListener('scroll', syncGutter);
function insertPlainBlock(text: string, keepBreaks: boolean) {
  const node = document.createElement('div');
  node.textContent = text;
  // A final BR is a placeholder in Chromium's textarea editor. It makes
  // Chromium keep the embedded newlines together in one text node. Only
  // the fixed placeholder is markup. Clipboard text is always escaped.
  return document.execCommand?.('insertHTML', false, node.innerHTML + (keepBreaks ? '<br>' : ''));
}
editor.addEventListener('paste', event => {
  if (!chromiumEditor || !event.isTrusted || !event.cancelable || event.defaultPrevented ||
      !event.clipboardData || event.clipboardData.files.length || !document.execCommand ||
      document.activeElement !== editor || pendingEdit || editor.readOnly || editor.disabled) return;
  const original = editor.value;
  const { selectionStart: start, selectionEnd: end, selectionDirection: direction } = editor;
  if (end !== original.length) return;
  const raw = event.clipboardData.getData('text/plain');
  if (raw.length > 2 * MAX_CODE_BYTES || !/[\r\n]$/.test(raw) || raw.includes('\0')) return;
  const text = raw.replace(/\r\n?/g, '\n');
  // Replacing the last newline of an existing selection can turn Redo
  // into a deletion. Leave the shared newline outside the edit.
  const keepLast = start < end && original.endsWith('\n');
  if (!keepLast && text.split('\n', 129).length < 129) return;
  if (!canInsert(text, start, end)) {
    event.preventDefault();
    return;
  }
  if (keepLast) editor.setSelectionRange(start, end - 1, direction);
  let inserted = false;
  try {
    inserted = insertPlainBlock(keepLast ? text.slice(0, -1) : text, true);
  } catch { /* Native paste remains available if insertion is disallowed. */ }
  if (!inserted && editor.value === original) {
    if (keepLast) editor.setSelectionRange(start, end, direction);
    return;
  }
  event.preventDefault();
  const expected = original.slice(0, start) + text;
  if (editor.value !== expected) {
    editor.value = expected;
    finishEdit();
  }
  if (!original && inserted) pasteHistory?.remember();
  editor.setSelectionRange(expected.length, expected.length);
  editor.scrollLeft = 0;
  editor.scrollTop = editor.scrollHeight;
});
function indent(from: number, end: number, text: string) {
  // Native insertion joins the browser's undo stack. Explicit selection
  // boundaries prevent Undo from removing adjacent typing with the indent.
  editor.setSelectionRange(from, end);
  try {
    // Chromium and WebKit insert multiline plain text one line at a time, repeatedly
    // laying out the whole script. A single escaped text node is one native
    // undoable edit. HTML parsing cannot preserve NUL.
    if (lineCount >= 128 && navigator.userAgent.includes('AppleWebKit/') && text.includes('\n') && !text.includes('\0')) {
      const original = editor.value;
      if (insertPlainBlock(text, chromiumEditor && lineCount >= 1024)) {
        const expected = original.slice(0, from) + text + original.slice(end);
        if (editor.value !== expected) {
          editor.value = expected;
          finishEdit();
        }
        return;
      }
    }
    if (document.execCommand?.('insertText', false, text)) return;
  } catch { /* Some browsers disallow programmatic editing commands. */ }
  editor.setRangeText(text, from, end, 'end');
  staleScript = undefined;
  updateResultStatus();
  scheduleSave();
}
// Chromium can spend seconds highlighting a large paste with Ctrl+A or
// setSelectionRange. Extending forward to the document boundary is fast
// unless the last line is empty. Keep native behavior on any mismatch.
function selectThroughEnd(start: number) {
  if (lineCount < 1024 || !chromiumEditor ||
      document.activeElement !== editor || editor.value.endsWith('\n')) return false;
  const selection = window.getSelection();
  if (!selection?.modify) return false;
  editor.setSelectionRange(start, start);
  selection.modify('extend', 'forward', 'documentboundary');
  return editor.selectionStart === start && editor.selectionEnd === editor.value.length;
}
// On macOS Ctrl+A moves to the beginning of the line.
const onMac = visitorPlatform() === 'macos';
// Tab indents. Esc then Tab leaves the editor, so keyboard users are never trapped.
let tabLeaves = false;
editor.addEventListener('keydown', event => {
  if (event.key === 'Escape' && !event.isComposing) { tabLeaves = true; return; }
  const leave = tabLeaves;
  tabLeaves = false;
  const selectModifier = onMac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  if (event.key.toLowerCase() === 'a' && selectModifier && !event.altKey && !event.shiftKey &&
      !event.isComposing && event.cancelable && !event.defaultPrevented && selectThroughEnd(0)) {
    event.preventDefault();
  }
  if (event.key === 'Tab' && !event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey && !event.isComposing && !leave) {
    event.preventDefault();
    const start = editor.selectionStart;
    const end = editor.selectionEnd;
    if (start === end) {
      if (canInsert('    ', start, end)) {
        indent(start, end, '    ');
        editor.setSelectionRange(start + 4, start + 4);
      }
    } else {
      const from = start === 0 ? 0 : editor.value.lastIndexOf('\n', start - 1) + 1;
      const block = editor.value.slice(from, end);
      const indented = block.replace(/(^|\n)(?=[^\n])/g, '$1    ');
      const added = indented.length - block.length;
      if (added && canInsert(indented, from, end)) {
        const direction = editor.selectionDirection;
        // Stop at the last indent. Replacing through the end of a paste
        // into an empty Chromium textarea can make Redo delete the script.
        let last = block.length - 1;
        while (block[last] === '\n') last--;
        const until = block.lastIndexOf('\n', last) + 1;
        indent(from, from + until, indented.slice(0, until + added));
        const newStart = start + (block.startsWith('\n') ? 0 : 4);
        if (direction !== 'forward' || end + added !== editor.value.length || !selectThroughEnd(newStart)) {
          editor.setSelectionRange(newStart, end + added, direction);
        }
      }
    }
    lineNumbers();
  }
});
editor.addEventListener('blur', () => { tabLeaves = false; });
document.addEventListener('keydown', event => {
  if (event.key !== 'Enter' || !(event.ctrlKey || event.metaKey) || event.isComposing || document.querySelector('dialog[open]')) return;
  // On a link this shortcut opens a new tab.
  if (event.target instanceof Element && event.target.closest('a[href]')) return;
  event.preventDefault();
  if (event.repeat || busy) return;
  const shortcutFromEditor = event.target === editor;
  void run().then(() => {
    if (!shortcutFromEditor || document.activeElement !== editor || busy || !lastRun) return;
    const bounds = status.getBoundingClientRect();
    if (bounds.top >= innerHeight || bounds.bottom <= 0) toast(lastRun.message);
  });
});
// Following #main would replace a #code link, and a reload would lose the script.
document.querySelector<HTMLAnchorElement>('.skip-link')!.addEventListener('click', event => {
  if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  const main = document.querySelector<HTMLElement>('#main')!;
  main.focus({ preventScroll: true });
  main.scrollIntoView();
});
document.querySelector('#share')!.addEventListener('click', () => {
  void (async () => {
    try {
      const current = ++shareAction;
      const script = editor.value;
      const code = await encodeCode(script);
      if (current !== shareAction) return;
      if (script !== editor.value) { toast('Script changed. Share again to copy the updated link.'); return; }
      const url = new URL(location.href); url.hash = `code=${code}`;
      pendingLink = undefined;
      history.replaceState(null, '', url);
      // Sharing an edit replaces the original URL. Undoing that edit
      // must still save the old text, even when it matches the first link.
      if (sharedPreview?.code !== script) sharedPreview = undefined;
      if (linkedSource) {
        linkedSource.original = script;
        updateResultStatus();
      }
      scheduleSave();
      await copyText(url.href, 'Link copied', 'Copy the link from the address bar.');
    } catch (error) { toast(error instanceof Error ? error.message : 'Could not create a share link.'); }
  })();
});
// The blank form always stays a plain link. Only the separate opt-in action
// sends a script link (or an excerpt) and output in GitHub's query string.
const report = document.querySelector<HTMLAnchorElement>('#report')!;
document.querySelector('#report-with-code')!.addEventListener('click', () => {
  const script = editor.value;
  const result = lastRun?.code === script ? outputExcerpt() : '';
  void (async () => {
    const form = new URL(report.href);
    try {
      const link = new URL(location.pathname, location.origin); link.hash = `code=${await encodeCode(script)}`;
      form.searchParams.set('script', link.href.length <= 4000 ? link.href : script.slice(0, 2000));
    } catch { form.searchParams.set('script', script.slice(0, 2000)); }
    form.searchParams.set('got', result);
    window.open(form.href, '_blank', 'noreferrer');
  })();
});
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'hidden') saveScript();
});
window.addEventListener('pagehide', event => {
  saveScript();
  // A back/forward-cache entry resumes with its existing worker and workspace.
  if (event.persisted) {
    try { storedOnLeave = sessionStorage.getItem(recoveryKey); } catch { /* Storage disabled. */ }
    return;
  }
  action++;
  workspace.pause();
  client.dispose();
  clearFigures();
});
window.addEventListener('pageshow', event => {
  if (event.persisted) recoverScript(true);
});
// Keep the latest navigation until the current job finishes. Never let a
// slow decode replace edits made after navigation, or restart a stopped job.
type SharedLink = { hash: string; encoded: string; original: string; decoding: boolean; autoRun: boolean; reveal: boolean };
let pendingLink: SharedLink | undefined;
// Check both ends of a potentially slow decode and download. A shared link
// should never move focus, override restored scroll or reveal a previous run.
function canRevealLink() {
  return stacked.matches && window.scrollY === 0 && document.activeElement === document.body;
}
function revealSharedResults(link: SharedLink, code: string, plot?: HTMLElement) {
  if (link.reveal && location.hash === link.hash && editor.value === code && canRevealLink()) {
    revealResults(0, plot);
  }
}
async function restore(link: SharedLink, autoRun: boolean) {
  // A run can start and stop while the original decode is still pending.
  // Keep the Stop decision on the link, including across subsequent runs.
  link.autoRun &&= autoRun;
  if (link.decoding) return;
  link.decoding = true;
  let code: string;
  try { code = await decodeCode(link.encoded); }
  catch (error) {
    if (link !== pendingLink || location.hash !== link.hash || busy) return;
    pendingLink = undefined;
    lastRun = undefined;
    hasResults = true; resultActions();
    clearOutput();
    appendOutput('', error instanceof Error ? error.message : 'Invalid share link.');
    status.textContent = 'Error';
    revealSharedResults(link, link.original);
    return;
  } finally { link.decoding = false; }
  if (link !== pendingLink || location.hash !== link.hash || busy) return;
  pendingLink = undefined;
  if (editor.value !== link.original) {
    toast('Kept your edits. Reload the page to load the shared script.');
    return;
  }
  // On reload the decoded URL can match the saved draft exactly. Keep its
  // selection and Reset target without disturbing an already open script.
  const saved = draft?.code === code && code !== editor.value ? draft : undefined;
  replaceScript(code, true, saved?.example);
  if (saved) editor.setSelectionRange(saved.start, saved.end, saved.direction);
  if (link.autoRun) await run(link);
  else toast('Shared script loaded. Press Run to start.');
}
function navigate() {
  shareAction++;
  if (sharedPreview) scheduleSave();
  const encoded = new URLSearchParams(location.hash.slice(1)).get('code');
  if (encoded !== null) closeFigure();
  pendingLink = encoded === null ? undefined : {
    hash: location.hash, encoded, original: editor.value, decoding: false, autoRun: true, reveal: canRevealLink(),
  };
  if (pendingLink && !busy) void restore(pendingLink, true);
}
recoverScript();
lineNumbers();
window.addEventListener('hashchange', navigate);
navigate();

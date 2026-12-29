// Keep the complete bounded transcript for downloads and reports. Only the
// active page goes into the DOM, even when the engine prints tiny lines.
export const output = document.querySelector<HTMLElement>('#command-output')!;
const pages = document.querySelector<HTMLElement>('#output-pages')!;
const picker = pages.querySelector('select')!;
const total = pages.querySelector<HTMLElement>('#output-total')!;
const position = document.querySelector<HTMLElement>('#output-position')!;
const previous = pages.querySelector<HTMLButtonElement>('#output-previous')!;
const next = pages.querySelector<HTMLButtonElement>('#output-next')!;
const save = pages.querySelector('a')!;
let transcript = '';
let diagnostic = '';
let boundaries = [0];
let scrollFrame = 0;
let pinned = false;
let bottom = 0;

// Keep the last line in view across orientation and text-size changes,
// unless the reader scrolled back to inspect earlier output.
output.addEventListener('scroll', () => {
  // A font change may trigger scroll anchoring before the resize callback.
  if (!scrollFrame && bottom === output.scrollHeight - output.clientHeight) {
    pinned = bottom - output.scrollTop <= 1;
  }
});
function alignOutput() {
  bottom = output.scrollHeight - output.clientHeight;
  if (pinned) output.scrollTop = bottom;
}
const resize = new ResizeObserver(() => {
  if (!scrollFrame) alignOutput();
});

function paginate(text: string) {
  const offsets = [0];
  // Leave enough slack for the truncation notice on a full final page.
  // Count lone CR as well as LF, and keep CRLF and surrogate pairs together.
  let start = 0;
  let afterLine = 0;
  let lines = 0;
  for (let i = 0; i < text.length;) {
    const ch = text.charCodeAt(i++);
    if (ch === 10 || ch === 13) {
      if (ch === 13 && text.charCodeAt(i) === 10) i++;
      afterLine = i;
      lines++;
    }
    if (lines === 512 || (i - start >= 65536 && text.length - i > 64)) {
      if (afterLine > start) i = afterLine;
      else if (ch >= 0xd800 && ch <= 0xdbff) i++;
      offsets.push(i);
      start = i;
      lines = 0;
    }
  }
  if (start < text.length) offsets.push(text.length);
  return offsets;
}

// DOM text preserves CR, but browsers only lay out LF as a preformatted
// break. A BR for each standalone CR keeps the original transcript intact.
function renderText(pre: HTMLElement, text: string) {
  let start = 0;
  for (let i = text.indexOf('\r'); i >= 0; i = text.indexOf('\r', i + 1)) {
    if (text[i + 1] === '\n') continue;
    pre.append(text.slice(start, i + 1), document.createElement('br'));
    start = i + 1;
  }
  pre.append(text.slice(start));
}

// Limit Select All to the focused log. Save output includes every page.
const onMac = /^Mac|^iP/.test(navigator.platform);
output.addEventListener('keydown', event => {
  const modifier = onMac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  if (!modifier || event.altKey || event.shiftKey || event.isComposing || event.defaultPrevented ||
      event.key.toLowerCase() !== 'a' || (!transcript && !diagnostic)) return;
  const selection = window.getSelection();
  if (!selection) return;
  selection.selectAllChildren(output);
  event.preventDefault();
});

// Native HTML selection can drop the final LF or add one after a lone CR.
// Copy the original text only for a complete page, leaving partial selections alone.
document.addEventListener('copy', event => {
  if (document.activeElement !== output || !event.clipboardData || event.defaultPrevented) return;
  const selection = window.getSelection();
  if (selection?.anchorNode !== output || selection.anchorOffset !== 0 ||
      selection.focusNode !== output || selection.focusOffset !== output.childNodes.length) return;
  const text = Array.from(output.children, pre => pre.textContent).join('\n');
  if (!text) return;
  event.clipboardData.setData('text/plain', text);
  event.preventDefault();
});

function show(page: number, follow = false) {
  cancelAnimationFrame(scrollFrame);
  const last = page === boundaries.length - 1;
  const focused = document.activeElement;
  if (!pages.hidden) {
    picker.selectedIndex = page - 1;
    position.textContent = `Page ${page} of ${boundaries.length - 1}`;
    previous.disabled = page === 1;
    next.disabled = last;
    if (focused === previous && previous.disabled) next.focus({ preventScroll: true });
    if (focused === next && next.disabled) previous.focus({ preventScroll: true });
  }
  resize.disconnect();
  output.replaceChildren();
  pinned = follow;
  if (transcript) {
    const pre = document.createElement('pre');
    renderText(pre, transcript.slice(boundaries[page - 1], boundaries[page]));
    output.append(pre);
  }
  if (last && diagnostic) {
    const error = document.createElement('pre');
    error.className = 'error';
    renderText(error, diagnostic);
    output.append(error);
  }
  resize.observe(output);
  for (const pre of output.children) resize.observe(pre);
  scrollFrame = requestAnimationFrame(() => {
    scrollFrame = 0;
    output.scrollLeft = 0;
    if (!follow) output.scrollTop = 0;
    alignOutput();
  });
}
picker.addEventListener('change', () => show(picker.selectedIndex + 1));
previous.addEventListener('click', () => show(picker.selectedIndex));
next.addEventListener('click', () => show(picker.selectedIndex + 2));
// A held Enter must not activate the opposite button when focus moves at an edge.
for (const button of [previous, next]) {
  button.addEventListener('keydown', event => {
    if (event.key === 'Enter' && event.repeat) event.preventDefault();
  });
}

function releaseDownload() {
  if (save.hasAttribute('href')) URL.revokeObjectURL(save.href);
  save.removeAttribute('href');
}

export function clearOutput() {
  cancelAnimationFrame(scrollFrame);
  scrollFrame = 0;
  pinned = false;
  if (pages.contains(document.activeElement)) output.focus({ preventScroll: true });
  releaseDownload();
  pages.hidden = true;
  position.textContent = '';
  picker.replaceChildren();
  resize.disconnect();
  output.replaceChildren();
  output.setAttribute('aria-live', 'polite');
  transcript = diagnostic = '';
  boundaries = [0];
}

export function outputExcerpt() {
  const limit = 1500;
  if (!transcript || !diagnostic) return excerpt(transcript || diagnostic, limit);
  // Leave room for the failure even when the preceding output fills the report.
  const error = excerpt(diagnostic, Math.max(limit / 2, limit - transcript.length - 1));
  return excerpt(transcript, limit - error.length - 1) + '\n' + error;
}

function excerpt(value: string, limit: number) {
  return value.length <= limit ? value : prefix(value, limit - 1) + '…';
}

function prefix(value: string, limit: number) {
  const end = /[\uD800-\uDBFF]/.test(value[limit - 1]) ? limit - 1 : limit;
  return value.slice(0, end);
}

function bounded(value: string, limit: number, note: string) {
  if (value.length <= limit) return value;
  return prefix(value, limit) + '\n' + note;
}

// A worker failure may arrive after the run printed output. Preserve both,
// with room reserved for an error even when the output buffer is full.
export function appendOutput(text: string, error?: string | null) {
  if (text) {
    transcript = bounded(text, 1048576, '[Output truncated at 1,048,576 UTF-16 code units]');
    boundaries = paginate(transcript);
  }
  if (error) {
    // A long script diagnostic must not hide a subsequent worker failure.
    const latest = bounded(error, 8192, '[Error message truncated]');
    const room = 8192 - latest.length - 1;
    diagnostic = diagnostic && room > 0 ? excerpt(diagnostic, room) + '\n' + latest : latest;
  }
  const count = boundaries.length - 1;
  if (count > 1) {
    if (pages.hidden) {
      const options = document.createDocumentFragment();
      for (let i = 1; i <= count; i++) options.append(new Option(String(i)));
      picker.append(options);
      total.textContent = 'of ' + count;
      // Announce page changes instead of reading up to 512 rows on each press.
      output.setAttribute('aria-live', 'off');
      pages.hidden = false;
    }
    releaseDownload();
    const parts = diagnostic ? [transcript, '\n', diagnostic] : [transcript];
    save.href = URL.createObjectURL(new Blob(parts, { type: 'text/plain;charset=utf-8' }));
  }
  show(count, true);
}

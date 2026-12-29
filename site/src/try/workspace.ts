import type { EngineClient, WorkspaceEntry, WorkspacePage } from './engine-client';

const body = document.querySelector<HTMLTableSectionElement>('#workspace')!;
const filter = document.querySelector<HTMLInputElement>('#workspace-filter')!;
const count = document.querySelector<HTMLElement>('#workspace-count')!;
const previous = document.querySelector<HTMLButtonElement>('#workspace-previous')!;
const next = document.querySelector<HTMLButtonElement>('#workspace-next')!;
const pages = document.querySelector<HTMLElement>('#workspace-pages')!;
const viewport = body.closest<HTMLElement>('.table-scroll')!;
const pageSize = 50;
// A preview worker or an older engine returns the whole list. Keep those
// sessions usable without a worker round trip on every filter keystroke.
function localPage(entries: WorkspaceEntry[], search: string, offset: number): WorkspacePage {
  const query = search.toLowerCase();
  const matches = query ? entries.filter(item =>
    item.name.toLowerCase().includes(query) || item.class.toLowerCase().includes(query)
  ) : entries;
  const last = Math.max(0, Math.ceil(matches.length / pageSize) - 1) * pageSize;
  const start = Math.min(offset, last);
  return { start, total: entries.length, matches: matches.length, items: matches.slice(start, start + pageSize) };
}

// Keep only the current page in the accessibility tree. A rerun with the
// same variables usually changes just a few values, so reuse existing cells.
function draw({ start, total, matches, items }: WorkspacePage, resetScroll: boolean) {
  const focus = document.activeElement;
  const end = start + items.length;
  if (!total) filter.value = '';
  // A rerun can leave a filter active on a small workspace. Let the user
  // clear it and start a new search without moving focus out of the field.
  filter.hidden = !total || (total < 10 && !filter.value && focus !== filter);
  const filtered = filter.value.trim() ? `${matches} of ${total}` : String(total);
  const range = `${start + 1}–${end} of ${matches}`;
  const text = matches <= pageSize
    ? `${filtered} ${total === 1 ? 'variable' : 'variables'}`
    : filter.value.trim() ? `${range} matches (${total} variables)` : `${range} variables`;
  if (count.textContent !== text) count.textContent = text;
  pages.hidden = matches <= pageSize;
  previous.disabled = start === 0;
  next.disabled = end >= matches;
  if ((filter.hidden && focus === filter) || (pages.hidden && (focus === next || focus === previous))) {
    // A keyboard rerun can shrink the workspace and hide the active control.
    (filter.hidden ? viewport : filter).focus();
  } else if (focus === next && next.disabled) previous.focus({ preventScroll: true });
  else if (focus === previous && previous.disabled) next.focus({ preventScroll: true });

  if (!matches) {
    const message = total ? 'No matching variables.' : 'Workspace is empty.';
    if (body.rows.length !== 1 || body.rows[0].cells.length !== 1) {
      body.replaceChildren();
      const cell = body.insertRow().insertCell();
      cell.colSpan = 4;
      cell.className = 'workspace-empty';
    }
    body.rows[0].cells[0].textContent = message;
  } else {
    if (body.rows[0]?.cells.length === 1) body.replaceChildren();
    while (body.rows.length > items.length) body.deleteRow(-1);
    for (let i = 0; i < items.length; i++) {
      const item = items[i];
      const row = body.rows[i] ?? body.insertRow();
      const size = Array.isArray(item.size) ? item.size.join(' × ') : item.size;
      const values = [item.name, item.class, size, item.value];
      for (let j = 0; j < values.length; j++) {
        const cell = row.cells[j] ?? row.insertCell();
        const text = String(values[j]);
        const value = text.length <= 4096 ? text
          : text.slice(0, /[\uD800-\uDBFF]/.test(text[4094]) ? 4094 : 4095) + '…';
        if (cell.textContent !== value) cell.textContent = value;
      }
    }
  }
  // Reveal names again after paging or searching from a wide value.
  if (resetScroll) viewport.scrollTop = viewport.scrollLeft = 0;
}

export function createWorkspace(client: EngineClient, onFailure: (message: string) => void) {
  let entries: WorkspaceEntry[] | undefined;
  let start = 0;
  let generation = 0;
  let active = false;
  let resetScroll = false;
  let timer: number | undefined;

  function loading(value: boolean) {
    viewport.setAttribute('aria-busy', String(value));
    // Keep the focused control in the tab order until we know the new page.
    for (const button of [previous, next]) {
      if (value) button.setAttribute('aria-disabled', 'true');
      else button.removeAttribute('aria-disabled');
    }
  }
  function pause() {
    clearTimeout(timer);
    generation++;
    active = false;
    entries = undefined;
    loading(true);
  }
  function show(page: WorkspacePage) {
    draw(page, resetScroll || !page.total || page.start !== start);
    start = page.start;
    resetScroll = false;
    active = page.total > 0;
    loading(false);
  }
  function clear() {
    pause();
    show({ start: 0, matches: 0, total: 0, items: [] });
  }
  async function refresh() {
    const current = ++generation;
    try {
      for (;;) {
        const query = filter.value.trim();
        const offset = start;
        const page = await client.workspacePage(query, offset);
        if (current !== generation) return;
        if (Array.isArray(page)) {
          entries = page;
          show(localPage(entries, filter.value.trim(), start));
          return;
        }
        // A filter edit during Run waits for the new session to be ready.
        if (query !== filter.value.trim() || offset !== start) continue;
        show(page);
        return;
      }
    } catch (error) {
      if (current === generation) throw error;
    }
  }
  function request() {
    void refresh().catch(error => onFailure(error instanceof Error ? error.message : 'Workspace unavailable.'));
  }
  function change(offset: number, typing = false) {
    if (!typing && (!active || viewport.getAttribute('aria-busy') === 'true')) return;
    start = offset;
    resetScroll = true;
    if (!active) return;
    if (entries) {
      show(localPage(entries, filter.value.trim(), start));
      return;
    }
    // Invalidate old replies immediately, including during the debounce.
    generation++;
    loading(true);
    clearTimeout(timer);
    if (typing) timer = window.setTimeout(request, 75);
    else request();
  }

  filter.addEventListener('input', () => change(0, true));
  // At a page boundary focus moves to the opposite arrow. Ignore key
  // repeats until the user releases Enter, as in the output pager.
  for (const button of [previous, next]) {
    button.addEventListener('keydown', event => {
      if (event.key === 'Enter' && event.repeat) event.preventDefault();
    });
  }
  previous.addEventListener('click', () => change(Math.max(0, start - pageSize)));
  next.addEventListener('click', () => change(start + pageSize));
  return { pause, clear, refresh };
}

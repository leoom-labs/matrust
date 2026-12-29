const input = document.querySelector<HTMLInputElement>('#function-search')!;
const list = document.querySelector<HTMLUListElement>('#functions-list')!;
const count = document.querySelector('#search-count')!;
const actions = document.querySelector<HTMLElement>('#function-actions')!;
const more = document.querySelector<HTMLButtonElement>('#function-more')!;
const all = document.querySelector<HTMLButtonElement>('#function-all')!;
const batchSize = list.childElementCount;

interface Entry {
  name: string;
  summary: string;
  text: string;
}

interface ReferenceState {
  query?: string;
  shown?: number;
  selected?: string;
  anchor?: string;
  top?: number;
  focus?: 'search';
}

function entry(name: string, summary: string): Entry {
  // Separate name and summary with NUL so queries cannot match across the boundary.
  return { name, summary, text: `${name}\0${summary}`.toLowerCase() };
}

// Reuse the first page of links and create each additional row only on demand.
const firstPage = [...list.querySelectorAll('li')];
const entries = firstPage.map(row =>
  entry(row.dataset.name!, row.querySelector('.function-summary')!.textContent!)
);
const index = document.querySelector('#function-index')!;
for (const [name, summary] of JSON.parse(index.textContent!)) entries.push(entry(name, summary));
index.remove();

// Queries change the links in the first page frequently. Keep those elements
// mounted while typing, and release the expanded tail when the query changes.
function rowFor(index: number) {
  const item = matches[index];
  const existing = firstPage[index];
  if (existing) {
    if (existing.dataset.name !== item.name) {
      existing.dataset.name = item.name;
      const link = existing.firstElementChild as HTMLAnchorElement;
      link.href = `/docs/functions/${item.name}/`;
      link.firstElementChild!.textContent = item.name;
      link.lastElementChild!.textContent = item.summary;
    }
    return existing;
  }
  const row = document.createElement('li');
  row.dataset.name = item.name;
  const link = document.createElement('a');
  link.href = `/docs/functions/${item.name}/`;
  const name = document.createElement('span');
  name.className = 'function-name';
  name.textContent = item.name;
  // Expanded rows are never edited in place, so only the reusable
  // first page needs a separate element for updating its summary.
  link.className = 'expanded-function';
  link.append(name, item.summary);
  row.append(link);
  return row;
}

function findMatches(query: string) {
  if (!query) return entries;
  const needle = query.toLowerCase();
  // Preserve alphabetical order within ranks. Case distinguishes help pages
  // such as Table and table, even though substring matching ignores it.
  const exact: Entry[] = [], prefix: Entry[] = [], names: Entry[] = [], other: Entry[] = [];
  for (const item of entries) {
    const position = item.text.indexOf(needle);
    if (position < 0) continue;
    if (position + needle.length > item.name.length) other.push(item);
    else if (position > 0) names.push(item);
    else if (item.name.length > needle.length) prefix.push(item);
    else if (item.name === query) exact.unshift(item);
    else exact.push(item);
  }
  return exact.concat(prefix, names, other);
}

let matches = entries;
let lastQuery = '';
let activated: 'search' | HTMLLIElement | undefined;
let streamFrame = 0;
let streamTarget = 0;
// Two batches for today's full directory. Smaller batches repeatedly
// lay out the expanding grid, while a single batch blocks interaction.
const chunkSize = 22 * batchSize;

function stopStream() {
  if (!streamFrame) return;
  cancelAnimationFrame(streamFrame);
  streamFrame = 0;
  count.removeAttribute('aria-busy');
}

const formatCount = new Intl.NumberFormat('en-US').format;
function updateCount() {
  const remaining = matches.length - list.childElementCount;
  const total = `${formatCount(matches.length)} function${matches.length === 1 ? '' : 's'}`;
  count.textContent = !matches.length ? 'No functions found. Try a different search.'
    : remaining ? `Showing ${formatCount(list.childElementCount)} of ${total}` : total;
  actions.hidden = remaining === 0 || streamFrame !== 0;
  all.hidden = remaining <= batchSize;
  more.textContent = `Show ${Math.min(batchSize, remaining)} more`;
}

function append(amount: number, focus = true, update = true) {
  const start = list.childElementCount;
  const end = Math.min(matches.length, start + amount);
  if (end <= start) return;
  const fragment = document.createDocumentFragment();
  for (let i = start; i < end; i++) fragment.append(rowFor(i));
  list.append(fragment);
  if (update) updateCount();
  if (focus) list.children[start].querySelector('a')?.focus();
}

// Keep the first focused page responsive. Each additional batch appends
// below the current rows so native scroll anchoring can keep its position.
function streamTo(target: number) {
  streamTarget = target;
  count.setAttribute('aria-busy', 'true');
  const next = () => {
    const remaining = target - list.childElementCount;
    streamFrame = remaining > chunkSize ? requestAnimationFrame(next) : 0;
    append(Math.min(chunkSize, remaining), false);
    if (!streamFrame) count.removeAttribute('aria-busy');
  };
  streamFrame = requestAnimationFrame(() => { streamFrame = requestAnimationFrame(next); });
}

function showAll() {
  stopStream();
  if (matches.length - list.childElementCount > batchSize) streamTo(matches.length);
  append(batchSize);
}

function render(targetCount = batchSize) {
  stopStream();
  const end = Math.min(matches.length, targetCount);
  const visible = list.childElementCount;
  for (let i = 0; i < Math.min(visible, end); i++) rowFor(i);
  if (end > visible) append(end - visible, false, false);
  if (end < visible) {
    // Remove the remainder in one operation, even after Show all.
    const range = document.createRange();
    range.setStartBefore(list.children[end]);
    range.setEndAfter(list.lastElementChild!);
    range.deleteContents();
  }
  updateCount();
}

function search() {
  const query = input.value.trim();
  if (query === lastQuery) return;
  lastQuery = query;
  activated = undefined;
  clearReference();
  matches = findMatches(query);
  render(batchSize);
}

more.addEventListener('click', () => {
  stopStream();
  append(batchSize);
});
all.addEventListener('click', showAll);
input.addEventListener('input', search);
// WebKit can leave the label clipped when the input itself is already visible.
input.addEventListener('focus', () => input.scrollIntoView({ block: 'nearest' }));
document.addEventListener('click', event => {
  if (!event.isTrusted) return;
  const target = event.target as Element | null;
  activated = undefined;
  if (!list.contains(target) || !target?.closest('a')) return;
  if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  activated = target.closest<HTMLLIElement>('li[data-name]') ?? undefined;
});
document.addEventListener('keydown', event => {
  if (event.defaultPrevented || event.isComposing) return;
  // Make the whole directory available to native Find, even mid-expansion.
  if (streamFrame && (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f') {
    stopStream();
    append(streamTarget - list.childElementCount, false);
  }
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  if (event.target === input) {
    if (event.key === 'Enter' && !event.shiftKey && !event.repeat && input.value.trim()) {
      event.preventDefault();
      const first = list.querySelector<HTMLAnchorElement>('a');
      if (first) {
        activated = 'search';
        first.click();
      }
    } else if (event.key === 'Escape' && input.value) {
      event.preventDefault();
      input.value = '';
      search();
    }
    return;
  }
  if (event.key !== '/' || document.querySelector('dialog[open]')) return;
  const target = event.target;
  if (target instanceof HTMLElement && (target.isContentEditable || target.matches('input, textarea, select'))) return;
  event.preventDefault();
  input.focus();
  input.select();
});
document.querySelector<HTMLElement>('#search-controls')!.hidden = false;

// Only consume a snapshot once. A later same-document fragment navigation
// can leave this entry behind without another pagehide to update it.
function clearReference(top?: number) {
  // Firefox can expose the pre-pagehide state on Reload while retaining the
  // outgoing snapshot for the next traversal. Explicitly replace it either way.
  if (!history.state?.reference && referenceNavigation?.type !== 'reload') return;
  const state = { ...history.state };
  if (top !== undefined) state.reference = { top };
  else delete state.reference;
  try { history.replaceState(state, ''); } catch { /* History writes can be restricted. */ }
}

function visible(element: Element) {
  const rect = element.getBoundingClientRect();
  return rect.bottom > 0 && rect.top < innerHeight;
}

// Grid rows are ordered by their bottom edge, including the two-column layout.
// Locate the row being read without measuring the entire expanded directory.
function visibleAnchor() {
  const rows = list.children;
  let low = 0, high = rows.length;
  while (low < high) {
    const mid = (low + high) >>> 1;
    if (rows[mid].getBoundingClientRect().bottom <= innerHeight / 2) low = mid + 1;
    else high = mid;
  }
  const row = rows[Math.min(low, rows.length - 1)] as HTMLLIElement | undefined;
  return row && visible(row) ? row : undefined;
}

// Back may recreate the page instead of resuming it from the browser cache.
// Keep the query, visible range and keyboard position with this history entry, out of the URL.
function saveReference() {
  const reference: ReferenceState = { query: input.value, shown: list.childElementCount };
  const focused = document.activeElement;
  if (activated === 'search' || (!activated && focused === input && visible(input))) {
    reference.focus = 'search';
  } else {
    // Some browsers leave the input focused when a link is clicked. Conversely,
    // simply scrolling away from a focused control shouldn't pull us back to it.
    const row = activated ?? (list.contains(focused) && focused?.closest<HTMLLIElement>('li'));
    if (row && (activated || visible(row))) {
      reference.selected = row.dataset.name;
      reference.top = Math.round(row.getBoundingClientRect().top);
    } else {
      const anchor = visibleAnchor();
      if (anchor) {
        reference.anchor = anchor.dataset.name;
        reference.top = Math.round(anchor.getBoundingClientRect().top);
      }
    }
  }
  try {
    history.replaceState({ ...history.state, reference }, '');
  } catch { /* The browser can restrict history writes. */ }
  return reference;
}

let cached: ReferenceState | undefined;
// WebKit takes its Back/Forward snapshot before pagehide. Save a settled
// position for expanded lists without writing history on every scroll frame.
document.addEventListener('scrollend', () => {
  if (list.childElementCount > batchSize && !activated) saveReference();
});
window.addEventListener('pagehide', () => {
  // A page cached during expansion keeps its existing DOM.
  // Leave the visible range and pagination usable if the browser resumes it.
  if (streamFrame) {
    stopStream();
    updateCount();
  }
  cached = saveReference();
  activated = undefined;
});

// Reload and links to the current URL can inherit an older Back snapshot.
// Only history traversal should restore it.
const referenceNavigation = performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined;
const saved: ReferenceState | undefined = referenceNavigation?.type === 'back_forward' ? history.state?.reference : undefined;
if (typeof saved?.query === 'string') input.value = saved.query;
const initialQuery = input.value.trim();
const savedShown = saved?.shown;
const targetShown = typeof savedShown === 'number' && Number.isInteger(savedShown) && savedShown > batchSize ? savedShown : batchSize;
if (initialQuery) {
  lastQuery = initialQuery;
  matches = findMatches(initialQuery);
}
const target = Math.min(targetShown, matches.length);
// Restore the complete prefix through the visible row before the browser
// restores scroll. Defer only rows comfortably below the viewport.
const viewed = saved?.selected ?? saved?.anchor;
const rowIndex = viewed ? matches.findIndex(item => item.name === viewed) : -1;
const prefix = rowIndex >= 0 ? rowIndex + batchSize : saved?.focus === 'search' ? batchSize : target;
const defer = target - prefix > chunkSize;
if (initialQuery || target > batchSize) render(defer ? prefix : target);
else updateCount();
if (defer) {
  streamTo(target);
  actions.hidden = true;
}

// Start live announcements only after rendering the initial results.
count.setAttribute('role', 'status');

function restorePosition(reference: ReferenceState) {
  if (reference.focus === 'search') {
    input.focus({ preventScroll: true });
    input.setSelectionRange(input.value.length, input.value.length);
    requestAnimationFrame(() => {
      if (document.activeElement === input) input.scrollIntoView({ block: 'nearest' });
    });
    return;
  }
  const name = reference.selected ?? reference.anchor;
  const active = document.activeElement;
  if (!reference.selected && active instanceof HTMLElement && (active === input || list.contains(active))) {
    active.blur();
  }
  if (!name) return;
  const row = list.children[matches.findIndex(entry => entry.name === name)] as HTMLLIElement | undefined;
  const link = row?.querySelector<HTMLAnchorElement>('a');
  if (!row || !link) return;
  if (reference.selected) link.focus({ preventScroll: true });
  const expectedFocus = document.activeElement;
  const align = (passesLeft: number) => {
    if (!row.isConnected || row.dataset.name !== name || document.activeElement !== expectedFocus) return;
    const rect = row.getBoundingClientRect();
    const top = reference.top;
    if (typeof top === 'number' && top >= 0 && top + rect.height <= innerHeight) {
      const delta = Math.round(rect.top - top);
      if (Math.abs(delta) <= 4) return;
      window.scrollBy(0, delta);
    } else if (rect.top < 0 || rect.bottom > innerHeight) {
      row.scrollIntoView({ block: 'center' });
    } else return;
    if (passesLeft > 0) requestAnimationFrame(() => align(passesLeft - 1));
  };
  requestAnimationFrame(() => align(2));
}

window.addEventListener('pageshow', event => {
  const reference = event.persisted ? cached : saved;
  cached = undefined;
  clearReference(reference?.selected ? reference.top : undefined);
  if (reference) restorePosition(reference);
});

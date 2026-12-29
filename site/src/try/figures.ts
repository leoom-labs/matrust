import type { Figure } from './engine-client';

const output = document.querySelector<HTMLElement>('#command-output')!;
const figures = document.querySelector<HTMLElement>('#figures')!;
const figurePlaceholder = document.querySelector<HTMLElement>('#figure-placeholder')!;
const dialog = document.querySelector<HTMLDialogElement>('#figure-dialog')!;
const largeImage = document.querySelector<HTMLImageElement>('#figure-large')!;
const figureNote = document.querySelector<HTMLElement>('#figure-note')!;
// A plot-only run may have a notice instead of a preview to focus.
figureNote.tabIndex = -1;
type Preview = { id: number; svg: string; url: string; card: HTMLElement; image: HTMLImageElement };
let previews: Preview[] = [];
const label = document.querySelector<HTMLElement>('#figure-name')!;
const previousButton = document.querySelector<HTMLButtonElement>('#figure-previous')!;
const nextButton = document.querySelector<HTMLButtonElement>('#figure-next')!;
const closeButton = document.querySelector<HTMLButtonElement>('#figure-close')!;
const save = document.querySelector<HTMLAnchorElement>('#figure-download')!;
let opener: number | undefined;
let selected: number | undefined;

// The browser may eagerly parse even distant blob images with loading="lazy".
// Keep all URLs ready for downloads and the dialog, but defer thumbnail work.
const thumbnails = new IntersectionObserver(entries => {
  for (const { target, isIntersecting } of entries) {
    if (!isIntersecting) continue;
    const item = previews.find(p => p.image === target);
    if (!item) continue; // A queued notification for a retired card.
    thumbnails.unobserve(target);
    item.image.src = item.url;
    item.image.style.visibility = '';
  }
}, { rootMargin: '480px 0px' });

function updateNavigation() {
  const single = previews.length < 2;
  if (single && (document.activeElement === previousButton || document.activeElement === nextButton)) {
    closeButton.focus();
  }
  previousButton.hidden = nextButton.hidden = single;
}
function showFigure(id: number) {
  const item = previews.find(p => p.id === id);
  if (!item) return;
  selected = id;
  largeImage.src = item.url;
  largeImage.alt = `Figure ${id} from the script`;
  label.textContent = `Figure ${id}`;
  save.href = item.url;
  save.download = `matrust-figure-${id}.svg`;
  save.setAttribute('aria-label', `Download SVG for figure ${id}`);
}
function step(by: number) {
  if (previews.length < 2) return;
  const index = previews.findIndex(item => item.id === selected);
  showFigure(previews[(index + by + previews.length) % previews.length].id);
}
export function closeFigure() {
  dialog.close();
  // A run can finish while the dialog is open and detach its original button.
  if (opener !== undefined) {
    const target = previews.find(item => item.id === opener && item.card.isConnected) ?? previews.find(item => item.id === selected);
    (target?.card.querySelector('button') ?? output).focus();
  }
  opener = undefined;
  selected = undefined;
  largeImage.removeAttribute('src');
  save.removeAttribute('href');
}
previousButton.addEventListener('click', () => step(-1));
nextButton.addEventListener('click', () => step(1));
closeButton.addEventListener('click', closeFigure);
dialog.addEventListener('cancel', event => { event.preventDefault(); closeFigure(); });
dialog.addEventListener('keydown', event => {
  if (event.ctrlKey || event.altKey || event.metaKey || event.shiftKey || event.isComposing) return;
  if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
    event.preventDefault();
    step(event.key === 'ArrowLeft' ? -1 : 1);
  }
});
dialog.addEventListener('click', event => {
  if (event.target !== dialog) return;
  const { left, right, top, bottom } = dialog.getBoundingClientRect();
  if (event.clientX < left || event.clientX > right || event.clientY < top || event.clientY > bottom) closeFigure();
});

export function clearFigures() {
  closeFigure();
  if (figures.contains(document.activeElement) || document.activeElement === figureNote) output.focus();
  thumbnails.disconnect();
  for (const item of previews) URL.revokeObjectURL(item.url);
  previews = [];
  figureNote.hidden = true;
  figures.replaceChildren(); figures.hidden = true; figurePlaceholder.hidden = false;
}
export function renderFigures(items: Figure[]) {
  if (!items.length) {
    if (previews.length || !figureNote.hidden) clearFigures();
    return { count: 0, skipped: 0, revealTarget: undefined };
  }
  let updated: HTMLButtonElement | undefined;
  let repeated: HTMLButtonElement | undefined;
  const previous = new Map(previews.map(item => [item.id, item]));
  const next: typeof previews = [];
  for (const figure of items.slice(0, 16)) {
    // A skipped plot may replace a smaller preview with the same ID. Leave
    // that stale card in previous for disposal, even if no SVG was sent.
    if (figure.skipped) continue;
    const existing = previous.get(figure.id);
    if (existing && (figure.unchanged || existing.svg === figure.svg)) {
      // A re-render can be byte-identical. Reuse its card but still reveal
      // it if nothing changed. A cache hit alone may be an unrelated run.
      if (!figure.unchanged) repeated ??= existing.card.querySelector('button')!;
      next.push(existing);
      previous.delete(figure.id);
      continue;
    }
    // SVG is displayed as an image, never inserted into the document. Image-mode
    // SVG disables scripts and external resources, including on shared-code runs.
    if (typeof figure.svg !== 'string' || figure.svg.length > 4194304) continue;
    const url = URL.createObjectURL(new Blob([figure.svg], { type: 'image/svg+xml' }));
    const card = document.createElement('figure'); card.className = 'figure-card';
    const button = document.createElement('button'); button.type = 'button'; button.className = 'figure-open'; button.setAttribute('aria-label', `Enlarge figure ${figure.id}`);
    const image = document.createElement('img');
    image.alt = `Figure ${figure.id} from the script`; image.width = 480; image.height = 280;
    if (next.length < 2) image.src = url;
    else {
      // Reserve the plot's dimensions without a broken-image icon.
      image.style.visibility = 'hidden';
      thumbnails.observe(image);
    }
    updated ??= button;
    button.append(image);
    button.addEventListener('click', () => {
      button.focus({ preventScroll: true });
      opener = figure.id;
      updateNavigation();
      showFigure(figure.id);
      dialog.showModal();
    });
    const caption = document.createElement('figcaption');
    const name = document.createElement('span'); name.textContent = `Figure ${figure.id}`;
    const download = document.createElement('a'); download.href = url; download.download = `matrust-figure-${figure.id}.svg`; download.textContent = 'Download SVG';
    download.setAttribute('aria-label', `Download SVG for figure ${figure.id}`);
    caption.append(name, download); card.append(button, caption);
    next.push({ id: figure.id, svg: figure.svg, url, card, image });
  }
  let refocus: HTMLElement | undefined;
  // Restore focus before removing any card. The selected plot and the
  // opener can both change in one run, in either order.
  if (selected !== undefined && previous.has(selected)) closeFigure();
  for (const item of previous.values()) {
    thumbnails.unobserve(item.image);
    if (item.card.contains(document.activeElement)) {
      const selector = document.activeElement?.matches('a') ? 'a' : 'button';
      refocus = next.find(entry => entry.id === item.id)?.card.querySelector<HTMLElement>(selector) ?? output;
    }
    URL.revokeObjectURL(item.url);
    item.card.remove();
  }
  next.forEach(({ card }, index) => {
    if (figures.children[index] !== card) figures.insertBefore(card, figures.children[index] ?? null);
  });
  previews = next;
  figures.hidden = !next.length;
  refocus?.focus();
  figurePlaceholder.hidden = true;
  const skipped = items.length - next.length;
  if (!skipped && document.activeElement === figureNote) output.focus();
  figureNote.hidden = skipped === 0;
  if (skipped) {
    figureNote.textContent = `Showing ${next.length} of ${items.length} figures. The console previews the first 16 and skips SVGs over 4,194,304 characters.`;
  }
  if (dialog.open) updateNavigation();
  return { count: items.length, skipped, revealTarget: updated ?? (skipped ? figureNote : repeated) };
}

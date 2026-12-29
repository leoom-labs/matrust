import fallback from '../data/release.json';
import { visitorPlatform } from '../lib/platform';
import { toast } from '../lib/ui';
import { archivesFor, compareTags, validTag } from '../lib/release';
const cacheKey = 'matrust-release-v1';
const endpoint = 'https://api.github.com/repos/leoom-labs/matrust';
const commands: Record<string,string> = { windows: 'Get-FileHash .\\{file} -Algorithm SHA256', macos: 'shasum -a 256 {file}', linux: 'sha256sum {file}' };
const container = document.querySelector<HTMLElement>('#release-assets')!;
const status = document.querySelector<HTMLElement>('#release-status')!;
const bundledLink = document.querySelector<HTMLElement>('#verify-bundled')!;
const os = visitorPlatform();
const recommended = os && container.querySelector<HTMLElement>(`[data-os="${os}"]`);
if (recommended) { container.prepend(recommended); recommended.classList.add('recommended'); recommended.querySelector<HTMLElement>('[data-recommended]')!.hidden = false; }
let copyRequest = 0;
for (const card of container.querySelectorAll('[data-os]')) {
  const button = card.querySelector('button')!;
  const checksum = card.querySelector<HTMLElement>('[data-sha256]')!;
  button.hidden = false;
  button.addEventListener('click', async () => {
    const request = ++copyRequest;
    try {
      await navigator.clipboard.writeText(checksum.textContent!);
      if (request === copyRequest) toast('SHA-256 copied');
    } catch {
      // A permission prompt may finish after the reader has moved on.
      if (request !== copyRequest) return;
      const selection = window.getSelection();
      if (!selection || (document.activeElement !== button && document.activeElement !== document.body)) return;
      // Firefox restarts Tab at the header after selecting a tabindex=-1 element.
      checksum.tabIndex = 0;
      checksum.addEventListener('blur', () => checksum.removeAttribute('tabindex'), { once: true });
      checksum.focus({ preventScroll: true });
      selection.selectAllChildren(checksum);
      toast('SHA-256 selected. Press Ctrl+C or ⌘C to copy.');
    }
  });
}
// Keep a slow response from swapping the checksum after an archive was
// selected, including keyboard activation, middle clicks and context menus.
let pinned = false;
// Space activates a button on keyup. Keep the checksum the reader pressed on.
container.addEventListener('keydown', event => {
  if (event.key === ' ' && event.target instanceof HTMLButtonElement) pinned = true;
});
for (const event of ['pointerdown', 'click', 'contextmenu', 'copy']) {
  document.addEventListener(event, e => {
    if (e.target instanceof Element && e.target.closest('#release-assets, [aria-labelledby="verify-title"]')) pinned = true;
  }, true);
}

function verifiedRelease(value: unknown) {
  const release = archivesFor(value);
  if (!release) return null;
  for (const asset of release.assets) {
    const bundled = fallback.assets.find(file => file.url === asset.url);
    if (bundled && (asset.size !== bundled.size || (asset.sha256 && asset.sha256 !== bundled.sha256))) return null;
    asset.sha256 ??= bundled?.sha256;
    if (!asset.sha256) return null;
  }
  return release;
}

function applyRelease(release: NonNullable<ReturnType<typeof verifiedRelease>>, cached = false) {
  if (pinned) return;
  for (const asset of release.assets) {
    const card = container.querySelector<HTMLElement>(`[data-os="${asset.os}"]`)!;
    card.querySelector('[data-filename]')!.textContent = asset.name;
    card.querySelector('[data-size]')!.textContent = `${(asset.size/1048576).toFixed(1)} MiB · ${asset.size.toLocaleString('en-US')} bytes`;
    card.querySelector('[data-sha256]')!.textContent = asset.sha256!;
    card.querySelector<HTMLAnchorElement>('[data-asset-download]')!.href = asset.url;
    document.querySelector(`[data-verify="${asset.os}"]`)!.textContent = commands[asset.os].replace('{file}', asset.name);
  }
  document.querySelectorAll<HTMLAnchorElement>(`a[href="${fallback.url}"]`).forEach(link => link.href = release.url);
  bundledLink.hidden = release.version === fallback.version;
  document.querySelector('#release-tag')!.textContent = release.version;
  status.textContent = `Version ${release.version.replace(/^v/,'')} · ${cached ? 'Cached release data' : 'Release data'} from GitHub.`;
}
async function fetchRelease(path: string): Promise<unknown> {
  const response = await fetch(endpoint + path, { signal: AbortSignal.timeout(5000), headers: { Accept: 'application/vnd.github+json' } });
  if (!response.ok) throw new Error(`GitHub ${response.status}`);
  return response.json();
}
function cachedRelease() {
  try {
    const cached = JSON.parse(localStorage.getItem(cacheKey) || 'null');
    if (!Number.isFinite(cached?.timestamp)) return null;
    const age = Date.now() - cached.timestamp;
    if (age >= 0 && age < 600_000) return verifiedRelease(cached.release);
  } catch { /* Bundled cards work without storage. */ }
  return null;
}

async function refresh() {
  const cached = cachedRelease();
  if (cached && compareTags(cached.version, fallback.version) >= 0) return applyRelease(cached, true);
  // GitHub excludes prereleases from latest.
  for (const path of ['/releases/latest', '/releases?per_page=5']) {
    let response: unknown;
    try { response = await fetchRelease(path); } catch { continue; }
    // The films of the course are a release too: take the newest one that holds the program.
    const release = (Array.isArray(response) ? response : [response]).find(verifiedRelease);
    const verified = verifiedRelease(release);
    if (!verified || compareTags(verified.version, fallback.version) < 0) continue;
    // Another tab may have finished checking for a release while we waited.
    const recent = cachedRelease();
    if (recent && compareTags(recent.version, verified.version) >= 0) return applyRelease(recent, true);
    applyRelease(verified);
    try { localStorage.setItem(cacheKey, JSON.stringify({ timestamp: Date.now(), release })); } catch { /* Optional cache. */ }
    return;
  }
}
// A saved home-page link can outlive its bundled release. Never substitute
// another version's checksums or overwrite the cache for the default page.
async function verifyVersion(tag: string) {
  if (tag === fallback.version) return;
  const downloads = document.querySelector<HTMLElement>('#downloads')!;
  downloads.hidden = true;
  bundledLink.hidden = false;
  if (!validTag(tag)) {
    status.textContent = 'Invalid release version. Check the verification link.';
    return;
  }
  status.textContent = `Loading checksums for ${tag}…`;
  try {
    const cached = cachedRelease();
    const exact = cached?.version === tag ? cached : verifiedRelease(await fetchRelease('/releases/tags/' + tag));
    if (exact?.version === tag) {
      applyRelease(exact, exact === cached);
      downloads.hidden = false;
      return;
    }
  } catch { /* The bundled version remains available via its own link. */ }
  status.textContent = `Checksums unavailable for ${tag}. Try again later.`;
}
const versions = new URLSearchParams(location.search).getAll('version');
if (!versions.length) void refresh();
else void verifyVersion(versions.length === 1 ? versions[0] : '');

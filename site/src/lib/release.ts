const releases = 'https://github.com/leoom-labs/matrust/releases';
const archives = [
  ['windows', 'windows-x64.zip'],
  ['macos', 'macos-arm64.tar.gz'],
  ['linux', 'linux-x64.tar.gz'],
] as const;

export function validTag(tag: unknown): tag is string {
  return typeof tag === 'string' && /^v\d+\.\d+\.\d+(?:-[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*)?$/.test(tag)
    && !identifiers(tag).some(id => /^0\d+$/.test(id));
}

function identifiers(tag: string) {
  // Only the first hyphen separates the core version from the prerelease.
  return tag.slice(1).replace('-', '.').split('.');
}

// SemVer precedence for validated tags. Numeric identifiers may exceed the
// safe integer range, and alphanumeric identifiers use ASCII ordering.
export function compareTags(a: string, b: string) {
  const left = identifiers(a), right = identifiers(b);
  for (let i = 0; i < Math.min(left.length, right.length); i++) {
    const x = left[i], y = right[i];
    if (x === y) continue;
    const nx = /^\d+$/.test(x), ny = /^\d+$/.test(y);
    if (nx !== ny) return nx ? -1 : 1;
    if (nx && x.length !== y.length) return x.length - y.length;
    return x < y ? -1 : 1;
  }
  // A stable release outranks any prerelease of the same core version.
  if (left.length === 3 || right.length === 3) return right.length - left.length;
  return left.length - right.length;
}

interface GithubAsset {
  name: string;
  size: number;
  browser_download_url: string;
  digest?: string | null;
}

// Match exactly what scripts/package.sh and scripts/package.ps1 produce.
// Both the browser and refresh-release use this before displaying or saving a release.
export function archivesFor(value: unknown) {
  const release = value as { tag_name?: unknown; draft?: boolean; assets?: GithubAsset[] } | null;
  const tag = release?.tag_name;
  const files = release?.assets;
  if (!validTag(tag) || release?.draft || !Array.isArray(files)) return null;
  const assets = [];
  for (const [os, suffix] of archives) {
    const name = `MatRust-${tag.slice(1)}-${suffix}`;
    const url = `${releases}/download/${tag}/${name}`;
    const [file, duplicate] = files.filter(asset => asset?.name === name);
    if (duplicate) return null;
    if (!file || file.browser_download_url !== url || !Number.isSafeInteger(file.size) || file.size <= 0) return null;
    if (file.digest != null && (typeof file.digest !== 'string' || !/^sha256:[a-f0-9]{64}$/i.test(file.digest))) return null;
    assets.push({ os, name, url, size: file.size, sha256: file.digest?.slice(7).toLowerCase() });
  }
  return { version: tag, url: `${releases}/tag/${tag}`, assets };
}

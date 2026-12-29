import { archivesFor, validTag } from '../src/lib/release.ts';
import { readFile, writeFile } from 'node:fs/promises';
const repository = 'https://api.github.com/repos/leoom-labs/matrust';
async function json(path) {
  const response = await fetch(repository + path, { headers: { Accept: 'application/vnd.github+json', 'User-Agent': 'MatRust-release-refresh' } });
  if (!response.ok) throw new Error(`GitHub ${response.status}: ${path}`);
  return response.json();
}
// This fallback is deliberately pinned to the initial release, including prereleases.
const tag = process.argv[2] ?? JSON.parse(await readFile(new URL('../src/data/release.json', import.meta.url), 'utf8')).version;
if (!validTag(tag)) throw new Error('Invalid release tag');
const release = await json(`/releases/tags/${tag}`);
const verified = archivesFor(release);
if (verified?.version !== tag) throw new Error('Incomplete or inconsistent release');
for (const asset of verified.assets) {
  const checksum = release.assets.find(file => file?.name === `${asset.name}.sha256`);
  if (checksum?.browser_download_url !== `${asset.url}.sha256`) throw new Error(`Missing checksum for ${asset.name}`);
  const response = await fetch(checksum.browser_download_url);
  if (!response.ok) throw new Error(`Checksum HTTP ${response.status}`);
  const text = await response.text();
  const sha256 = text.match(/^([a-f0-9]{64})\s+\*?(.+)$/im);
  if (!sha256 || sha256[2].trim() !== asset.name) throw new Error(`Invalid checksum for ${asset.name}`);
  const digest = sha256[1].toLowerCase();
  if (asset.sha256 && asset.sha256 !== digest) throw new Error(`Conflicting checksum for ${asset.name}`);
  asset.sha256 = digest;
}
await writeFile(new URL('../src/data/release.json', import.meta.url), JSON.stringify(verified, null, 2) + '\n');
console.log(`Saved verified checksums and sizes for ${verified.assets.length} ${tag} archives.`);

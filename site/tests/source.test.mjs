import { archivesFor, validTag } from '../src/lib/release.ts';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Worker } from 'node:worker_threads';
import { splitFunctions, functions } from '../src/lib/functions.ts';
import { detectPlatform } from '../src/lib/platform.ts';
import { encodeCode, decodeCode, plainCodeHash, MAX_CODE_BYTES } from '../src/lib/share.ts';
import release from '../src/data/release.json' with { type:'json' };

test('help split preserves every source section, its first example and evidence notes', () => {
  const source = readFileSync(new URL('../../assets/help/functions.md', import.meta.url),'utf8');
  const headings = [...source.matchAll(/^## ([^\r\n]+)/gm)].map(match=>match[1].trim());
  const count = new Set(headings).size;
  assert.equal(headings.length,count);
  assert.equal(functions.length,count);
  assert.ok(count>750);
  assert.equal(new Set(functions.map(fn=>fn.name)).size,count);
  assert.ok(functions.find(fn=>fn.name==='linspace').example.includes('linspace'));
  const input = '## demo\nFirst summary.\nSyntax: demo(A)\nExample: demo([1 2])\nCompatibility notes: Only scalar input; matrices are rejected.\n';
  const result = splitFunctions(input)[0];
  assert.equal(result.summary,'First summary.');
  assert.equal(result.example,'demo([1 2])');
  assert.ok(result.html.includes('matrices are rejected'));
  assert.ok(result.html.includes('Only scalar input'));
  assert.throws(()=>splitFunctions('## bad/name\nHelp'),/Invalid/);
  assert.equal(splitFunctions('## a\nFirst\n## a\nSecond')[0].summary,'Second');
  assert.ok(splitFunctions('## a\nFirst\n## a\nSecond')[0].html.includes('First'));
  assert.ok(functions.find(fn=>fn.name==='containers.Map'));
  assert.doesNotMatch(functions.find(fn=>fn.name==='norm').html,/Vectors only/);
  assert.match(functions.find(fn=>fn.name==='norm').summary,/Vector and matrix norms/);
  assert.ok(!result.html.includes(result.summary));
  const wrapped = splitFunctions('## demo\nSummary\nThe first line\ncontinues here.\nNext sentence.')[0];
  assert.equal(wrapped.html, '<p>The first line\ncontinues here.</p>\n<p>Next sentence.</p>');
  const overloaded = splitFunctions('## example\nShort.\nSyntax: a < b\nSyntax: b & c\nExample: f(1)')[0];
  assert.equal(overloaded.html,'<h2>Syntax</h2>\n<pre><code>a &lt; b\nb &amp; c</code></pre>\n<h2>Example</h2>\n<pre><code>f(1)</code></pre>');
});
test('release fallback is complete and version-consistent', () => {
  assert.ok(validTag(release.version));
  assert.deepEqual(release.assets.map(asset=>asset.os).sort(),['linux','macos','windows']);
  for (const asset of release.assets) {
    assert.match(asset.sha256,/^[a-f0-9]{64}$/);
    assert.ok(asset.size>20000000);
    assert.ok(asset.url.endsWith('/'+asset.name));
    assert.ok(asset.url.includes(`/${release.version}/`));
    assert.ok(asset.name.includes(release.version.slice(1)));
  }
});
test('release archives must match the tag, target architecture and canonical URL', () => {
  const assets = release.assets.map(file => ({ name:file.name, size:file.size, browser_download_url:file.url, digest:'sha256:'+file.sha256 }));
  const input = { tag_name: release.version, assets };
  const linux = assets.at(-1);
  const arm = { ...linux, name: linux.name.replace('x64', 'arm64'), browser_download_url: linux.browser_download_url.replace('x64', 'arm64') };
  assert.deepEqual(archivesFor({ ...input, assets: [arm, ...assets] }), release);
  assert.equal(archivesFor({ ...input, assets: [arm, ...assets.slice(0,-1)] }), null);
  for (const tag of ['v1.1.1/extra', 'v1.1.1;cmd', 'v1.1.1?test', 'v1.1.1-', null]) assert.equal(validTag(tag), false);
  for (const invalid of [{ size: 0 }, { size: 1.1 }, { digest: 'broken' }, { digest: {} },
    { browser_download_url: linux.browser_download_url.replace(release.version, 'v0.0.0') },
    { browser_download_url: linux.browser_download_url + '?x=1' }]) {
    assert.equal(archivesFor({ ...input, assets: [...assets.slice(0,-1), { ...linux, ...invalid }] }), null);
  }
});
test('platform detection excludes mobile devices and incompatible architectures', () => {
  assert.equal(detectPlatform('Windows NT 10.0'),'windows');
  assert.equal(detectPlatform('Macintosh; Intel Mac OS X'),'macos');
  assert.equal(detectPlatform('X11; Linux x86_64'),'linux');
  assert.equal(detectPlatform('Linux; Android 14'),null);
  assert.equal(detectPlatform('iPhone; CPU iPhone OS 17_0 like Mac OS X'),null);
  for (const ua of ['unknown', 'X11; FreeBSD', 'X11; CrOS x86_64', 'Linux aarch64', 'Linux i686', 'Windows NT 10.0; ARM64', 'Linux armv7l', 'Linux ppc64le']) {
    assert.equal(detectPlatform(ua), null, ua);
  }
});
test('versioned sharing round trips Unicode, plain and compressed links', async () => {
  const code = "s = 'שלום π';\ndisp(s)\n".repeat(200);
  const compressed = await encodeCode(code);
  assert.match(compressed,/^v1z\./);
  assert.equal(await decodeCode(compressed),code);
  assert.equal(await decodeCode(plainCodeHash(code).slice(6)),code);
  assert.equal(await decodeCode(await encodeCode('')),'');
  await assert.rejects(decodeCode('v9.Zg'),/Unsupported/);
  await assert.rejects(decodeCode('v1.%%%%'),/Invalid/);
  await assert.rejects(encodeCode('a'.repeat(MAX_CODE_BYTES+1)),/64 KiB/);
});
test('compressed payloads cannot expand beyond the code bound', async () => {
  const bytes = new TextEncoder().encode('a'.repeat(MAX_CODE_BYTES+1));
  const compressed = new Uint8Array(await new Response(new Blob([bytes]).stream().pipeThrough(new CompressionStream('deflate'))).arrayBuffer());
  await assert.rejects(decodeCode('v1z.'+Buffer.from(compressed).toString('base64url')),/64 KiB/);
});
test('mock worker implements run, workspace, reset and version contract', async () => {
  const worker = new Worker(new URL('../scripts/mock-node-runner.mjs',import.meta.url));
  let id=0;
  const request = (type,code) => new Promise((resolve,reject) => { worker.once('message',resolve);worker.once('error',reject);worker.postMessage({type,code,id:++id}); });
  try {
    const response = await request('run','anything');
    const result = JSON.parse(response.result);
    assert.equal(response.id,1);
    assert.match(result.output,/canned/);
    assert.equal(result.error,null);
    assert.match(result.figures[0].svg,/^<svg/);
    const workspace = JSON.parse((await request('workspace')).result);
    assert.equal(workspace[0].class,'double');
    await request('reset');
    assert.deepEqual(JSON.parse((await request('workspace')).result),[]);
    assert.match((await request('version')).result,/preview/);
  } finally { await worker.terminate(); }
});
test('sharing works without CompressionStream', async () => {
  const compression=globalThis.CompressionStream;
  try {
    globalThis.CompressionStream=undefined;
    const encoded=await encodeCode("disp('π')");
    assert.match(encoded,/^v1\./);
    assert.equal(await decodeCode(encoded),"disp('π')");
  } finally {globalThis.CompressionStream=compression;}
});
test('help text renders verbatim: apostrophes, Markdown and HTML characters, code listings', () => {
  const decode = html => html.replace(/<[^>]+>/g, '').replace(/&(amp|lt|gt|quot|#39);/g, (_, name) => ({ amp:'&', lt:'<', gt:'>', quot:'"', '#39':"'" })[name]).trim();
  const line = "Interpreter must be 'none' & <b>x</b> *a* _b_ `c` [l](u) #1 \\n ~s~ 1. - > |t| \"q\" www.example.com";
  const demo = splitFunctions('## demo\nSummary\n' + line + '\n')[0];
  assert.ok(demo.html.includes('<code>c</code>'));
  assert.equal(decode(demo.html), line.replace('`c`', 'c'));
  const untrusted = splitFunctions('## demo\n`<img>`\nUse `<b>&</b>` or `unclosed')[0];
  assert.equal(untrusted.summaryHtml, '<code>&lt;img&gt;</code>');
  assert.equal(untrusted.html, '<p>Use <code>&lt;b&gt;&amp;&lt;/b&gt;</code> or `unclosed</p>');
  const annotation = functions.find(fn => fn.name === 'annotation').html;
  assert.ok(decode(annotation).includes("supports Interpreter 'tex' or 'none' and EdgeColor 'none' or black"));
  const listing = functions.find(fn => fn.name === 'function').html;
  assert.ok(listing.includes('<pre><code>function y = twice(x)\ny = 2 * x;\nend</code></pre>'));
  for (const fn of functions) {
    assert.doesNotMatch(fn.html, /&amp;(#\d+|[a-z]+);/, fn.name);
    // Reconstruct inline delimiters before comparing to the source. Listings
    // keep their exact text, including any literal backticks.
    const prose = fn.html.replace(/<p>([^]*?)<\/p>/g, (_, body) =>
      body.replace(/<code>(.*?)<\/code>/g, '`$1`'));
    const text = fn.summary + '\n' + decode(prose);
    for (const field of fn.text.matchAll(/^(Syntax|Example):[ \t]*(.*)$/gm)) {
      assert.ok(fn.html.includes(`<h2>${field[1]}</h2>`), fn.name);
      assert.ok(text.includes(field[2].trim()), `${fn.name}: ${field[2]}`);
    }
    for (const source of fn.text.split('\n').map(line => line.trim()).filter(line => line && !/^(Syntax|Example):/.test(line))) assert.ok(text.includes(source), `${fn.name}: ${source}`);
  }
});

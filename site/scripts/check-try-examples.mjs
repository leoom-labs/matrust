// Offline deterministic audit of function-reference "Try it" links and
// src/data/browser-examples.json against the local browser Wasm engine.
// Runs every script inside a fresh standalone Wasm Session (no host/file side effects).
//
// Usage:
//   node scripts/check-try-examples.mjs [--dist <dir>] [--engine <dir>] [--source] [--jobs <n>] [--timeout-ms <ms>] [--json]
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { availableParallelism } from 'node:os';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';

if (!isMainThread) {
  const { engineJsUrl, wasmPath } = workerData;
  const { initSync, Session } = await import(engineJsUrl);
  const wasmBytes = readFileSync(wasmPath);
  initSync({ module: wasmBytes });

  parentPort.on('message', task => {
    if (task.type === 'exit') process.exit(0);
    const session = new Session();
    const started = performance.now();
    try {
      const raw = session.run(task.code);
      const parsed = JSON.parse(raw);
      const ms = Math.round(performance.now() - started);
      parentPort.postMessage({
        id: task.id,
        ok: parsed.error === null || parsed.error === undefined,
        panic: false,
        timeout: false,
        error: parsed.error ?? null,
        ms,
      });
    } catch (error) {
      const ms = Math.round(performance.now() - started);
      parentPort.postMessage({
        id: task.id,
        ok: false,
        panic: true,
        timeout: false,
        error: error instanceof Error ? `${error.name}: ${error.message}` : String(error),
        ms,
      });
      // A Wasm trap poisons the instance; terminate so the coordinator spawns a fresh worker.
      process.exit(0);
    } finally {
      try { session.free(); } catch {}
    }
  });
} else {
  const scriptDir = dirname(fileURLToPath(import.meta.url));
  const siteDir = resolve(scriptDir, '..');
  const { functions, browserExamples } = await import(pathToFileURL(resolve(siteDir, 'src/lib/functions.ts')).href);
  const { decodeCode } = await import(pathToFileURL(resolve(siteDir, 'src/lib/share.ts')).href);

  const args = process.argv.slice(2);
  let distDir = resolve(siteDir, 'dist');
  let engineDir = null;
  let sourceOnly = false;
  let jobs = Math.min(4, Math.max(1, availableParallelism()));
  let timeoutMs = 15000;
  let jsonOutput = false;

  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === '--dist') distDir = resolve(args[++i] ?? '');
    else if (arg === '--engine') engineDir = resolve(args[++i] ?? '');
    else if (arg === '--source') sourceOnly = true;
    else if (arg === '--jobs') jobs = Math.max(1, Number.parseInt(args[++i] ?? '1', 10) || 1);
    else if (arg === '--timeout-ms') timeoutMs = Math.max(1000, Number.parseInt(args[++i] ?? '15000', 10) || 15000);
    else if (arg === '--json') jsonOutput = true;
    else if (arg === '--help' || arg === '-h') {
      console.log('Usage: node scripts/check-try-examples.mjs [--dist <dir>] [--engine <dir>] [--source] [--jobs <n>] [--timeout-ms <ms>] [--json]');
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }

  const candidateEngines = engineDir
    ? [engineDir]
    : [resolve(distDir, 'engine'), resolve(siteDir, 'dist/engine'), resolve(siteDir, 'public/engine')];
  const resolvedEngineDir = candidateEngines.find(dir =>
    existsSync(resolve(dir, 'matrust_web.js')) && existsSync(resolve(dir, 'matrust_web_bg.wasm')));
  if (!resolvedEngineDir) {
    throw new Error(`Browser Wasm engine not found in: ${candidateEngines.join(', ')}`);
  }
  const engineJsUrl = pathToFileURL(resolve(resolvedEngineDir, 'matrust_web.js')).href;
  const wasmPath = resolve(resolvedEngineDir, 'matrust_web_bg.wasm');

  const startedAt = performance.now();
  const fnByName = new Map(functions.map(fn => [fn.name, fn]));
  const manifestIssues = [];
  const htmlIssues = [];

  // 1. Validate browser-examples.json integrity against assets/help/functions.md.
  for (const [key, note] of Object.entries(browserExamples.reasons)) {
    if (typeof note !== 'string' || !note.trim()) {
      manifestIssues.push({ name: key, message: 'Reason note must be a non-empty string.' });
    }
  }
  for (const [name, reason] of Object.entries(browserExamples.unavailable)) {
    if (!Object.hasOwn(browserExamples.reasons, reason)) {
      manifestIssues.push({ name, message: `Unknown reason "${reason}" in unavailable.` });
    }
    if (Object.hasOwn(browserExamples.skipExamples, name)) {
      manifestIssues.push({ name, message: 'Function listed in both unavailable and skipExamples.' });
    }
    const fn = fnByName.get(name);
    if (!fn) {
      manifestIssues.push({ name, message: 'Unavailable entry does not match any function in assets/help/functions.md.' });
    } else if (fn.examples.length === 0) {
      manifestIssues.push({ name, message: 'Unavailable entry has no Example: lines in assets/help/functions.md.' });
    }
  }
  for (const [name, entry] of Object.entries(browserExamples.skipExamples)) {
    if (!Object.hasOwn(browserExamples.reasons, entry.reason)) {
      manifestIssues.push({ name, message: `Unknown reason "${entry.reason}" in skipExamples.` });
    }
    const fn = fnByName.get(name);
    if (!fn) {
      manifestIssues.push({ name, message: 'skipExamples entry does not match any function in assets/help/functions.md.' });
      continue;
    }
    if (!Array.isArray(entry.examples) || entry.examples.length === 0) {
      manifestIssues.push({ name, message: 'skipExamples entry must list at least one example.' });
      continue;
    }
    const available = new Set(fn.examples);
    for (const ex of entry.examples) {
      if (!available.has(ex)) {
        manifestIssues.push({ name, message: `Skipped example not found verbatim in help source: ${ex.slice(0, 80)}` });
      }
    }
  }

  // 2. Collect Try it scripts (from built dist HTML unless --source is passed).
  const tryTasks = [];
  let alternateExampleCount = 0;
  let localGuidanceCount = 0;

  if (!sourceOnly) {
    const docsFunctionsDir = resolve(distDir, 'docs/functions');
    if (!existsSync(docsFunctionsDir)) {
      throw new Error(`Built function pages not found at ${docsFunctionsDir} (pass --dist <dir> or --source).`);
    }
    const builtNames = readdirSync(docsFunctionsDir, { withFileTypes: true })
      .filter(entry => entry.isDirectory())
      .map(entry => entry.name)
      .sort();
    const expectedNames = functions.map(fn => fn.name).sort();
    const builtSet = new Set(builtNames);
    const expectedSet = new Set(expectedNames);
    for (const name of expectedNames) {
      if (!builtSet.has(name)) htmlIssues.push({ name, message: 'Missing built function page in dist.' });
    }
    for (const name of builtNames) {
      if (!expectedSet.has(name)) htmlIssues.push({ name, message: 'Unexpected extra function directory in dist.' });
    }

    for (const fn of functions) {
      const pagePath = resolve(docsFunctionsDir, fn.name, 'index.html');
      if (!existsSync(pagePath)) continue;
      const html = readFileSync(pagePath, 'utf8');
      const tryLinks = [...html.matchAll(/href="\/try\/#code=([^"]+)"/g)].map(match => match[1]);
      if (fn.tryExample !== null) {
        if (tryLinks.length !== 1) {
          htmlIssues.push({ name: fn.name, message: `Expected 1 Try it link, found ${tryLinks.length}.` });
          continue;
        }
        let decoded;
        try {
          decoded = await decodeCode(tryLinks[0]);
        } catch (error) {
          htmlIssues.push({ name: fn.name, message: `Failed to decode Try it link: ${error}` });
          continue;
        }
        if (decoded !== fn.tryExample) {
          htmlIssues.push({ name: fn.name, message: 'Decoded Try it link does not match fn.tryExample.' });
        }
        if (fn.tryExample !== fn.examples[0]) alternateExampleCount++;
        tryTasks.push({ kind: 'try', name: fn.name, code: decoded });
      } else {
        if (tryLinks.length !== 0) {
          htmlIssues.push({ name: fn.name, message: `Expected 0 Try it links, found ${tryLinks.length}.` });
        }
        if (fn.examples.length > 0) {
          localGuidanceCount++;
          if (!fn.localRunNote) {
            htmlIssues.push({ name: fn.name, message: 'Function has examples but neither Try it link nor localRunNote.' });
          } else {
            if (!html.includes('href="/download/"')) {
              htmlIssues.push({ name: fn.name, message: 'Local-run guidance page is missing /download/ link.' });
            }
            if (!html.includes(fn.localRunNote)) {
              htmlIssues.push({ name: fn.name, message: 'Local-run guidance text missing from built HTML.' });
            }
          }
        }
      }
    }
  } else {
    for (const fn of functions) {
      if (fn.tryExample !== null) {
        if (fn.tryExample !== fn.examples[0]) alternateExampleCount++;
        tryTasks.push({ kind: 'try', name: fn.name, code: fn.tryExample });
      } else if (fn.examples.length > 0) {
        localGuidanceCount++;
        if (!fn.localRunNote) {
          manifestIssues.push({ name: fn.name, message: 'Function has examples but neither tryExample nor localRunNote.' });
        }
      }
    }
  }

  // 3. Also verify every suppressed/skipped example actually fails in Wasm (no stale entries).
  const suppressedTasks = [];
  for (const [name] of Object.entries(browserExamples.unavailable)) {
    const fn = fnByName.get(name);
    if (!fn) continue;
    for (let idx = 0; idx < fn.examples.length; idx++) {
      suppressedTasks.push({ kind: 'unavailable', name, idx, code: fn.examples[idx] });
    }
  }
  for (const [name, entry] of Object.entries(browserExamples.skipExamples)) {
    const fn = fnByName.get(name);
    if (!fn) continue;
    const available = new Set(fn.examples);
    for (let idx = 0; idx < entry.examples.length; idx++) {
      const code = entry.examples[idx];
      if (!available.has(code)) continue;
      suppressedTasks.push({ kind: 'skip', name, idx, code });
    }
  }

  // Run all Wasm tasks across a deterministic worker pool.
  const allTasks = [...tryTasks, ...suppressedTasks].map((task, id) => ({ ...task, id }));
  const results = new Array(allTasks.length);
  let nextIndex = 0;

  async function runWorkerLoop() {
    let worker = null;
    const spawn = () => new Worker(new URL(import.meta.url), {
      workerData: { engineJsUrl, wasmPath },
    });
    const dispose = async () => {
      if (!worker) return;
      const current = worker;
      worker = null;
      try { await current.terminate(); } catch {}
    };

    try {
      while (true) {
        const index = nextIndex++;
        if (index >= allTasks.length) break;
        const task = allTasks[index];
        worker ??= spawn();

        const outcome = await new Promise(resolveOutcome => {
          let settled = false;
          const finish = value => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            worker?.off('message', onMessage);
            worker?.off('error', onError);
            worker?.off('exit', onExit);
            resolveOutcome(value);
          };
          const onMessage = message => {
            if (message.id !== task.id) return;
            if (message.panic) worker = null;
            finish(message);
          };
          const onError = error => {
            worker = null;
            finish({ id: task.id, ok: false, panic: true, timeout: false, error: String(error), ms: 0 });
          };
          const onExit = code => {
            worker = null;
            finish({ id: task.id, ok: false, panic: true, timeout: false, error: `Worker exited unexpectedly (${code})`, ms: 0 });
          };
          const timer = setTimeout(async () => {
            await dispose();
            finish({ id: task.id, ok: false, panic: false, timeout: true, error: `Timed out after ${timeoutMs} ms`, ms: timeoutMs });
          }, timeoutMs);

          worker.on('message', onMessage);
          worker.on('error', onError);
          worker.on('exit', onExit);
          worker.postMessage({ id: task.id, code: task.code });
        });

        results[index] = { ...task, ...outcome };
      }
    } finally {
      await dispose();
    }
  }

  const workerCount = Math.min(jobs, Math.max(1, allTasks.length));
  await Promise.all(Array.from({ length: workerCount }, () => runWorkerLoop()));

  const tryFailures = [];
  const staleSuppressions = [];
  let tryPassed = 0;
  let suppressedVerified = 0;

  for (const res of results) {
    if (res.kind === 'try') {
      if (res.ok) tryPassed++;
      else tryFailures.push({ name: res.name, panic: res.panic, timeout: res.timeout, error: res.error, code: res.code });
    } else {
      if (!res.ok) suppressedVerified++;
      else staleSuppressions.push({ name: res.name, kind: res.kind, idx: res.idx, code: res.code });
    }
  }

  tryFailures.sort((a, b) => a.name.localeCompare(b.name));
  staleSuppressions.sort((a, b) => a.name.localeCompare(b.name) || a.idx - b.idx);
  manifestIssues.sort((a, b) => a.name.localeCompare(b.name));
  htmlIssues.sort((a, b) => a.name.localeCompare(b.name));

  const elapsedMs = Math.round(performance.now() - startedAt);
  const summary = {
    mode: sourceOnly ? 'source' : 'dist',
    distDir: sourceOnly ? null : distDir,
    engineDir: resolvedEngineDir,
    functionsTotal: functions.length,
    tryLinksTotal: tryTasks.length,
    tryLinksPassed: tryPassed,
    tryLinksFailed: tryFailures.length,
    alternateExamplesUsed: alternateExampleCount,
    localGuidancePages: localGuidanceCount,
    suppressedExamplesChecked: suppressedTasks.length,
    suppressedExamplesVerifiedFailing: suppressedVerified,
    staleSuppressionsCount: staleSuppressions.length,
    manifestIssuesCount: manifestIssues.length,
    htmlIssuesCount: htmlIssues.length,
    elapsedMs,
    tryFailures,
    staleSuppressions,
    manifestIssues,
    htmlIssues,
  };

  if (jsonOutput) {
    console.log(JSON.stringify(summary, null, 2));
  } else {
    console.log(
      `Try-it audit (${summary.mode}): ${summary.tryLinksPassed}/${summary.tryLinksTotal} Try it links passed ` +
      `(${summary.alternateExamplesUsed} alternate examples), ${summary.localGuidancePages} local-run pages, ` +
      `${summary.suppressedExamplesVerifiedFailing}/${summary.suppressedExamplesChecked} suppressed examples confirmed failing ` +
      `in ${(elapsedMs / 1000).toFixed(1)}s.`
    );
    if (manifestIssues.length) {
      console.error(`\nManifest issues (${manifestIssues.length}):`);
      for (const issue of manifestIssues) console.error(`  - ${issue.name}: ${issue.message}`);
    }
    if (htmlIssues.length) {
      console.error(`\nHTML issues (${htmlIssues.length}):`);
      for (const issue of htmlIssues) console.error(`  - ${issue.name}: ${issue.message}`);
    }
    if (staleSuppressions.length) {
      console.error(`\nStale suppressions that now pass in Wasm (${staleSuppressions.length}):`);
      for (const item of staleSuppressions) console.error(`  - ${item.name} [${item.kind}#${item.idx}]: ${item.code}`);
    }
    if (tryFailures.length) {
      console.error(`\nFailing Try it examples (${tryFailures.length}):`);
      for (const item of tryFailures) {
        const tag = item.panic ? 'PANIC' : item.timeout ? 'TIMEOUT' : 'ERROR';
        console.error(`  - ${item.name} [${tag}]: ${item.error}`);
      }
    }
  }

  const totalFailures = tryFailures.length + staleSuppressions.length + manifestIssues.length + htmlIssues.length;
  process.exit(totalFailures === 0 ? 0 : 1);
}

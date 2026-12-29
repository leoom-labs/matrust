// Offline transport checks. Run with Node 22.23+ using node --test web/worker.test.mjs.
// The real bundle check additionally needs web/pkg from web/build.sh.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { copyFile, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";
import { Worker as Thread } from "node:worker_threads";
import { EngineClient } from "../site/src/try/engine-client.ts";

// Match browser event delivery. In particular, browsers do not turn a rejected
// async onmessage promise into worker.onerror. Fail that case on timeout.
const bootstrap = new URL("data:text/javascript," + encodeURIComponent(`
    import { parentPort, workerData } from "node:worker_threads";
    globalThis.self = globalThis;
    globalThis.postMessage = data => parentPort.postMessage(data);
    globalThis.fetch = () => { throw new Error("unexpected second Wasm fetch"); };
    await import(workerData);
    parentPort.on("message", data => self.onmessage({ data })?.catch(() => {}));
`));
const stub = `
    const memory = { buffer: { byteLength: 0 } };
    export default async function init(options) {
        if (options && !(options.module_or_path instanceof WebAssembly.Module)) throw new Error("load failed");
        return { memory };
    }
    export const version = () => "0.1.5";
    export class Session {
        run(code) {
            if (code.startsWith("heap=")) memory.buffer.byteLength = Number(code.slice(5));
            if (code === "trap") throw new WebAssembly.RuntimeError("unreachable");
            return JSON.stringify({ output: code, error: null, figures: [], ms: 0 });
        }
        workspace() { return "[]"; }
        reset() {}
    }
`;
const pkg = new URL("./pkg/", import.meta.url);

async function harness(t, real = false) {
    const dir = await mkdtemp(join(tmpdir(), "matrust-worker-"));
    t.after(() => rm(dir, { recursive: true, force: true }));
    await writeFile(join(dir, "package.json"), '{"type":"module"}');
    await copyFile(new URL("./worker.js", import.meta.url), join(dir, "worker.js"));
    const glue = join(dir, "matrust_web.js");
    if (real) await copyFile(new URL("matrust_web.js", pkg), glue);
    else await writeFile(glue, stub);

    const seen = { messages: [], progress: [], workers: [], downloads: 0, idleErrors: [] };
    const previous = globalThis.Worker;
    globalThis.Worker = class {
        constructor(url) {
            const module = url instanceof URL ? url.href : pathToFileURL(join(dir, "worker.js")).href;
            this.thread = new Thread(bootstrap, { workerData: module });
            this.thread.on("message", data => this.onmessage({ data }));
            this.thread.on("error", () => this.onerror({ preventDefault() {} }));
            seen.workers.push(this);
        }
        postMessage(data, transfer) {
            seen.messages.push(data.type);
            this.thread.postMessage(data, transfer);
            if (data.wasm instanceof ArrayBuffer) assert.equal(data.wasm.byteLength, 0, "transfer ownership");
        }
        terminate() { void this.thread.terminate(); }
    };
    const bytes = real ? await readFile(new URL("matrust_web_bg.wasm", pkg)) : new Uint8Array([0,97,115,109,1,0,0,0]);
    const response = path => {
        if (path === "/engine/worker.js") return new Response("worker");
        if (path === "/engine/size.json") return Response.json({ bytes: bytes.length });
        assert.equal(path, "/engine/matrust_web_bg.wasm");
        seen.downloads++;
        return new Response(bytes);
    };
    const network = t.mock.method(globalThis, "fetch", async path => response(path));
    const client = new EngineClient(
        info => seen.progress.push(info),
        preview => { seen.preview = preview; },
        error => seen.idleErrors.push(error),
    );
    t.after(() => { client.dispose(); globalThis.Worker = previous; });
    return { client, seen, network, response };
}

test("a failed version handshake rejects every wait and retries with a fresh download", async t => {
    const { client, seen, network, response } = await harness(t);
    network.mock.mockImplementation(async path => path.endsWith(".wasm") ? new Response("") : response(path));
    await Promise.all([client.run("first"), client.workspace()].map(p => assert.rejects(p, /could not load/)));
    assert.deepEqual(seen.messages, ["version"]);
    network.mock.mockImplementation(async path => response(path));
    assert.equal((await client.run("ok")).output, "ok");
    assert.deepEqual(seen.messages, ["version", "version", "run"]);
    assert.equal(seen.progress.at(-1), null);
});

test("a trap delivers worker.onerror before the script timeout and resets the session", async t => {
    const { client, seen } = await harness(t);
    assert.equal((await client.run("ready")).output, "ready");
    await assert.rejects(client.run("trap"), /engine stopped.*workspace was cleared/);
    assert.equal((await client.run("recovered")).output, "recovered");
    assert.equal(seen.workers.length, 2);
    seen.workers[0].onmessageerror();
    assert.deepEqual(await client.workspace(), []);
    assert.equal(seen.workers.length, 2);
});

test("Stop during a download allows an immediate retry and ignores the late response", async t => {
    const { client, seen, network } = await harness(t);
    const delayed = Promise.withResolvers();
    network.mock.mockImplementationOnce(() => delayed.promise);
    const first = client.run("old");
    client.stop();
    assert.equal((await client.run("new")).output, "new");
    delayed.resolve(new Response("", { status: 404 }));
    await assert.rejects(first, /Execution stopped/);
    assert.equal(seen.preview, false);
    assert.deepEqual(seen.messages, ["version", "run"]);
    assert.equal(seen.downloads, 1);
    assert.equal(seen.progress.at(-1), null);
});

test("Stop rejects in-flight requests and late worker messages cannot affect a new Run", async t => {
    const { client, seen } = await harness(t);
    assert.equal((await client.run("ready")).output, "ready");
    const old = seen.workers[0];
    const pending = [client.run("old"), client.workspace()];
    client.stop();
    await Promise.all(pending.map(p => assert.rejects(p, /Execution stopped/)));
    assert.equal((await client.run("new")).output, "new");
    const workspace = client.workspace();
    old.onerror({ preventDefault() {} });
    old.onmessage({ data: { id: seen.messages.length, result: null, error: "old error" } });
    assert.deepEqual(await workspace, []);
    assert.equal(seen.workers.length, 2);
});

test("an idle failure is reported once and a retired worker cannot clear the new session", async t => {
    const { client, seen } = await harness(t);
    await client.run("ready");
    const old = seen.workers[0];
    old.onerror({ preventDefault() {} });
    assert.equal(seen.idleErrors.length, 1);
    assert.match(seen.idleErrors[0], /workspace was cleared/i);
    assert.equal((await client.run("retry")).output, "retry");
    old.onmessageerror();
    old.onerror({ preventDefault() {} });
    assert.equal(seen.idleErrors.length, 1);
    assert.deepEqual(await client.workspace(), []);
    assert.equal(seen.workers.length, 2);
});

test("Reset retires only large heaps and reuses compiled code without another download", async t => {
    const { client, seen } = await harness(t);
    const limit = 128 * 1024 * 1024;
    await client.run('heap=' + (limit - 1));
    await client.reset();
    assert.deepEqual(await client.workspacePage("", 0), []);
    assert.equal(seen.workers.length, 1);
    for (let i = 1; i <= 2; i++) {
        await client.run('heap=' + limit);
        await client.reset();
        assert.equal(seen.workers.length, i);
        assert.equal((await client.run('again')).output, 'again');
        assert.equal(seen.workers.length, i + 1);
        assert.equal(seen.downloads, 1);
    }
});

test("a pending Run keeps the session after a large Reset", async t => {
    const { client, seen } = await harness(t);
    await client.run('heap=' + 256 * 1024 * 1024);
    const [, result] = await Promise.all([client.reset(), client.run('after')]);
    assert.equal(result.output, 'after');
    assert.deepEqual(await client.workspacePage("", 0), []);
    assert.equal(seen.workers.length, 1);
});

test("the preview worker stays lazy and receives no Wasm bytes", async t => {
    const { client, seen, network } = await harness(t);
    network.mock.mockImplementation(() => new Response("", { status: 404 }));
    await client.reset();
    assert.equal(network.mock.callCount(), 0);
    assert.match((await client.run("x")).output, /canned/);
    assert.equal(seen.preview, true);
    assert.equal(network.mock.callCount(), 1);
});

test("older sessions fall back to complete responses and filters cannot restart a stopped worker", async t => {
    const { client, seen, network } = await harness(t);
    await assert.rejects(client.workspacePage("x", 0), /Execution stopped/);
    assert.equal(network.mock.callCount(), 0);
    assert.equal((await client.run("legacy", true)).output, "legacy");
    assert.deepEqual(await client.workspacePage("x", 50), []);
    client.stop();
    await assert.rejects(client.workspacePage("x", 0), /Execution stopped/);
    assert.equal(seen.downloads, 1);
    assert.deepEqual(seen.messages, ["version", "run", "workspace"]);
});

test("a newer filter, Run or Reset supersedes pending pages without stopping the session", async t => {
    const { client, seen } = await harness(t);
    await client.run("ready");
    for (const next of [() => client.workspacePage("new", 0), () => client.run("new"), () => client.reset()]) {
        const stale = assert.rejects(client.workspacePage("old", 0), /superseded/);
        await Promise.all([stale, next()]);
    }
    assert.equal((await client.run("ok")).output, "ok");
    assert.equal(seen.workers.length, 1);
});

test("the real worker runs the measured Wasm without another fetch", {
    skip: !existsSync(new URL("matrust_web_bg.wasm", pkg)),
}, async t => {
    const { client, seen } = await harness(t, true);
    assert.match((await client.run("x = 7")).output, /7/);
    assert.match((await client.run("missing_function(1)")).error, /missing_function/);
    assert.equal((await client.workspace())[0].name, "x");
    assert.equal(seen.downloads, 1);
    assert.equal(seen.workers.length, 1);
    assert.ok(seen.progress.some(p => p && p.loaded > 0 && p.loaded === p.total));
    await client.reset();
    assert.deepEqual(await client.workspace(), []);
});

test("the real worker opts into figure previews and filtered pages without changing full snapshots", {
    skip: !existsSync(new URL("matrust_web_bg.wasm", pkg)),
}, async t => {
    const { Session } = await import(new URL("matrust_web.js", pkg));
    const { client, seen } = await harness(t, true);
    const variables = Array.from({ length: 55 }, (_, i) => `var${i} = ${i};`).join("\n");
    const first = await client.run(`${variables}\nother = true; figure(1); plot(1:5);`, true);
    assert.equal(first.error, null);
    assert.equal(first.figures.length, 1);
    assert.match(first.figures[0].svg, /^<svg/);
    const second = await client.run("disp(42)", true);
    assert.equal(second.error, null);
    // Test against both current and previously installed web/pkg bundles.
    assert.deepEqual(second.figures, Session.prototype.runPreview ? [{ id: 1, unchanged: true }] : first.figures);
    assert.deepEqual((await client.run("disp(42)")).figures, first.figures);
    assert.deepEqual((await client.run("disp(42)", true)).figures, first.figures);

    const [full, page] = await Promise.all([client.workspace(), client.workspacePage(" VaR ", 52)]);
    const matches = full.filter(row => row.name.startsWith("var"));
    assert.equal(matches.length, 55);
    assert.ok(full.length > matches.length);
    assert.deepEqual(page, Session.prototype.workspacePage
        ? { start: 50, total: full.length, matches: 55, items: matches.slice(50) }
        : full);
    const logical = full.filter(row => row.class === "logical");
    assert.equal(logical.length, 1);
    assert.deepEqual(await client.workspacePage("LOGIC", 999), Session.prototype.workspacePage
        ? { start: 0, total: full.length, matches: 1, items: logical }
        : full);
    await client.reset();
    assert.deepEqual(await client.workspacePage("", 50), Session.prototype.workspacePage
        ? { start: 0, total: 0, matches: 0, items: [] }
        : []);
    assert.equal(seen.downloads, 1);
});

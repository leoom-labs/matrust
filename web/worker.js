// MatRust Web Worker: new Worker(new URL("worker.js", base), { type: "module" }).
// The page posts {type: "run" | "reset" | "workspace" | "version", id, code?}
// and receives {id, result}. A run cannot be interrupted from inside: to stop
// a runaway run, terminate this worker and start a new one.
import init, { Session, version } from "./matrust_web.js";

let ready;
let compiled;
let session = null;
let crashed = false;
// Reset frees the arrays, but a WebAssembly.Memory cannot shrink. Let the
// site retire unusually large heaps without downloading the module again.
const RECYCLE_BYTES = 128 * 1024 * 1024;

async function initialize(wasm) {
    if (wasm instanceof ArrayBuffer) compiled = await WebAssembly.compile(wasm);
    else if (wasm instanceof WebAssembly.Module) compiled = wasm;
    return compiled ? init({ module_or_path: compiled }) : init();
}

// A failed message still answers {id, result}: a run gets its usual JSON with
// the error, other types get null. `error` repeats the message for any type.
function fail(id, type, message) {
    const result =
        type === "run" ? JSON.stringify({ output: "", error: message, figures: [], ms: 0 }) : null;
    self.postMessage({ id, result, error: message });
}

self.onmessage = async (event) => {
    const { type, id, code, wasm, previewFigures, page } = event.data ?? {};
    try {
        // The site can transfer the bytes it measured for its progress bar.
        // Standalone clients still load the module next to this worker.
        ready ??= initialize(wasm);
        await ready;
    } catch (error) {
        fail(id, type, `MatRust could not load: ${error}`);
        return;
    }
    if (crashed) return;
    let result = null;
    try {
        session ??= new Session();
        switch (type) {
            case "run":
                result = previewFigures && typeof session.runPreview === "function"
                    ? session.runPreview(String(code ?? ""))
                    : session.run(String(code ?? ""));
                break;
            case "reset":
                session.reset();
                if (event.data.recycle && compiled &&
                    (await ready)?.memory?.buffer.byteLength >= RECYCLE_BYTES) {
                    try {
                        self.postMessage({ id, result: compiled });
                        return;
                    } catch {
                        // If this browser cannot clone a module, keep the
                        // cleared session alive and acknowledge a normal reset.
                    }
                }
                break;
            case "workspace":
                result = page && typeof session.workspacePage === "function"
                    ? session.workspacePage(String(page.query ?? ""), page.start >>> 0)
                    : session.workspace();
                break;
            case "version":
                result = version();
                break;
            default:
                fail(id, type, `Unknown message type: ${type}`);
                return;
        }
    } catch (error) {
        // A panic leaves the Wasm instance unusable. Throw outside this async
        // handler so the browser delivers worker.onerror immediately instead
        // of leaving the page waiting on an unobserved promise rejection.
        crashed = true;
        session = null;
        queueMicrotask(() => { throw error; });
        return;
    }
    self.postMessage({ id, result });
};

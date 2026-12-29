export interface Figure { id: number; svg?: string; unchanged?: boolean; skipped?: boolean; }
export interface RunResult { output: string; error: string | null; figures: Figure[]; ms: number; }
export interface WorkspaceEntry { name: string; class: string; size: string | number[]; value: string; }
export interface WorkspacePage { start: number; total: number; matches: number; items: WorkspaceEntry[]; }
interface RequestOptions { previewFigures?: boolean; page?: { query: string; start: number }; recycle?: boolean; }
export interface LoadProgress { loaded: number; total: number | null; preview: boolean; }
type Method = 'run' | 'reset' | 'workspace' | 'version';
interface Pending { page: boolean; resolve: (value: unknown) => void; reject: (reason: Error) => void; timer: ReturnType<typeof setTimeout>; }
const START_FAILED = 'The engine worker could not load. Try Run again.';
const CRASHED = 'The engine stopped. The workspace was cleared.';
const STOPPED = 'Execution stopped. Workspace cleared.';

export class EngineClient {
  private worker?: Worker;
  private compiled?: WebAssembly.Module;
  private loading?: Promise<void>;
  private abort?: AbortController;
  private pending = new Map<number, Pending>();
  private sequence = 0;
  private generation = 0;
  private onProgress: (progress: LoadProgress | null) => void;
  private onPreview: (preview: boolean) => void;
  private onIdleFailure: (message: string) => void;
  constructor(
    onProgress: (progress: LoadProgress | null) => void,
    onPreview: (preview: boolean) => void,
    onIdleFailure: (message: string) => void,
  ) {
    this.onIdleFailure = onIdleFailure;
    this.onProgress = onProgress;
    this.onPreview = onPreview;
  }
  private spawn(preview: boolean) {
    const worker = preview
      ? new Worker(new URL('./mock-worker.js', import.meta.url), { type: 'module' })
      : new Worker('/engine/worker.js', { type: 'module' });
    this.worker = worker;
    let loaded = false;
    const failed = (message = loaded ? CRASHED : START_FAILED) => {
      if (this.worker !== worker) return;
      // In-flight requests report the failure through their rejection.
      const idle = !this.loading && !this.pending.size;
      this.stop(message);
      if (idle) this.onIdleFailure(message);
    };
    worker.onmessage = ({ data }: MessageEvent<{ id: number; result: unknown; error?: string }>) => {
      if (this.worker !== worker) return;
      const request = this.pending.get(data?.id);
      if (!request) return;
      // A load failure also answers the version request, with result: null.
      // Script diagnostics live inside the run JSON and keep the session.
      if (data.error !== undefined || (!loaded && typeof data.result !== 'string')) {
        failed();
        return;
      }
      loaded = true;
      clearTimeout(request.timer);
      this.pending.delete(data.id);
      request.resolve(data.result);
    };
    worker.onerror = event => {
      event.preventDefault();
      failed();
    };
    worker.onmessageerror = () => {
      failed('The engine returned an unreadable response. Workspace cleared.');
    };
  }

  private async download(signal: AbortSignal, activity: () => void): Promise<ArrayBuffer | undefined> {
    const response = await fetch('/engine/worker.js', { signal });
    signal.throwIfAborted();
    if (response.status === 404 || (response.ok && response.headers.get('content-type')?.includes('text/html'))) {
      return undefined;
    }
    if (!response.ok) throw new Error(`Engine download failed (${response.status}). Try again.`);
    activity();
    await response.body?.pipeTo(new WritableStream({ write: activity }), { signal });
    signal.throwIfAborted();
    // Load the worker and its imports in parallel with the Wasm transfer.
    this.spawn(false);
    activity();
    const wasm = await fetch('/engine/matrust_web_bg.wasm', { signal });
    signal.throwIfAborted();
    if (!wasm.ok || wasm.headers.get('content-type')?.includes('text/html')) throw new Error('Engine files are incomplete. Please try again later.');
    activity();
    const header = Number(wasm.headers.get('content-length'));
    let total = Number.isSafeInteger(header) && header > 0 && !wasm.headers.get('content-encoding') ? header : null;
    let loaded = 0;
    this.onProgress({ loaded, total, preview: false });
    // Pass the measured response to wasm-bindgen even if the HTTP cache is
    // disabled. Let the browser assemble the buffer once, then transfer it.
    if (!wasm.body) return wasm.arrayBuffer();
    // A compressed transfer reports its wire size, but the stream counts
    // decoded bytes. Optional progress metadata must never delay the engine.
    const metadata = total === null ? new AbortController() : undefined;
    if (metadata) {
      void fetch('/engine/size.json', { signal: metadata.signal }).then(async response => {
        if (!response.ok || !response.headers.get('content-type')?.includes('application/json')) return;
        const size = await response.json() as { bytes?: number };
        if (typeof size.bytes === 'number' && Number.isSafeInteger(size.bytes) && size.bytes > 0) {
          total = size.bytes;
        }
      }).catch(() => { /* Keep indeterminate progress if metadata is unavailable. */ });
    }
    const stream = wasm.body.pipeThrough(new TransformStream<Uint8Array, Uint8Array>({
      transform: (chunk, controller) => {
        if (signal.aborted) return;
        activity();
        loaded += chunk.byteLength;
        this.onProgress({ loaded, total, preview: false });
        controller.enqueue(chunk);
      },
    }), { signal });
    try {
      return await new Response(stream).arrayBuffer();
    } finally {
      metadata?.abort();
    }
  }

  private async initialize() {
    const abort = new AbortController();
    this.abort = abort;
    this.onProgress({ loaded: 0, total: null, preview: false });
    // Limit silence, not total transfer time on a slow connection.
    let idle: ReturnType<typeof setTimeout>;
    const activity = () => {
      clearTimeout(idle);
      idle = setTimeout(() => {
        if (this.abort === abort) this.stop('Engine download stalled for 30 seconds. Try Run again.');
      }, 30000);
    };
    try {
      if (this.compiled) {
        const module = this.compiled;
        this.compiled = undefined;
        // Publish the shared loading promise before either worker operation
        // can throw synchronously and clear it. Otherwise every retry waits
        // on the same failed initialization.
        await Promise.resolve();
        abort.signal.throwIfAborted();
        try { this.spawn(false); } catch { throw new Error(START_FAILED); }
        await this.post('version', undefined, undefined, 60000, module);
        return;
      }
      activity();
      const wasm = await this.download(abort.signal, activity).catch(error => {
        // Fetch and interrupted response streams reject with a browser-specific TypeError.
        if (error instanceof TypeError) throw new Error('Engine download failed. Check your connection and try Run again.');
        throw error;
      }).finally(() => clearTimeout(idle));
      abort.signal.throwIfAborted();
      const preview = wasm === undefined;
      const loaded = wasm?.byteLength ?? 0;
      this.onProgress({ loaded, total: preview ? null : loaded, preview });
      this.onPreview(preview);
      if (preview) this.spawn(true);
      // Compiling Wasm can take well over the 10 s script budget.
      await this.post('version', undefined, undefined, 60000, wasm);
    } catch (error) {
      abort.signal.throwIfAborted();
      // A failed download must not leave an uninitialized worker for retry.
      this.worker?.terminate();
      this.worker = undefined;
      throw error;
    } finally {
      // A new Run can already be downloading after Stop.
      if (this.abort === abort) {
        this.abort = undefined;
        this.loading = undefined;
        this.onProgress(null);
      }
    }
  }
  async request(type: Method, code?: string, options?: RequestOptions): Promise<unknown> {
    const generation = this.generation;
    // Even concurrent requests must wait for the version handshake.
    if (!this.worker || this.loading) await (this.loading ??= this.initialize());
    if (generation !== this.generation || !this.worker) throw new Error(STOPPED);
    return this.post(type, code, options);
  }
  private post(type: Method, code?: string, options?: RequestOptions, ms = 10000, wasm?: ArrayBuffer | WebAssembly.Module): Promise<unknown> {
    // A newer filter or a session operation supersedes the pending page.
    // Its timeout must never terminate the new run.
    if (options?.page || type === 'run' || type === 'reset') {
      for (const [id, request] of this.pending) {
        if (!request.page) continue;
        clearTimeout(request.timer);
        this.pending.delete(id);
        request.reject(new Error('Workspace request superseded.'));
      }
    }
    const worker = this.worker!;
    const id = ++this.sequence;
    return new Promise((resolve, reject) => {
      const message = ms === 10000 ? 'Stopped after 10 seconds. Workspace cleared; you can run again.' : `The engine did not start within ${ms / 1000} seconds. Try Run again.`;
      const timer = setTimeout(() => this.stop(message), ms);
      this.pending.set(id, { page: !!options?.page, resolve, reject, timer });
      try {
        if (wasm) worker.postMessage({ type, id, wasm }, wasm instanceof ArrayBuffer ? [wasm] : []);
        else worker.postMessage({ type, id, ...(code === undefined ? {} : { code }), ...options });
      } catch {
        this.stop(this.loading ? START_FAILED : CRASHED);
      }
    });
  }
  async run(code: string, previewFigures = false): Promise<RunResult> {
    return JSON.parse(String(await this.request('run', code, { previewFigures }))) as RunResult;
  }
  async workspacePage(query: string, start: number): Promise<WorkspacePage | WorkspaceEntry[]> {
    // A late filter event must not start another engine after Stop.
    if (!this.worker || this.loading) throw new Error(STOPPED);
    return JSON.parse(String(await this.post('workspace', undefined, { page: { query, start } })));
  }
  async reset(): Promise<void> {
    if (!this.worker && !this.loading) return;
    const generation = this.generation;
    const result = await this.request('reset', undefined, { recycle: true });
    // Another client request may have started against the cleared session.
    if (result instanceof WebAssembly.Module && generation === this.generation && !this.pending.size) {
      this.compiled = result;
      this.worker?.terminate();
      this.worker = undefined;
    }
  }
  async workspace(): Promise<WorkspaceEntry[]> { return JSON.parse(String(await this.request('workspace'))) as WorkspaceEntry[]; }
  stop(message = STOPPED) {
    this.generation++;
    this.compiled = undefined;
    const error = new Error(message);
    this.abort?.abort(error);
    this.abort = undefined;
    this.loading = undefined;
    this.worker?.terminate();
    this.worker = undefined;
    for (const request of this.pending.values()) { clearTimeout(request.timer); request.reject(error); }
    this.pending.clear();
    this.onProgress(null);
  }
  dispose() { this.stop('Console closed.'); }
}

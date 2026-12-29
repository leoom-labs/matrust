// Smoke test of the browser build in Node: node web/smoke.mjs [pkg-dir]
// (default web/pkg, after web/build.sh).
// Loads the shipped pkg module: first through worker.js (the page's path,
// with fetch and the worker global stubbed), then calls Session directly.
// Prints one line per check and exits nonzero on any miss.
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const pkg = process.argv[2]
    ? pathToFileURL(`${resolve(process.argv[2])}/`)
    : new URL("./pkg/", import.meta.url);
const failures = [];
function check(name, ok, detail = "") {
    console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok ? "" : `: ${detail}`}`);
    if (!ok) failures.push(name);
}
const errors = [];
console.error = (...args) => errors.push(args.join(" "));

// --- worker.js: wasm-bindgen's init() fetches the .wasm next to the module.
const realFetch = globalThis.fetch;
globalThis.fetch = async (url, ...rest) => {
    const href = String(url);
    if (!href.startsWith("file:")) return realFetch(url, ...rest);
    const bytes = await readFile(fileURLToPath(href));
    return new Response(bytes, { headers: { "Content-Type": "application/wasm" } });
};
const replies = new Map();
// As in a real worker, `self` is the global object (js-sys looks up `self` first).
globalThis.self = globalThis;
globalThis.postMessage = (message) => replies.get(message.id)?.(message);
await import(new URL("worker.js", pkg));
let nextId = 1;
function ask(type, code, options) {
    const id = nextId++;
    return new Promise((resolve) => {
        replies.set(id, resolve);
        self.onmessage({ data: { type, id, code, ...options } });
    });
}
const v = await ask("version");
check("worker version", typeof v.result === "string" && /^\d+\.\d+\.\d+/.test(v.result), JSON.stringify(v));
const w1 = await ask("run", "y = 2 + 3");
const r1 = JSON.parse(w1.result);
check("worker run", w1.id === 2 && r1.error === null && /y =\s+5/.test(r1.output), w1.result);
const w2 = await ask("workspace");
check("worker workspace", JSON.parse(w2.result).some((row) => row.name === "y"), w2.result);
const w3 = await ask("reset");
check("worker reset", w3.result === null && w3.error === undefined, JSON.stringify(w3));
const w4 = await ask("workspace");
check("worker workspace after reset", w4.result === "[]", w4.result);
const w5 = await ask("bogus");
check("worker unknown type", w5.result === null && /Unknown message type/.test(w5.error), JSON.stringify(w5));

// A native wall clock panics on wasm32 and takes the whole workspace with it.
{
    const training = await ask("run", "rng(1); n=fitnet(3); n.divideFcn='dividetrain'; n.trainParam.epochs=5; [n,tr]=train(n,[-1 0 1],[1 0 1]);");
    check("worker training", training.result && JSON.parse(training.result).error === null, JSON.stringify(training));
    const followUp = await ask("run", "disp(exist('tr','var'))");
    check("worker retains training results", followUp.result && JSON.parse(followUp.result).output.trim() === "1", JSON.stringify(followUp));
    const som = await ask("run", "n=selforgmap([2 2]); n.trainParam.epochs=2; [n,tr]=train(n,[0 0 1 1;0 1 0 1]);");
    check("worker map training", som.result && JSON.parse(som.result).error === null, JSON.stringify(som));
    const interp = await ask("run", "assert(interp1([-1 0],[1e18 0],-1e-18)==1); assert(isequal(interp1([-1 1],[10 20],[-1e-20 0 1e-20],'*nearest'),[10 20 20])); assert(isequal(size(interp1([1 8],[1+1i 8+8i],reshape(1:8,2,2,2))),[2 2 2]));");
    check("worker interpolation", interp.result && JSON.parse(interp.result).error === null, JSON.stringify(interp));
    for (const code of ["matlabroot", "plot(1:3); print('-dpng','plot.png')", "readfis('a.fis')", "writefis(mamfis(),'a.fis')"]) {
        const reply = await ask("run", code);
        check("browser file diagnostic " + code, reply.result && /Files are not available in the browser version/.test(JSON.parse(reply.result).error), JSON.stringify(reply));
    }
    await ask("reset");
}

// Only one page crosses the worker boundary. Compare it with the full
// snapshot that standalone clients still receive.
{
    const rows = Array.from({ length: 107 }, (_, i) => "row" + i + "=" + i + ";").join("");
    await ask("run", rows + "other=zeros(0,5);");
    const all = JSON.parse((await ask("workspace")).result);
    const page = async (query, start) => JSON.parse((await ask("workspace", undefined, { page: { query, start } })).result);
    const middle = await page(" ROW ", 50);
    check("workspace page matches the full list", all.length === 108 && middle.start === 50 &&
        middle.total === 108 && middle.matches === 107 &&
        JSON.stringify(middle.items) === JSON.stringify(all.slice(51, 101)));
    const last = await page("Double", 500);
    check("class filter and stale page offset", last.matches === 108 && last.start === 100 && last.items.length === 8);
    check("workspace empty shape", all[0]?.value === "0×5 empty double matrix", JSON.stringify(all[0]));
    const empty = await page("absent", 50);
    check("empty filter result", empty.start === 0 && !empty.matches && !empty.items.length && empty.total === 108);
    await ask("reset");
    check("reset clears paged workspace", (await page("", 50)).total === 0);
}

// --- Session API, on the module instance the worker initialized.
const { Session, version } = await import(new URL("matrust_web.js", pkg));
check("version()", version() === v.result, version());
const s = new Session();
const run = (code) => JSON.parse(s.run(code));
const shape = (r) =>
    typeof r.output === "string" &&
    (r.error === null || typeof r.error === "string") &&
    Array.isArray(r.figures) &&
    typeof r.ms === "number";

let r = run("disp(magic(3))");
check("disp(magic(3))", shape(r) && r.error === null && /8\s+1\s+6\n\s+3\s+5\s+7\n\s+4\s+9\s+2/.test(r.output), JSON.stringify(r));

r = run("x = 1:3");
check("x = 1:3 display", r.error === null && /^x =\n/m.test(r.output) && /1\s+2\s+3/.test(r.output), JSON.stringify(r));

r = run("disp(7); undefined_fn(1)");
check("undefined_fn(1) error", typeof r.error === "string" && r.error.includes("undefined_fn"), JSON.stringify(r));
check("output before the error is kept", r.output.trim() === "7", JSON.stringify(r));

r = run("plot(1:10)");
check("plot(1:10) figure", r.error === null && r.figures.length === 1 && r.figures[0].id === 1 &&
    r.figures[0].svg.startsWith("<svg"), JSON.stringify({ ...r, figures: r.figures.map((f) => [f.id, f.svg.slice(0, 40)]) }));
r = run("plot(1:10)");
check("re-running a plot returns its figure again", r.error === null && r.figures.length === 1 && r.figures[0].id === 1, JSON.stringify(r.figures.map((f) => f.id)));
r = run("z = 1;");
check("open figures stay listed", r.error === null && r.figures.map((f) => f.id).join() === "1", JSON.stringify(r.figures.map((f) => f.id)));
r = run("hold on; plot(2:11); figure(2); bar([1 2 3])");
check("all open figures", r.error === null && r.figures.map((f) => f.id).join() === "1,2", JSON.stringify(r.figures.map((f) => f.id)));

r = run("tic; pause(0.05); t = toc; disp(t >= 0.04); tic; toc");
check("tic; toc and pause", r.error === null && /^\s*1\s*\n/.test(r.output) && /Elapsed time is [\d.]+ seconds/.test(r.output), JSON.stringify(r));

r = run("c = clock; disp(c(1) >= 2026 && c(2) >= 1 && c(2) <= 12); d = now; disp(d > 739000)");
check("clock and now", r.error === null && r.output.split(/\s+/).join("") === "11", JSON.stringify(r));

const noFiles = "Files are not available in the browser version.";
for (const code of ["save('a.mat')", "save a.mat", "load a.mat", "fid = fopen('a.txt')", "[fid, msg] = fopen('a.txt')",
    "readmatrix('a.csv')", "writematrix([1 2], 'a.csv')", "readtable('a.csv')", "t = readtable('a.csv')",
    "writetable(table(1), 'a.csv')", "VideoWriter('a.mp4')", "VideoReader('a.mp4')", "VideoReader('a.avi')",
    "v = VideoWriter('a.mp4')", "v = VideoReader('a.avi')",
    "rsetwrite('a.png')", "nitfread('a.ntf')", "nitfinfo('a.ntf')", "exrread('a.exr')", "niftiread('a.nii')",
    "hdrread('a.hdr')", "interfileread('a.hdr')", "path('a')",
    "cd ..", "dir", "pwd", "run('a.m')", "savefig('a.fig')",
    "textread('a.txt', '%f')", "[a,b] = textread('a.txt', '%f%f')", "zip('a.zip','a.txt')",
    "unzip('a.zip')", "gzip('a.txt')", "gunzip('a.gz')", "tar('a.tar','a.txt')", "untar('a.tar')",
    "imfinfo('a.png')", "audioinfo('a.wav')", "isdir('a')", "which('sin')",
    "delete(char([97 46 116 120 116]))", 'delete("a.txt")', "delete('a.txt')", "delete a.txt", "tempdir", "what", "ls", "mkdir('a')", "type('a.m')"]) {
    r = run(code);
    check(`files: ${code}`, r.error === `Line 1, column 1: ${noFiles}`, JSON.stringify(r));
}
for (const [code, prefix] of [
    ["Tiff('a.tif')", "Tiff: "],
    ["rawread('a.dng')", "rawread: "],
    ["rawinfo('a.dng')", "rawinfo: "],
]) {
    r = run(code);
    check(`files: ${code}`, r.error === `Line 1, column 1: ${prefix}${noFiles}`, JSON.stringify(r));
}
for (const [code, expected] of [
    ["input('x: ')", "input is not available in the browser console"],
    ["pause", "pause is not available in the browser console; use pause(seconds)."],
    ["system('echo hi')", "system is not available in the browser console"],
    ["edit('a.m')", "edit is not available in the browser console"],
    ["web('https://example.com')", "web is not available in the browser console"],
    ["webread('https://example.com')", "webread is not available in the browser build; use the desktop or command-line MatRust"],
]) {
    r = run(code);
    check(`host: ${code}`, r.error === `Line 1, column 1: ${expected}`, JSON.stringify(r));
}
r = run("p = prefdir; u = userpath; g = genpath('a'); disp([isempty(p) isempty(u) isempty(g)])");
check("browser path queries return empty", r.error === null && r.output.split(/\s+/).join(" ").trim() === "1 1 1", JSON.stringify(r));
r = run("sp = savepath; disp(sp)");
check("savepath warns and returns status 1", r.error === null && r.output.includes(noFiles) && /\b1\s*$/.test(r.output), JSON.stringify(r));
for (const code of ["exist('a.txt')", "exist('a.txt','file')", "exist('a','dir')",
    "kind='file'; exist('a.txt',kind)", "exist(char([97 46 116 120 116]),char([102 105 108 101]))",
    'exist("a.txt","file")', "exist('sin','file')", "isfile('a.txt')", "isfolder('a')",
    "isfile(char([97]))", 'isfolder("a")']) {
    r = run(code);
    check(`no browser files: ${code}`, r.error === null && /ans =\s+0\s*$/.test(r.output), JSON.stringify(r));
}
r = run("e=exist('a.txt','file'); f=isfile('a.txt'); d=isfolder('a'); disp([e f d]); disp(islogical(f) && islogical(d))");
check("assigned file queries and logical predicates", r.error === null && r.output.split(/\s+/).join(" ").trim() === "0 0 0 1", JSON.stringify(r));
r = run("f=@exist; disp(f('a.txt','file')); disp(builtin('exist','a','dir'))");
check("file queries through handles and builtin", r.error === null && r.output.split(/\s+/).join(" ").trim() === "0 0", JSON.stringify(r));
r = run("x=1; disp(exist('x')); disp(exist('sin')); disp(exist('x','var')); disp(exist('sin','builtin'))");
check("exist on variables and builtins", r.error === null && r.output.split(/\s+/).join(" ").trim() === "1 5 1 5", JSON.stringify(r));

// Kernels that use Rayon or GEMM above their size thresholds run on the one thread.
r = run("x = sort(rand(1, 2e6)); disp(issorted(x)); A = rand(300); B = A * A; disp(size(B))");
check("parallel kernels run serially", r.error === null && r.output.split(/\s+/).join(" ").trim() === "1 300 300", JSON.stringify(r));

r = run("disp(rand(1200, 100))");
check("output capped at 1 MiB", r.error === null && r.output.length < 1048576 + 200 && r.output.endsWith("at most 1 MiB of text.]"),
    `${r.output.length} chars, error ${r.error}`);

const ws = JSON.parse(s.workspace());
const x = ws.find((row) => row.name === "x");
const c = ws.find((row) => row.name === "c");
check("workspace() rows", Array.isArray(ws) && ws.every((row) => ["name", "class", "size", "value"].every((k) => typeof row[k] === "string")), s.workspace());
check("workspace() matrix row", x && x.class === "double" && x.size === "1x2000000" && x.value === "1x2000000 double", JSON.stringify(x));
check("workspace() vector row", c && c.size === "1x6" && /^\[2\d{3} /.test(c.value), JSON.stringify(c));

s.reset();
check("reset() clears workspace", s.workspace() === "[]", s.workspace());
r = run("x");
check("reset() clears variables", typeof r.error === "string" && r.error.includes("x"), JSON.stringify(r));
r = run("plot(1:3)");
check("reset() clears figures", r.figures.length === 1 && r.figures[0].id === 1, JSON.stringify(r.figures.map((f) => f.id)));

// The opt-in preview stream lists every open ID, but only sends changed, eligible SVGs.
{
    s.reset();
    const preview = (code) => JSON.parse(s.runPreview(code));
    const fresh = (f) => f?.svg?.startsWith("<svg") && !f.skipped && !f.unchanged;
    const unchanged = (f) => f?.unchanged === true && !("svg" in f) && !f.skipped;
    const skipped = (f) => f?.skipped === true && !("svg" in f) && !f.unchanged;
    const first = preview("h=plot(1:5); figure(7); plot(3:8);");
    check("preview sorted open IDs", first.error === null && first.figures.map(f => f.id).join() === "1,7" &&
        first.figures.every(fresh));
    r = preview("disp(42)");
    check("reuse visible previews", r.output.trim() === "42" && r.figures.length === 2 && r.figures.every(unchanged));
    r = preview("set(h,'YData',[1 4 2 5 3]);");
    check("same handle, changed points", r.error === null && fresh(r.figures[0]) &&
        r.figures[0].svg !== first.figures[0].svg && unchanged(r.figures[1]));
    r = preview("figure(1); title('Changed'); undefined_fn(1)");
    check("metadata update before error", r.error?.includes("undefined_fn") &&
        r.figures[0]?.svg?.includes("Changed") && unchanged(r.figures[1]));
    r = preview("close(1); figure(1); plot(1:5); close(7);");
    check("close and reuse ID", r.error === null && r.figures.length === 1 && r.figures[0].id === 1 &&
        r.figures[0].svg === first.figures[0].svg);
    check("full run still sends SVG", run("disp(1)").figures[0]?.svg === first.figures[0].svg);
    check("resume previews with full state", fresh(preview("disp(2)").figures[0]));
    s.reset();
    check("reset invalidates previews", fresh(preview("plot(1:5);").figures[0]));
    r = preview("close all; figure(2); plot(1:3); figure(1); plot(1:2); xticks(1:2); xticklabels({'west','east'});");
    check("custom tick labels rendered", r.error === null && r.figures[0]?.svg?.includes("west"));
    r = preview("disp(42);");
    check("reuse custom tick labels", r.figures.length === 2 && r.figures.every(unchanged));
    r = preview("xticklabels({'left','east'});");
    check("changed tick label refreshes only its figure", r.error === null &&
        r.figures[0]?.svg?.includes("left") && !r.figures[0].svg.includes("west") && unchanged(r.figures[1]));
    const three = preview("close all; h=plot3(1:4,1:4,1:4);");
    r = preview("set(h,'ZData',[1 2 4 3]);");
    check("changed Z data", r.error === null && fresh(r.figures[0]) && r.figures[0].svg !== three.figures[0].svg);

    r = preview("close all; for k=16:-1:1; figure(k); plot(1:3); end");
    check("16 previews", r.error === null && r.figures.length === 16 && r.figures.every((f, i) => f.id === i + 1 && fresh(f)));
    r = preview("figure(17);");
    check("open figure limit keeps previews", r.error?.includes("At most 16 figures") &&
        r.figures.length === 16 && r.figures.every(unchanged));
    r = preview("close(1); figure(17); plot(1:3);");
    check("preview limit uses sorted position", r.error === null && r.figures[15]?.id === 17 && fresh(r.figures[15]));

    s.reset();
    for (const code of ["for k=1:4; figure(k); plot(1:300000); end", "disp(42)"]) {
        const json = s.runPreview(code);
        r = JSON.parse(json);
        check(`compact skipped previews: ${code}`, r.error === null && json.length < 512 &&
            r.figures.length === 4 && r.figures.every((f, i) => f.id === i + 1 && skipped(f)), json.slice(0, 200));
    }
    r = preview("figure(2); plot(1:5);");
    check("replace a skipped preview", r.error === null && r.figures.length === 4 &&
        r.figures.every(f => f.id === 2 ? fresh(f) : skipped(f)));
    check("close all clears previews", preview("close all").figures.length === 0);

    // Pad a near-limit SVG with a Unicode title. This exceeds the byte limit
    // while fitting exactly in the browser's UTF-16 limit.
    const limit = 4194304;
    // The title can add up to 999 units, so the plot must end a little below
    // the limit. The size per point depends on the axis, hence the search.
    let base = Infinity;
    for (let points = 281900; ; points -= Math.ceil((base - limit + 400) / 15)) {
        base = run(`plot(1:${points}); title('x');`).figures[0].svg.length;
        if (base < limit) break;
    }
    const title = "😃" + "é".repeat(Math.max(0, limit - base - 1));
    r = preview(`title('${title}');`);
    check("preview at UTF-16 limit", r.error === null && r.figures[0]?.svg?.length === limit);
    r = preview(`title('${title}x');`);
    check("skip one UTF-16 unit over limit", r.error === null && skipped(r.figures[0]));
}

// Workspace shapes and previews across N-D, string, column, container, typed and sparse values.
s.reset();
r = run([
    "nd = zeros(2, 3, 4);",
    "nd1 = zeros(1, 1, 2);",
    "col = (1:3)';",
    's1 = "hello";',
    'sv = ["a", "b"];',
    "st = struct('a', 1, 'b', 'hi');",
    "tb = table([1; 2], [3; 4], 'VariableNames', {'x', 'y'});",
    "ce = {1, 'hi'};",
    "u1 = uint8(7);",
    "uv = uint8([1 2 3]);",
    "uc = uint8([1; 2; 3]);",
    "sp = sparse(eye(3));",
    "cs = single([1+2i 2+3i 3+4i]);",
    "emoji = '1234567890123456789012345678901😀x';",
].join("\n"));
check("workspace preview setup", r.error === null, JSON.stringify(r));
{
    const rows = new Map(JSON.parse(s.workspace()).map((row) => [row.name, row]));
    const expectRow = (name, cls, size, value) => {
        const row = rows.get(name);
        check(
            `workspace() ${name}`,
            row && row.class === cls && row.size === size && row.value === value,
            JSON.stringify(row),
        );
    };
    expectRow("nd", "double", "2x3x4", "2x3x4 double");
    expectRow("nd1", "double", "1x1x2", "1x1x2 double");
    expectRow("col", "double", "3x1", "[1;2;3]");
    expectRow("s1", "string", "1x1", '"hello"');
    expectRow("sv", "string", "1x2", '"a"  "b"');
    expectRow("st", "struct", "1x1", "1x1 struct");
    expectRow("tb", "table", "2x2", "2x2 table");
    expectRow("ce", "cell", "1x2", "1x2 cell");
    expectRow("u1", "uint8", "1x1", "7");
    expectRow("uv", "uint8", "1x3", "[1 2 3]");
    expectRow("uc", "uint8", "3x1", "[1;2;3]");
    expectRow("sp", "double", "3x3", "3x3 sparse double");
    expectRow("cs", "single", "1x3", "1x3 single (complex)");
    expectRow("emoji", "char", "1x34", "'1234567890123456789012345678901😀...'");
}

// Limits::browser() ceilings: steps (1e6), output_entries (2000), MAX_ELEMENTS (16 Mi), memory_bytes (256 MiB).
s.reset();
r = run("while true, end");
check("browser step limit", typeof r.error === "string" && r.error.includes("Execution exceeds 1000000 statement/loop steps"), JSON.stringify(r));
r = run("for k = 1:2005, disp(k), end");
check("browser output entry limit", typeof r.error === "string" && r.error.includes("Execution output exceeds 2000 entries"), JSON.stringify(r).slice(0, 300));
r = run("zeros(1, 16777217);");
check("browser dimension limit", typeof r.error === "string" && r.error.includes("bounded nonnegative integer"), JSON.stringify(r));
r = run("zeros(4097, 4096);");
check("browser MAX_ELEMENTS limit", typeof r.error === "string" && r.error.includes("16777216-element limit"), JSON.stringify(r));
s.reset();
r = run("a = zeros(1, 4000000); v1 = a; v2 = a; v3 = a; v4 = a; v5 = a; v6 = a; v7 = a; v8 = a;");
check("browser workspace memory limit", typeof r.error === "string" && r.error.includes("256 MiB"), JSON.stringify(r));
s.reset();

// The tallest tree the parser admits (MAX_EXPRESSION_HEIGHT = 1024 in wasm; 4096 native) must run on the wasm stack,
// in a script and in a function body; one level more is the parser's error, not a crash.
{
    const links = 1024 - 2;
    let chain = "s = x";
    for (let k = 0; k < links; k++) chain += k % 2 ? "-y" : "+x";
    chain += ";";
    const expected = 2 + 2 * Math.ceil(links / 2) - Math.floor(links / 2);
    const deep = (name, code, ok) => {
        try { r = run(code); check(name, ok(r), JSON.stringify(r).slice(0, 300)); }
        catch (e) { check(name, false, `threw ${e}`); }
    };
    deep("deepest admitted chain", `x = 2; y = 1; ${chain} disp(s == ${expected})`,
        (r) => r.error === null && r.output.trim() === "1");
    deep("deepest admitted chain in a function", `r = h(2, 1); disp(r == ${expected})\nfunction s = h(x, y)\n${chain}\nend`,
        (r) => r.error === null && r.output.trim() === "1");
    // MAX_EXPRESSION_NESTING = 128: nested calls recurse through the evaluator, not the chain loop.
    deep("deepest nested calls", `v = ${"abs(".repeat(126)}-3${")".repeat(126)}; disp(v)`,
        (r) => r.error === null && r.output.trim() === "3");
    deep("one level over the limit is an error", `s = x${"+x".repeat(1024)};`,
        (r) => typeof r.error === "string" && r.error.includes("Expression tree exceeds 1024 levels"));
}

check("no panic or console errors", errors.length === 0, errors.join(" | "));
if (failures.length) {
    console.log(`smoke: ${failures.length} failed: ${failures.join(", ")}`);
    process.exit(1);
}
console.log("smoke: all checks passed");

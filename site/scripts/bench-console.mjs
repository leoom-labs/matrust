// node site/scripts/bench-console.mjs BEFORE_DIST [AFTER_DIST] > console.csv
// Exercise the built editor, client, JSON parsing, table and layout. The in-memory
// transport excludes numerical kernels, downloads and worker scheduling.
import { chromium } from 'playwright';
import { fileURLToPath } from 'node:url';
import { cpus, loadavg } from 'node:os';
import { resolve, sep } from 'node:path';
import assert from 'node:assert/strict';

const [before, after = fileURLToPath(new URL('../dist/', import.meta.url))] = process.argv.slice(2);
assert(before, 'Pass the earlier static site directory');
const origin = 'https://bench.invalid';
const browser = await chromium.launch({ args: ['--host-resolver-rules=MAP * ~NOTFOUND'] });
const errors = [];
const samples = [];

async function setup(name, folder) {
  const root = resolve(folder);
  const page = await browser.newPage({ offline:true, serviceWorkers:'block', viewport:{width:1440,height:900} });
  page.on('pageerror', error => errors.push(error.message));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) return route.abort();
    if (url.pathname === '/engine/worker.js') return route.fulfill({status:404,body:''});
    const path = resolve(root, '.' + (url.pathname === '/try/' ? '/try/index.html' : url.pathname));
    if (!path.startsWith(root + sep)) return route.abort();
    return route.fulfill({path});
  });
  await page.addInitScript(() => {
    window.Worker = class {
      terminate() {}
      postMessage({id,type}) {
        let result = 'test';
        if (type === 'run') {
          window.rows[0].value = String(++window.runs);
          result = JSON.stringify({output:'ok',error:null,figures:[],ms:1});
        }
        if (type === 'workspace') result = JSON.stringify(window.rows);
        queueMicrotask(() => this.onmessage({data:{id,result}}));
      }
    };
    window.refresh = async (count, repeats) => {
      const button = document.querySelector('#run');
      const body = document.querySelector('#workspace');
      window.rows = Array.from({length:count}, (_, i) => ({
        name:'v'+String(i).padStart(4,'0'), class:'double', size:'1x1', value:String(i)
      }));
      window.runs = 0;
      let inserted = 0;
      const monitor = new MutationObserver(changes => {
        for (const change of changes) inserted += change.addedNodes.length;
      });
      monitor.observe(body, {childList:true});
      const durations = [];
      for (let i = 0; i < repeats; i++) {
        const start = performance.now();
        await new Promise((resolve, reject) => {
          const timeout = setTimeout(() => {
            observer.disconnect();
            reject(new Error('Run did not complete within 15 seconds'));
          }, 15000);
          const observer = new MutationObserver(() => {
            if (button.disabled || button.getAttribute('aria-disabled') === 'true') return;
            clearTimeout(timeout);
            observer.disconnect();
            resolve();
          });
          observer.observe(button,{attributes:true,attributeFilter:['disabled', 'aria-disabled']});
          button.click();
        });
        if (!body.offsetHeight || body.rows[0].cells[3]?.textContent !== String(i+1))
          throw new Error('The updated value did not appear');
        durations.push(performance.now()-start);
      }
      monitor.disconnect();
      durations.sort((a,b)=>a-b);
      const paged = !!document.querySelector('#workspace-pages');
      return {wall_median_ms:durations[Math.floor(repeats/2)].toFixed(3), paged,
        rendered:body.rows.length, inserted_per_run:inserted/repeats};
    };
  });
  await page.goto(origin+'/try/');
  await page.evaluate(() => document.fonts.ready);
  const client = await page.context().newCDPSession(page);
  await client.send('Performance.enable', {timeDomain:'threadTicks'});
  async function cpu() {
    const {metrics} = await client.send('Performance.getMetrics');
    return metrics.find(m => m.name === 'ThreadTime').value * 1000;
  }
  return {name, page, cpu};
}

try {
  const pair = [await setup('before',before), await setup('after',after)];
  const repeats = 7;
  for (const count of [10,100,1000]) {
    for (const {page} of pair) await page.evaluate(n => window.refresh(n,3),count);
    for (let round = 1; round <= 8; round++) {
      for (const {name,page,cpu} of round%2 ? pair : [...pair].reverse()) {
        const start = await cpu();
        const result = await page.evaluate(([n,k]) => window.refresh(n,k),[count,repeats]);
        const mean = (await cpu()-start)/repeats;
        if (name === 'after') assert(result.paged);
        assert.equal(result.rendered, result.paged ? Math.min(50,count) : count);
        assert(mean>0);
        samples.push({build:name,count,round,repeats,cpu_mean_ms:mean.toFixed(3),...result,
          chromium:browser.version(),cpu:cpus()[0].model.replaceAll(',', ' '),logical_cpus:cpus().length,
          load_1m:loadavg()[0].toFixed(2)});
      }
    }
  }
  assert.deepEqual(errors,[]);
  console.log(Object.keys(samples[0]).join(','));
  for (const sample of samples) console.log(Object.values(sample).join(','));
} finally {
  await browser.close();
}

import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import browserExamplesData from '../data/browser-examples.json' with { type: 'json' };
import { escapeHtml } from './highlight.ts';

export interface BrowserExamplesManifest {
  reasons: Record<string, string>;
  unavailable: Record<string, string>;
  skipExamples: Record<string, { reason: string; examples: string[] }>;
}

export const browserExamples: BrowserExamplesManifest = browserExamplesData;

export interface FunctionHelp {
  name: string;
  summary: string;
  summaryHtml: string;
  text: string;
  html: string;
  example: string | null;
  examples: string[];
  tryExample: string | null;
  localRunReason: string | null;
  localRunNote: string | null;
}

const codeBlock = (code: string) => `<pre><code>${escapeHtml(code)}</code></pre>`;

// Escape HTML first so both inline code spans and surrounding prose are escaped
// once and no raw HTML can be injected from backtick-delimited text.
export function formatInlineCode(text: string): string {
  return escapeHtml(text).replace(/`([^`\r\n]+)`/g, (_, code: string) => `<code>${code}</code>`);
}

function reasonNote(reason: string, manifest: BrowserExamplesManifest, name: string): string {
  if (!Object.hasOwn(manifest.reasons, reason)) {
    throw new Error(`Unknown browser-examples reason "${reason}" for ${name}`);
  }
  return manifest.reasons[reason];
}

export function resolveBrowserExample(
  name: string,
  examples: string[],
  manifest: BrowserExamplesManifest = browserExamples,
): { tryExample: string | null; localRunReason: string | null; localRunNote: string | null } {
  if (examples.length === 0) return { tryExample: null, localRunReason: null, localRunNote: null };
  if (Object.hasOwn(manifest.unavailable, name)) {
    const reason = manifest.unavailable[name];
    return { tryExample: null, localRunReason: reason, localRunNote: reasonNote(reason, manifest, name) };
  }
  if (Object.hasOwn(manifest.skipExamples, name)) {
    const entry = manifest.skipExamples[name];
    const skipped = new Set(entry.examples);
    const working = examples.find(example => !skipped.has(example)) ?? null;
    if (working !== null) return { tryExample: working, localRunReason: null, localRunNote: null };
    return { tryExample: null, localRunReason: entry.reason, localRunNote: reasonNote(entry.reason, manifest, name) };
  }
  return { tryExample: examples[0], localRunReason: null, localRunNote: null };
}

export function splitFunctions(
  source: string,
  manifest: BrowserExamplesManifest = browserExamples,
): FunctionHelp[] {
  const headings = [...source.matchAll(/^## ([^\r\n]+)\r?$/gm)];
  const entries = headings.map((match, i) => {
    const name = match[1].trim();
    if (!/^[A-Za-z][\w]*(?:\.[A-Za-z][\w]*)*$/.test(name)) throw new Error(`Invalid help heading: ${name}`);
    const text = source.slice(match.index! + match[0].length, headings[i+1]?.index ?? source.length).trim();
    const lines = text.split(/\r?\n/);
    const summary = lines.find(line => line.trim()) ?? '';
    const examples = lines
      .filter(line => /^Example:\s*/.test(line))
      .map(line => line.replace(/^Example:\s*/, '').trim())
      .filter(Boolean);
    const example = examples[0] ?? null;
    // The source format is plain text. The page heading owns the first
    // line, so the body starts after it. Escape each piece exactly once.
    const blocks: string[] = [];
    for (let i = 1; i < lines.length; i++) {
      if (!lines[i].trim()) continue;
      if (/^\s/.test(lines[i])) {
        const listing = [lines[i]];
        while (/^\s+\S/.test(lines[i+1] ?? '')) listing.push(lines[++i]);
        const indent = Math.min(...listing.map(line => /^\s*/.exec(line)![0].length));
        blocks.push(codeBlock(listing.map(line => line.slice(indent).trimEnd()).join('\n')));
        continue;
      }
      const field = /^(Syntax|Example):\s*(.*)$/.exec(lines[i]);
      if (!field) {
        // Let the viewport wrap a sentence that spans source lines. Keep
        // new fields, listings and complete sentences in separate blocks.
        const paragraph = [lines[i].trim()];
        while (!/[.!?:]$/.test(lines[i].trimEnd()) && /^[a-z]/.test(lines[i+1] ?? '')
          && !/^[\w-]+:/.test(lines[i+1])) {
          paragraph.push(lines[++i].trim());
        }
        blocks.push(`<p>${formatInlineCode(paragraph.join('\n'))}</p>`);
        continue;
      }
      // Keep overloads together and preserve the source order of all notes.
      const label = field[1];
      const listing = [field[2].trimEnd()];
      while (lines[i+1]?.startsWith(label + ':')) {
        listing.push(lines[++i].slice(label.length + 1).trim());
      }
      blocks.push(`<h2>${label}</h2>`, codeBlock(listing.join('\n')));
    }
    return {
      name,
      summary,
      summaryHtml: formatInlineCode(summary),
      text,
      html: blocks.join('\n'),
      example,
      examples,
      ...resolveBrowserExample(name, examples, manifest),
    };
  });
  const grouped = new Map<string, FunctionHelp[]>();
  for (const entry of entries) grouped.set(entry.name, [...(grouped.get(entry.name) ?? []), entry]);
  return [...grouped.values()].map(group => {
    const latest = group[group.length - 1];
    if (group.length === 1) return latest;
    const notice = '<p class="muted">The source help has multiple entries for this name. They are preserved below in source order, including differing compatibility notes.</p>';
    const allExamples = group.flatMap(entry => entry.examples);
    return {
      ...latest,
      text: group.map(entry => entry.text).join('\n\n'),
      example: allExamples[0] ?? null,
      examples: allExamples,
      ...resolveBrowserExample(latest.name, allExamples, manifest),
      html: notice + group.map((entry, index) => `<section><h2>Source entry ${index+1}</h2><p>${formatInlineCode(entry.summary)}</p>${entry.html}</section>`).join(''),
    };
  }).sort((a,b) => a.name.localeCompare(b.name));
}
// Resolve from the invoked project root, not a generated server chunk's import.meta.url.
// Both the documented site/ commands and root-level source proofs are supported.
const rootHelp = resolve(process.cwd(), 'assets/help/functions.md');
const helpPath = existsSync(rootHelp) ? rootHelp : resolve(process.cwd(), '../assets/help/functions.md');
export const functions = splitFunctions(readFileSync(helpPath, 'utf8'));

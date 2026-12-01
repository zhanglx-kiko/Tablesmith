// Hard real-world files (sample-data/import-corpus, scripts/generate-import-corpus.py):
// Excel CSV exports, HTML "Excel" exports, Excel 2003 XML, API JSON, YAML, Java XML and xlsx
// written by Python libraries. The expected tables come from the generator, which knows what
// it wrote. Each file is read by both paths: the fallback reader (parseFileBytes) and the
// desktop path (Rust payload snapshots from `cargo test --lib export_payloads -- --ignored`).
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { ImportError, parseDesktopPayload, parseFileBytes, type ImportResult, type ReadFileResponse } from './index';

const DIR = join(__dirname, '../../../sample-data/import-corpus');
const PAYLOADS = join(__dirname, '../../../src-tauri/target/import-payloads');

interface ExpectedTable {
  name: string;
  headers: string[];
  rows: string[][];
  formulas?: (string | null)[][];
}
interface Expected {
  sheets?: ExpectedTable[];
  notices_include?: string[];
  error_include?: string;
}
const corpus = JSON.parse(readFileSync(join(DIR, 'expected.json'), 'utf8')) as Record<string, Expected>;

function verify(name: string, exp: Expected, run: () => ImportResult): void {
  if (exp.error_include !== undefined) {
    const started = Date.now();
    expect(run).toThrow(ImportError);
    expect(run).toThrow(exp.error_include);
    expect(Date.now() - started, 'refused quickly').toBeLessThan(5000);
    return;
  }
  const result = run();
  const got = result.file.sheets.map((s) => ({
    name: s.name,
    headers: s.headers,
    rows: s.rows,
    ...(s.formulas ? { formulas: s.formulas.map((row) => row.map((f) => f ?? null)) } : {}),
  }));
  const want = (exp.sheets ?? []).map((t) => ({ ...t, ...(t.formulas ? { formulas: t.formulas } : {}) }));
  // Formulas are compared only where the expectation names them.
  expect(
    got.map((g, i) => (want[i]?.formulas ? g : { ...g, formulas: undefined })),
    name,
  ).toEqual(want.map((w) => ({ ...w, formulas: w.formulas })));
  for (const n of exp.notices_include ?? []) {
    expect(result.notices.join(' | '), `${name} notice`).toContain(n);
  }
}

describe('import corpus: fallback reader', () => {
  for (const [name, exp] of Object.entries(corpus)) {
    it(name, () => verify(name, exp, () => parseFileBytes(name, new Uint8Array(readFileSync(join(DIR, name))))));
  }
});

describe('import corpus: desktop reader', () => {
  for (const [name, exp] of Object.entries(corpus)) {
    const snapshot = join(PAYLOADS, `${name}.json`);
    it.skipIf(!existsSync(snapshot))(name, () => {
      const saved = JSON.parse(readFileSync(snapshot, 'utf8')) as { ok: ReadFileResponse } | { err: string };
      const bytes = new Uint8Array(readFileSync(join(DIR, name)));
      verify(name, exp, () => {
        if ('err' in saved) throw new ImportError(saved.err);
        // `unparsed` payloads go to the fallback reader, as fileService does.
        if (saved.ok.kind === 'unparsed') return parseFileBytes(name, bytes);
        return parseDesktopPayload(name, saved.ok, bytes);
      });
    });
  }
});

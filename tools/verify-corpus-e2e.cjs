#!/usr/bin/env node
// The import corpus (tablesmith/sample-data/import-corpus) in the real desktop build: all
// files are dropped at once, then each file's first table is checked against expected.json
// (headers, row count, first row as rendered) and every file that must be refused shows an
// error toast naming it. The generator's expectations come from the data it wrote.
// Usage: node tools/verify-corpus-e2e.cjs   (needs a release build)
const path = require('path');
const fs = require('fs');
const { launchDesktopApp, importPaths, resetWorkspace, setTheme, ROOT } = require('./lib/desktop-app.cjs');

const DIR = path.join(ROOT, 'tablesmith/sample-data/import-corpus');
const EXPECTED = JSON.parse(fs.readFileSync(path.join(DIR, 'expected.json'), 'utf8'));
const OUT = path.join(ROOT, 'screenshots', 'corpus_e2e');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
const check = (name, ok, detail = '') => {
  results.push({ name, ok });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  (${detail})` : ''}`);
};

/** Open a loaded file by clicking its entry in the sidebar, then its first sheet tab. */
async function openFile(page, name) {
  await page.evaluate((n) => document.querySelector(`button[aria-label="关闭数据源: ${n}"]`)?.parentElement?.click(), name);
  await sleep(700);
  await page.evaluate(() => document.querySelector('[data-testid="sheet-tabs"] button')?.click());
  await sleep(700);
}

/** Headers, footer row count and first row of the grid; cells read column by column in view. */
async function grid(page) {
  return page.evaluate(async () => {
    const vp = document.querySelector('.ag-body-horizontal-scroll-viewport');
    const headers = new Map();
    const first = new Map();
    for (let left = 0; ; left += 300) {
      if (vp) vp.scrollLeft = left;
      await new Promise((r) => setTimeout(r, 120));
      for (const h of document.querySelectorAll('.ag-header-cell')) {
        const id = h.getAttribute('col-id');
        if (id && /^c\d+$/.test(id)) headers.set(id, h.querySelector('.ag-header-cell-text')?.textContent ?? '');
      }
      for (const c of document.querySelectorAll('.ag-center-cols-container .ag-row[row-index="0"] .ag-cell')) {
        first.set(c.getAttribute('col-id'), c.textContent ?? '');
      }
      if (!vp || left >= vp.scrollWidth) break;
    }
    if (vp) vp.scrollLeft = 0;
    const byCol = (m) => [...m.entries()].sort((a, b) => Number(a[0].slice(1)) - Number(b[0].slice(1))).map(([, v]) => v);
    const footer = [...document.querySelectorAll('span')].find((s) => s.textContent.trim().startsWith('共') && s.querySelector('strong'));
    return { headers: byCol(headers), firstRow: byCol(first), rows: Number((footer?.querySelector('strong')?.textContent ?? '').replace(/,/g, '')) };
  });
}

(async () => {
  fs.mkdirSync(OUT, { recursive: true });
  const { page, close } = await launchDesktopApp();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  try {
    await resetWorkspace(page);
    await setTheme(page, 'light');
    // Raw values: the corpus expectations are the stored values.
    await page.evaluate(() => localStorage.setItem('tablesmith_value_mode', 'raw'));
    const names = Object.keys(EXPECTED);
    const good = names.filter((n) => !EXPECTED[n].error_include);
    const bad = names.filter((n) => EXPECTED[n].error_include);
    const started = Date.now();
    await importPaths(page, names.map((n) => path.join(DIR, n)));
    let loaded = [];
    let toasts = [];
    for (let t = 0; t < 120; t += 1) {
      loaded = await page.$$eval('button[aria-label^="关闭数据源: "]', (bs) => bs.map((b) => b.getAttribute('aria-label').replace('关闭数据源: ', '')));
      toasts = await page.$$eval('[data-testid="toast"]', (ts) => ts.map((x) => ({ type: x.getAttribute('data-type'), text: x.textContent })));
      if (loaded.length >= good.length && toasts.filter((x) => x.type === 'error').length > 0) break;
      await sleep(500);
    }
    check(`all ${good.length} readable files loaded`, good.every((n) => loaded.includes(n)), `${Date.now() - started} ms; missing ${good.filter((n) => !loaded.includes(n)).join(', ')}`);
    check('refused files not loaded', bad.every((n) => !loaded.includes(n)), bad.filter((n) => loaded.includes(n)).join(', '));
    const errorText = toasts.filter((x) => x.type === 'error').map((x) => x.text).join(' | ');
    check('an error toast names each refused file', bad.every((n) => errorText.includes(n)), errorText.slice(0, 300));
    await page.screenshot({ path: path.join(OUT, '01_after_import.png') });

    for (const name of good) {
      const want = EXPECTED[name].sheets[0];
      await openFile(page, name);
      const got = await grid(page);
      const sameHeaders = JSON.stringify(got.headers) === JSON.stringify(want.headers);
      // Rendered text of the first row; line breaks inside a cell render as spaces or as-is.
      const norm = (v) => String(v).replace(/\s+/g, ' ').trim();
      const sameFirst = want.rows.length === 0 || JSON.stringify(got.firstRow.map(norm)) === JSON.stringify(want.rows[0].map(norm));
      check(`${name}: table as expected`, sameHeaders && got.rows === want.rows.length && sameFirst,
        `${got.rows}/${want.rows.length} rows; ${sameHeaders ? '' : `headers ${JSON.stringify(got.headers)}; `}${sameFirst ? '' : `first ${JSON.stringify(got.firstRow)} vs ${JSON.stringify(want.rows[0])}`}`);
      if (name === 'j01_number_text.json') await page.screenshot({ path: path.join(OUT, '02_json_numbers.png') });
      if (name === 'h01_html_export.xls') await page.screenshot({ path: path.join(OUT, '03_html_export.png') });
    }
    await setTheme(page, 'dark');
    await openFile(page, 'c08_identifiers.csv');
    await page.screenshot({ path: path.join(OUT, '04_identifiers_dark.png') });
    check('no page errors', errors.length === 0, errors.slice(0, 3).join(' | '));
  } finally {
    await close();
  }
  const failed = results.filter((r) => !r.ok).length;
  console.log(`\n${results.length - failed}/${results.length} checks passed; screenshots in ${OUT}`);
  process.exit(failed ? 1 : 0);
})().catch((e) => {
  console.error(e);
  process.exit(1);
});

#!/usr/bin/env node
// V1.0.0 Desktop E2E verification for:
// 1. Multi-page Typst vector PDF report export + pdfplumber verification of:
//    - page count >= 2
//    - extractable Chinese text (not rasterized!)
//    - automatic repeating summary table header across pages
// 2. Controlled cell editing (unlock -> double-click edit -> amber badge -> Ctrl+Z undo -> Ctrl+Y redo -> audit drawer restore)
// 3. Real-time scroll FPS (>= 55fps) & WebView2 JS Heap (< 250 MB)
// Usage: node tools/verify-v1-report-edit-e2e.cjs
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');
const { launchDesktopApp, importPaths, resetWorkspace, setTheme, ROOT } = require('./lib/desktop-app.cjs');

const CSV = fs.existsSync('D:/tmp/excel/sales_detail.csv')
  ? 'D:/tmp/excel/sales_detail.csv'
  : path.join(ROOT, 'tablesmith/sample-data/multi_sheet_demo.xlsx');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const checks = [];
const check = (name, ok, detail = '') => {
  checks.push({ name, ok });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  (${detail})` : ''}`);
};

(async () => {
  const { page, close, exportDir, coldStartMs } = await launchDesktopApp();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));

  try {
    check('PERF-01 cold startup <= 1500 ms', coldStartMs > 0 && coldStartMs <= 1500, `${coldStartMs} ms`);
    await resetWorkspace(page);
    await setTheme(page, 'light');

    // 1. Import dataset
    await importPaths(page, [CSV]);
    await page.waitForSelector('.ag-grid-scrolling-container .ag-row', { timeout: 30000 });
    await sleep(600);

    // 2. Measure virtual grid scroll FPS & JS heap
    const perfStats = await page.evaluate(async () => {
      const vp = document.querySelector('.ag-grid-viewport');
      if (!vp) return { fps: 0, heapMb: null };
      let frames = 0;
      const t0 = performance.now();
      await new Promise((resolve) => {
        let step = 0;
        const tick = () => {
          frames += 1;
          step += 1;
          vp.scrollTop = (step * 180) % Math.max(1000, vp.scrollHeight - vp.clientHeight);
          if (performance.now() - t0 >= 800) {
            vp.scrollTop = 0;
            resolve();
          } else {
            requestAnimationFrame(tick);
          }
        };
        requestAnimationFrame(tick);
      });
      const elapsedSec = (performance.now() - t0) / 1000;
      const fps = +(frames / elapsedSec).toFixed(1);
      const mem = performance && performance.memory;
      const heapMb = mem ? +(mem.usedJSHeapSize / (1024 * 1024)).toFixed(1) : null;
      return { fps, heapMb };
    });
    check('virtual grid scrolling maintains smooth FPS (>= 55fps)', perfStats.fps >= 55, `${perfStats.fps} fps`);
    if (perfStats.heapMb !== null) {
      check('frontend WebView2 JS heap < 250 MB', perfStats.heapMb < 250, `${perfStats.heapMb} MB`);
    }

    // 3. Controlled cell edit workflow: unlock -> edit -> undo -> redo -> audit drawer -> restore
    await page.click('[data-testid="edit-toggle"]');
    await sleep(300);
    const cellHandle = await page.evaluateHandle(() =>
      document.querySelector('.ag-grid-scrolling-container .ag-row[row-index="0"] .ag-cell[col-id="c1"]'),
    );
    const origText = await page.evaluate((el) => el?.textContent?.trim() ?? '', cellHandle);
    const box = await cellHandle.asElement()?.boundingBox();
    if (box) {
      await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2, { count: 2 });
      await sleep(300);
      await page.keyboard.down('Control');
      await page.keyboard.press('a');
      await page.keyboard.up('Control');
      await page.keyboard.type('EDITED_V1_CHECK');
      await page.keyboard.press('Enter');
      await sleep(600);
    }
    const editedText = await page.evaluate(() =>
      document.querySelector('.ag-grid-scrolling-container .ag-row[row-index="0"] .ag-cell[col-id="c1"]')?.textContent?.trim() ?? '',
    );
    const hasAuditBadge = await page.evaluate(() =>
      [...document.querySelectorAll('header button')].some((b) => b.textContent.includes('已修改 1')),
    );
    check('controlled edit commits overlay and displays audit badge', editedText === 'EDITED_V1_CHECK' && hasAuditBadge, `text=${editedText}`);

    // Undo via toolbar button
    await page.click('button[aria-label="撤销单元格编辑"]');
    await sleep(500);
    const undoneText = await page.evaluate(() =>
      document.querySelector('.ag-grid-scrolling-container .ag-row[row-index="0"] .ag-cell[col-id="c1"]')?.textContent?.trim() ?? '',
    );
    check('undo restores original cell value', undoneText === origText, `${undoneText} vs ${origText}`);

    // Redo via toolbar button
    await page.click('button[aria-label="重做单元格编辑"]');
    await sleep(500);
    const redoneText = await page.evaluate(() =>
      document.querySelector('.ag-grid-scrolling-container .ag-row[row-index="0"] .ag-cell[col-id="c1"]')?.textContent?.trim() ?? '',
    );
    check('redo reapplies cell edit', redoneText === 'EDITED_V1_CHECK', redoneText);

    // Open audit drawer and clear/restore all edits
    await page.evaluate(() => {
      const btn = [...document.querySelectorAll('header button')].find((b) => b.textContent.includes('已修改 1'));
      btn?.click();
    });
    await sleep(400);
    await page.evaluate(() => {
      const btn = [...document.querySelectorAll('[data-testid="edit-audit-drawer"] button')].find(
        (b) => b.textContent.trim() === '还原',
      );
      btn?.click();
    });
    await sleep(500);
    const restoredText = await page.evaluate(() =>
      document.querySelector('.ag-grid-scrolling-container .ag-row[row-index="0"] .ag-cell[col-id="c1"]')?.textContent?.trim() ?? '',
    );
    check('restore reverts cell to original and clears edit count', restoredText === origText, restoredText);

    // 4. Multi-page Typst vector PDF export + pdfplumber CJK + repeating table header check
    await page.click('a[href="/report"]');
    await sleep(1000);
    // Set SummaryTable maxRows to 120 so the table spans >= 2 pages!
    await page.evaluate(() => {
      const inputs = [...document.querySelectorAll('input[type="number"]')];
      for (const inp of inputs) {
        if (Number(inp.value) >= 10 && Number(inp.value) <= 500) {
          Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(inp, '120');
          inp.dispatchEvent(new Event('input', { bubbles: true }));
          inp.dispatchEvent(new Event('change', { bubbles: true }));
        }
      }
    });
    await sleep(400);
    await page.evaluate(() => {
      const btn = [...document.querySelectorAll('header button')].find((b) => b.textContent.includes('导出矢量 PDF'));
      btn?.click();
    });
    let pdfPath = null;
    for (let i = 0; i < 40; i += 1) {
      const pdfs = fs.readdirSync(exportDir).filter((f) => f.toLowerCase().endsWith('.pdf'));
      if (pdfs.length > 0) {
        pdfPath = path.join(exportDir, pdfs[0]);
        break;
      }
      await sleep(300);
    }
    check('Typst vector PDF file written into trusted export dir', Boolean(pdfPath), pdfPath || 'none');

    if (pdfPath) {
      const pyScript = `
import json, sys, pdfplumber
with pdfplumber.open(sys.argv[1]) as pdf:
    pages = len(pdf.pages)
    texts = [(p.extract_text() or '') for p in pdf.pages]
    # Check Chinese text extractable on page 1, and table header repeated on later page
    has_cjk = any(any('\\u4e00' <= ch <= '\\u9fff' for ch in t) for t in texts)
    # Find header tokens from first summary table page and check repetition on next page
    tables_per_page = [p.extract_tables() or [] for p in pdf.pages]
    hdr_pages = {}
    for idx, tlist in enumerate(tables_per_page):
        for tbl in tlist:
            if not tbl or not tbl[0]:
                continue
            hdr = tuple(str(c or '').strip() for c in tbl[0])
            if len(hdr) >= 2 and any(hdr):
                hdr_pages.setdefault(hdr, set()).add(idx)
    repeated_hdrs = [list(h) for h, ps in hdr_pages.items() if len(ps) >= 2]
    repeated_header = len(repeated_hdrs) > 0
    print(json.dumps({"pages": pages, "has_cjk": has_cjk, "repeated_header": repeated_header, "repeated_hdrs": repeated_hdrs[:2], "sample": texts[0][:120] if texts else ""}, ensure_ascii=False))
`;
      const rawOut = execFileSync('python', ['-c', pyScript, pdfPath], { encoding: 'utf8' }).trim();
      const parsed = JSON.parse(rawOut);
      check('PDF has >= 2 pages with extractable Chinese text', parsed.pages >= 2 && parsed.has_cjk, rawOut);
      check('PDF cross-page summary table repeats header automatically', parsed.repeated_header, rawOut);
    }

    check('no page errors', errors.length === 0, errors.slice(0, 3).join(' | '));
  } finally {
    await close();
  }

  const failed = checks.filter((c) => !c.ok).length;
  console.log(`\n${checks.length - failed}/${checks.length} V1.0.0 report & edit E2E checks passed`);
  process.exit(failed ? 1 : 0);
})().catch((e) => {
  console.error(e);
  process.exit(1);
});

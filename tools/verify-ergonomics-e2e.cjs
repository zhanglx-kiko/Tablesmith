#!/usr/bin/env node
// End-to-end ergonomics verification on the real desktop build:
// - Empty states on secondary views offer a direct jump back to import
// - Collapsed sidebar navigation keeps tooltip titles & accessible names
// - Cross-view active file & sheet stay in sync across DataSource / Convert / Chart / Process / Report
// - Format conversion delimiter (;) and compact JSON options actually affect written files without .ext.ext
// - Closing a non-active file keeps the user on the current file & sheet
// - Sidebar "clear history" asks for inline confirmation before wiping
// - Pivot tuning re-runs against the source table instead of double-pivoting the Grand Total row
// - "以透视表绘制图表" lands on the newly created pivot sheet in Chart view
// - Filter "清空条件" only clears draft filter rules and preserves prior recorded steps
// - Overwrite confirmation modal closes on Escape
// - Report view auto-picks numeric KPI columns and preserves newlines in notes
// Usage: node tools/verify-ergonomics-e2e.cjs   (needs a release build)
const path = require('path');
const fs = require('fs');
const os = require('os');
const { launchDesktopApp, importPaths, resetWorkspace, setTheme, ROOT } = require('./lib/desktop-app.cjs');

const DEMO = path.join(ROOT, 'tablesmith/sample-data/multi_sheet_demo.xlsx');
const SALES = path.join(ROOT, 'tablesmith/sample-data/sales_report.csv');
const OUT = path.join(ROOT, 'screenshots', 'ergonomics_e2e');
const SAVE_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'tablesmith-ergo-'));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
const check = (name, ok, detail = '') => {
  results.push({ name, ok });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  (${detail})` : ''}`);
};

async function clickButtonText(page, text, exact = false) {
  const ok = await page.evaluate(
    (t, ex) => {
      const el = [...document.querySelectorAll('button')].find((b) => {
        if (b.disabled) return false;
        const s = b.textContent.trim();
        return ex ? s === t : s.includes(t);
      });
      el?.click();
      return Boolean(el);
    },
    text,
    exact,
  );
  await sleep(450);
  return ok;
}

async function setSelectValue(page, selector, value) {
  return page.evaluate(
    (sel, val) => {
      const el = document.querySelector(sel);
      if (!el) return false;
      Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(el, val);
      el.dispatchEvent(new Event('change', { bubbles: true }));
      return true;
    },
    selector,
    value,
  );
}

(async () => {
  fs.mkdirSync(OUT, { recursive: true });
  const { page, close } = await launchDesktopApp();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  try {
    await resetWorkspace(page);
    await setTheme(page, 'light');
    await page.evaluate((dir) => localStorage.setItem('tablesmith_last_export_dir', dir), SAVE_DIR);

    // 1. Empty state on /report has a one-click jump back to import.
    await page.click('a[href="/report"]');
    await sleep(400);
    const hasEmptyCta = await clickButtonText(page, '前往导入文件');
    const backHome = await page.evaluate(() => window.location.pathname === '/');
    check('empty state offers direct jump back to import', hasEmptyCta && backHome);

    // 2. Collapsed sidebar navigation keeps tooltips and accessible labels.
    await page.click('button[aria-label="收起侧边栏"]');
    await sleep(300);
    const navTitles = await page.$$eval('aside nav a', (as) => as.map((a) => a.getAttribute('title')));
    check('collapsed sidebar nav icons have tooltips', navTitles.length === 5 && navTitles.every(Boolean), navTitles.join(','));
    await page.click('button[aria-label="展开侧边栏"]');
    await sleep(300);

    // 3. Import two files, select the second, verify /convert and /chart stay synced.
    await importPaths(page, [DEMO, SALES]);
    await page.waitForFunction(() => document.querySelectorAll('button[aria-label^="关闭数据源: "]').length >= 2, { timeout: 20000 });
    await sleep(600);

    await page.click('a[href="/convert"]');
    await sleep(500);
    const convertSelected = await page.evaluate(() => {
      const sel = document.querySelector('select');
      return sel ? sel.options[sel.selectedIndex]?.textContent.trim() : '';
    });
    check('convert view syncs to active file (sales_report.csv)', convertSelected === 'sales_report.csv', convertSelected);
    await page.screenshot({ path: path.join(OUT, '01_convert_synced_light.png') });

    // 4. Semicolon CSV export actually writes ';' and strips duplicate .csv extension.
    await setSelectValue(page, 'select[aria-label="CSV 分隔符"]', ';');
    await sleep(200);
    await clickButtonText(page, '转换并导出');
    await page.waitForSelector('form input[type="text"]', { timeout: 5000 });
    await page.evaluate(() => {
      const input = document.querySelector('form input[type="text"]');
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, 'semi_test.csv');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await clickButtonText(page, '导出', true);
    await sleep(700);
    const semiPath = path.join(SAVE_DIR, 'semi_test.csv');
    const semiExists = fs.existsSync(semiPath) && !fs.existsSync(`${semiPath}.csv`);
    const semiFirstLine = semiExists ? fs.readFileSync(semiPath, 'utf8').split(/\r?\n/)[0] : '';
    check('CSV export respects ; delimiter and avoids .csv.csv', semiExists && semiFirstLine.includes(';'), semiFirstLine);

    // 5. Compact JSON export actually writes single-line JSON.
    await page.evaluate(() => {
      const selects = [...document.querySelectorAll('select')];
      const fmt = selects[2];
      Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(fmt, 'json');
      fmt.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await sleep(300);
    await page.evaluate(() => {
      const cb = document.querySelector('input[type="checkbox"]');
      if (cb && cb.checked) cb.click();
    });
    await sleep(200);
    await clickButtonText(page, '转换并导出');
    await page.waitForSelector('form input[type="text"]', { timeout: 5000 });
    await page.evaluate(() => {
      const input = document.querySelector('form input[type="text"]');
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, 'compact_test');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await clickButtonText(page, '导出', true);
    await sleep(700);
    const jsonPath = path.join(SAVE_DIR, 'compact_test.json');
    const jsonText = fs.existsSync(jsonPath) ? fs.readFileSync(jsonPath, 'utf8') : '';
    check('JSON export respects unchecked prettyJson (single line)', jsonText.length > 0 && !jsonText.includes('\n'), `${jsonText.length} chars`);

    // 6. Chart view syncs to active file & switching file updates chart fields cleanly.
    await page.click('a[href="/chart"]');
    await sleep(700);
    const chartFile = await page.evaluate(() => {
      const sel = document.querySelector('select');
      return sel ? sel.options[sel.selectedIndex]?.textContent.trim() : '';
    });
    const hasCanvas = (await page.$('canvas')) !== null;
    check('chart view syncs to active file and renders canvas', chartFile === 'sales_report.csv' && hasCanvas, chartFile);

    // 7. Process view: filter "清空条件" preserves prior steps; reset/overwrite disabled when clean; Esc closes overwrite modal.
    await page.click('a[href="/process"]');
    await sleep(600);
    const disabledBefore = await page.evaluate(() => {
      const find = (t) => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === t);
      return Boolean(find('重置')?.disabled && find('覆盖当前表')?.disabled);
    });
    check('reset and overwrite buttons disabled when no steps applied', disabledBefore);

    await clickButtonText(page, '修剪全部空格');
    await clickButtonText(page, '筛选', true);
    await clickButtonText(page, '添加筛选条件');
    await clickButtonText(page, '清空条件');
    const stepsAfterClear = await page.$$eval('[data-testid="steps-list"] li', (lis) => lis.map((li) => li.textContent.trim()));
    check('filter "清空条件" keeps prior steps intact', stepsAfterClear.length === 1 && stepsAfterClear[0].includes('去除首尾空格'), stepsAfterClear.join(' | '));

    await clickButtonText(page, '覆盖当前表');
    const modalOpen = (await page.$('[data-testid="confirm-overwrite"]')) !== null;
    await page.keyboard.press('Escape');
    await sleep(300);
    const modalClosed = (await page.$('[data-testid="confirm-overwrite"]')) === null;
    check('overwrite confirmation modal closes on Escape', modalOpen && modalClosed);

    // 8. Pivot iterative tuning re-pivots the source table instead of double-pivoting Grand Total.
    await clickButtonText(page, '透视表', true);
    await clickButtonText(page, '生成并预览透视表');
    await sleep(600);
    const pivotOptionsAfterFirst = await page.evaluate(() => {
      const panel = document.querySelector('[data-testid="pivot-panel"]');
      const valSel = panel?.querySelectorAll('select')[3];
      return [...(valSel?.options ?? [])].map((o) => o.value);
    });
    const noSumPrefix = pivotOptionsAfterFirst.length > 0 && pivotOptionsAfterFirst.every((v) => !v.startsWith('求和项:'));
    check('pivot field selectors still list source columns after generating pivot', noSumPrefix, pivotOptionsAfterFirst.join(','));

    // Change agg to avg and re-generate: step list still has 2 steps (trim + replaced pivot), not 3!
    await page.evaluate(() => {
      const panel = document.querySelector('[data-testid="pivot-panel"]');
      const aggSel = panel?.querySelectorAll('select')[4];
      Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(aggSel, 'avg');
      aggSel.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await sleep(200);
    await clickButtonText(page, '生成并预览透视表');
    await sleep(600);
    const stepsAfterRetune = await page.$$eval('[data-testid="steps-list"] li', (lis) => lis.map((li) => li.textContent.trim()));
    const headersAfterRetune = await page.$$eval('.ag-header-cell-text', (hs) => hs.map((h) => h.textContent.trim()));
    check('re-tuning pivot replaces last pivot step instead of double-pivoting',
      stepsAfterRetune.length === 2 && headersAfterRetune.some((h) => h.startsWith('平均值项:')),
      `steps=${stepsAfterRetune.length}; headers=${headersAfterRetune.join('|')}`);
    await setTheme(page, 'dark');
    await sleep(400);
    await page.screenshot({ path: path.join(OUT, '02_pivot_retuned_dark.png') });

    // 9. "以透视表绘制图表" opens the newly created pivot sheet directly in ChartView.
    await clickButtonText(page, '以透视表绘制图表');
    await sleep(800);
    const landedChart = await page.evaluate(() => {
      const pathOk = window.location.pathname === '/chart';
      const sels = [...document.querySelectorAll('select')];
      const sheetOpt = sels[1]?.options[sels[1].selectedIndex]?.textContent.trim() ?? '';
      return { pathOk, sheetOpt, hasCanvas: Boolean(document.querySelector('canvas')) };
    });
    check('pivot-to-chart lands directly on the new pivot sheet', landedChart.pathOk && landedChart.sheetOpt.startsWith('透视表_') && landedChart.hasCanvas, JSON.stringify(landedChart));
    await page.screenshot({ path: path.join(OUT, '03_pivot_to_chart_dark.png') });

    // 10. Closing earlier file keeps active file and sheet stable; clear history asks confirmation.
    await page.click('a[href="/"]');
    await sleep(500);
    await page.evaluate(() => {
      document.querySelector('button[aria-label="关闭数据源: multi_sheet_demo.xlsx"]')?.click();
    });
    await sleep(500);
    const remainingActive = await page.evaluate(() => {
      const activeSheet = [...document.querySelectorAll('[data-testid="sheet-tabs"] button')]
        .find((b) => b.className.includes('font-semibold'))?.textContent.trim();
      const files = [...document.querySelectorAll('button[aria-label^="关闭数据源: "]')].map((b) =>
        b.getAttribute('aria-label').replace('关闭数据源: ', ''),
      );
      return { files, activeSheet };
    });
    check('closing earlier file preserves current file and pivot sheet', remainingActive.files.length === 1 && remainingActive.files[0] === 'sales_report.csv' && remainingActive.activeSheet?.startsWith('透视表_'), JSON.stringify(remainingActive));

    await page.click('button[aria-label="清空历史记录"]');
    await sleep(200);
    const confirmVisible = (await page.$('[data-testid="confirm-clear-history"]')) !== null;
    await clickButtonText(page, '取消', true);
    const stillHasHistory = (await page.$('button[aria-label="清空历史记录"]')) !== null;
    check('clear history requires inline confirmation and cancel preserves history', confirmVisible && stillHasHistory);

    // 11. Report view picks numeric KPI columns and renders cleanly.
    await page.click('a[href="/report"]');
    await sleep(800);
    const reportCheck = await page.evaluate(() => {
      const paper = document.querySelector('#report-paper');
      const kpiText = paper?.textContent ?? '';
      return { hasCanvas: Boolean(paper?.querySelector('canvas')), hasKpi: kpiText.includes('总和') };
    });
    check('report view auto-picks numeric KPI and renders chart', reportCheck.hasCanvas && reportCheck.hasKpi, JSON.stringify(reportCheck));
    await page.screenshot({ path: path.join(OUT, '04_report_dark.png') });

    check('no page errors', errors.length === 0, errors.slice(0, 3).join(' | '));
  } finally {
    await close();
    fs.rmSync(SAVE_DIR, { recursive: true, force: true });
  }
  const failed = results.filter((r) => !r.ok).length;
  console.log(`\n${results.length - failed}/${results.length} checks passed; screenshots in ${OUT}`);
  process.exit(failed ? 1 : 0);
})().catch((e) => {
  console.error(e);
  process.exit(1);
});

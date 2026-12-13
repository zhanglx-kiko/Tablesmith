#!/usr/bin/env node
// P0 visual walkthrough & DOM contrast/layout regression check on the real desktop app
// (tablesmith/docs/SDD.md §5.3 & SRS.md NFR-03): 5 P0 scenarios in both dark and light modes.
// Usage: npm run verify:ui [outputDir]   (needs a release build: npx tauri build --no-bundle)
const fs = require('fs');
const path = require('path');
const { launchDesktopApp, importPaths, setTheme, ROOT } = require('./lib/desktop-app.cjs');

const OUTPUT_DIR = path.resolve(process.argv[2] || path.join(ROOT, 'screenshots'));
const SAMPLE = path.join(ROOT, 'tablesmith/sample-data/multi_sheet_demo.xlsx');
fs.mkdirSync(OUTPUT_DIR, { recursive: true });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const checks = [];
const check = (name, ok, detail = '') => {
  checks.push({ name, ok, detail });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  (${detail})` : ''}`);
};

async function clickByText(page, selector, text) {
  const ok = await page.evaluate(
    (sel, t) => {
      const el = [...document.querySelectorAll(sel)].find(
        (n) => n.textContent && n.textContent.includes(t) && !n.disabled,
      );
      if (el) el.click();
      return Boolean(el);
    },
    selector,
    text,
  );
  if (!ok) console.warn(`  (未找到包含“${text}”的 ${selector})`);
  return ok;
}

async function shot(page, name) {
  const file = path.join(OUTPUT_DIR, name);
  await page.screenshot({ path: file });
  console.log(`Saved: ${file}`);
}

/** Verify dark mode has zero unexpected white blocks outside intentionally white #report-paper. */
async function checkDarkNoWhiteBlocks(page, label, allowPaper = false) {
  const offending = await page.evaluate((paperAllowed) => {
    const bad = [];
    const nodes = document.querySelectorAll(
      'aside, main, header, footer, section, table, .ag-root-wrapper, .ag-header, .ag-grid-viewport, button, select, input',
    );
    for (const el of nodes) {
      if (paperAllowed && el.closest('#report-paper')) continue;
      const rect = el.getBoundingClientRect();
      if (rect.width < 20 || rect.height < 16) continue;
      const bg = getComputedStyle(el).backgroundColor;
      const m = bg.match(/^rgba?\((\d+),\s*(\d+),\s*(\d+)(?:,\s*([\d.]+))?\)$/);
      if (!m) continue;
      const r = Number(m[1]);
      const g = Number(m[2]);
      const b = Number(m[3]);
      const a = m[4] === undefined ? 1 : Number(m[4]);
      if (a > 0.5 && r >= 240 && g >= 240 && b >= 240) {
        bad.push(`${el.tagName}.${(el.className || '').toString().slice(0, 40)} bg=${bg}`);
      }
    }
    return bad.slice(0, 5);
  }, allowPaper);
  check(
    `${label}: dark mode has zero unexpected white blocks`,
    offending.length === 0,
    offending.join(' | '),
  );
}

/** Verify sidebar theme buttons and nav items never wrap into multi-line tall cells. */
async function checkNoNarrowWrap(page, label) {
  const issues = await page.evaluate(() => {
    const bad = [];
    for (const btn of document.querySelectorAll('aside [role="group"] button, aside nav a')) {
      const rect = btn.getBoundingClientRect();
      if (rect.height > 44) {
        bad.push(
          `${btn.textContent.trim() || btn.getAttribute('title')} h=${Math.round(rect.height)}px`,
        );
      }
    }
    return bad;
  });
  check(
    `${label}: sidebar narrow containers have zero single-char wrap`,
    issues.length === 0,
    issues.join(' | '),
  );
}

(async () => {
  const { page, close, coldStartMs } = await launchDesktopApp();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));

  try {
    console.log(`[desktop] coldStartMs = ${coldStartMs} ms`);
    check('PERF-01 cold startup <= 1500 ms', coldStartMs > 0 && coldStartMs <= 1500, `${coldStartMs} ms`);
    console.log('[0/5] Importing multi_sheet_demo.xlsx ...');
    await importPaths(page, [SAMPLE]);
    await page.waitForSelector('.ag-row', { timeout: 20000 });
    await sleep(400);

    // P0 Scenario 1: DataSourceView (AG Grid Theming API) — Dark & Light
    console.log('[1/5] DataSourceView (dark & light)');
    await setTheme(page, 'dark');
    await sleep(500);
    await checkDarkNoWhiteBlocks(page, '01_datasource_grid_dark', false);
    await checkNoNarrowWrap(page, '01_datasource_grid_dark');
    await shot(page, '01_datasource_grid_dark.png');

    await setTheme(page, 'light');
    await sleep(500);
    await checkNoNarrowWrap(page, '01_datasource_grid_light');
    await shot(page, '01_datasource_grid_light.png');

    // P0 Scenario 2: ConvertView (Multi-format export panel) — Dark & Light
    console.log('[2/5] ConvertView (dark & light)');
    await page.click('a[href="/convert"]');
    await sleep(600);
    await setTheme(page, 'dark');
    await sleep(500);
    await checkDarkNoWhiteBlocks(page, '02_convert_view_dark', false);
    await checkNoNarrowWrap(page, '02_convert_view_dark');
    await shot(page, '02_convert_view_dark.png');

    await setTheme(page, 'light');
    await sleep(500);
    await checkNoNarrowWrap(page, '02_convert_view_light');
    await shot(page, '02_convert_view_light.png');

    // P0 Scenario 3: ChartView (ECharts 6 + 3px halo labels) — Dark & Light
    console.log('[3/5] ChartView (dark & light)');
    await page.click('a[href="/chart"]');
    await sleep(900);
    await page.evaluate(() => {
      const label = [...document.querySelectorAll('label')].find(
        (l) => l.textContent && l.textContent.includes('数值标签'),
      );
      const input = label && label.querySelector('input[type="checkbox"]');
      if (input && !input.checked) input.click();
    });
    await sleep(700);
    await setTheme(page, 'dark');
    await sleep(600);
    const hasChartCanvas = (await page.$('canvas')) !== null;
    check('03_chart_view_dark: chart canvas rendered', hasChartCanvas);
    await checkDarkNoWhiteBlocks(page, '03_chart_view_dark', false);
    await shot(page, '03_chart_view_dark.png');

    await setTheme(page, 'light');
    await sleep(600);
    await checkNoNarrowWrap(page, '03_chart_view_light');
    await shot(page, '03_chart_view_light.png');

    // P0 Scenario 4: ProcessView Pivot Table — Dark & Light
    console.log('[4/5] ProcessView Pivot Table (dark & light)');
    await page.click('a[href="/process"]');
    await sleep(700);
    await clickByText(page, 'button', '透视表');
    await sleep(500);
    await clickByText(page, 'button', '生成并预览透视表');
    await sleep(900);
    await setTheme(page, 'dark');
    await sleep(500);
    const hasTotalRow = await page.evaluate(() =>
      Boolean(document.querySelector('.ts-total-row')),
    );
    check('04_pivot_view_dark: pivot total row styled', hasTotalRow);
    await checkDarkNoWhiteBlocks(page, '04_pivot_view_dark', false);
    await shot(page, '04_pivot_view_dark.png');

    await setTheme(page, 'light');
    await sleep(500);
    await checkNoNarrowWrap(page, '04_pivot_view_light');
    await shot(page, '04_pivot_view_light.png');

    // P0 Scenario 5: ReportView (A4 paper + heading/body font selectors) — Dark & Light
    console.log('[5/5] ReportView (dark & light)');
    await page.click('a[href="/report"]');
    await sleep(1100);
    await setTheme(page, 'dark');
    await sleep(500);
    const hasPaper = (await page.$('#report-paper')) !== null;
    const fontSelectFits = await page.evaluate(() => {
      const labels = ['标题字体', '正文字体'];
      const canvas = document.createElement('canvas');
      const ctx = canvas.getContext('2d');
      if (!ctx) return { ok: false, detail: 'no 2d canvas context' };
      const details = [];
      for (const label of labels) {
        const sel = document.querySelector(`select[aria-label="${label}"]`);
        if (!sel) return { ok: false, detail: `missing select ${label}` };
        const cs = getComputedStyle(sel);
        ctx.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
        const rect = sel.getBoundingClientRect();
        let maxTextW = 0;
        for (const opt of Array.from(sel.options)) {
          const w = ctx.measureText(opt.text).width;
          if (w > maxTextW) maxTextW = w;
        }
        // Require >= 34px room beyond longest option text for horizontal padding + native chevron
        if (rect.width < maxTextW + 34) {
          return {
            ok: false,
            detail: `${label} width=${rect.width.toFixed(1)}px < needed=${(maxTextW + 34).toFixed(1)}px`,
          };
        }
        details.push(`${label}:${rect.width.toFixed(0)}px>=${(maxTextW + 34).toFixed(0)}px`);
      }
      return { ok: true, detail: details.join(', ') };
    });
    check('05_report_view_dark: A4 report paper rendered', hasPaper);
    check(
      '05_report_view_dark: heading and body font selectors present without truncation',
      fontSelectFits.ok,
      fontSelectFits.detail,
    );
    await checkDarkNoWhiteBlocks(page, '05_report_view_dark', true);
    await shot(page, '05_report_view_dark.png');

    await setTheme(page, 'light');
    await sleep(500);
    await checkNoNarrowWrap(page, '05_report_view_light');
    await shot(page, '05_report_view_light.png');

    const heapMb = await page.evaluate(() => {
      const mem = performance && performance.memory;
      return mem ? +(mem.usedJSHeapSize / (1024 * 1024)).toFixed(1) : null;
    });
    if (heapMb !== null) {
      check('frontend JS heap < 250 MB', heapMb < 250, `${heapMb} MB`);
    }
    check('no page/console errors', errors.length === 0, errors.slice(0, 3).join(' | '));
    console.log('[Tablesmith Visual QA] done');
  } finally {
    await close();
  }

  const failed = checks.filter((c) => !c.ok).length;
  console.log(`\n${checks.length - failed}/${checks.length} visual/DOM checks passed`);
  if (failed > 0) process.exit(1);
})().catch((e) => {
  console.error('[Tablesmith Visual QA Error]:', e);
  process.exit(1);
});

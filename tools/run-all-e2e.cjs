// Sequentially run all desktop WebView2 E2E suites under tools/verify-*-e2e.cjs.
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');

const toolsDir = __dirname;
const suites = fs
  .readdirSync(toolsDir)
  .filter((name) => /^verify-.*-e2e\.cjs$/.test(name))
  .sort();

if (suites.length === 0) {
  console.error('未找到任何 tools/verify-*-e2e.cjs 测试脚本');
  process.exit(1);
}

const startedAt = Date.now();
for (let i = 0; i < suites.length; i += 1) {
  const name = suites[i];
  const fullPath = path.join(toolsDir, name);
  console.log(`\n========== [${i + 1}/${suites.length}] ${name} ==========`);
  execFileSync(process.execPath, [fullPath], {
    cwd: path.resolve(toolsDir, '..'),
    stdio: 'inherit',
  });
}

const elapsedSec = ((Date.now() - startedAt) / 1000).toFixed(1);
console.log(`\n全部 ${suites.length} 个桌面端 E2E 套件验证通过（耗时 ${elapsedSec}s）`);

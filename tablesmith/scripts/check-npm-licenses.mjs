import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const appRoot = path.resolve(scriptDir, '..');
const pkgJson = JSON.parse(fs.readFileSync(path.join(appRoot, 'package.json'), 'utf8'));
const lockJson = JSON.parse(fs.readFileSync(path.join(appRoot, 'package-lock.json'), 'utf8'));

// License allowlist strictly unified with SRS NFR-02 and src-tauri/deny.toml (W10 / W11).
const ALLOWED_LICENSES = new Set([
  'MIT',
  'Apache-2.0',
  'Apache-2.0 WITH LLVM-exception',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'ISC',
  'Unlicense',
  'Zlib',
  'Unicode-3.0',
  'Unicode-DFS-2016',
  'BSL-1.0',
  'CC0-1.0',
  '0BSD',
  'CDLA-Permissive-2.0',
  'MPL-2.0',
]);

const FORBIDDEN_VIRAL_PATTERNS = [
  /\bAGPL\b/i,
  /\bGPL\b/i,
  /\bLGPL\b/i,
  /\bSSPL\b/i,
  /\bCommons[\s-]*Clause\b/i,
  /\bCC-BY-NC/i,
  /\bCC-BY-SA/i,
  /^UNLICENSED$/i,
];

function evaluateSpdx(expr) {
  const cleaned = expr.trim().replace(/^\(+|\)+$/g, '').trim();
  if (!cleaned) return false;

  if (/\s+OR\s+/i.test(cleaned)) {
    return cleaned.split(/\s+OR\s+/i).some((part) => evaluateSpdx(part));
  }
  if (/\s+AND\s+/i.test(cleaned)) {
    return cleaned.split(/\s+AND\s+/i).every((part) => evaluateSpdx(part));
  }
  return ALLOWED_LICENSES.has(cleaned);
}

// 1. Verify exact version pinning in package.json (no ^ or ~ ranges)
const unpinned = [];
for (const section of ['dependencies', 'devDependencies']) {
  for (const [name, spec] of Object.entries(pkgJson[section] ?? {})) {
    if (typeof spec === 'string' && (/^[\^~><=*]/.test(spec) || spec === 'latest')) {
      unpinned.push(`${section}.${name} = "${spec}"`);
    }
  }
}
if (unpinned.length > 0) {
  console.error('package.json 存在未精确锁定的依赖版本：\n' + unpinned.join('\n'));
  process.exit(1);
}

// 2. Verify every resolved package in package-lock.json
const prodViolations = [];
const viralViolations = [];
let prodCount = 0;
let devCount = 0;

for (const [pkgPath, meta] of Object.entries(lockJson.packages ?? {})) {
  if (!pkgPath) continue; // root workspace entry
  const license = typeof meta.license === 'string' ? meta.license.trim() : '';
  const isDev = Boolean(meta.dev);

  if (FORBIDDEN_VIRAL_PATTERNS.some((re) => re.test(license))) {
    viralViolations.push(`${pkgPath}@${meta.version ?? '?'}: "${license}" (dev=${isDev})`);
  }

  if (isDev) {
    devCount += 1;
    continue;
  }

  prodCount += 1;
  if (!license || !evaluateSpdx(license)) {
    prodViolations.push(`${pkgPath}@${meta.version ?? '?'}: "${license || 'MISSING'}"`);
  }
}

if (viralViolations.length > 0) {
  console.error('检测到禁止的传染性或受限许可证依赖：\n' + viralViolations.join('\n'));
  process.exit(1);
}

if (prodViolations.length > 0) {
  console.error('检测到超出 SRS NFR-02 许可证白名单的前端运行时依赖：\n' + prodViolations.join('\n'));
  process.exit(1);
}

console.log(
  `npm license check passed: ${prodCount} production packages match SRS allowlist (${devCount} dev-only packages checked for zero copyleft/viral licenses).`,
);

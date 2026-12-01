import * as YAML from 'js-yaml';
import type { SheetData } from '../../types';
import { formatNumber } from './cellText';
import { JsonNumber, jsonText, parseJson, type Json, type JsonMap } from './jsonText';
import { uniqueHeaders } from './normalize';
import { ImportError } from './types';

/** Nested objects become dotted columns up to this depth; deeper values are kept as JSON text. */
const FLATTEN_DEPTH = 4;
/** How deep to look for arrays of records inside wrapper objects such as `{ data: { items: [...] } }`. */
const SEARCH_DEPTH = 4;
export const META_SHEET_NAME = '元信息';

const isMap = (value: Json): value is JsonMap => value instanceof Map;

function isRecordArray(value: Json): value is Json[] {
  if (!Array.isArray(value) || value.length === 0) return false;
  return value.filter(isMap).length / value.length >= 0.5;
}

/** Cell text of a value: numbers and scalars as written, nested data as JSON text. */
function valueText(value: Json): string {
  if (value === null) return '';
  if (typeof value === 'boolean') return value ? 'true' : 'false';
  if (typeof value === 'string') return value;
  if (value instanceof JsonNumber) return value.text;
  if (Array.isArray(value) && value.every((v) => !isMap(v) && !Array.isArray(v))) return value.map(valueText).join(', ');
  return jsonText(value);
}

/**
 * Flatten one record into cells keyed by path. The key is the JSON array of path segments,
 * so a literal key "a.b" and the nested path a → b stay two columns (both named "a.b").
 */
function flattenInto(target: Map<string, string>, value: Json, path: string[], depth: number): void {
  if (isMap(value) && depth < FLATTEN_DEPTH && value.size > 0) {
    for (const [key, child] of value) flattenInto(target, child, [...path, key], depth + 1);
    return;
  }
  target.set(JSON.stringify(path.length ? path : ['值']), valueText(value));
}

function recordsToSheet(name: string, items: Json[]): SheetData {
  const flat = items.map((item) => {
    const row = new Map<string, string>();
    flattenInto(row, item, [], 0);
    return row;
  });
  const columns: string[] = [];
  const seen = new Set<string>();
  for (const row of flat) {
    for (const key of row.keys()) {
      if (!seen.has(key)) {
        seen.add(key);
        columns.push(key);
      }
    }
  }
  return {
    name,
    headers: uniqueHeaders(columns.map((c) => (JSON.parse(c) as string[]).join('.'))),
    rows: flat.map((row) => columns.map((c) => row.get(c) ?? '')),
  };
}

interface Found {
  path: string[];
  items: Json[];
}

function collect(value: JsonMap, path: string[], depth: number, tables: Found[], meta: Map<string, string>): void {
  for (const [key, child] of value) {
    const childPath = [...path, key];
    if (isRecordArray(child)) {
      tables.push({ path: childPath, items: child });
    } else if (isMap(child) && depth < SEARCH_DEPTH) {
      collect(child, childPath, depth + 1, tables, meta);
    } else {
      meta.set(childPath.join('.'), valueText(child));
    }
  }
}

function tableName(found: Found, all: Found[]): string {
  const last = found.path[found.path.length - 1];
  const clash = all.filter((f) => f.path[f.path.length - 1] === last).length > 1;
  return clash ? found.path.join('.') : last;
}

/**
 * Turn a parsed JSON / YAML document into tables:
 * - a top-level array becomes one table;
 * - arrays of objects found inside wrapper objects become one table each, and the
 *   remaining scalar fields go into a key/value "元信息" table;
 * - a plain object with no record arrays becomes a single-row table.
 */
export function documentToSheets(value: Json, rootName: string): SheetData[] {
  if (Array.isArray(value)) {
    if (value.length === 0) return [];
    const items = value.map((v) => (isMap(v) ? v : (new Map([['值', v]]) as JsonMap)));
    return [recordsToSheet(rootName, items)];
  }
  if (!isMap(value)) return [{ name: rootName, headers: ['值'], rows: [[valueText(value)]] }];
  const tables: Found[] = [];
  const meta = new Map<string, string>();
  collect(value, [], 0, tables, meta);
  if (tables.length === 0) return [recordsToSheet(rootName, [value])];

  const sheets = tables.map((t) => recordsToSheet(tableName(t, tables), t.items));
  if (meta.size > 0) {
    sheets.push({
      name: META_SHEET_NAME,
      headers: ['字段', '值'],
      rows: [...meta.entries()].map(([k, v]) => [k, v]),
    });
  }
  return sheets;
}

/** Parse JSON, or JSON Lines (one value per line) when the whole text is not one JSON value. */
export function parseJsonText(text: string, rootName: string, preferLines: boolean): SheetData[] {
  const trimmed = text.trim();
  if (trimmed === '') throw new ImportError('文件内容为空');
  if (!preferLines) {
    try {
      return documentToSheets(parseJson(trimmed), rootName);
    } catch (err) {
      const lines = trimmed.split(/\r?\n/).filter((l) => l.trim() !== '');
      if (lines.length < 2 || !lines.every((l) => /^\s*[[{]/.test(l))) throw err;
    }
  }
  const items: Json[] = [];
  trimmed.split(/\r?\n/).forEach((line, idx) => {
    if (line.trim() === '') return;
    try {
      items.push(parseJson(line));
    } catch (err) {
      throw new ImportError(`第 ${idx + 1} 行不是有效的 JSON：${err instanceof Error ? err.message : String(err)}`);
    }
  });
  return documentToSheets(items, rootName);
}

/**
 * YAML read with the failsafe schema plus null and merge keys: every scalar stays the
 * text written in the file. The default (core) schema would turn `01234` into 1234,
 * `0x1F` into 31, `2024-01-31` into a timestamp and `.inf` into Infinity.
 * Explicit tags (`!!int 5`) still load.
 */
// js-yaml 4 exports its built-in types as `types`; @types/js-yaml does not declare it.
const YAML_TYPES = (YAML as unknown as { types: Record<'null' | 'merge' | 'bool' | 'int' | 'float', YAML.Type> }).types;
const YAML_SCHEMA = YAML.FAILSAFE_SCHEMA.extend({
  implicit: [YAML_TYPES.null, YAML_TYPES.merge],
  explicit: [YAML_TYPES.bool, YAML_TYPES.int, YAML_TYPES.float],
});

/**
 * Convert loaded YAML to {@link Json}, counting nodes: aliases share one node, so a small
 * file can expand to billions of cells ("billion laughs"). Expansion stops at `budget`.
 */
function fromYaml(value: unknown, budget: { left: number }): Json {
  budget.left -= 1;
  if (budget.left < 0) throw new ImportError('YAML 中的别名（&锚点 / *引用）展开后数据量过大，可能是恶意构造的文件，已停止读取');
  if (value === null || value === undefined) return null;
  if (typeof value === 'string' || typeof value === 'boolean') return value;
  if (typeof value === 'number') return new JsonNumber(formatNumber(value));
  if (Array.isArray(value)) return value.map((v) => fromYaml(v, budget));
  if (typeof value === 'object') {
    const map: JsonMap = new Map();
    for (const [k, v] of Object.entries(value)) map.set(k, fromYaml(v, budget));
    return map;
  }
  return String(value);
}

export function parseYamlText(text: string, rootName: string): SheetData[] {
  let docs: unknown[];
  try {
    docs = YAML.loadAll(text, undefined, { schema: YAML_SCHEMA });
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    throw new ImportError(`YAML 格式错误：${message}`);
  }
  const nonEmpty = docs.filter((d) => d !== null && d !== undefined);
  if (nonEmpty.length === 0) throw new ImportError('文件内容为空');
  // Generous for real files (a few cells per input character), small enough to stop fast.
  const budget = { left: 200_000 + text.length * 20 };
  return documentToSheets(fromYaml(nonEmpty.length === 1 ? nonEmpty[0] : nonEmpty, budget), rootName);
}

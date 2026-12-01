import { ImportError } from './types';

/**
 * A JSON number kept as written (`1.50`, `12345678901234567890`, `1e400`): JSON.parse
 * would turn these into doubles and change them (1.5, 12345678901234567000, Infinity).
 */
export class JsonNumber {
  constructor(readonly text: string) {}
}

/** Object members in source order (a plain object moves keys like "2024" to the front). */
export type JsonMap = Map<string, Json>;
export type Json = null | boolean | string | JsonNumber | Json[] | JsonMap;

const NUMBER_RE = /-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/y;
/** Nesting deeper than this is not tabular data; stop before the call stack runs out. */
const MAX_DEPTH = 512;

/** Line and column (1-based) of an offset, for error messages. */
function position(text: string, offset: number): { line: number; col: number } {
  let line = 1;
  let start = 0;
  for (let i = 0; i < offset; i += 1) {
    if (text.charCodeAt(i) === 10) {
      line += 1;
      start = i + 1;
    }
  }
  return { line, col: offset - start + 1 };
}

/**
 * Parse one JSON text. Numbers come back as {@link JsonNumber}, objects as Maps in source
 * order; a repeated key keeps the last value, as JSON.parse does.
 */
export function parseJson(text: string): Json {
  let i = 0;
  const fail = (what: string): never => {
    const { line, col } = position(text, i);
    throw new ImportError(`JSON 格式错误（第 ${line} 行第 ${col} 列）：${what}`);
  };
  const ws = () => {
    while (i < text.length) {
      const c = text.charCodeAt(i);
      if (c !== 32 && c !== 9 && c !== 10 && c !== 13) break;
      i += 1;
    }
  };
  const str = (): string => {
    // text[i] is the opening quote
    i += 1;
    let out = '';
    let run = i;
    while (i < text.length) {
      const c = text.charCodeAt(i);
      if (c === 34) {
        out += text.slice(run, i);
        i += 1;
        return out;
      }
      if (c < 32) fail('字符串中有未转义的控制字符');
      if (c === 92) {
        out += text.slice(run, i);
        const e = text[i + 1];
        const simple: Record<string, string> = { '"': '"', '\\': '\\', '/': '/', b: '\b', f: '\f', n: '\n', r: '\r', t: '\t' };
        if (e !== undefined && e in simple) {
          out += simple[e];
          i += 2;
        } else if (e === 'u' && /^[0-9a-fA-F]{4}$/.test(text.slice(i + 2, i + 6))) {
          out += String.fromCharCode(parseInt(text.slice(i + 2, i + 6), 16));
          i += 6;
        } else {
          fail('无效的转义字符');
        }
        run = i;
        continue;
      }
      i += 1;
    }
    return fail('字符串没有结束引号');
  };
  let depth = 0;
  const value = (): Json => {
    ws();
    const c = text[i];
    if ((c === '{' || c === '[') && depth >= MAX_DEPTH) fail(`嵌套超过 ${MAX_DEPTH} 层，不是表格数据`);
    if (c === '{') {
      i += 1;
      depth += 1;
      const map: JsonMap = new Map();
      ws();
      if (text[i] === '}') {
        i += 1;
        depth -= 1;
        return map;
      }
      for (;;) {
        ws();
        if (text[i] !== '"') fail('这里应是用双引号括起的键名');
        const key = str();
        ws();
        if (text[i] !== ':') fail('键名后应是冒号');
        i += 1;
        // A repeated key keeps the last value but its first position, like JSON.parse.
        map.set(key, value());
        ws();
        if (text[i] === ',') {
          i += 1;
          continue;
        }
        if (text[i] === '}') {
          i += 1;
          depth -= 1;
          return map;
        }
        fail('这里应是逗号或右花括号');
      }
    }
    if (c === '[') {
      i += 1;
      depth += 1;
      const arr: Json[] = [];
      ws();
      if (text[i] === ']') {
        i += 1;
        depth -= 1;
        return arr;
      }
      for (;;) {
        arr.push(value());
        ws();
        if (text[i] === ',') {
          i += 1;
          continue;
        }
        if (text[i] === ']') {
          i += 1;
          depth -= 1;
          return arr;
        }
        fail('这里应是逗号或右方括号');
      }
    }
    if (c === '"') return str();
    for (const [word, v] of [['true', true], ['false', false], ['null', null]] as const) {
      if (text.startsWith(word, i)) {
        i += word.length;
        return v;
      }
    }
    NUMBER_RE.lastIndex = i;
    const m = NUMBER_RE.exec(text);
    if (m) {
      i += m[0].length;
      return new JsonNumber(m[0]);
    }
    return fail(i >= text.length ? '内容意外结束' : `无法识别的字符“${c}”`);
  };
  const out = value();
  ws();
  if (i < text.length) fail('值之后还有多余内容');
  return out;
}

/** JSON text of a value, numbers as written (used for cells holding nested data). */
export function jsonText(value: Json): string {
  if (value === null) return 'null';
  if (typeof value === 'boolean') return value ? 'true' : 'false';
  if (typeof value === 'string') return JSON.stringify(value);
  if (value instanceof JsonNumber) return value.text;
  if (Array.isArray(value)) return `[${value.map(jsonText).join(',')}]`;
  return `{${[...value].map(([k, v]) => `${JSON.stringify(k)}:${jsonText(v)}`).join(',')}}`;
}

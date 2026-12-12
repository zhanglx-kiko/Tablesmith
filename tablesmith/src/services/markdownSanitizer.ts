export type InlineSpan =
  | { kind: 'text'; text: string }
  | { kind: 'bold'; text: string }
  | { kind: 'italic'; text: string };

export type SafeMarkdownNode =
  | { kind: 'heading'; level: 1 | 2 | 3; spans: InlineSpan[] }
  | { kind: 'paragraph'; spans: InlineSpan[] }
  | { kind: 'ul'; items: InlineSpan[][] }
  | { kind: 'ol'; items: InlineSpan[][] };

/**
 * Strip raw HTML tags/scripts to plain escaped text so preview rendering is 100% XSS-free
 * with zero `dangerouslySetInnerHTML` (SRS §5.10.2 & SDD §7.3 #10).
 */
export function stripHtmlTags(input: string): string {
  return input
    .replace(/<script[\s\S]*?<\/script>/gi, '')
    .replace(/<style[\s\S]*?<\/style>/gi, '')
    .replace(/<\/?[a-zA-Z][^>]*>/g, '');
}

export function parseInlineSpans(rawLine: string): InlineSpan[] {
  const clean = stripHtmlTags(rawLine);
  const spans: InlineSpan[] = [];
  let i = 0;
  let plain = '';

  const flushPlain = (): void => {
    if (plain.length > 0) {
      spans.push({ kind: 'text', text: plain });
      plain = '';
    }
  };

  while (i < clean.length) {
    if (clean.startsWith('**', i)) {
      const end = clean.indexOf('**', i + 2);
      if (end > i + 2) {
        flushPlain();
        spans.push({ kind: 'bold', text: clean.slice(i + 2, end) });
        i = end + 2;
        continue;
      }
    }
    if (clean[i] === '*' && !clean.startsWith('**', i)) {
      const end = clean.indexOf('*', i + 1);
      if (end > i + 1) {
        flushPlain();
        spans.push({ kind: 'italic', text: clean.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }
    plain += clean[i] ?? '';
    i += 1;
  }
  flushPlain();
  return spans;
}

/**
 * Restricted safe Markdown lexer supporting only:
 * `#`, `##`, `###` headings, `**bold**`, `*italic*`, `- ` unordered lists, `1. ` ordered lists,
 * and blank-line paragraphs. Raw HTML & script tags are stripped.
 */
export function parseSafeMarkdown(markdown: string): SafeMarkdownNode[] {
  const nodes: SafeMarkdownNode[] = [];
  const lines = markdown.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');

  let paraLines: string[] = [];
  let ulItems: InlineSpan[][] = [];
  let olItems: InlineSpan[][] = [];

  const flushPara = (): void => {
    if (paraLines.length > 0) {
      const combined = paraLines.join('\n').trim();
      if (combined.length > 0) {
        nodes.push({ kind: 'paragraph', spans: parseInlineSpans(combined) });
      }
      paraLines = [];
    }
  };

  const flushUl = (): void => {
    if (ulItems.length > 0) {
      nodes.push({ kind: 'ul', items: ulItems });
      ulItems = [];
    }
  };

  const flushOl = (): void => {
    if (olItems.length > 0) {
      nodes.push({ kind: 'ol', items: olItems });
      olItems = [];
    }
  };

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (trimmed === '') {
      flushPara();
      flushUl();
      flushOl();
      continue;
    }

    const headingMatch = /^(#{1,3})\s+(.*)$/.exec(trimmed);
    if (headingMatch) {
      flushPara();
      flushUl();
      flushOl();
      const level = (headingMatch[1]?.length ?? 1) as 1 | 2 | 3;
      nodes.push({ kind: 'heading', level, spans: parseInlineSpans(headingMatch[2] ?? '') });
      continue;
    }

    const ulMatch = /^[-*]\s+(.*)$/.exec(trimmed);
    if (ulMatch) {
      flushPara();
      flushOl();
      ulItems.push(parseInlineSpans(ulMatch[1] ?? ''));
      continue;
    }

    const olMatch = /^\d+\.\s+(.*)$/.exec(trimmed);
    if (olMatch) {
      flushPara();
      flushUl();
      olItems.push(parseInlineSpans(olMatch[1] ?? ''));
      continue;
    }

    flushUl();
    flushOl();
    paraLines.push(rawLine);
  }

  flushPara();
  flushUl();
  flushOl();
  return nodes;
}

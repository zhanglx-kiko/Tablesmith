import { describe, expect, it } from 'vitest';
import { parseSafeMarkdown, stripHtmlTags } from './markdownSanitizer';

describe('markdownSanitizer', () => {
  it('strips script tags and arbitrary HTML without executing', () => {
    const dirty = '结论 <script>alert(1)</script><img src=x onerror=alert(2)> **重点**';
    expect(stripHtmlTags(dirty)).toBe('结论  **重点**');
    const nodes = parseSafeMarkdown(dirty);
    expect(nodes).toHaveLength(1);
    expect(nodes[0]?.kind).toBe('paragraph');
  });

  it('parses restricted headings, lists, bold and italic safely', () => {
    const md = [
      '# 一级标题',
      '## 二级标题',
      '普通段落包含 **加粗** 与 *斜体*。',
      '',
      '- 无序项一',
      '- 无序项二',
      '',
      '1. 有序项一',
      '2. 有序项二',
    ].join('\n');
    const nodes = parseSafeMarkdown(md);
    expect(nodes.map((n) => n.kind)).toEqual(['heading', 'heading', 'paragraph', 'ul', 'ol']);
  });
});

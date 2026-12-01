"""Generate sample-data/import-corpus/: hard-to-read files from the formats people actually
receive (Excel CSV exports, web-system "Excel" exports that are really HTML, Excel 2003 XML,
API JSON, YAML configs, Java-generated XML, xlsx written by Python / Java libraries).

Each file's expected import is written to import-corpus/expected.json by this script, from
the data it wrote, not from the app. Text formats are expected to keep every value exactly as
written (Excel would turn 00501 into 501 or a long id into 1.23E+19; the import must not).

Usage: python scripts/generate-import-corpus.py
"""
import json
import os
import zipfile

import openpyxl
import xlsxwriter

ROOT = os.path.join(os.path.dirname(__file__), '..', 'sample-data', 'import-corpus')
os.makedirs(ROOT, exist_ok=True)
expected = {}


def write(name, data, exp):
    exp.pop('excel', None)
    with open(os.path.join(ROOT, name), 'wb') as f:
        f.write(data if isinstance(data, bytes) else data.encode('utf-8'))
    expected[name] = exp


def table(headers, rows, name='Sheet1', **extra):
    return {'name': name, 'headers': headers, 'rows': rows, **extra}


# ── delimited text ────────────────────────────────────────────────────

# Excel's "sep=" hint (European exports): semicolons, decimal commas stay text.
write('c01_sep_hint.csv', 'sep=;\r\nartikel;menge;preis\r\nSchraube M4;1200;0,05\r\n"Mutter; verzinkt";300;0,12\r\n',
      {'sheets': [table(['artikel', 'menge', 'preis'], [['Schraube M4', '1200', '0,05'], ['Mutter; verzinkt', '300', '0,12']])],
       'excel': 'csv'})

# Rows appended by different tools: CRLF, LF and CR line ends in one file; a quoted cell
# keeps its own line break untouched.
write('c02_mixed_line_ends.csv', 'id,note\r\n1,a\n2,b\r3,"x\r\ny"\r\n4,d\n',
      {'sheets': [table(['id', 'note'], [['1', 'a'], ['2', 'b'], ['3', 'x\r\ny'], ['4', 'd']])],
       'excel': 'csv'})

# ERP exports that keep leading zeros with ="..." (Excel shows the text inside).
write('c03_text_formulas.csv', 'code,name,qty\r\n="00123",="A""B",5\r\n="0042",Plain,=2+3\r\n',
      {'sheets': [table(['code', 'name', 'qty'], [['00123', 'A"B', '5'], ['0042', 'Plain', '=2+3']],
                        formulas=[['"00123"', '"A""B"', None], ['"0042"', None, None]])],
       'excel': None})

# A report title line above the header: not data, but the import must say it skipped it.
write('c04_title_line.csv', '2024年10月销售明细\r\n\r\n门店,金额\r\n徐汇店,1200.50\r\n静安店,980\r\n',
      {'sheets': [table(['门店', '金额'], [['徐汇店', '1200.50'], ['静安店', '980']])],
       'excel': None})

# Excel "CSV UTF-8" export: BOM, CRLF, quoted line breaks and quotes, emoji, CJK ext. B.
write('c05_excel_utf8_export.csv',
      '\ufeff客户,地址,备注\r\n"王 ""小"" 明","上海市\n徐汇区",😀👍🏽\r\n𠮷野家,,""\r\n',
      {'sheets': [table(['客户', '地址', '备注'], [['王 "小" 明', '上海市\n徐汇区', '😀👍🏽'], ['𠮷野家', '', '']])],
       'excel': 'csv'})

# GB18030 (what Chinese Excel writes for plain "CSV"), including a 4-byte character.
write('c06_gb18030.csv', '姓名,城市\r\n𠮷田,廣州\r\n张三,北京\r\n'.encode('gb18030'),
      {'sheets': [table(['姓名', '城市'], [['𠮷田', '廣州'], ['张三', '北京']])],
       'notices_include': ['GB18030'], 'excel': None})

# Excel "Unicode text": UTF-16LE with BOM, tab separated, .txt.
write('c07_excel_unicode_text.txt', '\ufeff编号\t名称\r\n001\t苹果\r\n002\t香蕉\r\n'.encode('utf-16-le'),
      {'sheets': [table(['编号', '名称'], [['001', '苹果'], ['002', '香蕉']])],
       'notices_include': ['UTF-16LE'], 'excel': None})

# Identifiers that Excel's General format would destroy: kept exactly as typed.
write('c08_identifiers.csv',
      'id_card,order_no,zip,sci,price,neg_zero,spaced\r\n'
      '110105199001011234,20241031000000000001,00501,1E5,1.50,-0, 12 \r\n'
      '11010519900101123X,20241031000000000002,02134,2e-3,10.00,0,7\r\n',
      {'sheets': [table(['id_card', 'order_no', 'zip', 'sci', 'price', 'neg_zero', 'spaced'],
                        [['110105199001011234', '20241031000000000001', '00501', '1E5', '1.50', '-0', ' 12 '],
                         ['11010519900101123X', '20241031000000000002', '02134', '2e-3', '10.00', '0', '7']])],
       'excel': 'csv'})

# ── JSON / YAML / XML ─────────────────────────────────────────────────

# Numbers are kept as written: long ids beyond 2^53, trailing zeros, out-of-range values.
write('j01_number_text.json',
      '[{"id": 12345678901234567890, "big": 9007199254740993, "price": 1.50, "huge": 1e400, '
      '"neg": -0, "exp": 2.5E-7, "ok": 42, "flag": true, "none": null},\n'
      ' {"id": 1, "big": 2, "price": 3, "huge": 4, "neg": 5, "exp": 6, "ok": 7, "flag": false, "none": "x"}]',
      {'sheets': [table(['id', 'big', 'price', 'huge', 'neg', 'exp', 'ok', 'flag', 'none'],
                        [['12345678901234567890', '9007199254740993', '1.50', '1e400', '-0', '2.5E-7', '42', 'true', ''],
                         ['1', '2', '3', '4', '5', '6', '7', 'false', 'x']])]})

# A literal dotted key next to a nested object of the same path: both values survive.
write('j02_dotted_key_collision.json', '[{"a.b": "literal", "a": {"b": "nested"}, "c": 1}]',
      {'sheets': [table(['a.b', 'a.b_2', 'c'], [['literal', 'nested', '1']])]})

# Typical API envelope: records under data.list, the rest as metadata.
write('j03_api_envelope.json',
      json.dumps({'code': 0, 'msg': 'ok', 'data': {'total': 2, 'list': [
          {'orderId': '0012', 'amount': 99.9, 'buyer': {'name': '李雷', 'level': 'VIP'}, 'tags': ['新客', '直播']},
          {'orderId': '0013', 'amount': 5, 'buyer': {'name': '韩梅梅', 'level': None}, 'tags': []}]}}, ensure_ascii=False),
      {'sheets': [table(['orderId', 'amount', 'buyer.name', 'buyer.level', 'tags'],
                        [['0012', '99.9', '李雷', 'VIP', '新客, 直播'], ['0013', '5', '韩梅梅', '', '']], name='list'),
                  table(['字段', '值'], [['code', '0'], ['msg', 'ok'], ['data.total', '2']], name='元信息')]})

# JSON Lines with BOM, CRLF and blank lines.
write('j04_events.jsonl', '\ufeff{"t":"2024-10-01T08:00:00Z","v":1.0}\r\n\r\n{"t":"2024-10-01T08:05:00Z","v":2}\r\n',
      {'sheets': [table(['t', 'v'], [['2024-10-01T08:00:00Z', '1.0'], ['2024-10-01T08:05:00Z', '2']])]})

# Pathologically deep nesting: a clear error, not a stack overflow.
write('j05_deep_nesting.json', '[' * 5000 + ']' * 5000, {'error_include': '嵌套超过'})

# YAML scalars stay as written (YAML 1.1/1.2 typing would change dates, zips and hex codes).
write('y01_scalars.yaml',
      'defaults: &d\n  region: 华东\n  active: yes\nitems:\n'
      '  - <<: *d\n    sku: 0x1F\n    zip: 01234\n    date: 2024-01-31\n    at: 2024-01-31 10:20:30\n'
      '    price: 1.10\n    limit: .inf\n    count: 1_000\n    note: ~\n    quoted: "~"\n    text: |\n      第一行\n      第二行\n'
      '  - region: 华南\n    active: no\n    sku: "0x20"\n    zip: "02134"\n    date: 2024-02-29\n    at: ""\n'
      '    price: 2\n    limit: 10\n    count: 3\n    note: null\n    quoted: x\n    text: y\n',
      {'sheets': [table(['region', 'active', 'sku', 'zip', 'date', 'at', 'price', 'limit', 'count', 'note', 'quoted', 'text'],
                        [['华东', 'yes', '0x1F', '01234', '2024-01-31', '2024-01-31 10:20:30', '1.10', '.inf', '1_000', '', '~', '第一行\n第二行\n'],
                         ['华南', 'no', '0x20', '02134', '2024-02-29', '', '2', '10', '3', '', 'x', 'y']], name='items'),
                  table(['字段', '值'], [['defaults.region', '华东'], ['defaults.active', 'yes']], name='元信息')]})

# Alias expansion bomb: refused quickly instead of exhausting memory.
bomb = 'a: &a ["x","x","x","x","x","x","x","x","x"]\n'
prev = 'a'
for ch in 'bcdefghij':
    bomb += f'{ch}: &{ch} [{",".join("*" + prev for _ in range(9))}]\n'
    prev = ch
write('y02_alias_bomb.yaml', bomb, {'error_include': '别名'})

# Java-style XML: numeric character references in text and attributes, CDATA, an internal
# DTD entity, namespaces.
write('x01_char_refs.xml',
      '<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE orders [<!ENTITY co "表匠有限公司">]>\n'
      '<ns:orders xmlns:ns="urn:x">\n'
      '  <ns:order id="&#x4E00;" seller="&co;"><ns:name>&#20013;&#25991;</ns:name><ns:memo><![CDATA[a < b & c]]></ns:memo></ns:order>\n'
      '  <ns:order id="2" seller="x"><ns:name>A&amp;B &lt;C&gt;</ns:name><ns:memo>&#x1F600;</ns:memo></ns:order>\n'
      '</ns:orders>\n',
      {'sheets': [table(['id', 'seller', 'name', 'memo'], [['一', '表匠有限公司', '中文', 'a < b & c'], ['2', 'x', 'A&B <C>', '😀']], name='order')]})

# External entity: refused, the file it names is never read.
write('x02_external_entity.xml',
      '<?xml version="1.0"?>\n<!DOCTYPE r [<!ENTITY x SYSTEM "file:///C:/Windows/win.ini">]>\n<rows><row><v>&x;</v></row><row><v>2</v></row></rows>\n',
      {'error_include': 'XML'})

# Excel 2003 XML Spreadsheet (still produced by many report servers).
write('x03_spreadsheetml_2003.xml',
      '<?xml version="1.0"?>\n<?mso-application progid="Excel.Sheet"?>\n'
      '<Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet" xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet">\n'
      ' <Worksheet ss:Name="报表"><Table>\n'
      '  <Row><Cell><Data ss:Type="String">编号</Data></Cell><Cell><Data ss:Type="String">金额</Data></Cell></Row>\n'
      '  <Row><Cell><Data ss:Type="String">00123</Data></Cell><Cell><Data ss:Type="Number">1234.5</Data></Cell></Row>\n'
      '  <Row><Cell><Data ss:Type="String">00124</Data></Cell><Cell><Data ss:Type="Number">0.1</Data></Cell></Row>\n'
      ' </Table></Worksheet>\n</Workbook>\n',
      {'sheets': [table(['编号', '金额'], [['00123', '1234.5'], ['00124', '0.1']], name='报表')]})

# Web-system "导出 Excel": an HTML table saved as .xls. Like CSV it is text, so every cell
# keeps what the page says: ids keep their zeros, the non-breaking space stays U+00A0 and
# "1,200.50" stays as written (SheetJS's typed reading would turn 000123 into 123).
write('h01_html_export.xls',
      '<html xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel">\n'
      '<head><meta charset="utf-8"><style>.t{mso-number-format:"\\@";}</style></head><body>\n'
      '<table border="1">\n<tr><th>订单号</th><th>客户</th><th>金额</th></tr>\n'
      '<tr><td class="t">000123</td><td>上海&nbsp;门店</td><td>1,200.50</td></tr>\n'
      '<tr><td class="t">000124</td><td>A&amp;B</td><td>88</td></tr>\n</table></body></html>\n',
      {'sheets': [table(['订单号', '客户', '金额'], [['000123', '上海\u00a0门店', '1,200.50'], ['000124', 'A&B', '88']])],
       'excel': 'open'})

# ── xlsx written by libraries ─────────────────────────────────────────


def raw_xlsx(name, sheet_xml, shared=None, styles=True):
    """Minimal xlsx with exactly the parts given (no dimension, optional styles)."""
    path = os.path.join(ROOT, name)
    ct = ('<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
          '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
          '<Default Extension="xml" ContentType="application/xml"/>'
          '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
          '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
          + ('<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>' if shared else '')
          + ('<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>' if styles else '')
          + '</Types>')
    rels = ('<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>')
    wb = ('<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
          'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="数据" sheetId="1" r:id="rId1"/></sheets></workbook>')
    wbrels = ('<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
              '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>'
              + ('<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>' if shared else '')
              + ('<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>' if styles else '')
              + '</Relationships>')
    style = ('<?xml version="1.0" encoding="UTF-8"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
             '<fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills>'
             '<borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="1"><xf xfId="0"/></cellXfs></styleSheet>')
    ws = ('<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>'
          + sheet_xml + '</sheetData></worksheet>')
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml', ct)
        z.writestr('_rels/.rels', rels)
        z.writestr('xl/workbook.xml', wb)
        z.writestr('xl/_rels/workbook.xml.rels', wbrels)
        z.writestr('xl/worksheets/sheet1.xml', ws)
        if shared:
            z.writestr('xl/sharedStrings.xml', '<?xml version="1.0" encoding="UTF-8"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">' + shared + '</sst>')
        if styles:
            z.writestr('xl/styles.xml', style)


# Streaming writers (some Java / Go libraries) omit the r= cell references and styles.xml,
# and write inline strings.
raw_xlsx('s01_no_cell_refs.xlsx',
         '<row><c t="inlineStr"><is><t>编号</t></is></c><c t="inlineStr"><is><t>数量</t></is></c><c t="inlineStr"><is><t>备注</t></is></c></row>'
         '<row><c t="inlineStr"><is><t>A01</t></is></c><c><v>3</v></c><c t="inlineStr"><is><t xml:space="preserve"> 前后空格 </t></is></c></row>'
         '<row><c t="inlineStr"><is><t>A02</t></is></c><c><v>0.1</v></c><c t="b"><v>1</v></c></row>',
         styles=False)
expected['s01_no_cell_refs.xlsx'] = {'sheets': [table(['编号', '数量', '备注'], [['A01', '3', ' 前后空格 '], ['A02', '0.1', 'TRUE']], name='数据')]}

# Shared strings with rich-text runs and Japanese phonetic guides: only the base text shows.
raw_xlsx('s02_rich_and_phonetic.xlsx',
         '<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>'
         '<row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2" t="s"><v>3</v></c></row>',
         shared='<si><t>都市</t></si><si><t>说明</t></si>'
                '<si><r><t>東京</t></r><rPh sb="0" eb="2"><t>トウキョウ</t></rPh><phoneticPr fontId="0"/></si>'
                '<si><r><rPr><b/></rPr><t>粗体</t></r><r><t xml:space="preserve"> 普通</t></r></si>')
expected['s02_rich_and_phonetic.xlsx'] = {'sheets': [table(['都市', '说明'], [['東京', '粗体 普通']], name='数据')]}

# xlsxwriter stores 0 as every formula's result and asks Excel to recalculate on open, so
# the stored results are not what Excel shows: the import must warn.
p = os.path.join(ROOT, 's03_xlsxwriter_formulas.xlsx')
wbx = xlsxwriter.Workbook(p)
wsx = wbx.add_worksheet('明细')
wsx.write_row(0, 0, ['单价', '数量', '金额'])
wsx.write_row(1, 0, [2, 3])
wsx.write_formula(1, 2, '=A2*B2')
wsx.write_row(2, 0, [4, 5])
wsx.write_formula(2, 2, '=A3*B3')
wbx.close()
expected['s03_xlsxwriter_formulas.xlsx'] = {'sheets': [table(['单价', '数量', '金额'], [['2', '3', '0'], ['4', '5', '0']], name='明细',
                                                             formulas=[[None, None, 'A2*B2'], [None, None, 'A3*B3']])],
                                            'notices_include': ['重新计算']}

# openpyxl writes formulas with no stored result at all.
p = os.path.join(ROOT, 's04_openpyxl_formulas.xlsx')
wbo = openpyxl.Workbook()
wso = wbo.active
wso.title = '明细'
wso.append(['单价', '数量', '金额'])
wso.append([2, 3, '=A2*B2'])
wso.append([4, 5, '=A3*B3'])
wbo.save(p)
expected['s04_openpyxl_formulas.xlsx'] = {'sheets': [table(['单价', '数量', '金额'], [['2', '3', ''], ['4', '5', '']], name='明细',
                                                           formulas=[[None, None, 'A2*B2'], [None, None, 'A3*B3']])],
                                          'notices_include': ['2 个公式单元格没有保存计算结果']}

with open(os.path.join(ROOT, 'expected.json'), 'w', encoding='utf-8', newline='\n') as f:
    json.dump(expected, f, ensure_ascii=False, indent=1)
    f.write('\n')
print(f'wrote {len(expected)} files to {os.path.normpath(ROOT)}')

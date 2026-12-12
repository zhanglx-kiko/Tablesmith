# Tablesmith 导入与对账测试样本

本目录提供 15 份合成业务输入。另有一份持久保留的百万行 CSV，共 16 份。用 Tablesmith 的“打开文件”或拖入文件导入。目录里的 `truth.json` 和 `binary-truth.json` 用于核对结果，记录了源数据、公式坐标、期望值或文件哈希。

## 从简单到复杂

| 用例 | 输入 | 导入后核对 |
| --- | --- | --- |
| 基础收货 | [basic-receipts.xlsx](workbooks/basic-receipts.xlsx) | 5 条记录，数量合计 22。首个收货编号为文本 `000001`，包含闰日、零数量、FALSE 和空备注。 |
| 财务原值 | [billing-lines.csv](text/billing-lines.csv) | 4 行，金额合计 39.30。核对 19 位编号、前导零和文本尾数 `19.50`。 |
| 换行和分隔符 | [delivery-notes.tsv](text/delivery-notes.tsv) | 4 条逻辑记录、6 个含表头的物理行。说明字段中的换行、制表符、引号要留在原单元格。 |
| 嵌套与命名空间 | [包裹事件 JSONL](text/parcel-events.jsonl)、[仓库收货 XML](text/warehouse-receipts.xml)、[排班 YAML](text/dispatch-shifts.yaml) | 分别为 4、3、3 条记录。核对长编号、空值、CDATA 文本、属性、块文本和 `ON/OFF`。 |
| 跨工作簿库存对账 | [基准库存 CSV](text/stock-before.csv)、[对比库存 CSV](text/stock-after.csv) | 两表各 6 行，列顺序不同。按“门店＋SKU”匹配，预期不变 2、修改 1、新增 1、删除 1。两侧各隔离 1 个重复键，每组 2 行。 |
| 多 Sheet 公式 | [monthly-reconciliation.xlsx](workbooks/monthly-reconciliation.xlsx) | 价目、订单、退货、月度对账共 4 张表，38 个公式。销售 478.85 元，退款 143.75 元，净额 335.10 元。两个月净额分别为 187.85、147.25 元。更改单价观察跨表重算请用 Excel 副本，Tablesmith 读取保存时的公式与缓存。 |
| 大表跨行边界 | [发运明细 XLSX](scale/dispatch-boundary-50010.xlsx)、[同内容原生 XLSB](scale/dispatch-boundary-50010.xlsb) | 各 3 张表，明细 50,010 行 × 7 列，含 300,067 个非空数据格。案例覆盖 `G49999` 至 `G50002` 及末行。每箱 12 件时 `G50002=54`，实发合计 5,050,844，抽检合计 439。在 Excel 副本把每箱数改到 13，`G50002` 应为 58。 |
| 百万行导入与滚动 | [million-audit.csv](../performance/million-audit.csv) | 1,000,000 行数据 × 15 列，另有表头，149,019,507 字节。流水号从 `ORD-00000000` 至 `ORD-00999999`。主样本已设置只读，供持续使用。 |

逐文件真值见[文本数据](text/truth.json)、[基础和对账工作簿](workbooks/truth.json)、[大表坐标与汇总](scale/truth.json)及[XLSB 对照](scale/binary-truth.json)。百万行 CSV 的 SHA-256 为 `587187a2397fc3d4d457a860ece332c8aeffbdb5a8ae0f32b21b0d048f885479`。

## 四份回归输入

| 输入 | 操作 | 正确结果 |
| --- | --- | --- |
| [小文件末行加列](regressions/late-column-small.csv)、[大文件末行加列](regressions/late-column-stream.csv) | 导入后检查第 900 条数据。两份文件只有填充字段的长度不同，大文件超过 2 MiB。 | 末行第三个字段应保留 `LATE_FIELD`，均有 900 条数据。 |
| [纠错后透视](regressions/edit-and-pivot.csv) | 以 `category` 分组，将 `amount` 求和。将第一条金额 10 改为 12 后再次透视。 | 改前合计 35，改后 37。改后 north 组 17，south 组 20。 |
| [金额纠错与配方](regressions/kpi-and-recipe.csv) | 把首行 `amount` 从 10 改到 20，再改为文字。另从原表重放“去空格 → 以 loc 作列交叉的透视”。 | 金额合计依次为 2,050、2,060、2,040；透视因 205 个唯一值超限应拒绝，整套配方应保留 0 个步骤。 |

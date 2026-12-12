use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::error::AppErrorPayload;

// ==================== 1. Import Intermediate Grid Contracts ====================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum GridCell {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    Date {
        date: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        serial: Option<f64>,
    },
    Error {
        error: String,
    },
}

pub type MergeRange = [u32; 4];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawSheet {
    pub name: String,
    pub hidden: bool,
    pub origin: [u32; 2],
    pub cells: Vec<Vec<GridCell>>,
    pub merges: Vec<MergeRange>,
    pub uncached_formulas: usize,
    pub formats: Vec<String>,
    pub cell_formats: Vec<Vec<i32>>,
    pub formulas: Vec<(u32, u32, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawWorkbook {
    pub sheets: Vec<RawSheet>,
    pub notices: Vec<String>,
    pub date1904: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formulas_pending: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recalc_on_open: Option<bool>,
}

// ==================== 2. Workspace, Sheet Metadata & Progress Contracts ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ValueMode {
    #[default]
    Excel,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ColumnProfile {
    #[default]
    Text,
    Number,
    Date,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CompanionFlags {
    pub has_num: bool,
    pub has_date: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PivotColRole {
    RowDim,
    BucketMetric,
    RowTotalMetric,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PivotColDescriptor {
    pub col_idx: usize,
    pub role: PivotColRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col_dim_value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metric_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetMeta {
    pub sheet_id: String,
    pub name: String,
    pub headers: Vec<String>,
    pub row_count: u64,
    pub column_profiles: Vec<ColumnProfile>,
    pub has_display: bool,
    pub has_formulas: bool,
    pub edit_count: u64,
    pub step_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pivot_cols: Option<Vec<PivotColDescriptor>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatasetMeta {
    pub dataset_id: String,
    pub file_name: String,
    pub file_type: String,
    pub sheets: Vec<SheetMeta>,
    pub import_notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSnapshot {
    pub datasets: Vec<DatasetMeta>,
    pub active_dataset_index: usize,
    pub active_sheet_index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_export_dir: Option<String>,
    pub workspace_bytes: u64,
    pub recovered_from_corruption: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskProgressPayload {
    pub task_id: String,
    pub phase: String,
    pub processed_rows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_rows: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImportOutcomePayload {
    Imported {
        dataset: DatasetMeta,
        #[serde(rename = "workspaceBytes")]
        workspace_bytes: u64,
    },
    NeedsFallback {
        #[serde(rename = "fileName")]
        file_name: String,
        #[serde(rename = "fileType")]
        file_type: String,
        reason: String,
    },
    NeedsFormulaBytes {
        dataset: DatasetMeta,
        #[serde(rename = "workspaceBytes")]
        workspace_bytes: u64,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardImportResult {
    pub dataset: DatasetMeta,
    pub workspace_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceBytesResult {
    pub workspace_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RawWorkbookImportResult {
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dataset: Option<DatasetMeta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_bytes: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormulaSheetPatch {
    pub sheet_index: usize,
    pub formulas: Vec<(u32, u32, String)>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppendFormulasResult {
    pub updated_count: usize,
}

// ==================== 3. Virtual Pagination, Sort/Filter, Search & Copy ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortSpec {
    pub col_idx: usize,
    pub direction: SortDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOperator {
    Contains,
    NotContains,
    Eq,
    Neq,
    Gt,
    Lt,
    Gte,
    Lte,
    IsEmpty,
    NotEmpty,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnFilterSpec {
    pub col_idx: usize,
    pub kind: ColumnProfile,
    #[serde(default)]
    pub op: Option<FilterOperator>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub selected_values: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageRow {
    pub row_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_total_row: Option<bool>,
    pub cells: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display: Option<HashMap<usize, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formulas: Option<HashMap<usize, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edited: Option<HashMap<usize, String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryPageResult {
    pub rows: Vec<PageRow>,
    pub total_rows: u64,
    pub filtered_rows: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DistinctValuesResult {
    pub values: Vec<String>,
    pub total_distinct: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub row_index: u64,
    pub row_id: i64,
    pub col_idx: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub total_matches: u64,
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellRange {
    pub r1: u64,
    pub c1: usize,
    pub r2: u64,
    pub c2: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RangeStats {
    pub count: u64,
    pub numeric_count: u64,
    pub sum: f64,
    pub avg: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyRangeResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tsv: Option<String>,
    pub stats_truncated: bool,
    pub stats: RangeStats,
}

// ==================== 4. Health, Cell Edits, Steps, Pivot, Compare & Join ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HealthFindingType {
    DuplicateKey,
    FormulaError,
    DuplicateRow,
    Whitespace,
    NumberAsText,
    NonNumeric,
    MixedDateFormat,
    VariantSpelling,
    TypedInFormulaColumn,
    Missing,
    Outlier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HealthSeverity {
    Error,
    Warn,
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantCandidate {
    pub value: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthFinding {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: HealthFindingType,
    pub severity: HealthSeverity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col_idx: Option<usize>,
    pub count: u64,
    pub message: String,
    pub sample_rows: Vec<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant_candidates: Option<Vec<VariantCandidate>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_step: Option<RecipeStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthReport {
    pub sheet_id: String,
    pub total_rows: u64,
    pub error_count: usize,
    pub warn_count: usize,
    pub info_count: usize,
    pub findings: Vec<HealthFinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellEditActionResult {
    pub edit_id: i64,
    pub row_id: i64,
    pub col_idx: usize,
    pub old_value: String,
    pub new_value: String,
    pub edited_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellEditRecord {
    pub row_id: i64,
    pub col_idx: usize,
    pub header: String,
    pub original_value: String,
    pub current_value: String,
    pub last_edit_id: i64,
    pub edited_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyCellEditResponse {
    pub edit: Option<CellEditActionResult>,
    pub edit_count: u64,
    pub step_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_replay_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoCellEditResponse {
    pub undone_edit: Option<CellEditActionResult>,
    pub edit_count: u64,
    pub step_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_replay_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RedoCellEditResponse {
    pub redone_edit: Option<CellEditActionResult>,
    pub edit_count: u64,
    pub step_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_replay_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreCellResponse {
    pub restored_count: u64,
    pub edit_count: u64,
    pub step_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_replay_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearEditsResponse {
    pub cleared_count: u64,
    pub step_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_replay_warning: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PivotAggType {
    Sum,
    Avg,
    Count,
    Distinct,
    Max,
    Min,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PivotValueMode {
    Raw,
    PercentTotal,
    PercentRow,
    PercentCol,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PivotMetric {
    pub id: String,
    pub value_field: String,
    pub agg_type: PivotAggType,
    pub value_mode: PivotValueMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PivotPreFilter {
    pub col: String,
    pub selected_values: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PivotSortKind {
    Default,
    RowAsc,
    RowDesc,
    MetricAsc,
    MetricDesc,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PivotSortBy {
    pub kind: PivotSortKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PivotConfig {
    pub row_fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col_field: Option<String>,
    pub metrics: Vec<PivotMetric>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_filters: Option<Vec<PivotPreFilter>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_by: Option<PivotSortBy>,
    pub show_row_totals: bool,
    pub show_col_totals: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum DrillRowTarget {
    Total,
    Keys { values: Vec<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum DrillColTarget {
    Total,
    Value { value: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillMissingStrategy {
    DropRow,
    DefaultValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum FilterLogic {
    And,
    Or,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterRuleCondition {
    pub col: String,
    pub op: FilterOperator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskStrategy {
    Phone,
    IdCard,
    Name,
    Email,
    All,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RecipeStep {
    Dedupe {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cols: Option<Vec<String>>,
    },
    RemoveEmptyRows,
    Trim {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cols: Option<Vec<String>>,
    },
    NormalizeNumbers {
        cols: Vec<String>,
    },
    NormalizeDates {
        cols: Vec<String>,
    },
    UnifyVariants {
        col: String,
        canonical: String,
        variants: Vec<String>,
    },
    ReplaceText {
        col: String,
        find: String,
        replace: String,
        #[serde(rename = "caseSensitive")]
        case_sensitive: bool,
    },
    SplitColumn {
        col: String,
        delimiter: String,
        #[serde(rename = "newCols")]
        new_cols: Vec<String>,
    },
    FillMissing {
        col: String,
        strategy: FillMissingStrategy,
        #[serde(
            default,
            rename = "defaultValue",
            skip_serializing_if = "Option::is_none"
        )]
        default_value: Option<String>,
    },
    Filter {
        logic: FilterLogic,
        conditions: Vec<FilterRuleCondition>,
    },
    ComputeExpr {
        #[serde(rename = "newCol")]
        new_col: String,
        expr: String,
    },
    Mask {
        col: String,
        strategy: MaskStrategy,
    },
    DeleteColumns {
        cols: Vec<String>,
    },
    Pivot {
        config: PivotConfig,
    },
}

impl RecipeStep {
    pub fn op_type(&self) -> &'static str {
        match self {
            Self::Dedupe { .. } => "dedupe",
            Self::RemoveEmptyRows => "removeEmptyRows",
            Self::Trim { .. } => "trim",
            Self::NormalizeNumbers { .. } => "normalizeNumbers",
            Self::NormalizeDates { .. } => "normalizeDates",
            Self::UnifyVariants { .. } => "unifyVariants",
            Self::ReplaceText { .. } => "replaceText",
            Self::SplitColumn { .. } => "splitColumn",
            Self::FillMissing { .. } => "fillMissing",
            Self::Filter { .. } => "filter",
            Self::ComputeExpr { .. } => "computeExpr",
            Self::Mask { .. } => "mask",
            Self::DeleteColumns { .. } => "deleteColumns",
            Self::Pivot { .. } => "pivot",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recipe {
    pub version: u32,
    pub name: String,
    pub source_headers: Vec<String>,
    pub steps: Vec<RecipeStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepSummary {
    pub step_index: usize,
    pub op_type: String,
    pub label: String,
    pub step: RecipeStep,
    pub rows_before: u64,
    pub rows_after: u64,
    pub cols_before: usize,
    pub cols_after: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetStepsState {
    pub sheet_id: String,
    pub steps: Vec<StepSummary>,
    pub working_sheet_meta: SheetMeta,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pivot_source_step_index: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewExpressionResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub samples: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<AppErrorPayload>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitStepsResult {
    pub committed_sheet_meta: SheetMeta,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PivotDrillResult {
    pub label: String,
    pub result_sheet: SheetMeta,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SaveResultSource {
    Temp {
        #[serde(rename = "tempSheetId")]
        temp_sheet_id: String,
    },
    WorkingSteps {
        #[serde(rename = "sheetId")]
        sheet_id: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveResultAsSheetResponse {
    pub new_sheet_meta: SheetMeta,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareKeyPair {
    pub baseline_col: String,
    pub target_col: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareConfig {
    pub key_pairs: Vec<CompareKeyPair>,
    pub ignore_trim: bool,
    pub ignore_case: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinKeyPair {
    pub left_col: String,
    pub right_col: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JoinType {
    Inner,
    Left,
    Right,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinDuplicateMode {
    FirstMatch,
    AllMatches,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum JoinOrUnionConfig {
    Join {
        #[serde(rename = "joinType")]
        join_type: JoinType,
        #[serde(rename = "keyPairs")]
        key_pairs: Vec<JoinKeyPair>,
        #[serde(rename = "duplicateMode")]
        duplicate_mode: JoinDuplicateMode,
    },
    Union {
        #[serde(rename = "includeSourceColumn")]
        include_source_column: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffOrJoinSummary {
    pub baseline_rows: u64,
    pub target_rows: u64,
    pub result_rows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unchanged: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dup_baseline_keys: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dup_target_keys: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty_keys: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only_baseline_cols: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only_target_cols: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duplicate_right_samples: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffOrJoinResponse {
    pub summary: DiffOrJoinSummary,
    pub result_sheet: SheetMeta,
}

// ==================== 5. Chart, Export & Report Contracts ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChartType {
    Line,
    Bar,
    Area,
    Pie,
    Scatter,
    Combo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarStackMode {
    Grouped,
    Stacked,
    PercentStacked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChartAgg {
    None,
    Sum,
    Avg,
    Count,
    Max,
    Min,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartSeriesSpec {
    pub y_field: String,
    pub render_as: String,
    pub y_axis_index: u8,
    #[serde(default)]
    pub agg: Option<ChartAgg>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartQueryConfig {
    pub chart_type: ChartType,
    #[serde(default)]
    pub bar_stack_mode: Option<BarStackMode>,
    pub x_field: String,
    pub series: Vec<ChartSeriesSpec>,
    #[serde(default = "default_max_points")]
    pub max_points: usize,
}

fn default_max_points() -> usize {
    2000
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartSeriesData {
    pub name: String,
    pub render_as: String,
    pub y_axis_index: u8,
    pub values: Vec<Option<f64>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartSeriesPayload {
    pub categories: Vec<String>,
    pub series: Vec<ChartSeriesData>,
    pub aggregated_or_sampled: bool,
    pub applied_strategy: String,
    pub source_row_count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KpiAgg {
    Sum,
    Avg,
    Count,
    Max,
    Min,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportKpiItem {
    pub id: String,
    pub label: String,
    pub sheet_id: String,
    #[serde(default)]
    pub use_working_steps: Option<bool>,
    pub col: String,
    pub agg: KpiAgg,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub suffix: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KpiMetricResult {
    pub id: String,
    pub value: Option<f64>,
    pub display: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KpiMetricsResponse {
    pub results: Vec<KpiMetricResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Xlsx,
    Csv,
    Json,
    Xml,
    Yaml,
    Sql,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportOptions {
    #[serde(default)]
    pub csv_delimiter: Option<String>,
    #[serde(default)]
    pub csv_bom: Option<bool>,
    #[serde(default)]
    pub csv_escape_formula_prefix: Option<bool>,
    #[serde(default)]
    pub json_pretty: Option<bool>,
    #[serde(default)]
    pub xml_root_name: Option<String>,
    #[serde(default)]
    pub xml_row_name: Option<String>,
    #[serde(default)]
    pub sql_table_name: Option<String>,
    #[serde(default)]
    pub sql_include_ddl: Option<bool>,
    #[serde(default)]
    pub sql_empty_text_as_null: Option<bool>,
    #[serde(default)]
    pub sql_batch_size: Option<usize>,
    #[serde(default)]
    pub xlsx_sheet_names: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenFilePurpose {
    Import,
    Recipe,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickFilesResult {
    pub paths: Vec<String>,
}

pub const TRUSTED_FILES_DROPPED_EVENT: &str = "tablesmith://files-dropped";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedFilesDroppedPayload {
    pub paths: Vec<String>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickDirResult {
    pub dir_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportDatasetResult {
    pub saved_path: String,
    pub bytes_written: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPdfResult {
    pub saved_path: String,
    pub page_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveArtifactResult {
    pub saved_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ReportBlock {
    Header {
        id: String,
        title: String,
        #[serde(default)]
        subtitle: Option<String>,
        #[serde(default)]
        author: Option<String>,
        #[serde(default)]
        department: Option<String>,
        #[serde(default)]
        date: Option<String>,
        #[serde(default, rename = "showDivider")]
        show_divider: Option<bool>,
    },
    KpiRow {
        id: String,
        items: Vec<ReportKpiItem>,
    },
    Chart {
        id: String,
        title: String,
        #[serde(rename = "svgContent")]
        svg_content: String,
        #[serde(default, rename = "aspectRatio")]
        aspect_ratio: Option<f64>,
    },
    SummaryTable {
        id: String,
        title: String,
        #[serde(rename = "sheetId")]
        sheet_id: String,
        #[serde(default, rename = "useWorkingSteps")]
        use_working_steps: Option<bool>,
        cols: Vec<String>,
        #[serde(rename = "maxRows")]
        max_rows: usize,
        #[serde(rename = "valueMode")]
        value_mode: ValueMode,
    },
    MarkdownNotes {
        id: String,
        #[serde(default)]
        title: Option<String>,
        markdown: String,
    },
    PageBreak {
        id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageOrientation {
    Portrait,
    Landscape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ReportFontFamily {
    #[default]
    Sans,
    Serif,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportDocumentSpec {
    pub orientation: PageOrientation,
    #[serde(default)]
    pub header_text: Option<String>,
    pub show_page_numbers: bool,
    pub heading_font: ReportFontFamily,
    pub body_font: ReportFontFamily,
    pub blocks: Vec<ReportBlock>,
}

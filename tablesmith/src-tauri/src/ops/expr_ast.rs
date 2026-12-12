use duckdb::Connection;
use duckdb::types::Value as DuckValue;

use crate::engine::query_builder::build_query_parts;
use crate::engine::schema::ResolvedSheet;
use crate::error::{AppError, AppResult};
use crate::types::{PreviewExpressionResult, ValueMode};

const MAX_AST_DEPTH: usize = 64;

/// Exact 27 whitelisted pure computation functions (SRS §5.5.2 & SDD §4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhitelistedFn {
    // Logical (6)
    If,
    And,
    Or,
    Not,
    Coalesce,
    IfBlank,
    // Math (6)
    Round,
    Abs,
    Floor,
    Ceil,
    Min,
    Max,
    // Text (9)
    Concat,
    Trim,
    Upper,
    Lower,
    Left,
    Right,
    Mid,
    Len,
    Replace,
    Contains,
    // Date (5)
    Year,
    Month,
    Day,
    FormatDate,
    DateDiff,
}

// Note: 6 + 6 + 10 + 5 = 27! (Text has 10: CONCAT, TRIM, UPPER, LOWER, LEFT, RIGHT, MID, LEN, REPLACE, CONTAINS)

impl WhitelistedFn {
    fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_uppercase().as_str() {
            "IF" => Some(Self::If),
            "AND" => Some(Self::And),
            "OR" => Some(Self::Or),
            "NOT" => Some(Self::Not),
            "COALESCE" => Some(Self::Coalesce),
            "IFBLANK" => Some(Self::IfBlank),
            "ROUND" => Some(Self::Round),
            "ABS" => Some(Self::Abs),
            "FLOOR" => Some(Self::Floor),
            "CEIL" => Some(Self::Ceil),
            "MIN" => Some(Self::Min),
            "MAX" => Some(Self::Max),
            "CONCAT" => Some(Self::Concat),
            "TRIM" => Some(Self::Trim),
            "UPPER" => Some(Self::Upper),
            "LOWER" => Some(Self::Lower),
            "LEFT" => Some(Self::Left),
            "RIGHT" => Some(Self::Right),
            "MID" => Some(Self::Mid),
            "LEN" => Some(Self::Len),
            "REPLACE" => Some(Self::Replace),
            "CONTAINS" => Some(Self::Contains),
            "YEAR" => Some(Self::Year),
            "MONTH" => Some(Self::Month),
            "DAY" => Some(Self::Day),
            "FORMAT_DATE" => Some(Self::FormatDate),
            "DATEDIFF" => Some(Self::DateDiff),
            _ => None,
        }
    }

    fn arity_range(self) -> (usize, usize) {
        match self {
            Self::If => (3, 3),
            Self::And | Self::Or => (2, 16),
            Self::Not => (1, 1),
            Self::Coalesce => (2, 16),
            Self::IfBlank => (2, 2),
            Self::Round => (1, 2),
            Self::Abs | Self::Floor | Self::Ceil => (1, 1),
            Self::Min | Self::Max => (2, 16),
            Self::Concat => (2, 16),
            Self::Trim | Self::Upper | Self::Lower | Self::Len => (1, 1),
            Self::Left | Self::Right => (2, 2),
            Self::Mid => (3, 3),
            Self::Replace => (3, 3),
            Self::Contains => (2, 2),
            Self::Year | Self::Month | Self::Day => (1, 1),
            Self::FormatDate => (2, 2),
            Self::DateDiff => (3, 3),
        }
    }
}

// ==================== Stage 1: Lexer ====================

#[derive(Debug, Clone, PartialEq)]
enum TokenKind {
    Number(f64),
    Str(String),
    Bool(bool),
    ColRef(String),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    LParen,
    RParen,
    Comma,
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    start: usize,
    end: usize,
}

fn expr_err(msg: impl Into<String>, start: usize, end: usize) -> AppError {
    AppError::expression_error(
        msg,
        Some(serde_json::json!({
            "start": start,
            "end": end,
        })),
    )
}

fn tokenize(input: &str) -> AppResult<Vec<Token>> {
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let mut i = 0usize;
    let mut tokens = Vec::new();

    while i < chars.len() {
        let (pos, ch) = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        // Column reference `[col name]` with `]]` escape
        if ch == '[' {
            i += 1;
            let mut col = String::new();
            let mut closed = false;
            while i < chars.len() {
                let (_, c) = chars[i];
                if c == ']' {
                    if i + 1 < chars.len() && chars[i + 1].1 == ']' {
                        col.push(']');
                        i += 2;
                        continue;
                    }
                    let end = chars[i].0 + 1;
                    i += 1;
                    closed = true;
                    tokens.push(Token {
                        kind: TokenKind::ColRef(col),
                        start: pos,
                        end,
                    });
                    break;
                }
                col.push(c);
                i += 1;
            }
            if !closed {
                return Err(expr_err("列引用缺少右方括号 `]`", pos, input.len()));
            }
            continue;
        }
        // String literal `"..."` or `'...'`
        if ch == '"' || ch == '\'' {
            let quote = ch;
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < chars.len() {
                let (_, c) = chars[i];
                if c == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1].1;
                    match next {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        '\\' => s.push('\\'),
                        '"' => s.push('"'),
                        '\'' => s.push('\''),
                        other => s.push(other),
                    }
                    i += 2;
                    continue;
                }
                if c == quote {
                    if i + 1 < chars.len() && chars[i + 1].1 == quote {
                        s.push(quote);
                        i += 2;
                        continue;
                    }
                    let end = chars[i].0 + 1;
                    i += 1;
                    closed = true;
                    tokens.push(Token {
                        kind: TokenKind::Str(s),
                        start: pos,
                        end,
                    });
                    break;
                }
                s.push(c);
                i += 1;
            }
            if !closed {
                return Err(expr_err("字符串常量未闭合", pos, input.len()));
            }
            continue;
        }
        // Numeric literal
        if ch.is_ascii_digit()
            || (ch == '.' && i + 1 < chars.len() && chars[i + 1].1.is_ascii_digit())
        {
            let start_i = i;
            let mut seen_dot = ch == '.';
            i += 1;
            while i < chars.len() {
                let c = chars[i].1;
                if c.is_ascii_digit() {
                    i += 1;
                } else if c == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            let end_pos = if i < chars.len() {
                chars[i].0
            } else {
                input.len()
            };
            let raw = &input[chars[start_i].0..end_pos];
            let num: f64 = raw
                .parse()
                .map_err(|_| expr_err(format!("非法数字字面量 `{raw}`"), pos, end_pos))?;
            tokens.push(Token {
                kind: TokenKind::Number(num),
                start: pos,
                end: end_pos,
            });
            continue;
        }
        // Identifier / Boolean keyword / Function name
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start_i = i;
            i += 1;
            while i < chars.len() && (chars[i].1.is_ascii_alphanumeric() || chars[i].1 == '_') {
                i += 1;
            }
            let end_pos = if i < chars.len() {
                chars[i].0
            } else {
                input.len()
            };
            let ident = &input[chars[start_i].0..end_pos];
            let kind = if ident.eq_ignore_ascii_case("TRUE") {
                TokenKind::Bool(true)
            } else if ident.eq_ignore_ascii_case("FALSE") {
                TokenKind::Bool(false)
            } else {
                TokenKind::Ident(ident.to_string())
            };
            tokens.push(Token {
                kind,
                start: pos,
                end: end_pos,
            });
            continue;
        }

        // Operators & punctuation
        let next_ch = chars.get(i + 1).map(|&(_, c)| c);
        let (kind, adv) = match (ch, next_ch) {
            ('=', Some('=')) => (TokenKind::Eq, 2),
            ('=', _) => (TokenKind::Eq, 1),
            ('!', Some('=')) => (TokenKind::Neq, 2),
            ('<', Some('>')) => (TokenKind::Neq, 2),
            ('<', Some('=')) => (TokenKind::Lte, 2),
            ('<', _) => (TokenKind::Lt, 1),
            ('>', Some('=')) => (TokenKind::Gte, 2),
            ('>', _) => (TokenKind::Gt, 1),
            ('+', _) => (TokenKind::Plus, 1),
            ('-', _) => (TokenKind::Minus, 1),
            ('*', _) => (TokenKind::Star, 1),
            ('/', _) => (TokenKind::Slash, 1),
            ('%', _) => (TokenKind::Percent, 1),
            ('&', _) => (TokenKind::Amp, 1),
            ('(', _) => (TokenKind::LParen, 1),
            (')', _) => (TokenKind::RParen, 1),
            (',', _) => (TokenKind::Comma, 1),
            _ => {
                return Err(expr_err(
                    format!("不支持的字符 `{ch}`（请使用 [列名] 引用列）"),
                    pos,
                    pos + ch.len_utf8(),
                ));
            }
        };
        i += adv;
        let end = if i < chars.len() {
            chars[i].0
        } else {
            input.len()
        };
        tokens.push(Token {
            kind,
            start: pos,
            end,
        });
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        start: input.len(),
        end: input.len(),
    });
    Ok(tokens)
}

// ==================== Stage 2: Recursive Descent Parser ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Concat,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
}

#[derive(Debug, Clone)]
enum Expr {
    Number(f64),
    Str(String),
    Bool(bool),
    ColRef {
        name: String,
        start: usize,
        end: usize,
    },
    UnaryNeg(Box<Expr>),
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        name: String,
        args: Vec<Expr>,
        start: usize,
        end: usize,
    },
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| &self.tokens[self.tokens.len() - 1])
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn parse_expr(&mut self, depth: usize) -> AppResult<Expr> {
        if depth > MAX_AST_DEPTH {
            let t = self.peek();
            return Err(expr_err(
                format!("表达式嵌套深度超过上限（{MAX_AST_DEPTH} 层）"),
                t.start,
                t.end,
            ));
        }
        self.parse_comparison(depth)
    }

    fn parse_comparison(&mut self, depth: usize) -> AppResult<Expr> {
        let mut left = self.parse_concat(depth)?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Eq => BinOp::Eq,
                TokenKind::Neq => BinOp::Neq,
                TokenKind::Lt => BinOp::Lt,
                TokenKind::Lte => BinOp::Lte,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::Gte => BinOp::Gte,
                _ => break,
            };
            self.advance();
            let right = self.parse_concat(depth + 1)?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_concat(&mut self, depth: usize) -> AppResult<Expr> {
        let mut left = self.parse_additive(depth)?;
        while self.peek().kind == TokenKind::Amp {
            self.advance();
            let right = self.parse_additive(depth + 1)?;
            left = Expr::Binary {
                op: BinOp::Concat,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_additive(&mut self, depth: usize) -> AppResult<Expr> {
        let mut left = self.parse_multiplicative(depth)?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_multiplicative(depth + 1)?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self, depth: usize) -> AppResult<Expr> {
        let mut left = self.parse_unary(depth)?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_unary(depth + 1)?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self, depth: usize) -> AppResult<Expr> {
        if depth > MAX_AST_DEPTH {
            let t = self.peek();
            return Err(expr_err(
                format!("表达式嵌套深度超过上限（{MAX_AST_DEPTH} 层）"),
                t.start,
                t.end,
            ));
        }
        match self.peek().kind {
            TokenKind::Minus => {
                self.advance();
                let inner = self.parse_unary(depth + 1)?;
                Ok(Expr::UnaryNeg(Box::new(inner)))
            }
            TokenKind::Plus => {
                self.advance();
                self.parse_unary(depth + 1)
            }
            _ => self.parse_primary(depth),
        }
    }

    fn parse_primary(&mut self, depth: usize) -> AppResult<Expr> {
        let tok = self.advance();
        match tok.kind {
            TokenKind::Number(n) => Ok(Expr::Number(n)),
            TokenKind::Str(s) => Ok(Expr::Str(s)),
            TokenKind::Bool(b) => Ok(Expr::Bool(b)),
            TokenKind::ColRef(name) => Ok(Expr::ColRef {
                name,
                start: tok.start,
                end: tok.end,
            }),
            TokenKind::Ident(name) => {
                if self.peek().kind != TokenKind::LParen {
                    return Err(expr_err(
                        format!("未知标识符 `{name}`（若要引用列请写作 `[{name}]`）"),
                        tok.start,
                        tok.end,
                    ));
                }
                self.advance(); // consume '('
                let mut args = Vec::new();
                if self.peek().kind != TokenKind::RParen {
                    loop {
                        args.push(self.parse_expr(depth + 1)?);
                        if self.peek().kind == TokenKind::Comma {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                }
                if self.peek().kind != TokenKind::RParen {
                    let p = self.peek();
                    return Err(expr_err(
                        format!("函数 `{name}` 缺少右括号 `)`"),
                        p.start,
                        p.end,
                    ));
                }
                let rp = self.advance();
                Ok(Expr::Call {
                    name,
                    args,
                    start: tok.start,
                    end: rp.end,
                })
            }
            TokenKind::LParen => {
                let inner = self.parse_expr(depth + 1)?;
                if self.peek().kind != TokenKind::RParen {
                    let p = self.peek();
                    return Err(expr_err("括号未闭合，缺少 `)`", p.start, p.end));
                }
                self.advance();
                Ok(inner)
            }
            _ => Err(expr_err(
                "表达式语法错误，期望数值、字符串、[列名] 或函数调用",
                tok.start,
                tok.end,
            )),
        }
    }
}

// ==================== Stage 3: Static Validator ====================

#[derive(Debug, Clone)]
enum ValidatedExpr {
    Number(f64),
    Str(String),
    Bool(bool),
    Col(usize),
    UnaryNeg(Box<ValidatedExpr>),
    Binary {
        op: BinOp,
        left: Box<ValidatedExpr>,
        right: Box<ValidatedExpr>,
    },
    Call {
        func: WhitelistedFn,
        args: Vec<ValidatedExpr>,
    },
}

fn validate_expr(
    expr: &Expr,
    headers: &[String],
    used_cols: &mut Vec<usize>,
) -> AppResult<ValidatedExpr> {
    match expr {
        Expr::Number(n) => Ok(ValidatedExpr::Number(*n)),
        Expr::Str(s) => Ok(ValidatedExpr::Str(s.clone())),
        Expr::Bool(b) => Ok(ValidatedExpr::Bool(*b)),
        Expr::ColRef { name, start, end } => {
            let idx = headers
                .iter()
                .position(|h| h == name)
                .ok_or_else(|| expr_err(format!("未找到名为「{name}」的列"), *start, *end))?;
            if !used_cols.contains(&idx) {
                used_cols.push(idx);
            }
            Ok(ValidatedExpr::Col(idx))
        }
        Expr::UnaryNeg(inner) => Ok(ValidatedExpr::UnaryNeg(Box::new(validate_expr(
            inner, headers, used_cols,
        )?))),
        Expr::Binary { op, left, right } => Ok(ValidatedExpr::Binary {
            op: *op,
            left: Box::new(validate_expr(left, headers, used_cols)?),
            right: Box::new(validate_expr(right, headers, used_cols)?),
        }),
        Expr::Call {
            name,
            args,
            start,
            end,
        } => {
            let Some(func) = WhitelistedFn::from_name(name) else {
                return Err(expr_err(
                    format!("不支持函数 `{name}`（仅允许 27 个白名单纯计算函数）"),
                    *start,
                    *end,
                ));
            };
            let (min_a, max_a) = func.arity_range();
            if args.len() < min_a || args.len() > max_a {
                return Err(expr_err(
                    format!(
                        "函数 `{}` 参数数量应为 {}~{} 个，当前为 {} 个",
                        name.to_ascii_uppercase(),
                        min_a,
                        max_a,
                        args.len()
                    ),
                    *start,
                    *end,
                ));
            }
            let mut vargs = Vec::with_capacity(args.len());
            for a in args {
                vargs.push(validate_expr(a, headers, used_cols)?);
            }
            Ok(ValidatedExpr::Call { func, args: vargs })
        }
    }
}

/// Validate expression syntax, columns, and whitelisted functions without compiling SQL.
/// Used by Recipe static preflight validation!
pub fn validate_expression_against_headers(
    expr_text: &str,
    headers: &[String],
) -> AppResult<Vec<usize>> {
    let trimmed = expr_text.trim();
    if trimmed.is_empty() {
        return Err(expr_err("表达式不能为空", 0, 0));
    }
    let tokens = tokenize(trimmed)?;
    let mut parser = Parser { tokens, pos: 0 };
    let ast = parser.parse_expr(0)?;
    if parser.peek().kind != TokenKind::Eof {
        let p = parser.peek();
        return Err(expr_err("表达式末尾存在多余符号", p.start, p.end));
    }
    let mut used = Vec::new();
    let _ = validate_expr(&ast, headers, &mut used)?;
    Ok(used)
}

// ==================== Stage 4: Parameterized Vectorized DuckDB SQL Codegen ====================

/// Compiled SQL expression bundle (zero user string literals embedded in SQL!).
/// `text_sql` evaluates to a VARCHAR cell text (including Excel error strings `#VALUE!`/`#DIV/0!`/`#NUM!`).
/// `num_sql` evaluates to `DOUBLE` (NULL if non-numeric or error).
/// `err_sql` evaluates to `VARCHAR` error tag (NULL if no error).
#[derive(Debug, Clone)]
struct ValBundle {
    text_sql: String,
    num_sql: String,
    bool_sql: String,
    err_sql: Option<String>,
    is_numeric: bool,
}

const EXPR_WS_CHARS: &str =
    "' ' || chr(9) || chr(10) || chr(13) || chr(160) || chr(12288) || chr(65279) || chr(8203)";

fn sql_expr_is_excel_error(expr: &str) -> String {
    format!(
        "(left({expr}, 1) = '#' AND {expr} IN ('#NULL!','#DIV/0!','#VALUE!','#REF!','#NAME?','#NUM!','#N/A','#GETTING_DATA','#SPILL!','#CALC!','#FIELD!','#CONNECT!','#BLOCKED!','#UNKNOWN!'))"
    )
}

fn sql_expr_format_num(v: &str) -> String {
    format!(
        "(CASE WHEN ({v}) IS NULL OR isnan({v}) OR isinf({v}) THEN NULL WHEN ({v}) = 0.0 THEN '0' WHEN ({v}) = trunc({v}) AND abs({v}) < 1e15 THEN CAST(CAST({v} AS BIGINT) AS VARCHAR) ELSE CAST({v} AS VARCHAR) END)"
    )
}

fn combine_errs(parts: &[Option<String>]) -> Option<String> {
    let mut non_empty: Vec<&str> = Vec::new();
    for p in parts.iter().flatten() {
        if !non_empty.contains(&p.as_str()) {
            non_empty.push(p.as_str());
        }
    }
    match non_empty.len() {
        0 => None,
        1 => Some(non_empty[0].to_string()),
        _ => Some(format!("COALESCE({})", non_empty.join(", "))),
    }
}

fn wrap_err_text(err: &Option<String>, val_sql: String) -> String {
    match err {
        Some(e) => format!("COALESCE({e}, {val_sql})"),
        None => val_sql,
    }
}

fn wrap_err_text_fallback(err: &Option<String>, val_sql: String, fallback: &str) -> String {
    match err {
        Some(e) => format!("COALESCE({e}, {val_sql}, {fallback})"),
        None => format!("COALESCE({val_sql}, {fallback})"),
    }
}

fn numeric_arg_sql(v: &ValBundle) -> String {
    if v.is_numeric {
        v.num_sql.clone()
    } else {
        format!(
            "(CASE WHEN ({}) = '' THEN 0.0 ELSE ({}) END)",
            v.text_sql, v.num_sql
        )
    }
}

fn err_or_null(err: &Option<String>) -> &str {
    err.as_deref().unwrap_or("CAST(NULL AS VARCHAR)")
}

pub struct CompiledExprSql {
    pub value_sql: String,
    pub used_cols: Vec<usize>,
    pub params: Vec<DuckValue>,
    /// When the top-level expression is purely numeric (e.g. `IF(..., ROUND(...), 0)`),
    /// provides `(num_sql, err_sql, params)` so `ComputeExpr` computes the `DOUBLE` value ONCE
    /// and formats `c_new` directly without `DOUBLE -> VARCHAR -> TRY_CAST` round-tripping.
    pub numeric_direct: Option<(String, String, Vec<DuckValue>)>,
}

struct SqlGen<'a> {
    col_raw: &'a dyn Fn(usize) -> String,
    col_num: &'a dyn Fn(usize) -> String,
    literals: Vec<String>,
}

impl<'a> SqlGen<'a> {
    fn push_str(&mut self, s: &str) -> String {
        let idx = self.literals.len();
        self.literals.push(s.to_string());
        format!("__TS_EXPR_PARAM_{idx}__")
    }

    fn emit(&mut self, node: &ValidatedExpr) -> ValBundle {
        match node {
            ValidatedExpr::Number(n) => {
                let txt = crate::ops::numeric_date::format_f64_raw(*n);
                let p_txt = self.push_str(&txt);
                let num_lit = if n.is_finite() {
                    format!("CAST({n:?} AS DOUBLE)")
                } else {
                    "CAST(NULL AS DOUBLE)".to_string()
                };
                let b_lit = if *n != 0.0 { "TRUE" } else { "FALSE" };
                ValBundle {
                    text_sql: format!("CAST({p_txt} AS VARCHAR)"),
                    num_sql: num_lit,
                    bool_sql: b_lit.to_string(),
                    err_sql: None,
                    is_numeric: true,
                }
            }
            ValidatedExpr::Str(s) => {
                let p_txt = self.push_str(s);
                let num_sql = if let Some(n) = crate::ops::numeric_date::parse_numeric_cell(s) {
                    format!("CAST({n:?} AS DOUBLE)")
                } else {
                    "CAST(NULL AS DOUBLE)".to_string()
                };
                let bool_sql = if s.eq_ignore_ascii_case("TRUE") {
                    "TRUE"
                } else if s.eq_ignore_ascii_case("FALSE") || s.is_empty() {
                    "FALSE"
                } else {
                    "TRUE"
                };
                ValBundle {
                    text_sql: format!("CAST({p_txt} AS VARCHAR)"),
                    num_sql,
                    bool_sql: bool_sql.to_string(),
                    err_sql: None,
                    is_numeric: false,
                }
            }
            ValidatedExpr::Bool(b) => {
                let s = if *b { "TRUE" } else { "FALSE" };
                let p_txt = self.push_str(s);
                ValBundle {
                    text_sql: format!("CAST({p_txt} AS VARCHAR)"),
                    num_sql: if *b {
                        "CAST(1.0 AS DOUBLE)".to_string()
                    } else {
                        "CAST(0.0 AS DOUBLE)".to_string()
                    },
                    bool_sql: if *b { "TRUE" } else { "FALSE" }.to_string(),
                    err_sql: None,
                    is_numeric: true,
                }
            }
            ValidatedExpr::Col(idx) => {
                let raw = (self.col_raw)(*idx);
                let num = (self.col_num)(*idx);
                let err = format!(
                    "CASE WHEN {} THEN {raw} ELSE NULL END",
                    sql_expr_is_excel_error(&raw)
                );
                let bool_sql = format!(
                    "(CASE WHEN upper({raw}) = 'TRUE' THEN TRUE WHEN upper({raw}) = 'FALSE' OR {raw} = '' THEN FALSE WHEN {num} IS NOT NULL THEN ({num} <> 0.0) ELSE TRUE END)"
                );
                ValBundle {
                    text_sql: raw,
                    num_sql: num,
                    bool_sql,
                    err_sql: Some(err),
                    is_numeric: false,
                }
            }
            ValidatedExpr::UnaryNeg(inner) => {
                let a = self.emit(inner);
                let num_eff = numeric_arg_sql(&a);
                let val_err = format!("CASE WHEN ({num_eff}) IS NULL THEN '#VALUE!' ELSE NULL END");
                let err_sql = combine_errs(&[a.err_sql, Some(val_err)]);
                let res_num = format!("(-({num_eff}))");
                let text_sql =
                    wrap_err_text_fallback(&err_sql, sql_expr_format_num(&res_num), "''");
                ValBundle {
                    text_sql,
                    num_sql: res_num.clone(),
                    bool_sql: format!("COALESCE(({res_num}) <> 0.0, FALSE)"),
                    err_sql,
                    is_numeric: true,
                }
            }
            ValidatedExpr::Binary { op, left, right } => self.emit_binary(*op, left, right),
            ValidatedExpr::Call { func, args } => self.emit_call(*func, args),
        }
    }

    fn emit_binary(&mut self, op: BinOp, left: &ValidatedExpr, right: &ValidatedExpr) -> ValBundle {
        let l = self.emit(left);
        let r = self.emit(right);

        match op {
            BinOp::Concat => {
                let err_sql = combine_errs(&[l.err_sql, r.err_sql]);
                let text_sql = wrap_err_text(
                    &err_sql,
                    format!(
                        "concat(COALESCE({}, ''), COALESCE({}, ''))",
                        l.text_sql, r.text_sql
                    ),
                );
                ValBundle {
                    num_sql: format!("ts_parse_num({text_sql})"),
                    bool_sql: format!("({text_sql} <> '')"),
                    text_sql,
                    err_sql,
                    is_numeric: false,
                }
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                let ln = numeric_arg_sql(&l);
                let rn = numeric_arg_sql(&r);
                let div_zero = matches!(op, BinOp::Div | BinOp::Mod);
                let op_err = if div_zero {
                    format!(
                        "CASE WHEN ({ln}) IS NULL OR ({rn}) IS NULL THEN '#VALUE!' WHEN ({rn}) = 0.0 THEN '#DIV/0!' ELSE NULL END"
                    )
                } else {
                    format!(
                        "CASE WHEN ({ln}) IS NULL OR ({rn}) IS NULL THEN '#VALUE!' ELSE NULL END"
                    )
                };
                let err_sql = combine_errs(&[l.err_sql, r.err_sql, Some(op_err)]);
                let res_num = match op {
                    BinOp::Add => format!("(({ln}) + ({rn}))"),
                    BinOp::Sub => format!("(({ln}) - ({rn}))"),
                    BinOp::Mul => format!("(({ln}) * ({rn}))"),
                    BinOp::Div => format!("(({ln}) / NULLIF(({rn}), 0.0))"),
                    BinOp::Mod => format!("fmod(({ln}), NULLIF(({rn}), 0.0))"),
                    _ => unreachable!(),
                };
                let text_sql =
                    wrap_err_text_fallback(&err_sql, sql_expr_format_num(&res_num), "'#NUM!'");
                ValBundle {
                    text_sql,
                    num_sql: res_num.clone(),
                    bool_sql: format!("COALESCE(({res_num}) <> 0.0, FALSE)"),
                    err_sql,
                    is_numeric: true,
                }
            }
            BinOp::Eq | BinOp::Neq | BinOp::Lt | BinOp::Lte | BinOp::Gt | BinOp::Gte => {
                let err_sql = combine_errs(&[l.err_sql, r.err_sql]);
                let sql_op = match op {
                    BinOp::Eq => "=",
                    BinOp::Neq => "<>",
                    BinOp::Lt => "<",
                    BinOp::Lte => "<=",
                    BinOp::Gt => ">",
                    BinOp::Gte => ">=",
                    _ => unreachable!(),
                };
                let cmp = if l.is_numeric && r.is_numeric {
                    format!("(({}) {sql_op} ({}))", l.num_sql, r.num_sql)
                } else {
                    format!(
                        "(CASE WHEN ({}) IS NOT NULL AND ({}) IS NOT NULL THEN (({}) {sql_op} ({})) ELSE (lower(COALESCE({}, '')) {sql_op} lower(COALESCE({}, ''))) END)",
                        l.num_sql, r.num_sql, l.num_sql, r.num_sql, l.text_sql, r.text_sql
                    )
                };
                let text_sql = wrap_err_text(
                    &err_sql,
                    format!("CASE WHEN {cmp} THEN 'TRUE' ELSE 'FALSE' END"),
                );
                let num_sql = format!("(CASE WHEN {cmp} THEN 1.0 ELSE 0.0 END)");
                let bool_sql = match &err_sql {
                    Some(e) => format!(
                        "(CASE WHEN ({e}) IS NOT NULL THEN FALSE ELSE COALESCE({cmp}, FALSE) END)"
                    ),
                    None => format!("COALESCE({cmp}, FALSE)"),
                };
                ValBundle {
                    text_sql,
                    num_sql,
                    bool_sql,
                    err_sql,
                    is_numeric: true,
                }
            }
        }
    }

    fn emit_call(&mut self, func: WhitelistedFn, args: &[ValidatedExpr]) -> ValBundle {
        match func {
            // Lazy IF: only evaluate error of chosen branch!
            WhitelistedFn::If => {
                let cond = self.emit(&args[0]);
                let t_br = self.emit(&args[1]);
                let f_br = self.emit(&args[2]);
                let branch_err = if t_br.err_sql.is_none() && f_br.err_sql.is_none() {
                    None
                } else {
                    Some(format!(
                        "CASE WHEN {} THEN {} ELSE {} END",
                        cond.bool_sql,
                        err_or_null(&t_br.err_sql),
                        err_or_null(&f_br.err_sql)
                    ))
                };
                let err_sql = combine_errs(&[cond.err_sql.clone(), branch_err]);
                let text_sql = wrap_err_text(
                    &cond.err_sql,
                    format!(
                        "CASE WHEN {} THEN {} ELSE {} END",
                        cond.bool_sql, t_br.text_sql, f_br.text_sql
                    ),
                );
                let num_sql = match &cond.err_sql {
                    Some(ce) => format!(
                        "(CASE WHEN ({ce}) IS NOT NULL THEN NULL WHEN {} THEN {} ELSE {} END)",
                        cond.bool_sql, t_br.num_sql, f_br.num_sql
                    ),
                    None => format!(
                        "(CASE WHEN {} THEN {} ELSE {} END)",
                        cond.bool_sql, t_br.num_sql, f_br.num_sql
                    ),
                };
                let bool_sql = match &cond.err_sql {
                    Some(ce) => format!(
                        "(CASE WHEN ({ce}) IS NOT NULL THEN FALSE WHEN {} THEN {} ELSE {} END)",
                        cond.bool_sql, t_br.bool_sql, f_br.bool_sql
                    ),
                    None => format!(
                        "(CASE WHEN {} THEN {} ELSE {} END)",
                        cond.bool_sql, t_br.bool_sql, f_br.bool_sql
                    ),
                };
                ValBundle {
                    text_sql,
                    num_sql,
                    bool_sql,
                    err_sql,
                    is_numeric: t_br.is_numeric && f_br.is_numeric,
                }
            }
            WhitelistedFn::And | WhitelistedFn::Or => {
                let parts: Vec<ValBundle> = args.iter().map(|a| self.emit(a)).collect();
                let errs: Vec<Option<String>> = parts.iter().map(|p| p.err_sql.clone()).collect();
                let bools: Vec<String> =
                    parts.iter().map(|p| format!("({})", p.bool_sql)).collect();
                let err_sql = combine_errs(&errs);
                let joiner = if func == WhitelistedFn::And {
                    " AND "
                } else {
                    " OR "
                };
                let cond = format!("({})", bools.join(joiner));
                let text_sql = wrap_err_text(
                    &err_sql,
                    format!("CASE WHEN {cond} THEN 'TRUE' ELSE 'FALSE' END"),
                );
                ValBundle {
                    text_sql,
                    num_sql: format!("(CASE WHEN {cond} THEN 1.0 ELSE 0.0 END)"),
                    bool_sql: match &err_sql {
                        Some(e) => {
                            format!("(CASE WHEN ({e}) IS NOT NULL THEN FALSE ELSE {cond} END)")
                        }
                        None => cond,
                    },
                    err_sql,
                    is_numeric: true,
                }
            }
            WhitelistedFn::Not => {
                let a = self.emit(&args[0]);
                let cond = format!("(NOT ({}))", a.bool_sql);
                let text_sql = wrap_err_text(
                    &a.err_sql,
                    format!("CASE WHEN {cond} THEN 'TRUE' ELSE 'FALSE' END"),
                );
                ValBundle {
                    text_sql,
                    num_sql: format!("(CASE WHEN {cond} THEN 1.0 ELSE 0.0 END)"),
                    bool_sql: match &a.err_sql {
                        Some(e) => {
                            format!("(CASE WHEN ({e}) IS NOT NULL THEN FALSE ELSE {cond} END)")
                        }
                        None => cond,
                    },
                    err_sql: a.err_sql,
                    is_numeric: true,
                }
            }
            WhitelistedFn::Coalesce | WhitelistedFn::IfBlank => {
                let parts: Vec<ValBundle> = args.iter().map(|a| self.emit(a)).collect();
                let mut text_items: Vec<String> = parts
                    .iter()
                    .map(|p| format!("NULLIF(COALESCE({}, ''), '')", p.text_sql))
                    .collect();
                text_items.push("''".to_string());
                let text_sql = format!("COALESCE({})", text_items.join(", "));
                ValBundle {
                    num_sql: format!("ts_parse_num({text_sql})"),
                    bool_sql: format!("({text_sql} <> '')"),
                    err_sql: Some(format!(
                        "CASE WHEN {} THEN {text_sql} ELSE NULL END",
                        sql_expr_is_excel_error(&text_sql)
                    )),
                    text_sql,
                    is_numeric: false,
                }
            }
            WhitelistedFn::Round => {
                let x = self.emit(&args[0]);
                let d_sql = if args.len() == 2 {
                    let d = self.emit(&args[1]);
                    format!("CAST(COALESCE(({}), 0.0) AS INTEGER)", d.num_sql)
                } else {
                    "0".to_string()
                };
                let xn = numeric_arg_sql(&x);
                let val_err = format!("CASE WHEN ({xn}) IS NULL THEN '#VALUE!' ELSE NULL END");
                let err_sql = combine_errs(&[x.err_sql, Some(val_err)]);
                // Excel symmetric half-away-from-zero ROUND (SDD §4.3)
                let rounded = format!(
                    "(CASE WHEN ({xn}) >= 0.0 THEN floor(({xn}) * pow(10.0, {d_sql}) + 0.5) / pow(10.0, {d_sql}) ELSE ceil(({xn}) * pow(10.0, {d_sql}) - 0.5) / pow(10.0, {d_sql}) END)"
                );
                let text_sql =
                    wrap_err_text_fallback(&err_sql, sql_expr_format_num(&rounded), "'#NUM!'");
                ValBundle {
                    text_sql,
                    num_sql: rounded.clone(),
                    bool_sql: format!("COALESCE(({rounded}) <> 0.0, FALSE)"),
                    err_sql,
                    is_numeric: true,
                }
            }
            WhitelistedFn::Abs | WhitelistedFn::Floor | WhitelistedFn::Ceil => {
                let x = self.emit(&args[0]);
                let xn = numeric_arg_sql(&x);
                let val_err = format!("CASE WHEN ({xn}) IS NULL THEN '#VALUE!' ELSE NULL END");
                let err_sql = combine_errs(&[x.err_sql, Some(val_err)]);
                let res_num = match func {
                    WhitelistedFn::Abs => format!("abs({xn})"),
                    WhitelistedFn::Floor => format!("floor({xn})"),
                    WhitelistedFn::Ceil => format!("ceil({xn})"),
                    _ => unreachable!(),
                };
                let text_sql =
                    wrap_err_text_fallback(&err_sql, sql_expr_format_num(&res_num), "''");
                ValBundle {
                    text_sql,
                    num_sql: res_num.clone(),
                    bool_sql: format!("COALESCE(({res_num}) <> 0.0, FALSE)"),
                    err_sql,
                    is_numeric: true,
                }
            }
            WhitelistedFn::Min | WhitelistedFn::Max => {
                let parts: Vec<ValBundle> = args.iter().map(|a| self.emit(a)).collect();
                let mut errs: Vec<Option<String>> =
                    parts.iter().map(|p| p.err_sql.clone()).collect();
                for p in &parts {
                    if !p.is_numeric {
                        errs.push(Some(format!(
                            "CASE WHEN COALESCE({}, '') <> '' AND ({}) IS NULL THEN '#VALUE!' ELSE NULL END",
                            p.text_sql, p.num_sql
                        )));
                    }
                }
                let nums: Vec<String> = parts.iter().map(|p| p.num_sql.clone()).collect();
                let err_sql = combine_errs(&errs);
                let duck_fn = if func == WhitelistedFn::Min {
                    "least"
                } else {
                    "greatest"
                };
                let res_num = format!("COALESCE({duck_fn}({}), 0.0)", nums.join(", "));
                let text_sql =
                    wrap_err_text_fallback(&err_sql, sql_expr_format_num(&res_num), "'0'");
                ValBundle {
                    text_sql,
                    num_sql: res_num.clone(),
                    bool_sql: format!("COALESCE(({res_num}) <> 0.0, FALSE)"),
                    err_sql,
                    is_numeric: true,
                }
            }
            WhitelistedFn::Concat => {
                let parts: Vec<ValBundle> = args.iter().map(|a| self.emit(a)).collect();
                let errs: Vec<Option<String>> = parts.iter().map(|p| p.err_sql.clone()).collect();
                let txts: Vec<String> = parts
                    .iter()
                    .map(|p| format!("COALESCE({}, '')", p.text_sql))
                    .collect();
                let err_sql = combine_errs(&errs);
                let text_sql = wrap_err_text(&err_sql, format!("concat({})", txts.join(", ")));
                ValBundle {
                    num_sql: format!("ts_parse_num({text_sql})"),
                    bool_sql: format!("({text_sql} <> '')"),
                    text_sql,
                    err_sql,
                    is_numeric: false,
                }
            }
            WhitelistedFn::Trim | WhitelistedFn::Upper | WhitelistedFn::Lower => {
                let a = self.emit(&args[0]);
                let expr = match func {
                    WhitelistedFn::Trim => {
                        format!("trim(COALESCE({}, ''), {EXPR_WS_CHARS})", a.text_sql)
                    }
                    WhitelistedFn::Upper => format!("upper(COALESCE({}, ''))", a.text_sql),
                    WhitelistedFn::Lower => format!("lower(COALESCE({}, ''))", a.text_sql),
                    _ => unreachable!(),
                };
                let text_sql = wrap_err_text(&a.err_sql, expr);
                ValBundle {
                    num_sql: format!("ts_parse_num({text_sql})"),
                    bool_sql: format!("({text_sql} <> '')"),
                    text_sql,
                    err_sql: a.err_sql,
                    is_numeric: false,
                }
            }
            WhitelistedFn::Len => {
                let a = self.emit(&args[0]);
                let res_num = format!("CAST(length(COALESCE({}, '')) AS DOUBLE)", a.text_sql);
                let text_sql =
                    wrap_err_text_fallback(&a.err_sql, sql_expr_format_num(&res_num), "'0'");
                ValBundle {
                    text_sql,
                    num_sql: res_num.clone(),
                    bool_sql: format!("COALESCE(({res_num}) <> 0.0, FALSE)"),
                    err_sql: a.err_sql,
                    is_numeric: true,
                }
            }
            WhitelistedFn::Left | WhitelistedFn::Right => {
                let s = self.emit(&args[0]);
                let n = self.emit(&args[1]);
                let arg_err = format!(
                    "CASE WHEN ({}) IS NULL OR ({}) < 0.0 THEN '#VALUE!' ELSE NULL END",
                    n.num_sql, n.num_sql
                );
                let err_sql = combine_errs(&[s.err_sql, n.err_sql, Some(arg_err)]);
                let fn_name = if func == WhitelistedFn::Left {
                    "left"
                } else {
                    "right"
                };
                let text_sql = wrap_err_text(
                    &err_sql,
                    format!(
                        "{fn_name}(COALESCE({}, ''), CAST(GREATEST(0, floor(COALESCE({}, 0.0))) AS BIGINT))",
                        s.text_sql, n.num_sql
                    ),
                );
                ValBundle {
                    num_sql: format!("ts_parse_num({text_sql})"),
                    bool_sql: format!("({text_sql} <> '')"),
                    text_sql,
                    err_sql,
                    is_numeric: false,
                }
            }
            WhitelistedFn::Mid => {
                let s = self.emit(&args[0]);
                let start = self.emit(&args[1]);
                let cnt = self.emit(&args[2]);
                let arg_err = format!(
                    "CASE WHEN ({}) IS NULL OR ({}) IS NULL OR ({}) < 1.0 OR ({}) < 0.0 THEN '#VALUE!' ELSE NULL END",
                    start.num_sql, cnt.num_sql, start.num_sql, cnt.num_sql
                );
                let err_sql = combine_errs(&[s.err_sql, start.err_sql, cnt.err_sql, Some(arg_err)]);
                let text_sql = wrap_err_text(
                    &err_sql,
                    format!(
                        "substring(COALESCE({}, ''), CAST(GREATEST(1, floor(COALESCE({}, 1.0))) AS BIGINT), CAST(GREATEST(0, floor(COALESCE({}, 0.0))) AS BIGINT))",
                        s.text_sql, start.num_sql, cnt.num_sql
                    ),
                );
                ValBundle {
                    num_sql: format!("ts_parse_num({text_sql})"),
                    bool_sql: format!("({text_sql} <> '')"),
                    text_sql,
                    err_sql,
                    is_numeric: false,
                }
            }
            WhitelistedFn::Replace => {
                let s = self.emit(&args[0]);
                let old = self.emit(&args[1]);
                let new = self.emit(&args[2]);
                let err_sql = combine_errs(&[s.err_sql, old.err_sql, new.err_sql]);
                let text_sql = wrap_err_text(
                    &err_sql,
                    format!(
                        "replace(COALESCE({}, ''), COALESCE({}, ''), COALESCE({}, ''))",
                        s.text_sql, old.text_sql, new.text_sql
                    ),
                );
                ValBundle {
                    num_sql: format!("ts_parse_num({text_sql})"),
                    bool_sql: format!("({text_sql} <> '')"),
                    text_sql,
                    err_sql,
                    is_numeric: false,
                }
            }
            WhitelistedFn::Contains => {
                let s = self.emit(&args[0]);
                let sub = self.emit(&args[1]);
                let err_sql = combine_errs(&[s.err_sql, sub.err_sql]);
                let cond = format!(
                    "contains(lower(COALESCE({}, '')), lower(COALESCE({}, '')))",
                    s.text_sql, sub.text_sql
                );
                let text_sql = wrap_err_text(
                    &err_sql,
                    format!("CASE WHEN {cond} THEN 'TRUE' ELSE 'FALSE' END"),
                );
                ValBundle {
                    text_sql,
                    num_sql: format!("(CASE WHEN {cond} THEN 1.0 ELSE 0.0 END)"),
                    bool_sql: match &err_sql {
                        Some(e) => {
                            format!("(CASE WHEN ({e}) IS NOT NULL THEN FALSE ELSE {cond} END)")
                        }
                        None => cond,
                    },
                    err_sql,
                    is_numeric: true,
                }
            }
            WhitelistedFn::Year | WhitelistedFn::Month | WhitelistedFn::Day => {
                let d = self.emit(&args[0]);
                let pat = match func {
                    WhitelistedFn::Year => "YYYY",
                    WhitelistedFn::Month => "MM",
                    WhitelistedFn::Day => "DD",
                    _ => unreachable!(),
                };
                let p_pat = self.push_str(pat);
                let extracted = format!(
                    "ts_format_date(COALESCE({}, ''), CAST({p_pat} AS VARCHAR))",
                    d.text_sql
                );
                let d_err = format!(
                    "CASE WHEN COALESCE({}, '') = '' THEN NULL WHEN ({extracted}) IS NULL THEN '#VALUE!' ELSE NULL END",
                    d.text_sql
                );
                let err_sql = combine_errs(&[d.err_sql, Some(d_err)]);
                let res_num = format!(
                    "(CASE WHEN ({extracted}) IS NULL THEN NULL ELSE CAST({extracted} AS DOUBLE) END)"
                );
                let text_sql =
                    wrap_err_text_fallback(&err_sql, sql_expr_format_num(&res_num), "''");
                ValBundle {
                    text_sql,
                    num_sql: res_num.clone(),
                    bool_sql: format!("COALESCE(({res_num}) <> 0.0, FALSE)"),
                    err_sql,
                    is_numeric: true,
                }
            }
            WhitelistedFn::FormatDate => {
                let d = self.emit(&args[0]);
                let fmt = self.emit(&args[1]);
                let formatted = format!(
                    "ts_format_date(COALESCE({}, ''), COALESCE({}, ''))",
                    d.text_sql, fmt.text_sql
                );
                let d_err = format!(
                    "CASE WHEN COALESCE({}, '') = '' THEN NULL WHEN ({formatted}) IS NULL THEN '#VALUE!' ELSE NULL END",
                    d.text_sql
                );
                let err_sql = combine_errs(&[d.err_sql, fmt.err_sql, Some(d_err)]);
                let text_sql = wrap_err_text_fallback(&err_sql, formatted, "''");
                ValBundle {
                    num_sql: format!("ts_parse_num({text_sql})"),
                    bool_sql: format!("({text_sql} <> '')"),
                    text_sql,
                    err_sql,
                    is_numeric: false,
                }
            }
            WhitelistedFn::DateDiff => {
                let d1 = self.emit(&args[0]);
                let d2 = self.emit(&args[1]);
                let unit = self.emit(&args[2]);
                let diff = format!(
                    "ts_datediff(COALESCE({}, ''), COALESCE({}, ''), COALESCE({}, ''))",
                    d1.text_sql, d2.text_sql, unit.text_sql
                );
                let d_err = format!(
                    "CASE WHEN COALESCE({}, '') = '' OR COALESCE({}, '') = '' THEN NULL WHEN ({diff}) IS NULL THEN '#VALUE!' ELSE NULL END",
                    d1.text_sql, d2.text_sql
                );
                let err_sql = combine_errs(&[d1.err_sql, d2.err_sql, unit.err_sql, Some(d_err)]);
                let res_num = format!(
                    "(CASE WHEN ({diff}) IS NULL THEN NULL ELSE CAST({diff} AS DOUBLE) END)"
                );
                let text_sql =
                    wrap_err_text_fallback(&err_sql, sql_expr_format_num(&res_num), "''");
                ValBundle {
                    text_sql,
                    num_sql: res_num.clone(),
                    bool_sql: format!("COALESCE(({res_num}) <> 0.0, FALSE)"),
                    err_sql,
                    is_numeric: true,
                }
            }
        }
    }
}

pub fn compile_expression_to_sql(
    expr_text: &str,
    headers: &[String],
    col_raw: &dyn Fn(usize) -> String,
    col_num: &dyn Fn(usize) -> String,
) -> AppResult<CompiledExprSql> {
    let trimmed = expr_text.trim();
    if trimmed.is_empty() {
        return Err(expr_err("表达式不能为空", 0, 0));
    }
    let tokens = tokenize(trimmed)?;
    let mut parser = Parser { tokens, pos: 0 };
    let ast = parser.parse_expr(0)?;
    if parser.peek().kind != TokenKind::Eof {
        let p = parser.peek();
        return Err(expr_err("表达式末尾存在多余符号", p.start, p.end));
    }
    let mut used_cols = Vec::new();
    let validated = validate_expr(&ast, headers, &mut used_cols)?;
    let mut sql_gen = SqlGen {
        col_raw,
        col_num,
        literals: Vec::new(),
    };
    let bundle = sql_gen.emit(&validated);
    let raw_sql = format!("COALESCE({}, '')", bundle.text_sql);
    let (value_sql, params) = finalize_expr_placeholders(&raw_sql, &sql_gen.literals);

    let numeric_direct = if bundle.is_numeric && !matches!(validated, ValidatedExpr::Bool(_)) {
        let pair_template = format!(
            "{}__TS_SPLIT_NUM_ERR__{}",
            bundle.num_sql,
            err_or_null(&bundle.err_sql)
        );
        let (resolved_pair, pair_params) =
            finalize_expr_placeholders(&pair_template, &sql_gen.literals);
        resolved_pair
            .split_once("__TS_SPLIT_NUM_ERR__")
            .map(|(ns, es)| (ns.to_string(), es.to_string(), pair_params))
    } else {
        None
    };

    Ok(CompiledExprSql {
        value_sql,
        used_cols,
        params,
        numeric_direct,
    })
}

/// Resolve every `__TS_EXPR_PARAM_<idx>__` token in exact left-to-right SQL order into `?`
/// and collect the matching `DuckValue::Text` bindings. Guarantees zero parameter-count drift
/// regardless of how many times a sub-expression is referenced or pruned in SQL codegen.
fn finalize_expr_placeholders(sql: &str, literals: &[String]) -> (String, Vec<DuckValue>) {
    const PREFIX: &str = "__TS_EXPR_PARAM_";
    const SUFFIX: &str = "__";
    let mut out = String::with_capacity(sql.len());
    let mut params = Vec::new();
    let mut rest = sql;

    while let Some(pos) = rest.find(PREFIX) {
        out.push_str(&rest[..pos]);
        let after_prefix = &rest[pos + PREFIX.len()..];
        if let Some(end_rel) = after_prefix.find(SUFFIX)
            && let Ok(idx) = after_prefix[..end_rel].parse::<usize>()
            && let Some(lit) = literals.get(idx)
        {
            out.push('?');
            params.push(DuckValue::Text(lit.clone()));
            rest = &after_prefix[end_rel + SUFFIX.len()..];
            continue;
        }
        out.push_str(PREFIX);
        rest = after_prefix;
    }
    out.push_str(rest);
    (out, params)
}

pub fn preview_expression_rows(
    conn: &Connection,
    sheet: &ResolvedSheet,
    expr_text: &str,
    sample_size: usize,
) -> PreviewExpressionResult {
    let limit = sample_size.clamp(1, 20);
    let used_cols = match validate_expression_against_headers(expr_text, &sheet.headers) {
        Ok(cols) => cols,
        Err(err) => {
            return PreviewExpressionResult {
                ok: false,
                samples: None,
                error: Some(err.to_payload()),
            };
        }
    };

    let parts = match build_query_parts(sheet, &[], &[], ValueMode::Raw, &used_cols, &[]) {
        Ok(p) => p,
        Err(err) => {
            return PreviewExpressionResult {
                ok: false,
                samples: None,
                error: Some(err.to_payload()),
            };
        }
    };

    let compiled = match compile_expression_to_sql(
        expr_text,
        &sheet.headers,
        &|idx| parts.eff_raw(sheet, idx),
        &|idx| parts.eff_num(sheet, idx),
    ) {
        Ok(c) => c,
        Err(err) => {
            return PreviewExpressionResult {
                ok: false,
                samples: None,
                error: Some(err.to_payload()),
            };
        }
    };

    let sql = format!(
        "{}SELECT {} {} {} ORDER BY s.__row_id ASC LIMIT ?",
        parts.cte, compiled.value_sql, parts.from_joins, parts.where_clause
    );
    let mut all_params = compiled.params;
    all_params.extend(parts.params);
    all_params.push(DuckValue::BigInt(limit as i64));

    let eval_res: AppResult<Vec<String>> = (|| {
        let mut stmt = conn.prepare(&sql)?;
        let iter = stmt.query_map(duckdb::params_from_iter(all_params.iter()), |r| {
            let v: Option<String> = r.get(0)?;
            Ok(v.unwrap_or_default())
        })?;
        let mut samples = Vec::new();
        for item in iter {
            samples.push(item?);
        }
        Ok(samples)
    })();

    match eval_res {
        Ok(samples) => PreviewExpressionResult {
            ok: true,
            samples: Some(samples),
            error: None,
        },
        Err(err) => PreviewExpressionResult {
            ok: false,
            samples: None,
            error: Some(err.to_payload()),
        },
    }
}

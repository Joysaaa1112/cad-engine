use std::collections::{BTreeMap, HashMap};
use std::f64::consts::PI;

use cad_types::DocError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const MAX_EXPR_DEPTH: usize = 256;

/// Canonical engineering unit associated with a parametric [`ParamDef`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum ParamUnit {
    #[default]
    Millimeter,
    Degree,
    Unitless,
}

/// Named parametric expression and its associated engineering unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ParamDef {
    pub expression: String,
    pub unit: ParamUnit,
}

/// Ordered parameter dictionary resolved via topological DAG evaluation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ParamTable {
    pub params: BTreeMap<String, ParamDef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisitState {
    Visiting,
    Visited,
}

impl ParamTable {
    /// Evaluates all parameters in topological dependency order, failing loud on cycles or invalid expressions.
    pub fn evaluate_all(&self) -> Result<HashMap<String, f64>, DocError> {
        let mut states: HashMap<&str, VisitState> = HashMap::with_capacity(self.params.len());
        let mut stack: Vec<&str> = Vec::new();
        let mut env: HashMap<String, f64> = HashMap::with_capacity(self.params.len());

        for name in self.params.keys() {
            if name == "pi" {
                return Err(DocError::InvalidExpression(
                    "cannot redefine built-in constant 'pi'".to_string(),
                ));
            }
            eval_param_dfs(name, self, &mut states, &mut stack, &mut env)?;
        }

        Ok(env)
    }
}

fn eval_param_dfs<'a>(
    name: &'a str,
    table: &'a ParamTable,
    states: &mut HashMap<&'a str, VisitState>,
    stack: &mut Vec<&'a str>,
    env: &mut HashMap<String, f64>,
) -> Result<(), DocError> {
    match states.get(name).copied() {
        Some(VisitState::Visited) => return Ok(()),
        Some(VisitState::Visiting) => {
            let start = stack.iter().position(|&n| n == name).unwrap_or(0);
            let mut cycle: Vec<&str> = stack[start..].to_vec();
            cycle.push(name);
            return Err(DocError::CyclicDependency(format!(
                "parameter cycle detected: {}",
                cycle.join(" -> ")
            )));
        }
        None => {}
    }

    let Some(def) = table.params.get(name) else {
        return Ok(());
    };

    states.insert(name, VisitState::Visiting);
    stack.push(name);

    let tokens = tokenize(&def.expression)
        .map_err(|msg| DocError::InvalidExpression(format!("parameter '{name}': {msg}")))?;

    for idx in 0..tokens.len() {
        if let Token::Ident(ref ident) = tokens[idx] {
            let is_call = matches!(tokens.get(idx + 1), Some(Token::LParen));
            if !is_call && ident != "pi" {
                if let Some((dep_name, _)) = table.params.get_key_value(ident.as_str()) {
                    eval_param_dfs(dep_name.as_str(), table, states, stack, env)?;
                }
            }
        }
    }

    let val = evaluate_tokens(&tokens, env)
        .map_err(|msg| DocError::InvalidExpression(format!("parameter '{name}': {msg}")))?;

    env.insert(name.to_string(), val);
    stack.pop();
    states.insert(name, VisitState::Visited);
    Ok(())
}

/// Evaluates an arithmetic/trigonometric expression against parameter bindings in `env`.
pub fn evaluate_expression(expr: &str, env: &HashMap<String, f64>) -> Result<f64, String> {
    let tokens = tokenize(expr)?;
    evaluate_tokens(&tokens, env)
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    LParen,
    RParen,
    Comma,
    Eof,
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        match b {
            b'+' => {
                tokens.push(Token::Plus);
                i += 1;
            }
            b'-' => {
                tokens.push(Token::Minus);
                i += 1;
            }
            b'*' => {
                tokens.push(Token::Star);
                i += 1;
            }
            b'/' => {
                tokens.push(Token::Slash);
                i += 1;
            }
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            b',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            b'0'..=b'9' | b'.' => {
                let (num, next_i) = lex_number(input, i)?;
                tokens.push(Token::Number(num));
                i = next_i;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = i;
                i += 1;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                tokens.push(Token::Ident(input[start..i].to_string()));
            }
            _ => {
                let ch = input[i..].chars().next().unwrap_or('?');
                return Err(format!("unexpected character '{ch}' at byte offset {i}"));
            }
        }
    }

    tokens.push(Token::Eof);
    Ok(tokens)
}

fn lex_number(input: &str, start: usize) -> Result<(f64, usize), String> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = start;
    let mut has_digits = false;

    while i < len && bytes[i].is_ascii_digit() {
        has_digits = true;
        i += 1;
    }

    if i < len && bytes[i] == b'.' {
        i += 1;
        while i < len && bytes[i].is_ascii_digit() {
            has_digits = true;
            i += 1;
        }
    }

    if !has_digits {
        return Err(format!("invalid numeric literal at byte offset {start}"));
    }

    if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut exp_i = i + 1;
        if exp_i < len && (bytes[exp_i] == b'+' || bytes[exp_i] == b'-') {
            exp_i += 1;
        }
        let exp_digits_start = exp_i;
        while exp_i < len && bytes[exp_i].is_ascii_digit() {
            exp_i += 1;
        }
        if exp_i > exp_digits_start {
            i = exp_i;
        }
    }

    let slice = &input[start..i];
    let val: f64 = slice
        .parse()
        .map_err(|_| format!("invalid floating-point literal '{slice}'"))?;
    if !val.is_finite() {
        return Err(format!("non-finite numeric literal '{slice}'"));
    }
    Ok((val, i))
}

fn evaluate_tokens(tokens: &[Token], env: &HashMap<String, f64>) -> Result<f64, String> {
    if matches!(tokens.first(), None | Some(Token::Eof)) {
        return Err("empty expression".to_string());
    }
    let mut parser = Parser {
        tokens,
        pos: 0,
        env,
    };
    let val = parser.parse_expr(0)?;
    match parser.peek() {
        Token::Eof => {
            if val.is_finite() {
                Ok(val)
            } else {
                Err("expression evaluated to a non-finite number".to_string())
            }
        }
        other => Err(format!("unexpected trailing token {other:?}")),
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    env: &'a HashMap<String, f64>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }

    fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn parse_expr(&mut self, depth: usize) -> Result<f64, String> {
        if depth > MAX_EXPR_DEPTH {
            return Err("expression exceeds maximum nesting depth".to_string());
        }
        let mut lhs = self.parse_term(depth + 1)?;
        loop {
            match self.peek() {
                Token::Plus => {
                    self.bump();
                    let rhs = self.parse_term(depth + 1)?;
                    lhs += rhs;
                }
                Token::Minus => {
                    self.bump();
                    let rhs = self.parse_term(depth + 1)?;
                    lhs -= rhs;
                }
                _ => break,
            }
            if !lhs.is_finite() {
                return Err("arithmetic overflow to non-finite value".to_string());
            }
        }
        Ok(lhs)
    }

    fn parse_term(&mut self, depth: usize) -> Result<f64, String> {
        if depth > MAX_EXPR_DEPTH {
            return Err("expression exceeds maximum nesting depth".to_string());
        }
        let mut lhs = self.parse_unary(depth + 1)?;
        loop {
            match self.peek() {
                Token::Star => {
                    self.bump();
                    let rhs = self.parse_unary(depth + 1)?;
                    lhs *= rhs;
                }
                Token::Slash => {
                    self.bump();
                    let rhs = self.parse_unary(depth + 1)?;
                    if rhs == 0.0 {
                        return Err("division by zero".to_string());
                    }
                    lhs /= rhs;
                }
                _ => break,
            }
            if !lhs.is_finite() {
                return Err("arithmetic overflow to non-finite value".to_string());
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self, depth: usize) -> Result<f64, String> {
        if depth > MAX_EXPR_DEPTH {
            return Err("expression exceeds maximum nesting depth".to_string());
        }
        match self.peek() {
            Token::Plus => {
                self.bump();
                self.parse_unary(depth + 1)
            }
            Token::Minus => {
                self.bump();
                Ok(-self.parse_unary(depth + 1)?)
            }
            _ => self.parse_primary(depth + 1),
        }
    }

    fn parse_primary(&mut self, depth: usize) -> Result<f64, String> {
        if depth > MAX_EXPR_DEPTH {
            return Err("expression exceeds maximum nesting depth".to_string());
        }
        match self.bump() {
            Token::Number(v) => Ok(v),
            Token::LParen => {
                let inner = self.parse_expr(depth + 1)?;
                match self.bump() {
                    Token::RParen => Ok(inner),
                    other => Err(format!("expected ')', found {other:?}")),
                }
            }
            Token::Ident(name) => {
                if matches!(self.peek(), Token::LParen) {
                    self.bump();
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Token::RParen) {
                        loop {
                            args.push(self.parse_expr(depth + 1)?);
                            match self.peek() {
                                Token::Comma => {
                                    self.bump();
                                }
                                Token::RParen => break,
                                other => {
                                    return Err(format!(
                                        "expected ',' or ')' in call to '{name}', found {other:?}"
                                    ));
                                }
                            }
                        }
                    }
                    self.bump();
                    eval_builtin(&name, &args)
                } else if name == "pi" {
                    Ok(PI)
                } else {
                    let val = self
                        .env
                        .get(&name)
                        .copied()
                        .ok_or_else(|| format!("unknown identifier '{name}'"))?;
                    if !val.is_finite() {
                        return Err(format!("parameter '{name}' has non-finite value {val}"));
                    }
                    Ok(val)
                }
            }
            other => Err(format!("unexpected token {other:?}")),
        }
    }
}

fn eval_builtin(name: &str, args: &[f64]) -> Result<f64, String> {
    let val = match name {
        "sin" => {
            expect_arity(name, args, 1)?;
            args[0].sin()
        }
        "cos" => {
            expect_arity(name, args, 1)?;
            args[0].cos()
        }
        "tan" => {
            expect_arity(name, args, 1)?;
            args[0].tan()
        }
        "sqrt" => {
            expect_arity(name, args, 1)?;
            if args[0] < 0.0 {
                return Err(format!("sqrt of negative number ({})", args[0]));
            }
            args[0].sqrt()
        }
        "abs" => {
            expect_arity(name, args, 1)?;
            args[0].abs()
        }
        "min" => {
            expect_arity(name, args, 2)?;
            args[0].min(args[1])
        }
        "max" => {
            expect_arity(name, args, 2)?;
            args[0].max(args[1])
        }
        _ => return Err(format!("unknown function '{name}'")),
    };

    if val.is_finite() {
        Ok(val)
    } else {
        Err(format!("function '{name}' evaluated to a non-finite value"))
    }
}

fn expect_arity(name: &str, args: &[f64], expected: usize) -> Result<(), String> {
    if args.len() == expected {
        Ok(())
    } else {
        Err(format!(
            "function '{name}' expects {expected} argument(s), got {}",
            args.len()
        ))
    }
}

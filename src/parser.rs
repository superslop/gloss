//! Parser: turns the token list into an AST.
//!
//! This is a recursive-descent parser: one method per grammar rule, with
//! expression precedence handled by a chain of methods — assignment
//! (lowest) down through logical, equality, comparison, term, factor,
//! unary, and call (highest) to primary expressions.

use crate::ast::{BinaryOp, Expr, InterpPart, LogicalOp, MatchArm, Param, Pattern, Stmt, UnaryOp};
use crate::error::GlossError;
use crate::lexer::{StrPart, Token, TokenKind};

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

/// Parses a whole Gloss program (a list of statements).
pub fn parse(tokens: Vec<Token>) -> Result<Vec<Stmt>, GlossError> {
    let mut parser = Parser { tokens, pos: 0 };
    parser.parse_program()
}

impl Parser {
    // ----- token helpers ------------------------------------------------

    fn current_kind(&self) -> &TokenKind {
        &self.tokens[self.pos].kind
    }

    fn current_line(&self) -> usize {
        self.tokens[self.pos].line
    }

    fn current_lexeme(&self) -> &str {
        &self.tokens[self.pos].lexeme
    }

    fn at_end(&self) -> bool {
        matches!(self.current_kind(), TokenKind::Eof)
    }

    /// Consumes the current token and returns it.
    fn advance(&mut self) -> Token {
        let token = self.tokens[self.pos].clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        token
    }

    /// Consumes the current token if it is `kind`; reports success.
    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.current_kind() == kind {
            self.advance();
            return true;
        }
        false
    }

    /// Consumes the current token if it is `kind`, else a parse error.
    fn expect(&mut self, kind: &TokenKind, message: &str) -> Result<Token, GlossError> {
        if self.current_kind() == kind {
            return Ok(self.advance());
        }
        Err(GlossError::parse(
            self.current_line(),
            format!("{message}, found '{}'", self.current_lexeme()),
        ))
    }

    /// Consumes an identifier token and returns its name and line.
    fn expect_identifier(&mut self, message: &str) -> Result<(String, usize), GlossError> {
        if let TokenKind::Identifier(name) = self.current_kind().clone() {
            let line = self.current_line();
            self.advance();
            return Ok((name, line));
        }
        Err(GlossError::parse(
            self.current_line(),
            format!("{message}, found '{}'", self.current_lexeme()),
        ))
    }

    /// Kind of the token `offset` positions ahead (clamped to EOF).
    fn peek_kind(&self, offset: usize) -> &TokenKind {
        let index = (self.pos + offset).min(self.tokens.len() - 1);
        &self.tokens[index].kind
    }

    /// Identifier name `offset` tokens ahead, if that token is one.
    fn peek_identifier(&self, offset: usize) -> Option<&str> {
        match self.peek_kind(offset) {
            TokenKind::Identifier(name) => Some(name.as_str()),
            _ => None,
        }
    }

    /// Consumes the current token if it is the identifier `name`.
    /// Used for Rust keywords Gloss treats contextually (`mut`, `pub`,
    /// `const`), so those words stay usable as ordinary variables.
    fn eat_identifier(&mut self, name: &str) -> bool {
        if self.peek_identifier(0) == Some(name) {
            self.advance();
            return true;
        }
        false
    }

    // ----- Rust-style type annotations (parsed, then erased) -------------

    /// Parses an optional `: Type` annotation and discards it. Gloss
    /// values stay dynamically typed; annotations exist so Rust-style
    /// declarations parse unchanged.
    fn parse_optional_type_annotation(&mut self) -> Result<(), GlossError> {
        if self.eat(&TokenKind::Colon) {
            self.parse_type()?;
        }
        Ok(())
    }

    /// Parses one Rust type: paths (`std::vec::Vec`), generics
    /// (`HashMap<String, i64>`), references (`&'a mut str`), tuples,
    /// arrays/slices (`[i64; 3]`, `[u8]`), function pointers, `dyn` /
    /// `impl` prefixes, and the never type `!`. The result is erased.
    fn parse_type(&mut self) -> Result<(), GlossError> {
        match self.current_kind().clone() {
            TokenKind::Amp => {
                self.advance();
                if matches!(self.current_kind(), TokenKind::Lifetime(_)) {
                    self.advance();
                }
                self.eat_identifier("mut");
                self.parse_type()
            }
            TokenKind::Star => {
                // Raw pointer: `*const T` / `*mut T`.
                self.advance();
                if !self.eat_identifier("const") {
                    self.eat_identifier("mut");
                }
                self.parse_type()
            }
            TokenKind::Bang => {
                self.advance(); // never type `!`
                Ok(())
            }
            TokenKind::Fn => {
                self.advance();
                self.expect(&TokenKind::LeftParen, "expected '(' in function type")?;
                if !matches!(self.current_kind(), TokenKind::RightParen) {
                    loop {
                        self.parse_type()?;
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if matches!(self.current_kind(), TokenKind::RightParen) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RightParen, "expected ')' in function type")?;
                if self.eat(&TokenKind::Arrow) {
                    self.parse_type()?;
                }
                Ok(())
            }
            TokenKind::LeftParen => {
                self.advance();
                if !matches!(self.current_kind(), TokenKind::RightParen) {
                    loop {
                        self.parse_type()?;
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if matches!(self.current_kind(), TokenKind::RightParen) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RightParen, "expected ')' after tuple type")?;
                Ok(())
            }
            TokenKind::LeftBracket => {
                self.advance();
                self.parse_type()?;
                if self.eat(&TokenKind::Semicolon) {
                    // Array length: a number or a constant name.
                    match self.current_kind().clone() {
                        TokenKind::Number(_) | TokenKind::Identifier(_) => {
                            self.advance();
                        }
                        _ => {
                            return Err(GlossError::parse(
                                self.current_line(),
                                "expected an array length in type annotation",
                            ));
                        }
                    }
                }
                self.expect(&TokenKind::RightBracket, "expected ']' after array type")?;
                Ok(())
            }
            TokenKind::Identifier(name) => {
                if name == "dyn" || name == "impl" {
                    self.advance();
                    return self.parse_type();
                }
                self.advance();
                // Path segments: `std::collections::HashMap`.
                while self.eat(&TokenKind::DoubleColon) {
                    match self.current_kind().clone() {
                        TokenKind::Identifier(_) => {
                            self.advance();
                        }
                        _ => {
                            return Err(GlossError::parse(
                                self.current_line(),
                                "expected a name after '::' in type annotation",
                            ));
                        }
                    }
                }
                // Generic arguments: `Vec<i64>`, `Result<T, E>`.
                if self.eat(&TokenKind::Less) {
                    loop {
                        match self.current_kind().clone() {
                            TokenKind::Lifetime(_) | TokenKind::Number(_) => {
                                self.advance();
                            }
                            TokenKind::Identifier(_)
                                if matches!(self.peek_kind(1), TokenKind::Equal) =>
                            {
                                // Associated-type binding: `Item = i64`.
                                self.advance();
                                self.advance();
                                self.parse_type()?;
                            }
                            _ => self.parse_type()?,
                        }
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if matches!(self.current_kind(), TokenKind::Greater) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::Greater, "expected '>' after generic arguments")?;
                }
                Ok(())
            }
            _ => Err(GlossError::parse(
                self.current_line(),
                format!(
                    "expected a type annotation, found '{}'",
                    self.current_lexeme()
                ),
            )),
        }
    }

    // ----- program and statements ----------------------------------------

    fn parse_program(&mut self) -> Result<Vec<Stmt>, GlossError> {
        let mut statements = Vec::new();
        while !self.at_end() {
            // Tolerate stray empty statements (`;;`).
            if self.eat(&TokenKind::Semicolon) {
                continue;
            }
            statements.push(self.parse_statement()?);
        }
        Ok(statements)
    }

    fn parse_statement(&mut self) -> Result<Stmt, GlossError> {
        // Rust-style `pub fn`, and `const` / `static` as `let` aliases.
        // These words are contextual: `pub`, `const`, and `static`
        // remain usable as ordinary variable names elsewhere.
        if self.peek_identifier(0) == Some("pub") && matches!(self.peek_kind(1), TokenKind::Fn) {
            self.advance(); // 'pub'
            return self.parse_function_declaration();
        }
        if matches!(self.peek_identifier(0), Some("const") | Some("static"))
            && self.peek_identifier(1).is_some()
        {
            return self.parse_const_declaration();
        }
        match self.current_kind() {
            TokenKind::LeftBrace => {
                let statements = self.parse_block()?;
                Ok(Stmt::Block(statements))
            }
            TokenKind::Let => self.parse_let(),
            TokenKind::Fn => self.parse_function_declaration(),
            TokenKind::If => self.parse_if(),
            TokenKind::While => self.parse_while(),
            TokenKind::For => self.parse_for_in(),
            TokenKind::Return => self.parse_return(),
            TokenKind::Try => self.parse_try(),
            TokenKind::Import => self.parse_import(),
            _ => {
                let expr = self.parse_expression()?;
                self.expect(&TokenKind::Semicolon, "expected ';' after expression")?;
                Ok(Stmt::Expression(expr))
            }
        }
    }

    /// Parses `{ statement* }` and returns the statements inside.
    fn parse_block(&mut self) -> Result<Vec<Stmt>, GlossError> {
        self.expect(&TokenKind::LeftBrace, "expected '{'")?;
        let mut statements = Vec::new();
        while !matches!(self.current_kind(), TokenKind::RightBrace) && !self.at_end() {
            if self.eat(&TokenKind::Semicolon) {
                continue;
            }
            statements.push(self.parse_statement()?);
        }
        self.expect(&TokenKind::RightBrace, "expected '}' after block")?;
        Ok(statements)
    }

    fn parse_let(&mut self) -> Result<Stmt, GlossError> {
        self.advance(); // 'let'
                        // Rust-style `let mut x` is an alias for `let x`: every Gloss
                        // binding is already mutable.
        self.eat_identifier("mut");
        let (name, _line) = self.expect_identifier("expected a variable name after 'let'")?;
        self.parse_optional_type_annotation()?;
        let initializer = if self.eat(&TokenKind::Equal) {
            Some(self.parse_expression()?)
        } else {
            None
        };
        self.expect(&TokenKind::Semicolon, "expected ';' after let declaration")?;
        Ok(Stmt::Let { name, initializer })
    }

    /// Rust-style `const NAME: Type = value;` (and `static`), treated
    /// exactly like a `let` declaration.
    fn parse_const_declaration(&mut self) -> Result<Stmt, GlossError> {
        self.advance(); // 'const' or 'static'
        self.eat_identifier("mut");
        let (name, _line) = self.expect_identifier("expected a name after 'const'/'static'")?;
        self.parse_optional_type_annotation()?;
        self.expect(&TokenKind::Equal, "expected '=' in const declaration")?;
        let initializer = Some(self.parse_expression()?);
        self.expect(
            &TokenKind::Semicolon,
            "expected ';' after const declaration",
        )?;
        Ok(Stmt::Let { name, initializer })
    }

    fn parse_function_declaration(&mut self) -> Result<Stmt, GlossError> {
        let fn_token = self.advance(); // 'fn'
        let (name, _line) = self.expect_identifier("expected a function name after 'fn'")?;
        self.parse_optional_generics()?;
        let (params, body) = self.parse_function_tail()?;
        Ok(Stmt::Function {
            name,
            params,
            body,
            line: fn_token.line,
        })
    }

    /// Parses an optional Rust generic parameter list (`<'a, T: Clone,
    /// const N: usize>`) and erases it.
    fn parse_optional_generics(&mut self) -> Result<(), GlossError> {
        if !self.eat(&TokenKind::Less) {
            return Ok(());
        }
        loop {
            match self.current_kind().clone() {
                TokenKind::Lifetime(_) => {
                    self.advance();
                    if self.eat(&TokenKind::Colon) {
                        self.parse_type_bounds()?;
                    }
                }
                TokenKind::Identifier(name) if name == "const" => {
                    self.advance();
                    self.expect_identifier("expected a const generic name")?;
                    self.parse_optional_type_annotation()?;
                }
                TokenKind::Identifier(_) => {
                    self.advance();
                    if self.eat(&TokenKind::Colon) {
                        self.parse_type_bounds()?;
                    }
                    if self.eat(&TokenKind::Equal) {
                        self.parse_type()?;
                    }
                }
                _ => {
                    return Err(GlossError::parse(
                        self.current_line(),
                        format!(
                            "expected a generic parameter, found '{}'",
                            self.current_lexeme()
                        ),
                    ));
                }
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
            if matches!(self.current_kind(), TokenKind::Greater) {
                break;
            }
        }
        self.expect(&TokenKind::Greater, "expected '>' after generic parameters")?;
        Ok(())
    }

    /// Parses `Bound + Bound + 'lifetime` after a generic colon.
    fn parse_type_bounds(&mut self) -> Result<(), GlossError> {
        loop {
            if matches!(self.current_kind(), TokenKind::Lifetime(_)) {
                self.advance();
            } else {
                self.parse_type()?;
            }
            if !self.eat(&TokenKind::Plus) {
                break;
            }
        }
        Ok(())
    }

    /// Parses an optional Rust `where` clause and erases it.
    fn parse_optional_where_clause(&mut self) -> Result<(), GlossError> {
        if !self.eat_identifier("where") {
            return Ok(());
        }
        loop {
            match self.current_kind().clone() {
                TokenKind::Lifetime(_) => {
                    self.advance();
                }
                TokenKind::Identifier(_) => {
                    self.advance();
                }
                _ => {
                    return Err(GlossError::parse(
                        self.current_line(),
                        "expected a type name in where clause",
                    ));
                }
            }
            self.expect(&TokenKind::Colon, "expected ':' in where clause")?;
            self.parse_type_bounds()?;
            if !self.eat(&TokenKind::Comma) {
                break;
            }
            if matches!(self.current_kind(), TokenKind::LeftBrace) {
                break;
            }
        }
        Ok(())
    }

    /// Parses the shared `(params) { body }` part of a function.
    /// Each parameter may carry a default (`fn greet(name = "world")`)
    /// and/or a Rust-style type annotation (`fn add(a: i64) -> i64`),
    /// which is parsed and erased.
    fn parse_function_tail(&mut self) -> Result<(Vec<Param>, Vec<Stmt>), GlossError> {
        self.expect(&TokenKind::LeftParen, "expected '(' after function name")?;
        let mut params = Vec::new();
        if !matches!(self.current_kind(), TokenKind::RightParen) {
            loop {
                self.eat_identifier("mut");
                let (name, _line) = self.expect_identifier("expected a parameter name")?;
                self.parse_optional_type_annotation()?;
                let default = if self.eat(&TokenKind::Equal) {
                    Some(self.parse_expression()?)
                } else {
                    None
                };
                params.push(Param { name, default });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if matches!(self.current_kind(), TokenKind::RightParen) {
                    break; // trailing comma
                }
            }
        }
        self.expect(&TokenKind::RightParen, "expected ')' after parameters")?;
        if self.eat(&TokenKind::Arrow) {
            self.parse_type()?; // return type annotation, erased
        }
        self.parse_optional_where_clause()?;
        let body = self.parse_function_body()?;
        Ok((params, body))
    }

    /// Parses a function body block. Like Rust, a final expression
    /// without a semicolon is the return value:
    /// `fn add(a: i64, b: i64) -> i64 { a + b }`.
    fn parse_function_body(&mut self) -> Result<Vec<Stmt>, GlossError> {
        self.expect(&TokenKind::LeftBrace, "expected '{'")?;
        let mut statements = Vec::new();
        while !matches!(self.current_kind(), TokenKind::RightBrace) && !self.at_end() {
            if self.eat(&TokenKind::Semicolon) {
                continue;
            }
            if self.could_start_expression() {
                let checkpoint = self.pos;
                let line = self.current_line();
                if let Ok(expr) = self.parse_expression() {
                    if matches!(self.current_kind(), TokenKind::RightBrace) {
                        statements.push(Stmt::Return {
                            value: Some(expr),
                            line,
                        });
                        break;
                    }
                }
                self.pos = checkpoint;
            }
            statements.push(self.parse_statement()?);
        }
        self.expect(&TokenKind::RightBrace, "expected '}' after function body")?;
        Ok(statements)
    }

    fn could_start_expression(&self) -> bool {
        matches!(
            self.current_kind(),
            TokenKind::Number(_)
                | TokenKind::Str(_)
                | TokenKind::InterpStr(_)
                | TokenKind::Identifier(_)
                | TokenKind::True
                | TokenKind::False
                | TokenKind::Nil
                | TokenKind::Match
                | TokenKind::LeftParen
                | TokenKind::LeftBracket
                | TokenKind::LeftBrace
                | TokenKind::Fn
                | TokenKind::Minus
                | TokenKind::Bang
        )
    }

    fn parse_if(&mut self) -> Result<Stmt, GlossError> {
        self.advance(); // 'if'
        let condition = self.parse_expression()?;
        let then_branch = Box::new(self.parse_statement()?);
        let else_branch = if self.eat(&TokenKind::Else) {
            // `else if` chains fall out naturally: the else branch is
            // itself an if statement.
            Some(Box::new(self.parse_statement()?))
        } else {
            None
        };
        Ok(Stmt::If {
            condition,
            then_branch,
            else_branch,
        })
    }

    fn parse_while(&mut self) -> Result<Stmt, GlossError> {
        self.advance(); // 'while'
        let condition = self.parse_expression()?;
        let body = Box::new(self.parse_statement()?);
        Ok(Stmt::While { condition, body })
    }

    fn parse_for_in(&mut self) -> Result<Stmt, GlossError> {
        let for_token = self.advance(); // 'for'
        let (variable, _line) = self.expect_identifier("expected a loop variable after 'for'")?;
        self.expect(&TokenKind::In, "expected 'in' after the loop variable")?;
        let iterable = self.parse_expression()?;
        let body = Box::new(self.parse_statement()?);
        Ok(Stmt::ForIn {
            variable,
            iterable,
            body,
            line: for_token.line,
        })
    }

    /// Parses `try { ... } catch err { ... }`.
    fn parse_try(&mut self) -> Result<Stmt, GlossError> {
        self.advance(); // 'try'
        let body = self.parse_block()?;
        self.expect(&TokenKind::Catch, "expected 'catch' after the try block")?;
        let (catch_variable, _line) =
            self.expect_identifier("expected an error variable name after 'catch'")?;
        let catch_body = self.parse_block()?;
        Ok(Stmt::Try {
            body,
            catch_variable,
            catch_body,
        })
    }

    /// Parses `import "path/to/file.gloss";`.
    fn parse_import(&mut self) -> Result<Stmt, GlossError> {
        let import_token = self.advance(); // 'import'
        let token = self.tokens[self.pos].clone();
        let path = match token.kind {
            TokenKind::Str(text) => {
                self.advance();
                text
            }
            _ => {
                return Err(GlossError::parse(
                    token.line,
                    format!(
                        "expected a string path after 'import', found '{}'",
                        token.lexeme
                    ),
                ));
            }
        };
        self.expect(&TokenKind::Semicolon, "expected ';' after import")?;
        Ok(Stmt::Import {
            path,
            line: import_token.line,
        })
    }

    fn parse_return(&mut self) -> Result<Stmt, GlossError> {
        let return_token = self.advance(); // 'return'
        let value = if matches!(self.current_kind(), TokenKind::Semicolon) {
            None
        } else {
            Some(self.parse_expression()?)
        };
        self.expect(&TokenKind::Semicolon, "expected ';' after return value")?;
        Ok(Stmt::Return {
            value,
            line: return_token.line,
        })
    }

    // ----- expressions -----------------------------------------------------

    fn parse_expression(&mut self) -> Result<Expr, GlossError> {
        self.parse_pipe()
    }

    /// The pipe operator `|>` is the lowest-precedence operator and
    /// left-associative: `x |> f` is `f(x)`, and `x |> f(a, b)` is
    /// `f(x, a, b)` — the piped value becomes the first argument.
    /// Because it binds loosest, parenthesize a piped result when it
    /// is used inside a larger expression. The transformation into a
    /// plain call happens here, at parse time.
    fn parse_pipe(&mut self) -> Result<Expr, GlossError> {
        let mut left = self.parse_range()?;
        while matches!(self.current_kind(), TokenKind::Pipe) {
            let pipe_token = self.advance();
            let target = self.parse_range()?;
            left = match target {
                Expr::Call {
                    callee,
                    arguments,
                    line,
                } => {
                    let mut new_arguments = vec![left];
                    new_arguments.extend(arguments);
                    Expr::Call {
                        callee,
                        arguments: new_arguments,
                        line,
                    }
                }
                Expr::Variable { .. }
                | Expr::Function { .. }
                | Expr::Index { .. }
                | Expr::DotAccess { .. } => Expr::Call {
                    callee: Box::new(target),
                    arguments: vec![left],
                    line: pipe_token.line,
                },
                _ => {
                    return Err(GlossError::parse(
                        pipe_token.line,
                        "the right side of '|>' must be a function or a function call",
                    ));
                }
            };
        }
        Ok(left)
    }

    /// Rust-style ranges: `0..5` is `range(0, 5)` and `0..=5` is
    /// `range(0, 6)`, so `for i in 0..5 { ... }` works as in Rust.
    fn parse_range(&mut self) -> Result<Expr, GlossError> {
        let left = self.parse_assignment()?;
        let inclusive = match self.current_kind() {
            TokenKind::DotDot => false,
            TokenKind::DotDotEqual => true,
            _ => return Ok(left),
        };
        let operator = self.advance();
        let right = self.parse_assignment()?;
        let end = if inclusive {
            Expr::Binary {
                left: Box::new(right),
                op: BinaryOp::Add,
                right: Box::new(Expr::Number(1.0)),
                line: operator.line,
            }
        } else {
            right
        };
        Ok(Expr::Call {
            callee: Box::new(Expr::Variable {
                name: "range".to_string(),
                line: operator.line,
            }),
            arguments: vec![left, end],
            line: operator.line,
        })
    }

    fn parse_assignment(&mut self) -> Result<Expr, GlossError> {
        let expr = self.parse_logical_or()?;
        // Compound assignment: `x += 1`, `a[i] -= 2`, `m.k *= 3`.
        let compound_op = match self.current_kind() {
            TokenKind::PlusEqual => Some(BinaryOp::Add),
            TokenKind::MinusEqual => Some(BinaryOp::Subtract),
            TokenKind::StarEqual => Some(BinaryOp::Multiply),
            TokenKind::SlashEqual => Some(BinaryOp::Divide),
            TokenKind::PercentEqual => Some(BinaryOp::Modulo),
            _ => None,
        };
        if let Some(op) = compound_op {
            let operator = self.advance();
            let value = self.parse_assignment()?;
            return match expr {
                Expr::Variable { .. } | Expr::Index { .. } | Expr::DotAccess { .. } => {
                    Ok(Expr::CompoundAssign {
                        target: Box::new(expr),
                        op,
                        value: Box::new(value),
                        line: operator.line,
                    })
                }
                _ => Err(GlossError::parse(
                    operator.line,
                    "invalid compound assignment target (expected a variable, an index, or a map field)",
                )),
            };
        }
        if self.current_kind() == &TokenKind::Equal {
            let equals = self.advance();
            let value = self.parse_assignment()?; // right-associative
            return match expr {
                Expr::Variable { name, line } => Ok(Expr::Assign {
                    name,
                    value: Box::new(value),
                    line,
                }),
                Expr::Index {
                    object,
                    index,
                    line,
                } => Ok(Expr::IndexAssign {
                    object,
                    index,
                    value: Box::new(value),
                    line,
                }),
                Expr::DotAccess { object, name, line } => Ok(Expr::DotAssign {
                    object,
                    name,
                    value: Box::new(value),
                    line,
                }),
                _ => Err(GlossError::parse(
                    equals.line,
                    "invalid assignment target (expected a variable, an index, or a map field)",
                )),
            };
        }
        Ok(expr)
    }

    fn parse_logical_or(&mut self) -> Result<Expr, GlossError> {
        let mut left = self.parse_logical_and()?;
        while self.eat(&TokenKind::OrOr) {
            let right = self.parse_logical_and()?;
            left = Expr::Logical {
                left: Box::new(left),
                op: LogicalOp::Or,
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_logical_and(&mut self) -> Result<Expr, GlossError> {
        let mut left = self.parse_equality()?;
        while self.eat(&TokenKind::AndAnd) {
            let right = self.parse_equality()?;
            left = Expr::Logical {
                left: Box::new(left),
                op: LogicalOp::And,
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, GlossError> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = match self.current_kind() {
                TokenKind::EqualEqual => BinaryOp::Equal,
                TokenKind::BangEqual => BinaryOp::NotEqual,
                _ => break,
            };
            let operator = self.advance();
            let right = self.parse_comparison()?;
            left = Expr::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
                line: operator.line,
            };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, GlossError> {
        let mut left = self.parse_term()?;
        loop {
            let op = match self.current_kind() {
                TokenKind::Less => BinaryOp::Less,
                TokenKind::LessEqual => BinaryOp::LessEqual,
                TokenKind::Greater => BinaryOp::Greater,
                TokenKind::GreaterEqual => BinaryOp::GreaterEqual,
                _ => break,
            };
            let operator = self.advance();
            let right = self.parse_term()?;
            left = Expr::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
                line: operator.line,
            };
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<Expr, GlossError> {
        let mut left = self.parse_factor()?;
        loop {
            let op = match self.current_kind() {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Subtract,
                _ => break,
            };
            let operator = self.advance();
            let right = self.parse_factor()?;
            left = Expr::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
                line: operator.line,
            };
        }
        Ok(left)
    }

    fn parse_factor(&mut self) -> Result<Expr, GlossError> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.current_kind() {
                TokenKind::Star => BinaryOp::Multiply,
                TokenKind::Slash => BinaryOp::Divide,
                TokenKind::Percent => BinaryOp::Modulo,
                _ => break,
            };
            let operator = self.advance();
            let right = self.parse_unary()?;
            left = Expr::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
                line: operator.line,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, GlossError> {
        match self.current_kind() {
            TokenKind::Bang => {
                let operator = self.advance();
                let right = self.parse_unary()?;
                return Ok(Expr::Unary {
                    op: UnaryOp::Not,
                    right: Box::new(right),
                    line: operator.line,
                });
            }
            TokenKind::Minus => {
                let operator = self.advance();
                let right = self.parse_unary()?;
                return Ok(Expr::Unary {
                    op: UnaryOp::Negate,
                    right: Box::new(right),
                    line: operator.line,
                });
            }
            _ => {}
        }
        self.parse_call()
    }

    fn parse_call(&mut self) -> Result<Expr, GlossError> {
        let mut expr = self.parse_primary()?;
        loop {
            if matches!(self.current_kind(), TokenKind::LeftParen) {
                let paren = self.advance();
                let mut arguments = Vec::new();
                if !matches!(self.current_kind(), TokenKind::RightParen) {
                    loop {
                        arguments.push(self.parse_expression()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if matches!(self.current_kind(), TokenKind::RightParen) {
                            break; // trailing comma
                        }
                    }
                }
                self.expect(&TokenKind::RightParen, "expected ')' after arguments")?;
                expr = Expr::Call {
                    callee: Box::new(expr),
                    arguments,
                    line: paren.line,
                };
            } else if matches!(self.current_kind(), TokenKind::LeftBracket) {
                let bracket = self.advance();
                let index = self.parse_expression()?;
                self.expect(&TokenKind::RightBracket, "expected ']' after index")?;
                expr = Expr::Index {
                    object: Box::new(expr),
                    index: Box::new(index),
                    line: bracket.line,
                };
            } else if matches!(self.current_kind(), TokenKind::Dot) {
                let dot = self.advance();
                let (name, _line) = self.expect_identifier("expected a field name after '.'")?;
                expr = Expr::DotAccess {
                    object: Box::new(expr),
                    name,
                    line: dot.line,
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    /// Parses a match expression:
    /// `match value { pattern => body, ..., _ => fallback }`.
    fn parse_match(&mut self) -> Result<Expr, GlossError> {
        let match_token = self.advance(); // 'match'
        let scrutinee = self.parse_expression()?;
        self.expect(&TokenKind::LeftBrace, "expected '{' after the match value")?;
        let mut arms = Vec::new();
        while !matches!(self.current_kind(), TokenKind::RightBrace) {
            if self.at_end() {
                return Err(GlossError::parse(
                    self.current_line(),
                    "unterminated match expression (missing '}')",
                ));
            }
            let pattern = self.parse_pattern()?;
            self.expect(&TokenKind::FatArrow, "expected '=>' after a match pattern")?;
            let body = self.parse_expression()?;
            arms.push(MatchArm { pattern, body });
            // Arms are separated by commas; a trailing comma is fine.
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RightBrace, "expected '}' after match arms")?;
        Ok(Expr::Match {
            scrutinee: Box::new(scrutinee),
            arms,
            line: match_token.line,
        })
    }

    /// Parses one match pattern: a literal, `_`, or a binding name.
    fn parse_pattern(&mut self) -> Result<Pattern, GlossError> {
        let token = self.tokens[self.pos].clone();
        match token.kind {
            TokenKind::Number(number) => {
                self.advance();
                Ok(Pattern::Number(number))
            }
            TokenKind::Minus => {
                self.advance();
                let number_token = self.tokens[self.pos].clone();
                match number_token.kind {
                    TokenKind::Number(number) => {
                        self.advance();
                        Ok(Pattern::Number(-number))
                    }
                    _ => Err(GlossError::parse(
                        number_token.line,
                        "expected a number after '-' in a match pattern",
                    )),
                }
            }
            TokenKind::Str(text) => {
                self.advance();
                Ok(Pattern::Str(text))
            }
            TokenKind::True => {
                self.advance();
                Ok(Pattern::Bool(true))
            }
            TokenKind::False => {
                self.advance();
                Ok(Pattern::Bool(false))
            }
            TokenKind::Nil => {
                self.advance();
                Ok(Pattern::Nil)
            }
            TokenKind::Identifier(name) => {
                self.advance();
                if name == "_" {
                    Ok(Pattern::Wildcard)
                } else {
                    Ok(Pattern::Binding(name))
                }
            }
            _ => Err(GlossError::parse(
                token.line,
                format!(
                    "expected a match pattern (a literal, '_', or a name), found '{}'",
                    token.lexeme
                ),
            )),
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, GlossError> {
        let token = self.tokens[self.pos].clone();
        match token.kind {
            TokenKind::Number(number) => {
                self.advance();
                Ok(Expr::Number(number))
            }
            TokenKind::Str(text) => {
                self.advance();
                Ok(Expr::Str(text))
            }
            TokenKind::InterpStr(parts) => {
                self.advance();
                let mut interp_parts = Vec::new();
                for part in parts {
                    match part {
                        StrPart::Text(text) => interp_parts.push(InterpPart::Text(text)),
                        StrPart::Expr(inner_tokens) => {
                            // The lexer already tokenized the embedded
                            // expression; parse it with a sub-parser.
                            let mut sub_parser = Parser {
                                tokens: inner_tokens,
                                pos: 0,
                            };
                            let inner = sub_parser.parse_expression()?;
                            if !sub_parser.at_end() {
                                return Err(GlossError::parse(
                                    token.line,
                                    "unexpected tokens after the expression in string interpolation",
                                ));
                            }
                            interp_parts.push(InterpPart::Expr(Box::new(inner)));
                        }
                    }
                }
                Ok(Expr::Interpolated(interp_parts))
            }
            TokenKind::Match => self.parse_match(),
            TokenKind::True => {
                self.advance();
                Ok(Expr::Bool(true))
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr::Bool(false))
            }
            TokenKind::Nil => {
                self.advance();
                Ok(Expr::Nil)
            }
            TokenKind::Identifier(name) => {
                // Rust macro sugar: `println!(...)`, `format!(...)`,
                // and `vec![...]`. The `!` keeps these unambiguous
                // with ordinary variables of the same name.
                if matches!(self.peek_kind(1), TokenKind::Bang)
                    && matches!(name.as_str(), "println" | "format" | "vec")
                {
                    return self.parse_macro(name, token.line);
                }
                self.advance();
                Ok(Expr::Variable {
                    name,
                    line: token.line,
                })
            }
            TokenKind::LeftParen => {
                self.advance();
                let expr = self.parse_expression()?;
                self.expect(&TokenKind::RightParen, "expected ')' after expression")?;
                Ok(expr)
            }
            TokenKind::LeftBracket => {
                // Array literal: [expr, expr, ...]
                self.advance();
                let mut elements = Vec::new();
                if !matches!(self.current_kind(), TokenKind::RightBracket) {
                    loop {
                        elements.push(self.parse_expression()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if matches!(self.current_kind(), TokenKind::RightBracket) {
                            break; // trailing comma
                        }
                    }
                }
                self.expect(&TokenKind::RightBracket, "expected ']' after array literal")?;
                Ok(Expr::ArrayLiteral(elements))
            }
            TokenKind::LeftBrace => {
                // Map literal: {"key": expr, ...} — keys are strings.
                self.advance();
                let mut entries = Vec::new();
                if !matches!(self.current_kind(), TokenKind::RightBrace) {
                    loop {
                        let key_token = self.tokens[self.pos].clone();
                        let key = match key_token.kind {
                            TokenKind::Str(text) => {
                                self.advance();
                                text
                            }
                            _ => {
                                return Err(GlossError::parse(
                                    key_token.line,
                                    "map keys must be strings",
                                ));
                            }
                        };
                        self.expect(&TokenKind::Colon, "expected ':' after map key")?;
                        let value = self.parse_expression()?;
                        entries.push((key, value));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if matches!(self.current_kind(), TokenKind::RightBrace) {
                            break; // trailing comma
                        }
                    }
                }
                self.expect(&TokenKind::RightBrace, "expected '}' after map literal")?;
                Ok(Expr::MapLiteral(entries))
            }
            TokenKind::Fn => {
                // Function expression: fn (params) { body }
                // An optional name may follow `fn`; it is accepted and
                // ignored (the value is bound by the surrounding code).
                self.advance();
                if matches!(self.current_kind(), TokenKind::Identifier(_)) {
                    self.advance();
                }
                self.parse_optional_generics()?;
                let (params, body) = self.parse_function_tail()?;
                Ok(Expr::Function { params, body })
            }
            _ => Err(GlossError::parse(
                token.line,
                format!("expected an expression, found '{}'", token.lexeme),
            )),
        }
    }

    /// Parses Rust macro sugar after seeing `name` followed by `!`:
    /// `println!(...)` maps to Gloss `print`, `format!(...)` builds a
    /// string, and `vec![...]` is an array literal (including the
    /// `vec![value; count]` repeat form).
    fn parse_macro(&mut self, name: String, line: usize) -> Result<Expr, GlossError> {
        self.advance(); // macro name
        self.advance(); // '!'
        if name == "vec" {
            self.expect(&TokenKind::LeftBracket, "expected '[' after 'vec!'")?;
            let mut elements = Vec::new();
            if !matches!(self.current_kind(), TokenKind::RightBracket) {
                let first = self.parse_expression()?;
                if self.eat(&TokenKind::Semicolon) {
                    let count = self.parse_expression()?;
                    self.expect(&TokenKind::RightBracket, "expected ']' after vec! repeat")?;
                    return Ok(Expr::ArrayRepeat {
                        value: Box::new(first),
                        count: Box::new(count),
                        line,
                    });
                }
                elements.push(first);
                while self.eat(&TokenKind::Comma) {
                    if matches!(self.current_kind(), TokenKind::RightBracket) {
                        break; // trailing comma
                    }
                    elements.push(self.parse_expression()?);
                }
            }
            self.expect(&TokenKind::RightBracket, "expected ']' after vec! elements")?;
            return Ok(Expr::ArrayLiteral(elements));
        }

        self.expect(&TokenKind::LeftParen, "expected '(' after macro name")?;
        let mut arguments = Vec::new();
        if !matches!(self.current_kind(), TokenKind::RightParen) {
            loop {
                arguments.push(self.parse_expression()?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if matches!(self.current_kind(), TokenKind::RightParen) {
                    break; // trailing comma
                }
            }
        }
        self.expect(&TokenKind::RightParen, "expected ')' after macro arguments")?;

        if name == "format" {
            return self.format_expression(arguments, line);
        }
        // println!(...): fill `{}` / `{:?}` placeholders when the
        // first argument is a format string, else print as-is.
        if let Some(formatted) = self.try_format_expression(&arguments, line)? {
            return Ok(Expr::Call {
                callee: Box::new(Expr::Variable {
                    name: "print".to_string(),
                    line,
                }),
                arguments: vec![formatted],
                line,
            });
        }
        Ok(Expr::Call {
            callee: Box::new(Expr::Variable {
                name: "print".to_string(),
                line,
            }),
            arguments,
            line,
        })
    }

    /// `format!("{} + {}", a, b)` as a Gloss string concatenation.
    fn format_expression(&mut self, arguments: Vec<Expr>, line: usize) -> Result<Expr, GlossError> {
        match self.try_format_expression(&arguments, line)? {
            Some(formatted) => Ok(formatted),
            None => {
                if arguments.len() == 1 {
                    Ok(arguments.into_iter().next().unwrap())
                } else {
                    Err(GlossError::parse(
                        line,
                        "format! needs a format string with {} placeholders",
                    ))
                }
            }
        }
    }

    /// If `arguments` starts with a string containing `{}` or `{:?}`
    /// placeholders, builds the concatenation that fills them with
    /// the remaining arguments (display form). Returns `None` when
    /// there is no format string to fill.
    fn try_format_expression(
        &mut self,
        arguments: &[Expr],
        line: usize,
    ) -> Result<Option<Expr>, GlossError> {
        let text = match arguments.first() {
            Some(Expr::Str(text)) => text.clone(),
            _ => return Ok(None),
        };
        if !text.contains("{}") && !text.contains("{:?}") {
            return Ok(None);
        }
        let mut parts: Vec<String> = Vec::new();
        let mut rest = text.as_str();
        loop {
            let plain = rest.find("{}");
            let debug = rest.find("{:?}");
            let (index, width) = match (plain, debug) {
                (Some(a), Some(b)) if a <= b => (a, 2),
                (Some(a), None) => (a, 2),
                (_, Some(b)) => (b, 4),
                (None, None) => break,
            };
            parts.push(rest[..index].to_string());
            rest = &rest[index + width..];
        }
        parts.push(rest.to_string());
        let placeholders = parts.len() - 1;
        if placeholders != arguments.len() - 1 {
            return Err(GlossError::parse(
                line,
                format!(
                    "format string has {placeholders} placeholder(s) but {} argument(s) were given",
                    arguments.len() - 1
                ),
            ));
        }
        let mut expr = Expr::Str(parts[0].clone());
        for (index, argument) in arguments.iter().skip(1).enumerate() {
            expr = Expr::Binary {
                left: Box::new(expr),
                op: BinaryOp::Add,
                right: Box::new(argument.clone()),
                line,
            };
            expr = Expr::Binary {
                left: Box::new(expr),
                op: BinaryOp::Add,
                right: Box::new(Expr::Str(parts[index + 1].clone())),
                line,
            };
        }
        Ok(Some(expr))
    }
}

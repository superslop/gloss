//! Gloss-to-Rust transpiler: lowers the AST into standalone Rust
//! source code.
//!
//! The generated file is the `gloss_runtime` source (embedded
//! verbatim) followed by one native Rust function per Gloss function
//! and a `main` that runs the program. Local variables resolve to
//! Rust lexical bindings — shared cells, so closures capture and
//! mutate them exactly as the interpreter's environments do — instead
//! of `Environment` hash-map lookups. Every generated Gloss function
//! returns `Result<Value, GlossError>`; `try`/`catch` becomes a
//! closure returning `Result<Flow, GlossError>` so Gloss `return`
//! still leaves the enclosing function while runtime errors are
//! caught.
//!
//! Top-level `import` statements are expanded at compile time
//! (relative to the importing file, cycles are a compile error).
//! Nested imports are rejected: move them to the top level to build.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ast::{BinaryOp, Expr, InterpPart, LogicalOp, Param, Pattern, Stmt, UnaryOp};
use crate::error::GlossError;
use crate::gloss_runtime::Builtin;
use crate::lexer;
use crate::parser;

/// The runtime source embedded into every generated program.
const RUNTIME_SOURCE: &str = include_str!("gloss_runtime.rs");

/// Transpiles Gloss source into standalone Rust source code.
/// `base_dir` resolves relative top-level `import` paths.
pub fn generate_rust(source: &str, base_dir: Option<&Path>) -> Result<String, GlossError> {
    let tokens = lexer::tokenize(source)?;
    let statements = parser::parse(tokens)?;
    let main_line = statements.iter().find_map(|statement| match statement {
        Stmt::Function { name, line, .. } if name == "main" => Some(*line),
        _ => None,
    });
    let mut import_stack = Vec::new();
    let statements = expand_imports(statements, base_dir, &mut import_stack)?;
    let mut codegen = Codegen::new();
    codegen.generate_program(&statements, main_line)
}

/// Replaces top-level `import` statements with the imported file's
/// statements, recursively. Imported definitions land in the global
/// scope, matching the interpreter.
fn expand_imports(
    statements: Vec<Stmt>,
    base_dir: Option<&Path>,
    import_stack: &mut Vec<PathBuf>,
) -> Result<Vec<Stmt>, GlossError> {
    let mut expanded = Vec::new();
    for statement in statements {
        match statement {
            Stmt::Import { path, line } => {
                let requested = PathBuf::from(&path);
                let resolved = if requested.is_absolute() {
                    requested
                } else if let Some(base) = base_dir {
                    base.join(requested)
                } else {
                    requested
                };
                let canonical = std::fs::canonicalize(&resolved).map_err(|error| {
                    GlossError::compile(line, format!("cannot import '{path}': {error}"))
                })?;
                if import_stack.contains(&canonical) {
                    return Err(GlossError::compile(
                        line,
                        format!("import cycle detected at '{path}'"),
                    ));
                }
                let source = std::fs::read_to_string(&canonical).map_err(|error| {
                    GlossError::compile(line, format!("cannot import '{path}': {error}"))
                })?;
                let tokens = lexer::tokenize(&source)?;
                let imported = parser::parse(tokens)?;
                import_stack.push(canonical.clone());
                let imported = expand_imports(imported, canonical.parent(), import_stack)?;
                import_stack.pop();
                expanded.extend(imported);
            }
            other => expanded.push(other),
        }
    }
    Ok(expanded)
}

/// Names declared directly by a statement sequence (including
/// declarations in immediate `if`/`while` bodies, which the
/// interpreter defines in the enclosing scope), in first-seen order.
fn collect_declarations(statements: &[Stmt]) -> Vec<String> {
    let mut names = Vec::new();
    for statement in statements {
        collect_declarations_from_statement(statement, &mut names);
    }
    names
}

fn collect_declarations_from_statement(statement: &Stmt, names: &mut Vec<String>) {
    match statement {
        Stmt::Let { name, .. } | Stmt::Function { name, .. } => {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            collect_declarations_from_statement(then_branch, names);
            if let Some(else_branch) = else_branch {
                collect_declarations_from_statement(else_branch, names);
            }
        }
        Stmt::While { body, .. } => collect_declarations_from_statement(body, names),
        _ => {}
    }
}

// ----- free-variable analysis -------------------------------------------
//
// A Gloss function captures the lexical cells it references from
// enclosing scopes. This analysis finds those names: anything
// referenced inside the function (including inside nested functions
// and default-parameter expressions) that is not bound by a
// declaration inside the function itself. A direct reference that
// happens before its shadowing `let` executes can fall back to an
// outer binding in the interpreter, so it also counts as free.

struct AnalysisScope {
    declared: HashSet<String>,
    defined: HashSet<String>,
}

struct FreeCollector {
    free: Vec<String>,
}

impl FreeCollector {
    fn mark(&mut self, name: &str) {
        if !self.free.iter().any(|existing| existing == name) {
            self.free.push(name.to_string());
        }
    }

    fn reference(&mut self, name: &str, scopes: &[AnalysisScope], from_nested: bool) {
        for (index, scope) in scopes.iter().enumerate().rev() {
            if scope.declared.contains(name) {
                if from_nested {
                    // The declaration inside this function is the
                    // capture target, whenever it executes.
                    return;
                }
                if scope.defined.contains(name) {
                    return;
                }
                // Direct reference before the declaration executes:
                // it falls back to an outer binding, so that binding
                // must be captured too — unless an outer scope in
                // this function definitely defines the name.
                let outer_defined = scopes[..index]
                    .iter()
                    .any(|outer| outer.declared.contains(name) && outer.defined.contains(name));
                if !outer_defined {
                    self.mark(name);
                }
                return;
            }
        }
        self.mark(name);
    }

    fn collect_sequence(&mut self, statements: &[Stmt], scopes: &mut Vec<AnalysisScope>) {
        for statement in statements {
            self.collect_statement(statement, scopes);
            if let Stmt::Let { name, .. } | Stmt::Function { name, .. } = statement {
                if let Some(scope) = scopes.last_mut() {
                    scope.defined.insert(name.clone());
                }
            }
        }
    }

    fn collect_block(&mut self, statements: &[Stmt], scopes: &mut Vec<AnalysisScope>) {
        scopes.push(AnalysisScope {
            declared: collect_declarations(statements).into_iter().collect(),
            defined: HashSet::new(),
        });
        self.collect_sequence(statements, scopes);
        scopes.pop();
    }

    fn collect_statement(&mut self, statement: &Stmt, scopes: &mut Vec<AnalysisScope>) {
        match statement {
            Stmt::Expression(expr) => self.collect_expr(expr, scopes),
            Stmt::Let { initializer, .. } => {
                if let Some(initializer) = initializer {
                    self.collect_expr(initializer, scopes);
                }
            }
            Stmt::Block(statements) => self.collect_block(statements, scopes),
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.collect_expr(condition, scopes);
                self.collect_statement(then_branch, scopes);
                if let Some(else_branch) = else_branch {
                    self.collect_statement(else_branch, scopes);
                }
            }
            Stmt::While { condition, body } => {
                self.collect_expr(condition, scopes);
                self.collect_statement(body, scopes);
            }
            Stmt::ForIn {
                variable,
                iterable,
                body,
                ..
            } => {
                self.collect_expr(iterable, scopes);
                let mut declared: HashSet<String> = HashSet::new();
                declared.insert(variable.clone());
                let mut extra = Vec::new();
                collect_declarations_from_statement(body, &mut extra);
                declared.extend(extra);
                let mut defined = HashSet::new();
                defined.insert(variable.clone());
                scopes.push(AnalysisScope { declared, defined });
                self.collect_statement(body, scopes);
                scopes.pop();
            }
            Stmt::Function { params, body, .. } => {
                for name in collect_function_free_vars(params, body) {
                    self.reference(&name, scopes, true);
                }
            }
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.collect_expr(value, scopes);
                }
            }
            Stmt::Try {
                body,
                catch_variable,
                catch_body,
            } => {
                self.collect_block(body, scopes);
                let mut declared: HashSet<String> =
                    collect_declarations(catch_body).into_iter().collect();
                declared.insert(catch_variable.clone());
                let mut defined = HashSet::new();
                defined.insert(catch_variable.clone());
                scopes.push(AnalysisScope { declared, defined });
                self.collect_sequence(catch_body, scopes);
                scopes.pop();
            }
            Stmt::Import { .. } => {}
        }
    }

    fn collect_expr(&mut self, expr: &Expr, scopes: &mut Vec<AnalysisScope>) {
        match expr {
            Expr::Number(_) | Expr::Str(_) | Expr::Bool(_) | Expr::Nil => {}
            Expr::Interpolated(parts) => {
                for part in parts {
                    if let InterpPart::Expr(inner) = part {
                        self.collect_expr(inner, scopes);
                    }
                }
            }
            Expr::Variable { name, .. } => self.reference(name, scopes, false),
            Expr::Assign { name, value, .. } => {
                self.reference(name, scopes, false);
                self.collect_expr(value, scopes);
            }
            Expr::IndexAssign {
                object,
                index,
                value,
                ..
            } => {
                self.collect_expr(object, scopes);
                self.collect_expr(index, scopes);
                self.collect_expr(value, scopes);
            }
            Expr::DotAccess { object, .. } => self.collect_expr(object, scopes),
            Expr::DotAssign { object, value, .. } => {
                self.collect_expr(object, scopes);
                self.collect_expr(value, scopes);
            }
            Expr::CompoundAssign { target, value, .. } => {
                self.collect_expr(target, scopes);
                self.collect_expr(value, scopes);
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                self.collect_expr(scrutinee, scopes);
                for arm in arms {
                    if let Pattern::Binding(name) = &arm.pattern {
                        let mut declared = HashSet::new();
                        declared.insert(name.clone());
                        let mut defined = HashSet::new();
                        defined.insert(name.clone());
                        scopes.push(AnalysisScope { declared, defined });
                        self.collect_expr(&arm.body, scopes);
                        scopes.pop();
                    } else {
                        self.collect_expr(&arm.body, scopes);
                    }
                }
            }
            Expr::Binary { left, right, .. } | Expr::Logical { left, right, .. } => {
                self.collect_expr(left, scopes);
                self.collect_expr(right, scopes);
            }
            Expr::Unary { right, .. } => self.collect_expr(right, scopes),
            Expr::Call {
                callee, arguments, ..
            } => {
                self.collect_expr(callee, scopes);
                for argument in arguments {
                    self.collect_expr(argument, scopes);
                }
            }
            Expr::Index { object, index, .. } => {
                self.collect_expr(object, scopes);
                self.collect_expr(index, scopes);
            }
            Expr::ArrayLiteral(elements) => {
                for element in elements {
                    self.collect_expr(element, scopes);
                }
            }
            Expr::ArrayRepeat { value, count, .. } => {
                self.collect_expr(value, scopes);
                self.collect_expr(count, scopes);
            }
            Expr::MapLiteral(entries) => {
                for (_, value) in entries {
                    self.collect_expr(value, scopes);
                }
            }
            Expr::Function { params, body } => {
                for name in collect_function_free_vars(params, body) {
                    self.reference(&name, scopes, true);
                }
            }
        }
    }
}

/// Free variables of one Gloss function, in first-reference order.
fn collect_function_free_vars(params: &[Param], body: &[Stmt]) -> Vec<String> {
    let mut collector = FreeCollector { free: Vec::new() };
    let mut declared: HashSet<String> = collect_declarations(body).into_iter().collect();
    for param in params {
        declared.insert(param.name.clone());
    }
    let mut scopes = vec![AnalysisScope {
        declared,
        defined: HashSet::new(),
    }];
    // Defaults evaluate in the call scope before the body runs; a
    // reference to a parameter there can still fall back outwards if
    // that parameter was not supplied, so parameters are not yet
    // "defined" while defaults are collected.
    for param in params {
        if let Some(default) = &param.default {
            collector.collect_expr(default, &mut scopes);
        }
    }
    for param in params {
        scopes[0].defined.insert(param.name.clone());
    }
    collector.collect_sequence(body, &mut scopes);
    collector.free
}

// ----- code generation ----------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReturnContext {
    /// Top-level script code: `return` is an error.
    TopLevel,
    /// Inside a generated Gloss function: `return Ok(value)`.
    Function,
    /// Inside a `try` closure in a function: `return Ok(Flow::Return(value))`.
    TryInFunction,
    /// Inside a `try` closure at top level: `return` is an error the
    /// enclosing `try` can catch.
    TryAtTopLevel,
}

struct Codegen {
    /// Generated Rust function definitions, in creation order.
    functions: Vec<String>,
    next_id: usize,
    /// Lexical scopes: Gloss name -> Rust cell variable name.
    scopes: Vec<HashMap<String, String>>,
    return_context: ReturnContext,
}

impl Codegen {
    fn new() -> Codegen {
        Codegen {
            functions: Vec::new(),
            next_id: 0,
            scopes: Vec::new(),
            return_context: ReturnContext::TopLevel,
        }
    }

    fn fresh(&mut self, prefix: &str) -> String {
        let id = self.next_id;
        self.next_id += 1;
        format!("__gloss_{prefix}_{id}")
    }

    /// Cell variables for `name`, innermost scope first.
    fn resolve_chain(&self, name: &str) -> Vec<String> {
        self.scopes
            .iter()
            .rev()
            .filter_map(|scope| scope.get(name).cloned())
            .collect()
    }

    fn resolve_nearest(&self, name: &str) -> Option<String> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    /// Pushes a scope binding each name to a fresh cell variable and
    /// returns the (name, cell) pairs for allocation code emission.
    fn begin_scope(&mut self, names: &[String]) -> Vec<(String, String)> {
        let mut bindings = Vec::new();
        let mut scope = HashMap::new();
        for name in names {
            if scope.contains_key(name) {
                continue;
            }
            let cell = self.fresh("cell");
            scope.insert(name.clone(), cell.clone());
            bindings.push((name.clone(), cell));
        }
        self.scopes.push(scope);
        bindings
    }

    fn end_scope(&mut self) {
        self.scopes.pop();
    }

    fn generate_program(
        &mut self,
        statements: &[Stmt],
        main_line: Option<usize>,
    ) -> Result<String, GlossError> {
        // Global scope: builtins first (so a user declaration of the
        // same name shares the cell and shadows it when it executes),
        // then every top-level declaration.
        let mut names: Vec<String> = Builtin::all()
            .iter()
            .map(|builtin| builtin.name().to_string())
            .collect();
        for name in collect_declarations(statements) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let bindings = self.begin_scope(&names);
        let mut allocation = String::new();
        for (name, cell) in &bindings {
            match Builtin::all().iter().find(|builtin| builtin.name() == name) {
                Some(builtin) => {
                    allocation.push_str(&format!(
                        "    let {cell} = defined_cell(Value::Builtin(Builtin::{builtin:?}));\n"
                    ));
                }
                None => {
                    allocation.push_str(&format!("    let {cell} = new_undefined_cell();\n"));
                }
            }
        }
        let body = self.emit_statements(statements)?;
        let main_call = match main_line {
            Some(line) => {
                let main_cell = self
                    .resolve_nearest("main")
                    .expect("main declaration was collected");
                format!(
                    "    let __gloss_main = read_cells(&[&{main_cell}], \"main\", {line})?;\n    rt.call_value(__gloss_main, &[], {line})?;\n"
                )
            }
            None => String::new(),
        };
        self.end_scope();

        let runtime = RUNTIME_SOURCE
            .lines()
            .map(|line| {
                if let Some(rest) = line.strip_prefix("//!") {
                    format!("//{rest}")
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<String>>()
            .join("\n");

        let mut output = String::new();
        output.push_str(
            "// Generated by `gloss build` — Gloss is Rust rewritten in Rust,\n\
             // without the borrow checker.\n\
             #![allow(dead_code, unused_mut, unused_variables)]\n\n",
        );
        output.push_str(&runtime);
        output.push_str("\n\n// ----- generated Gloss functions -----\n\n");
        for function in &self.functions {
            output.push_str(function);
            output.push('\n');
        }
        output.push_str(&format!(
            "fn gloss_program(rt: &mut Runtime) -> Result<Value, GlossError> {{\n{allocation}{body}{main_call}    Ok(Value::Nil)\n}}\n\n"
        ));
        output.push_str(
            "fn main() {\n    let mut rt = Runtime::with_args(std::env::args().skip(1).collect());\n    if let Err(error) = gloss_program(&mut rt) {\n        eprintln!(\"{error}\");\n        std::process::exit(1);\n    }\n}\n",
        );
        Ok(output)
    }

    fn emit_statements(&mut self, statements: &[Stmt]) -> Result<String, GlossError> {
        let mut code = String::new();
        for statement in statements {
            code.push_str(&self.emit_statement(statement)?);
        }
        Ok(code)
    }

    fn emit_statement(&mut self, statement: &Stmt) -> Result<String, GlossError> {
        match statement {
            Stmt::Expression(expr) => {
                let code = self.emit_expr(expr)?;
                Ok(format!("    let _ = {code};\n"))
            }
            Stmt::Let { name, initializer } => {
                let cell = self.resolve_nearest(name).ok_or_else(|| {
                    GlossError::compile(1, format!("internal: unscoped declaration '{name}'"))
                })?;
                let value = match initializer {
                    Some(expr) => self.emit_expr(expr)?,
                    None => "Value::Nil".to_string(),
                };
                let temp = self.fresh("value");
                Ok(format!(
                    "    {{ let {temp} = {value}; set_cell(&{cell}, {temp}); }}\n"
                ))
            }
            Stmt::Function {
                name,
                params,
                body,
                line: _,
            } => {
                let cell = self.resolve_nearest(name).ok_or_else(|| {
                    GlossError::compile(1, format!("internal: unscoped function '{name}'"))
                })?;
                let value = self.emit_function_value(params, body)?;
                Ok(format!("    set_cell(&{cell}, {value});\n"))
            }
            Stmt::Block(statements) => {
                let names = collect_declarations(statements);
                let bindings = self.begin_scope(&names);
                let mut allocation = String::new();
                for (_, cell) in &bindings {
                    allocation.push_str(&format!("    let {cell} = new_undefined_cell();\n"));
                }
                let body = self.emit_statements(statements)?;
                self.end_scope();
                Ok(format!("    {{\n{allocation}{body}    }}\n"))
            }
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let condition = self.emit_expr(condition)?;
                let then_code = self.emit_statement(then_branch)?;
                let else_code = match else_branch {
                    Some(else_branch) => {
                        format!(" else {{\n{}    }}", self.emit_statement(else_branch)?)
                    }
                    None => String::new(),
                };
                Ok(format!(
                    "    if ({condition}).is_truthy() {{\n{then_code}    }}{else_code}\n"
                ))
            }
            Stmt::While { condition, body } => {
                let condition = self.emit_expr(condition)?;
                let body_code = self.emit_statement(body)?;
                Ok(format!(
                    "    loop {{\n        if !({condition}).is_truthy() {{ break; }}\n{body_code}    }}\n"
                ))
            }
            Stmt::ForIn {
                variable,
                iterable,
                body,
                line,
            } => {
                let iterable = self.emit_expr(iterable)?;
                let items = self.fresh("items");
                let item = self.fresh("item");
                let mut names = vec![variable.clone()];
                let mut extra = Vec::new();
                collect_declarations_from_statement(body, &mut extra);
                for name in extra {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
                let bindings = self.begin_scope(&names);
                let mut allocation = String::new();
                for (name, cell) in &bindings {
                    if name == variable {
                        allocation
                            .push_str(&format!("    let {cell} = defined_cell({item});\n"));
                    } else {
                        allocation
                            .push_str(&format!("    let {cell} = new_undefined_cell();\n"));
                    }
                }
                let body_code = self.emit_statement(body)?;
                self.end_scope();
                Ok(format!(
                    "    {{\n        let {items} = array_items_for({iterable}, {line})?;\n        for {item} in {items} {{\n{allocation}{body_code}        }}\n    }}\n"
                ))
            }
            Stmt::Return { value, line } => {
                let value = match value {
                    Some(expr) => self.emit_expr(expr)?,
                    None => "Value::Nil".to_string(),
                };
                Ok(match self.return_context {
                    ReturnContext::TopLevel | ReturnContext::TryAtTopLevel => {
                        format!(
                            "    return Err(GlossError::runtime({line}, \"'return' outside of a function\"));\n"
                        )
                    }
                    ReturnContext::Function => format!("    return Ok({value});\n"),
                    ReturnContext::TryInFunction => {
                        format!("    return Ok(Flow::Return({value}));\n")
                    }
                })
            }
            Stmt::Try {
                body,
                catch_variable,
                catch_body,
            } => self.emit_try(body, catch_variable, catch_body),
            Stmt::Import { path, line } => Err(GlossError::compile(
                *line,
                format!(
                    "gloss build only supports top-level import; move 'import \"{path}\"' to the top level"
                ),
            )),
        }
    }

    fn emit_try(
        &mut self,
        body: &[Stmt],
        catch_variable: &str,
        catch_body: &[Stmt],
    ) -> Result<String, GlossError> {
        let enclosing = self.return_context;
        // Cells visible here are cloned (same shared Rc) and moved
        // into the try closure, so the closure owns lexical bindings
        // while assignments stay visible afterwards.
        let mut visible_cells: Vec<String> = Vec::new();
        for scope in &self.scopes {
            for cell in scope.values() {
                if !visible_cells.contains(cell) {
                    visible_cells.push(cell.clone());
                }
            }
        }
        visible_cells.sort();
        let mut shadows = String::new();
        for cell in &visible_cells {
            shadows.push_str(&format!("        let {cell} = {cell}.clone();\n"));
        }

        self.return_context = match enclosing {
            ReturnContext::TopLevel | ReturnContext::TryAtTopLevel => ReturnContext::TryAtTopLevel,
            ReturnContext::Function | ReturnContext::TryInFunction => ReturnContext::TryInFunction,
        };
        let names = collect_declarations(body);
        let bindings = self.begin_scope(&names);
        let mut allocation = String::new();
        for (_, cell) in &bindings {
            allocation.push_str(&format!("    let {cell} = new_undefined_cell();\n"));
        }
        let body_code = self.emit_statements(body)?;
        self.end_scope();
        self.return_context = enclosing;

        let error_temp = self.fresh("error");
        let value_temp = self.fresh("value");
        let mut catch_names = vec![catch_variable.to_string()];
        for name in collect_declarations(catch_body) {
            if !catch_names.contains(&name) {
                catch_names.push(name);
            }
        }
        let catch_bindings = self.begin_scope(&catch_names);
        let mut catch_allocation = String::new();
        for (name, cell) in &catch_bindings {
            if name == catch_variable {
                catch_allocation.push_str(&format!(
                    "    let {cell} = defined_cell(Value::Str({error_temp}.message.clone()));\n"
                ));
            } else {
                catch_allocation.push_str(&format!("    let {cell} = new_undefined_cell();\n"));
            }
        }
        let catch_code = self.emit_statements(catch_body)?;
        self.end_scope();

        let propagate = match enclosing {
            ReturnContext::Function => format!("return Ok({value_temp});"),
            ReturnContext::TryInFunction => format!("return Ok(Flow::Return({value_temp}));"),
            ReturnContext::TopLevel | ReturnContext::TryAtTopLevel => {
                "return Err(GlossError::runtime(1, \"'return' outside of a function\"));"
                    .to_string()
            }
        };

        Ok(format!(
            "    match {{\n{shadows}        let rt = &mut *rt;\n        (move || -> Result<Flow, GlossError> {{\n{allocation}{body_code}            Ok(Flow::Continue)\n        }})()\n    }} {{\n        Ok(Flow::Continue) => {{}}\n        Ok(Flow::Return({value_temp})) => {{ {propagate} }}\n        Err({error_temp}) => {{\n{catch_allocation}{catch_code}        }}\n    }}\n"
        ))
    }

    /// Emits a Gloss function as a native Rust function and returns
    /// the expression that creates its function value (capturing the
    /// lexical cells it references).
    fn emit_function_value(
        &mut self,
        params: &[Param],
        body: &[Stmt],
    ) -> Result<String, GlossError> {
        let free_vars = collect_function_free_vars(params, body);

        // Capture chains at the definition site, innermost first.
        let mut capture_exprs: Vec<String> = Vec::new();
        let mut capture_layers: Vec<(String, String)> = Vec::new(); // (name, cell) outermost first
        for name in &free_vars {
            let chain = self.resolve_chain(name);
            let chain: Vec<Option<String>> = if chain.is_empty() {
                vec![None]
            } else {
                chain.into_iter().map(Some).collect()
            };
            let mut layer_cells: Vec<String> = Vec::new();
            for cell in &chain {
                let capture_cell = self.fresh("capture");
                layer_cells.push(capture_cell);
                capture_exprs.push(match cell {
                    Some(cell) => format!("{cell}.clone()"),
                    None => "new_undefined_cell()".to_string(),
                });
            }
            // Push outermost layer first so resolution finds the
            // innermost capture first.
            for capture_cell in layer_cells.iter().rev() {
                capture_layers.push((name.clone(), capture_cell.clone()));
            }
        }
        // Flatten capture cells in the same order as capture_exprs.
        let mut flat_capture_cells: Vec<String> = Vec::new();
        {
            // capture_layers is grouped by free var, outermost first;
            // reverse each group to recover innermost-first order.
            let mut index = 0;
            for name in &free_vars {
                let chain_len = {
                    let chain = self.resolve_chain(name);
                    if chain.is_empty() {
                        1
                    } else {
                        chain.len()
                    }
                };
                let group: Vec<String> = capture_layers[index..index + chain_len]
                    .iter()
                    .map(|(_, cell)| cell.clone())
                    .collect();
                for cell in group.iter().rev() {
                    flat_capture_cells.push(cell.clone());
                }
                index += chain_len;
            }
        }

        let function_id = self.next_id;
        self.next_id += 1;
        let function_name = format!("gloss_function_{function_id}");

        let saved_scopes = std::mem::take(&mut self.scopes);
        let saved_context = self.return_context;
        self.return_context = ReturnContext::Function;
        for (name, cell) in &capture_layers {
            let mut scope = HashMap::new();
            scope.insert(name.clone(), cell.clone());
            self.scopes.push(scope);
        }

        let mut names: Vec<String> = params.iter().map(|param| param.name.clone()).collect();
        for name in collect_declarations(body) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let bindings = self.begin_scope(&names);
        let cell_for = |name: &str| -> String {
            bindings
                .iter()
                .find(|(binding_name, _)| binding_name == name)
                .map(|(_, cell)| cell.clone())
                .expect("parameter binding")
        };

        let mut code = String::new();
        code.push_str(&format!(
            "fn {function_name}(rt: &mut Runtime, captures: &[Cell], args: &[Value], line: usize) -> Result<Value, GlossError> {{\n"
        ));
        for (index, cell) in flat_capture_cells.iter().enumerate() {
            code.push_str(&format!(
                "    let {cell} = captures.get({index}).cloned().unwrap_or_else(new_undefined_cell);\n"
            ));
        }
        for (_, cell) in &bindings {
            code.push_str(&format!("    let {cell} = new_undefined_cell();\n"));
        }

        let total = params.len();
        let required = params
            .iter()
            .filter(|param| param.default.is_none())
            .count();
        code.push_str(&format!(
            "    if args.len() > {total} {{ return Err(GlossError::runtime(line, format!(\"expected at most {total} argument(s) but got {{}}\", args.len()))); }}\n"
        ));
        code.push_str(&format!(
            "    if args.len() < {required} {{ return Err(GlossError::runtime(line, format!(\"expected at least {required} argument(s) but got {{}}\", args.len()))); }}\n"
        ));
        for (index, param) in params.iter().enumerate() {
            let cell = cell_for(&param.name);
            code.push_str(&format!(
                "    if let Some(__gloss_arg) = args.get({index}) {{ set_cell(&{cell}, __gloss_arg.clone()); }}\n"
            ));
        }
        for (index, param) in params.iter().enumerate() {
            let cell = cell_for(&param.name);
            match &param.default {
                Some(default) => {
                    let default_code = self.emit_expr(default)?;
                    let temp = self.fresh("value");
                    code.push_str(&format!(
                        "    if args.len() <= {index} {{ let {temp} = {default_code}; set_cell(&{cell}, {temp}); }}\n"
                    ));
                }
                None => {
                    code.push_str(&format!(
                        "    if args.len() <= {index} {{ return Err(GlossError::runtime(line, \"missing argument for parameter '{}'\")); }}\n",
                        param.name
                    ));
                }
            }
        }

        let body_code = self.emit_statements(body)?;
        code.push_str(&body_code);
        code.push_str("    Ok(Value::Nil)\n}\n");

        self.scopes = saved_scopes;
        self.return_context = saved_context;
        self.functions.push(code);

        let captures_temp = self.fresh("captures");
        Ok(format!(
            "Value::native_function({{ let {captures_temp} = vec![{}]; move |rt, args, line| {function_name}(rt, &{captures_temp}, args, line) }})",
            capture_exprs.join(", ")
        ))
    }

    fn emit_expr(&mut self, expr: &Expr) -> Result<String, GlossError> {
        match expr {
            Expr::Number(number) => Ok(format!("Value::Number({})", number_literal(*number))),
            Expr::Str(text) => Ok(format!("Value::Str({text:?}.to_string())")),
            Expr::Bool(value) => Ok(format!("Value::Bool({value})")),
            Expr::Nil => Ok("Value::Nil".to_string()),
            Expr::Interpolated(parts) => {
                let temp = self.fresh("text");
                let mut code = format!("({{ let mut {temp} = String::new();");
                for part in parts {
                    match part {
                        InterpPart::Text(text) => {
                            code.push_str(&format!(" {temp}.push_str({text:?});"));
                        }
                        InterpPart::Expr(inner) => {
                            let inner = self.emit_expr(inner)?;
                            code.push_str(&format!(" {temp}.push_str(&({inner}).display());"));
                        }
                    }
                }
                code.push_str(&format!(" Value::Str({temp}) }})"));
                Ok(code)
            }
            Expr::Variable { name, line } => {
                let chain = self.resolve_chain(name);
                let refs: Vec<String> = chain.iter().map(|cell| format!("&{cell}")).collect();
                Ok(format!(
                    "read_cells(&[{}], {name:?}, {line})?",
                    refs.join(", ")
                ))
            }
            Expr::Assign { name, value, line } => {
                let chain = self.resolve_chain(name);
                let refs: Vec<String> = chain.iter().map(|cell| format!("&{cell}")).collect();
                let value = self.emit_expr(value)?;
                let temp = self.fresh("value");
                Ok(format!(
                    "({{ let {temp} = {value}; assign_cells(&[{}], {temp}, {name:?}, {line})? }})",
                    refs.join(", ")
                ))
            }
            Expr::IndexAssign {
                object,
                index,
                value,
                line,
            } => {
                let object = self.emit_expr(object)?;
                let index = self.emit_expr(index)?;
                let value = self.emit_expr(value)?;
                let object_temp = self.fresh("object");
                let index_temp = self.fresh("index");
                let value_temp = self.fresh("value");
                Ok(format!(
                    "({{ let {object_temp} = {object}; let {index_temp} = {index}; let {value_temp} = {value}; assign_index({object_temp}, {index_temp}, {value_temp}, {line})? }})"
                ))
            }
            Expr::DotAccess { object, name, line } => {
                let object = self.emit_expr(object)?;
                Ok(format!("dot_access({object}, {name:?}, {line})?"))
            }
            Expr::DotAssign {
                object,
                name,
                value,
                line,
            } => {
                let object = self.emit_expr(object)?;
                let value = self.emit_expr(value)?;
                let object_temp = self.fresh("object");
                let value_temp = self.fresh("value");
                Ok(format!(
                    "({{ let {object_temp} = {object}; let {value_temp} = {value}; dot_assign({object_temp}, {name:?}, {value_temp}, {line})? }})"
                ))
            }
            Expr::CompoundAssign {
                target,
                op,
                value,
                line,
            } => self.emit_compound_assign(target, *op, value, *line),
            Expr::Match {
                scrutinee,
                arms,
                line,
            } => {
                let scrutinee = self.emit_expr(scrutinee)?;
                let subject = self.fresh("subject");
                let mut code = format!("({{ let {subject} = {scrutinee}; ");
                if arms.is_empty() {
                    code.push_str(&format!("match_no_arm({line})? }})"));
                    return Ok(code);
                }
                for (index, arm) in arms.iter().enumerate() {
                    let condition = pattern_condition(&arm.pattern, &subject);
                    let body = match &arm.pattern {
                        Pattern::Binding(name) => {
                            let bindings = self.begin_scope(std::slice::from_ref(name));
                            let cell = bindings[0].1.clone();
                            let body = self.emit_expr(&arm.body)?;
                            self.end_scope();
                            format!("{{ let {cell} = defined_cell({subject}.clone()); {body} }}")
                        }
                        _ => self.emit_expr(&arm.body)?,
                    };
                    if index == 0 {
                        code.push_str(&format!("if {condition} {{ {body} }}"));
                    } else {
                        code.push_str(&format!(" else if {condition} {{ {body} }}"));
                    }
                }
                code.push_str(&format!(" else {{ match_no_arm({line})? }} }})"));
                Ok(code)
            }
            Expr::Binary {
                left,
                op,
                right,
                line,
            } => {
                let left = self.emit_expr(left)?;
                let right = self.emit_expr(right)?;
                let left_temp = self.fresh("left");
                let right_temp = self.fresh("right");
                Ok(format!(
                    "({{ let {left_temp} = {left}; let {right_temp} = {right}; binary_op({left_temp}, BinaryOp::{op:?}, {right_temp}, {line})? }})"
                ))
            }
            Expr::Logical { left, op, right } => {
                let left = self.emit_expr(left)?;
                let right = self.emit_expr(right)?;
                let temp = self.fresh("value");
                Ok(match op {
                    LogicalOp::And => format!(
                        "({{ let {temp} = {left}; if !{temp}.is_truthy() {{ Value::Bool(false) }} else {{ Value::Bool(({right}).is_truthy()) }} }})"
                    ),
                    LogicalOp::Or => format!(
                        "({{ let {temp} = {left}; if {temp}.is_truthy() {{ Value::Bool(true) }} else {{ Value::Bool(({right}).is_truthy()) }} }})"
                    ),
                })
            }
            Expr::Unary { op, right, line } => {
                let right = self.emit_expr(right)?;
                Ok(match op {
                    UnaryOp::Not => format!("Value::Bool(!({right}).is_truthy())"),
                    UnaryOp::Negate => format!("negate({right}, {line})?"),
                })
            }
            Expr::Call {
                callee,
                arguments,
                line,
            } => {
                let callee = self.emit_expr(callee)?;
                let callee_temp = self.fresh("callee");
                let mut code = format!("({{ let {callee_temp} = {callee};");
                let mut arg_temps = Vec::new();
                for argument in arguments {
                    let argument = self.emit_expr(argument)?;
                    let temp = self.fresh("arg");
                    code.push_str(&format!(" let {temp} = {argument};"));
                    arg_temps.push(temp);
                }
                code.push_str(&format!(
                    " rt.call_value({callee_temp}, &[{}], {line})? }})",
                    arg_temps.join(", ")
                ));
                Ok(code)
            }
            Expr::Index {
                object,
                index,
                line,
            } => {
                let object = self.emit_expr(object)?;
                let index = self.emit_expr(index)?;
                let object_temp = self.fresh("object");
                let index_temp = self.fresh("index");
                Ok(format!(
                    "({{ let {object_temp} = {object}; let {index_temp} = {index}; read_index({object_temp}, {index_temp}, {line})? }})"
                ))
            }
            Expr::ArrayLiteral(elements) => {
                let mut code = "({".to_string();
                let mut temps = Vec::new();
                for element in elements {
                    let element = self.emit_expr(element)?;
                    let temp = self.fresh("value");
                    code.push_str(&format!(" let {temp} = {element};"));
                    temps.push(temp);
                }
                code.push_str(&format!(" Value::array(vec![{}]) }})", temps.join(", ")));
                Ok(code)
            }
            Expr::ArrayRepeat { value, count, line } => {
                let value = self.emit_expr(value)?;
                let count = self.emit_expr(count)?;
                let value_temp = self.fresh("value");
                let count_temp = self.fresh("count");
                Ok(format!(
                    "({{ let {value_temp} = {value}; let {count_temp} = {count}; repeat_value({value_temp}, {count_temp}, {line})? }})"
                ))
            }
            Expr::MapLiteral(entries) => {
                let mut code = "({".to_string();
                let mut pairs = Vec::new();
                for (key, value) in entries {
                    let value = self.emit_expr(value)?;
                    let temp = self.fresh("value");
                    code.push_str(&format!(" let {temp} = {value};"));
                    pairs.push(format!("({key:?}.to_string(), {temp})"));
                }
                code.push_str(&format!(" Value::map(vec![{}]) }})", pairs.join(", ")));
                Ok(code)
            }
            Expr::Function { params, body } => self.emit_function_value(params, body),
        }
    }

    fn emit_compound_assign(
        &mut self,
        target: &Expr,
        op: BinaryOp,
        value: &Expr,
        line: usize,
    ) -> Result<String, GlossError> {
        match target {
            Expr::Variable {
                name,
                line: var_line,
            } => {
                let chain = self.resolve_chain(name);
                let refs: Vec<String> = chain.iter().map(|cell| format!("&{cell}")).collect();
                let value = self.emit_expr(value)?;
                let current = self.fresh("current");
                let rhs = self.fresh("value");
                let new_value = self.fresh("value");
                Ok(format!(
                    "({{ let {current} = read_cells(&[{}], {name:?}, {var_line})?; let {rhs} = {value}; let {new_value} = binary_op({current}, BinaryOp::{op:?}, {rhs}, {line})?; assign_cells(&[{}], {new_value}, {name:?}, {var_line})? }})",
                    refs.join(", "),
                    refs.join(", ")
                ))
            }
            Expr::Index {
                object,
                index,
                line: index_line,
            } => {
                let object = self.emit_expr(object)?;
                let index = self.emit_expr(index)?;
                let value = self.emit_expr(value)?;
                let object_temp = self.fresh("object");
                let index_temp = self.fresh("index");
                let current = self.fresh("current");
                let rhs = self.fresh("value");
                let new_value = self.fresh("value");
                Ok(format!(
                    "({{ let {object_temp} = {object}; let {index_temp} = {index}; let {current} = read_index({object_temp}.clone(), {index_temp}.clone(), {index_line})?; let {rhs} = {value}; let {new_value} = binary_op({current}, BinaryOp::{op:?}, {rhs}, {line})?; assign_index({object_temp}, {index_temp}, {new_value}, {index_line})? }})"
                ))
            }
            Expr::DotAccess {
                object,
                name,
                line: dot_line,
            } => {
                let object = self.emit_expr(object)?;
                let value = self.emit_expr(value)?;
                let object_temp = self.fresh("object");
                let current = self.fresh("current");
                let rhs = self.fresh("value");
                let new_value = self.fresh("value");
                Ok(format!(
                    "({{ let {object_temp} = {object}; let {current} = dot_access({object_temp}.clone(), {name:?}, {dot_line})?; let {rhs} = {value}; let {new_value} = binary_op({current}, BinaryOp::{op:?}, {rhs}, {line})?; dot_assign({object_temp}, {name:?}, {new_value}, {dot_line})? }})"
                ))
            }
            _ => Err(GlossError::compile(
                line,
                "invalid compound assignment target",
            )),
        }
    }
}

fn pattern_condition(pattern: &Pattern, subject: &str) -> String {
    match pattern {
        Pattern::Number(expected) => {
            format!(
                "matches!(&{subject}, Value::Number(__gloss_actual) if *__gloss_actual == {})",
                number_literal(*expected)
            )
        }
        Pattern::Str(expected) => {
            format!(
                "matches!(&{subject}, Value::Str(__gloss_actual) if __gloss_actual == {expected:?})"
            )
        }
        Pattern::Bool(expected) => {
            format!("matches!(&{subject}, Value::Bool({expected}))")
        }
        Pattern::Nil => format!("matches!(&{subject}, Value::Nil)"),
        Pattern::Wildcard | Pattern::Binding(_) => "true".to_string(),
    }
}

fn number_literal(number: f64) -> String {
    if number.is_nan() {
        "f64::NAN".to_string()
    } else if number.is_infinite() {
        if number > 0.0 {
            "f64::INFINITY".to_string()
        } else {
            "f64::NEG_INFINITY".to_string()
        }
    } else {
        format!("{number:?}")
    }
}

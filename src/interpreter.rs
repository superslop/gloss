//! Interpreter: walks the AST and executes it (a tree-walk interpreter).
//!
//! The interpreter owns the global environment (kept between
//! `interpret` calls, which is what makes the REPL keep its
//! variables), the current environment, and an output buffer that
//! `print` writes into. Value operations and the builtin standard
//! library live in `gloss_runtime`, shared with compiled programs, so
//! interpreted and native execution cannot drift apart.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use crate::ast::{Expr, InterpPart, LogicalOp, Pattern, Stmt, UnaryOp};
use crate::environment::Environment;
use crate::error::GlossError;
use crate::gloss_runtime::{self, BuiltinHost, Runtime};
use crate::lexer;
use crate::parser;
use crate::value::{Builtin, FunctionKind, InterpretedFunction, Value};

/// Internal control flow: executing code can either fail with an error
/// or bail out of a function with a `return` value.
enum Control {
    Error(GlossError),
    Return(Value),
}

impl From<GlossError> for Control {
    fn from(error: GlossError) -> Control {
        Control::Error(error)
    }
}

type EvalResult<T> = Result<T, Control>;

pub struct Interpreter {
    globals: Rc<RefCell<Environment>>,
    environment: Rc<RefCell<Environment>>,
    output: String,
    call_depth: usize,
    /// Directory that relative `import` paths start from. Set by the
    /// CLI to the main script's directory.
    base_dir: Option<PathBuf>,
    /// Arguments exposed to Gloss code through the `args()` builtin.
    script_args: Vec<String>,
    /// Canonical paths of files currently being imported, used to
    /// detect import cycles.
    import_stack: Vec<PathBuf>,
}

impl Default for Interpreter {
    fn default() -> Interpreter {
        Interpreter::new()
    }
}

impl Interpreter {
    /// Creates an interpreter with a fresh global environment that has
    /// all the builtin functions (the standard library) defined.
    pub fn new() -> Interpreter {
        let globals = Environment::new_global();
        {
            let mut global_env = globals.borrow_mut();
            for builtin in Builtin::all() {
                global_env.define(builtin.name(), Value::Builtin(builtin));
            }
        }
        Interpreter {
            environment: globals.clone(),
            globals,
            output: String::new(),
            call_depth: 0,
            base_dir: None,
            script_args: Vec::new(),
            import_stack: Vec::new(),
        }
    }

    /// Sets the directory that relative `import` paths resolve against.
    pub fn set_base_dir(&mut self, dir: PathBuf) {
        self.base_dir = Some(dir);
    }

    /// Sets the argument list returned by the `args()` builtin.
    pub fn set_args(&mut self, args: Vec<String>) {
        self.script_args = args;
    }

    /// Runs one chunk of Gloss source. The global environment and the
    /// output buffer are kept, so calling this repeatedly behaves like
    /// one long session (used by the REPL).
    ///
    /// Rust-style entry point: if the chunk declares a top-level
    /// `fn main()`, it is called automatically after the chunk's
    /// top-level statements have run. Plain top-level scripts without
    /// a `main` keep working exactly as before.
    pub fn interpret(&mut self, source: &str) -> Result<(), GlossError> {
        let tokens = lexer::tokenize(source)?;
        let statements = parser::parse(tokens)?;
        let main_line = statements.iter().find_map(|statement| match statement {
            Stmt::Function { name, line, .. } if name == "main" => Some(*line),
            _ => None,
        });
        for statement in &statements {
            match self.execute(statement) {
                Ok(()) => {}
                Err(Control::Error(error)) => return Err(error),
                Err(Control::Return(_)) => {
                    return Err(GlossError::runtime(1, "'return' outside of a function"));
                }
            }
        }
        if let Some(line) = main_line {
            let main = self.globals.borrow().get("main");
            if let Some(main) = main {
                match self.call_value(main, &[], line) {
                    Ok(_) => {}
                    Err(Control::Error(error)) => return Err(error),
                    Err(Control::Return(_)) => {
                        return Err(GlossError::runtime(line, "'return' outside of a function"));
                    }
                }
            }
        }
        Ok(())
    }

    /// Everything printed so far.
    pub fn output(&self) -> &str {
        &self.output
    }

    /// Returns everything printed so far and clears the buffer.
    pub fn take_output(&mut self) -> String {
        std::mem::take(&mut self.output)
    }

    /// The global environment (exposed for tests and debugging).
    pub fn globals(&self) -> Rc<RefCell<Environment>> {
        self.globals.clone()
    }

    // ----- statements ------------------------------------------------------

    fn execute(&mut self, statement: &Stmt) -> EvalResult<()> {
        match statement {
            Stmt::Expression(expr) => {
                self.evaluate(expr)?;
                Ok(())
            }
            Stmt::Let { name, initializer } => {
                let value = match initializer {
                    Some(expr) => self.evaluate(expr)?,
                    None => Value::Nil,
                };
                self.environment.borrow_mut().define(name, value);
                Ok(())
            }
            Stmt::Block(statements) => {
                let child = Environment::new_child(self.environment.clone());
                self.execute_block(statements, child)
            }
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let condition_value = self.evaluate(condition)?;
                if condition_value.is_truthy() {
                    self.execute(then_branch)
                } else if let Some(else_branch) = else_branch {
                    self.execute(else_branch)
                } else {
                    Ok(())
                }
            }
            Stmt::While { condition, body } => {
                loop {
                    let condition_value = self.evaluate(condition)?;
                    if !condition_value.is_truthy() {
                        break;
                    }
                    self.execute(body)?;
                }
                Ok(())
            }
            Stmt::ForIn {
                variable,
                iterable,
                body,
                line,
            } => {
                let iterable_value = self.evaluate(iterable)?;
                let items = gloss_runtime::array_items_for(iterable_value, *line)?;
                for item in items {
                    let loop_env = Environment::new_child(self.environment.clone());
                    loop_env.borrow_mut().define(variable, item);
                    let previous = std::mem::replace(&mut self.environment, loop_env);
                    let result = self.execute(body);
                    self.environment = previous;
                    result?;
                }
                Ok(())
            }
            Stmt::Function {
                name,
                params,
                body,
                line: _,
            } => {
                let function = InterpretedFunction {
                    params: params.clone(),
                    body: body.clone(),
                    closure: self.environment.clone(),
                };
                self.environment
                    .borrow_mut()
                    .define(name, function.into_value());
                Ok(())
            }
            Stmt::Return { value, line } => {
                if self.call_depth == 0 {
                    return Err(GlossError::runtime(*line, "'return' outside of a function").into());
                }
                let return_value = match value {
                    Some(expr) => self.evaluate(expr)?,
                    None => Value::Nil,
                };
                Err(Control::Return(return_value))
            }
            Stmt::Try {
                body,
                catch_variable,
                catch_body,
            } => {
                let try_env = Environment::new_child(self.environment.clone());
                let result = self.execute_block(body, try_env);
                match result {
                    Err(Control::Error(error)) => {
                        let catch_env = Environment::new_child(self.environment.clone());
                        catch_env
                            .borrow_mut()
                            .define(catch_variable, Value::Str(error.message.clone()));
                        self.execute_block(catch_body, catch_env)
                    }
                    other => other,
                }
            }
            Stmt::Import { path, line } => self.execute_import(path, *line),
        }
    }

    /// Executes an `import "path"` statement in the global
    /// environment. Relative paths resolve against the importing
    /// file's directory; import cycles are a runtime error. An
    /// imported file's `fn main` is defined but not auto-called.
    fn execute_import(&mut self, import_path: &str, line: usize) -> EvalResult<()> {
        let requested = PathBuf::from(import_path);
        let resolved = if requested.is_absolute() {
            requested
        } else if let Some(base) = &self.base_dir {
            base.join(requested)
        } else {
            requested
        };

        let canonical = match std::fs::canonicalize(&resolved) {
            Ok(path) => path,
            Err(error) => {
                return Err(GlossError::runtime(
                    line,
                    format!("cannot import '{import_path}': {error}"),
                )
                .into());
            }
        };
        if self.import_stack.contains(&canonical) {
            return Err(GlossError::runtime(
                line,
                format!("import cycle detected at '{import_path}'"),
            )
            .into());
        }
        let source = match std::fs::read_to_string(&canonical) {
            Ok(source) => source,
            Err(error) => {
                return Err(GlossError::runtime(
                    line,
                    format!("cannot import '{import_path}': {error}"),
                )
                .into());
            }
        };
        let tokens = lexer::tokenize(&source)?;
        let statements = parser::parse(tokens)?;

        self.import_stack.push(canonical.clone());
        let previous_base = self.base_dir.clone();
        if let Some(parent) = canonical.parent() {
            self.base_dir = Some(parent.to_path_buf());
        }
        let previous_env = std::mem::replace(&mut self.environment, self.globals.clone());
        let mut result = Ok(());
        for statement in &statements {
            if let Err(control) = self.execute(statement) {
                result = Err(control);
                break;
            }
        }
        self.environment = previous_env;
        self.base_dir = previous_base;
        self.import_stack.pop();
        result
    }

    /// Runs statements inside `env`, restoring the previous
    /// environment afterwards.
    fn execute_block(
        &mut self,
        statements: &[Stmt],
        env: Rc<RefCell<Environment>>,
    ) -> EvalResult<()> {
        let previous = std::mem::replace(&mut self.environment, env);
        let mut result = Ok(());
        for statement in statements {
            match self.execute(statement) {
                Ok(()) => {}
                Err(control) => {
                    result = Err(control);
                    break;
                }
            }
        }
        self.environment = previous;
        result
    }

    // ----- expressions -------------------------------------------------------

    fn evaluate(&mut self, expr: &Expr) -> EvalResult<Value> {
        match expr {
            Expr::Number(number) => Ok(Value::Number(*number)),
            Expr::Str(text) => Ok(Value::Str(text.clone())),
            Expr::Interpolated(parts) => {
                let mut result = String::new();
                for part in parts {
                    match part {
                        InterpPart::Text(text) => result.push_str(text),
                        InterpPart::Expr(inner) => {
                            let value = self.evaluate(inner)?;
                            result.push_str(&value.display());
                        }
                    }
                }
                Ok(Value::Str(result))
            }
            Expr::Bool(value) => Ok(Value::Bool(*value)),
            Expr::Nil => Ok(Value::Nil),

            Expr::Variable { name, line } => {
                let value = self.environment.borrow().get(name);
                match value {
                    Some(value) => Ok(value),
                    None => Err(
                        GlossError::runtime(*line, format!("undefined variable '{name}'")).into(),
                    ),
                }
            }

            Expr::Assign { name, value, line } => {
                let new_value = self.evaluate(value)?;
                let assigned = self
                    .environment
                    .borrow_mut()
                    .assign(name, new_value.clone());
                if assigned {
                    Ok(new_value)
                } else {
                    Err(GlossError::runtime(
                        *line,
                        format!("cannot assign to undefined variable '{name}' (declare it with 'let' first)"),
                    )
                    .into())
                }
            }

            Expr::IndexAssign {
                object,
                index,
                value,
                line,
            } => {
                let object_value = self.evaluate(object)?;
                let index_value = self.evaluate(index)?;
                let new_value = self.evaluate(value)?;
                Ok(gloss_runtime::assign_index(
                    object_value,
                    index_value,
                    new_value,
                    *line,
                )?)
            }

            Expr::DotAccess { object, name, line } => {
                let object_value = self.evaluate(object)?;
                Ok(gloss_runtime::dot_access(object_value, name, *line)?)
            }

            Expr::DotAssign {
                object,
                name,
                value,
                line,
            } => {
                let object_value = self.evaluate(object)?;
                let new_value = self.evaluate(value)?;
                Ok(gloss_runtime::dot_assign(
                    object_value,
                    name,
                    new_value,
                    *line,
                )?)
            }

            Expr::CompoundAssign {
                target,
                op,
                value,
                line,
            } => self.evaluate_compound_assign(target, *op, value, *line),

            Expr::Match {
                scrutinee,
                arms,
                line,
            } => {
                let subject = self.evaluate(scrutinee)?;
                for arm in arms {
                    let binding = match &arm.pattern {
                        Pattern::Wildcard => Some(None),
                        Pattern::Binding(name) => Some(Some((name.clone(), subject.clone()))),
                        Pattern::Nil => {
                            if matches!(subject, Value::Nil) {
                                Some(None)
                            } else {
                                None
                            }
                        }
                        Pattern::Bool(expected) => match &subject {
                            Value::Bool(actual) if actual == expected => Some(None),
                            _ => None,
                        },
                        Pattern::Number(expected) => match &subject {
                            Value::Number(actual) if actual == expected => Some(None),
                            _ => None,
                        },
                        Pattern::Str(expected) => match &subject {
                            Value::Str(actual) if actual == expected => Some(None),
                            _ => None,
                        },
                    };
                    if let Some(binding) = binding {
                        if let Some((name, value)) = binding {
                            let arm_env = Environment::new_child(self.environment.clone());
                            arm_env.borrow_mut().define(&name, value);
                            let previous = std::mem::replace(&mut self.environment, arm_env);
                            let result = self.evaluate(&arm.body);
                            self.environment = previous;
                            return result;
                        }
                        return self.evaluate(&arm.body);
                    }
                }
                Err(GlossError::runtime(
                    *line,
                    "no pattern matched in match expression (add a '_' arm to handle other values)",
                )
                .into())
            }

            Expr::Binary {
                left,
                op,
                right,
                line,
            } => {
                let left_value = self.evaluate(left)?;
                let right_value = self.evaluate(right)?;
                Ok(gloss_runtime::binary_op(
                    left_value,
                    *op,
                    right_value,
                    *line,
                )?)
            }

            Expr::Logical { left, op, right } => {
                let left_value = self.evaluate(left)?;
                match op {
                    LogicalOp::And => {
                        if !left_value.is_truthy() {
                            return Ok(Value::Bool(false));
                        }
                        let right_value = self.evaluate(right)?;
                        Ok(Value::Bool(right_value.is_truthy()))
                    }
                    LogicalOp::Or => {
                        if left_value.is_truthy() {
                            return Ok(Value::Bool(true));
                        }
                        let right_value = self.evaluate(right)?;
                        Ok(Value::Bool(right_value.is_truthy()))
                    }
                }
            }

            Expr::Unary { op, right, line } => {
                let value = self.evaluate(right)?;
                match op {
                    UnaryOp::Not => Ok(Value::Bool(!value.is_truthy())),
                    UnaryOp::Negate => Ok(gloss_runtime::negate(value, *line)?),
                }
            }

            Expr::Call {
                callee,
                arguments,
                line,
            } => {
                let callee_value = self.evaluate(callee)?;
                let mut argument_values = Vec::new();
                for argument in arguments {
                    argument_values.push(self.evaluate(argument)?);
                }
                self.call_value(callee_value, &argument_values, *line)
            }

            Expr::Index {
                object,
                index,
                line,
            } => {
                let object_value = self.evaluate(object)?;
                let index_value = self.evaluate(index)?;
                Ok(gloss_runtime::read_index(object_value, index_value, *line)?)
            }

            Expr::ArrayLiteral(elements) => {
                let mut values = Vec::new();
                for element in elements {
                    values.push(self.evaluate(element)?);
                }
                Ok(Value::array(values))
            }

            Expr::ArrayRepeat { value, count, line } => {
                let repeated = self.evaluate(value)?;
                let count_value = self.evaluate(count)?;
                Ok(gloss_runtime::repeat_value(repeated, count_value, *line)?)
            }

            Expr::MapLiteral(entries) => {
                let mut pairs = Vec::new();
                for (key, value_expr) in entries {
                    let value = self.evaluate(value_expr)?;
                    pairs.push((key.clone(), value));
                }
                Ok(Value::map(pairs))
            }

            Expr::Function { params, body } => {
                let function = InterpretedFunction {
                    params: params.clone(),
                    body: body.clone(),
                    closure: self.environment.clone(),
                };
                Ok(function.into_value())
            }
        }
    }

    /// `target op= value`: reads the target once, combines, writes back.
    fn evaluate_compound_assign(
        &mut self,
        target: &Expr,
        op: crate::ast::BinaryOp,
        value: &Expr,
        line: usize,
    ) -> EvalResult<Value> {
        match target {
            Expr::Variable {
                name,
                line: var_line,
            } => {
                let current = self.evaluate(target)?;
                let rhs = self.evaluate(value)?;
                let new_value = gloss_runtime::binary_op(current, op, rhs, line)?;
                let assigned = self
                    .environment
                    .borrow_mut()
                    .assign(name, new_value.clone());
                if assigned {
                    Ok(new_value)
                } else {
                    Err(GlossError::runtime(
                        *var_line,
                        format!("cannot assign to undefined variable '{name}' (declare it with 'let' first)"),
                    )
                    .into())
                }
            }
            Expr::Index {
                object,
                index,
                line: index_line,
            } => {
                let object_value = self.evaluate(object)?;
                let index_value = self.evaluate(index)?;
                let current = gloss_runtime::read_index(
                    object_value.clone(),
                    index_value.clone(),
                    *index_line,
                )?;
                let rhs = self.evaluate(value)?;
                let new_value = gloss_runtime::binary_op(current, op, rhs, line)?;
                Ok(gloss_runtime::assign_index(
                    object_value,
                    index_value,
                    new_value,
                    *index_line,
                )?)
            }
            Expr::DotAccess {
                object,
                name,
                line: dot_line,
            } => {
                let object_value = self.evaluate(object)?;
                let current = gloss_runtime::dot_access(object_value.clone(), name, *dot_line)?;
                let rhs = self.evaluate(value)?;
                let new_value = gloss_runtime::binary_op(current, op, rhs, line)?;
                Ok(gloss_runtime::dot_assign(
                    object_value,
                    name,
                    new_value,
                    *dot_line,
                )?)
            }
            _ => Err(GlossError::runtime(line, "invalid compound assignment target").into()),
        }
    }

    fn call_value(&mut self, callee: Value, arguments: &[Value], line: usize) -> EvalResult<Value> {
        match callee {
            Value::Builtin(builtin) => {
                Ok(gloss_runtime::call_builtin(self, builtin, arguments, line)?)
            }
            Value::Function(function) => match &function.kind {
                FunctionKind::Native(native) => {
                    // A native function called from the interpreter
                    // prints into a buffer so output stays captured.
                    let mut runtime = Runtime::buffered(self.script_args.clone());
                    let result = native.call(&mut runtime, arguments, line);
                    self.output.push_str(&runtime.take_output());
                    Ok(result?)
                }
                FunctionKind::Interpreted(payload) => {
                    let function = payload
                        .downcast_ref::<InterpretedFunction>()
                        .expect("interpreted function payload")
                        .clone();
                    self.call_interpreted(&function, arguments, line)
                }
            },
            other => Err(GlossError::runtime(
                line,
                format!("can only call a function, got {}", other.type_name()),
            )
            .into()),
        }
    }

    fn call_interpreted(
        &mut self,
        function: &InterpretedFunction,
        arguments: &[Value],
        line: usize,
    ) -> EvalResult<Value> {
        let total = function.params.len();
        let required = function
            .params
            .iter()
            .filter(|param| param.default.is_none())
            .count();
        if arguments.len() > total {
            return Err(GlossError::runtime(
                line,
                format!(
                    "expected at most {total} argument(s) but got {}",
                    arguments.len()
                ),
            )
            .into());
        }
        if arguments.len() < required {
            return Err(GlossError::runtime(
                line,
                format!(
                    "expected at least {required} argument(s) but got {}",
                    arguments.len()
                ),
            )
            .into());
        }
        let call_env = Environment::new_child(function.closure.clone());
        {
            let mut borrowed = call_env.borrow_mut();
            for (param, argument) in function.params.iter().zip(arguments.iter()) {
                borrowed.define(&param.name, argument.clone());
            }
        }
        for param in function.params.iter().skip(arguments.len()) {
            let default = match &param.default {
                Some(default) => default,
                None => {
                    return Err(GlossError::runtime(
                        line,
                        format!("missing argument for parameter '{}'", param.name),
                    )
                    .into());
                }
            };
            let previous = std::mem::replace(&mut self.environment, call_env.clone());
            let value = self.evaluate(default);
            self.environment = previous;
            let value = value?;
            call_env.borrow_mut().define(&param.name, value);
        }
        self.call_depth += 1;
        let result = self.execute_block(&function.body, call_env);
        self.call_depth -= 1;
        match result {
            Ok(()) => Ok(Value::Nil),
            Err(Control::Return(value)) => Ok(value),
            Err(Control::Error(error)) => Err(Control::Error(error)),
        }
    }
}

/// Lets the shared builtin library print into the interpreter's
/// output buffer and call back into interpreted functions.
impl BuiltinHost for Interpreter {
    fn print_line(&mut self, text: &str) {
        self.output.push_str(text);
        self.output.push('\n');
    }

    fn script_args(&self) -> Vec<String> {
        self.script_args.clone()
    }

    fn call_value(
        &mut self,
        callee: Value,
        arguments: &[Value],
        line: usize,
    ) -> Result<Value, GlossError> {
        match Interpreter::call_value(self, callee, arguments, line) {
            Ok(value) => Ok(value),
            Err(Control::Error(error)) => Err(error),
            Err(Control::Return(_)) => {
                Err(GlossError::runtime(line, "'return' outside of a function"))
            }
        }
    }
}

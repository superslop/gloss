//! Reusable Gloss runtime shared by the interpreter and by native
//! programs produced by `gloss build`.
//!
//! This file is deliberately self-contained: the Rust code generator
//! embeds its source verbatim at the top of every generated `.rs`
//! file, so a compiled Gloss program needs no Gloss crate at runtime.
//! It therefore must not reference other modules in this crate.
//!
//! The runtime owns the dynamic `Value` type, `GlossError`, the
//! builtin standard library, and the operations whose semantics must
//! be identical under interpretation and native compilation.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

/// Which stage produced an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Lex,
    Parse,
    Runtime,
    Compile,
}

impl ErrorKind {
    pub fn label(&self) -> &'static str {
        match self {
            ErrorKind::Lex => "Lex error",
            ErrorKind::Parse => "Parse error",
            ErrorKind::Runtime => "Runtime error",
            ErrorKind::Compile => "Compile error",
        }
    }
}

/// A single Gloss error with a line number and a human-readable message.
#[derive(Debug, Clone, PartialEq)]
pub struct GlossError {
    pub kind: ErrorKind,
    pub line: usize,
    pub message: String,
}

impl GlossError {
    pub fn lex(line: usize, message: impl Into<String>) -> GlossError {
        GlossError {
            kind: ErrorKind::Lex,
            line,
            message: message.into(),
        }
    }

    pub fn parse(line: usize, message: impl Into<String>) -> GlossError {
        GlossError {
            kind: ErrorKind::Parse,
            line,
            message: message.into(),
        }
    }

    pub fn runtime(line: usize, message: impl Into<String>) -> GlossError {
        GlossError {
            kind: ErrorKind::Runtime,
            line,
            message: message.into(),
        }
    }

    pub fn compile(line: usize, message: impl Into<String>) -> GlossError {
        GlossError {
            kind: ErrorKind::Compile,
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for GlossError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at line {}: {}",
            self.kind.label(),
            self.line,
            self.message
        )
    }
}

impl std::error::Error for GlossError {}

/// Binary operators that need both operands evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

/// Built-in functions provided by Gloss itself (the standard library).
/// They are ordinary global values, so user code can pass them to
/// `map`/`filter`/`reduce` or shadow them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Print,
    Len,
    Push,
    Type,
    Str,
    Num,
    Upper,
    Lower,
    Trim,
    Contains,
    Split,
    Join,
    Abs,
    Floor,
    Ceil,
    Round,
    Sqrt,
    Min,
    Max,
    Range,
    Map,
    Filter,
    Reduce,
    ReadFile,
    WriteFile,
    Args,
}

impl Builtin {
    pub fn name(&self) -> &'static str {
        match self {
            Builtin::Print => "print",
            Builtin::Len => "len",
            Builtin::Push => "push",
            Builtin::Type => "type",
            Builtin::Str => "str",
            Builtin::Num => "num",
            Builtin::Upper => "upper",
            Builtin::Lower => "lower",
            Builtin::Trim => "trim",
            Builtin::Contains => "contains",
            Builtin::Split => "split",
            Builtin::Join => "join",
            Builtin::Abs => "abs",
            Builtin::Floor => "floor",
            Builtin::Ceil => "ceil",
            Builtin::Round => "round",
            Builtin::Sqrt => "sqrt",
            Builtin::Min => "min",
            Builtin::Max => "max",
            Builtin::Range => "range",
            Builtin::Map => "map",
            Builtin::Filter => "filter",
            Builtin::Reduce => "reduce",
            Builtin::ReadFile => "read_file",
            Builtin::WriteFile => "write_file",
            Builtin::Args => "args",
        }
    }

    /// Every builtin, for registering them all as globals.
    pub fn all() -> Vec<Builtin> {
        vec![
            Builtin::Print,
            Builtin::Len,
            Builtin::Push,
            Builtin::Type,
            Builtin::Str,
            Builtin::Num,
            Builtin::Upper,
            Builtin::Lower,
            Builtin::Trim,
            Builtin::Contains,
            Builtin::Split,
            Builtin::Join,
            Builtin::Abs,
            Builtin::Floor,
            Builtin::Ceil,
            Builtin::Round,
            Builtin::Sqrt,
            Builtin::Min,
            Builtin::Max,
            Builtin::Range,
            Builtin::Map,
            Builtin::Filter,
            Builtin::Reduce,
            Builtin::ReadFile,
            Builtin::WriteFile,
            Builtin::Args,
        ]
    }
}

/// A native (compiled) Gloss function: a Rust closure produced by the
/// code generator. Captured Gloss variables live inside the closure as
/// shared cells.
/// Signature of a compiled Gloss function.
pub type NativeCallable = dyn Fn(&mut Runtime, &[Value], usize) -> Result<Value, GlossError>;

pub struct NativeFunction {
    callable: Rc<NativeCallable>,
}

impl NativeFunction {
    pub fn new<F>(callable: F) -> NativeFunction
    where
        F: Fn(&mut Runtime, &[Value], usize) -> Result<Value, GlossError> + 'static,
    {
        NativeFunction {
            callable: Rc::new(callable),
        }
    }

    pub fn call(
        &self,
        runtime: &mut Runtime,
        arguments: &[Value],
        line: usize,
    ) -> Result<Value, GlossError> {
        (self.callable)(runtime, arguments, line)
    }
}

impl fmt::Debug for NativeFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<function>")
    }
}

/// The two ways a Gloss function value can be implemented. The
/// interpreter stores its AST-plus-closure payload as an opaque
/// `Any`; compiled programs store a native Rust closure. Keeping the
/// interpreted payload opaque is what lets this file stay standalone.
pub enum FunctionKind {
    Native(NativeFunction),
    Interpreted(Rc<dyn Any>),
}

/// A user-defined Gloss function value.
pub struct FunctionValue {
    pub kind: FunctionKind,
}

impl FunctionValue {
    pub fn native<F>(callable: F) -> FunctionValue
    where
        F: Fn(&mut Runtime, &[Value], usize) -> Result<Value, GlossError> + 'static,
    {
        FunctionValue {
            kind: FunctionKind::Native(NativeFunction::new(callable)),
        }
    }

    pub fn interpreted(payload: Rc<dyn Any>) -> FunctionValue {
        FunctionValue {
            kind: FunctionKind::Interpreted(payload),
        }
    }
}

impl fmt::Debug for FunctionValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<function>")
    }
}

/// Any value a Gloss program can hold. Arrays and maps live behind
/// `Rc<RefCell<...>>` so assignment, function arguments, and closures
/// all share the same underlying collection.
#[derive(Clone)]
pub enum Value {
    Nil,
    Bool(bool),
    Number(f64),
    Str(String),
    Array(Rc<RefCell<Vec<Value>>>),
    Map(Rc<RefCell<HashMap<String, Value>>>),
    Function(Rc<FunctionValue>),
    Builtin(Builtin),
}

impl Value {
    pub fn array(items: Vec<Value>) -> Value {
        Value::Array(Rc::new(RefCell::new(items)))
    }

    pub fn map(entries: Vec<(String, Value)>) -> Value {
        Value::Map(Rc::new(RefCell::new(entries.into_iter().collect())))
    }

    pub fn native_function<F>(callable: F) -> Value
    where
        F: Fn(&mut Runtime, &[Value], usize) -> Result<Value, GlossError> + 'static,
    {
        Value::Function(Rc::new(FunctionValue::native(callable)))
    }

    pub fn interpreted_function(payload: Rc<dyn Any>) -> Value {
        Value::Function(Rc::new(FunctionValue::interpreted(payload)))
    }

    /// The Gloss type name, used in error messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::Str(_) => "string",
            Value::Array(_) => "array",
            Value::Map(_) => "map",
            Value::Function(_) => "function",
            Value::Builtin(_) => "builtin function",
        }
    }

    /// The name returned by the `type()` builtin.
    pub fn gloss_type(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::Str(_) => "string",
            Value::Array(_) => "array",
            Value::Map(_) => "map",
            Value::Function(_) => "function",
            Value::Builtin(_) => "function",
        }
    }

    /// Gloss truthiness: only `false` and `nil` are falsey.
    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Nil => false,
            Value::Bool(value) => *value,
            _ => true,
        }
    }

    /// How the value is shown by `print`.
    pub fn display(&self) -> String {
        match self {
            Value::Nil => "nil".to_string(),
            Value::Bool(value) => value.to_string(),
            Value::Number(number) => format_number(*number),
            Value::Str(text) => text.clone(),
            Value::Array(items) => {
                let parts: Vec<String> = items.borrow().iter().map(|item| item.display()).collect();
                format!("[{}]", parts.join(", "))
            }
            Value::Map(entries) => {
                let borrowed = entries.borrow();
                let mut keys: Vec<&String> = borrowed.keys().collect();
                keys.sort();
                let parts: Vec<String> = keys
                    .iter()
                    .map(|key| format!("\"{}\": {}", key, borrowed[*key].display()))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
            Value::Function(_) => "<function>".to_string(),
            Value::Builtin(builtin) => format!("<builtin {}>", builtin.name()),
        }
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Nil => f.write_str("Nil"),
            Value::Bool(value) => write!(f, "Bool({value:?})"),
            Value::Number(number) => write!(f, "Number({number:?})"),
            Value::Str(text) => write!(f, "Str({text:?})"),
            Value::Array(items) => write!(f, "Array({:?})", items.borrow()),
            Value::Map(entries) => write!(f, "Map({:?})", entries.borrow()),
            Value::Function(_) => f.write_str("Function(<function>)"),
            Value::Builtin(builtin) => write!(f, "Builtin({})", builtin.name()),
        }
    }
}

impl PartialEq for Value {
    /// Gloss equality: different types are never equal; arrays, maps,
    /// and functions are equal only when they are the same object.
    fn eq(&self, other: &Self) -> bool {
        values_equal(self, other)
    }
}

/// Formats a number the way Gloss prints it.
pub fn format_number(number: f64) -> String {
    if number.is_finite() && number.fract() == 0.0 && number.abs() < 9_007_199_254_740_992.0 {
        format!("{}", number as i64)
    } else {
        format!("{number}")
    }
}

/// A lexical variable cell in compiled Gloss code. `None` means the
/// declaration has not executed yet, which lets compiled code keep
/// the interpreter's fallback-to-outer-scope behaviour for reads and
/// assignments that happen before a shadowing `let` runs.
pub type Cell = Rc<RefCell<Option<Value>>>;

pub fn new_undefined_cell() -> Cell {
    Rc::new(RefCell::new(None))
}

pub fn defined_cell(value: Value) -> Cell {
    Rc::new(RefCell::new(Some(value)))
}

/// Executes a declaration: stores `value` in the declaration's own
/// cell, regardless of any outer cell with the same name.
pub fn set_cell(cell: &Cell, value: Value) {
    *cell.borrow_mut() = Some(value);
}

/// Reads a variable through its lexical cell chain, innermost first.
pub fn read_cells(cells: &[&Cell], name: &str, line: usize) -> Result<Value, GlossError> {
    for cell in cells {
        if let Some(value) = cell.borrow().as_ref() {
            return Ok(value.clone());
        }
    }
    Err(GlossError::runtime(
        line,
        format!("undefined variable '{name}'"),
    ))
}

/// Assigns through a lexical cell chain, innermost defined cell first.
pub fn assign_cells(
    cells: &[&Cell],
    value: Value,
    name: &str,
    line: usize,
) -> Result<Value, GlossError> {
    for cell in cells {
        let mut borrowed = cell.borrow_mut();
        if borrowed.is_some() {
            *borrowed = Some(value.clone());
            return Ok(value);
        }
    }
    Err(GlossError::runtime(
        line,
        format!("cannot assign to undefined variable '{name}' (declare it with 'let' first)"),
    ))
}

/// Control flow out of a compiled `try` block: either execution
/// continues, or a Gloss `return` must leave the enclosing function.
pub enum Flow {
    Continue,
    Return(Value),
}

/// The services builtin functions need from their host: printing,
/// script arguments, and calling Gloss values (for `map` and friends).
/// The interpreter and the native `Runtime` both implement this, so
/// builtin semantics exist exactly once.
pub trait BuiltinHost {
    fn print_line(&mut self, text: &str);
    fn script_args(&self) -> Vec<String>;
    fn call_value(
        &mut self,
        callee: Value,
        arguments: &[Value],
        line: usize,
    ) -> Result<Value, GlossError>;
}

/// Runtime state for a compiled Gloss program.
pub struct Runtime {
    script_args: Vec<String>,
    /// `Some` buffers printed output (used when a native function is
    /// called from the interpreter); `None` writes to stdout.
    output: Option<String>,
}

impl Default for Runtime {
    fn default() -> Runtime {
        Runtime::new()
    }
}

impl Runtime {
    pub fn new() -> Runtime {
        Runtime {
            script_args: Vec::new(),
            output: None,
        }
    }

    pub fn with_args(script_args: Vec<String>) -> Runtime {
        Runtime {
            script_args,
            output: None,
        }
    }

    pub fn buffered(script_args: Vec<String>) -> Runtime {
        Runtime {
            script_args,
            output: Some(String::new()),
        }
    }

    pub fn take_output(&mut self) -> String {
        match &mut self.output {
            Some(output) => std::mem::take(output),
            None => String::new(),
        }
    }

    pub fn call_value(
        &mut self,
        callee: Value,
        arguments: &[Value],
        line: usize,
    ) -> Result<Value, GlossError> {
        match callee {
            Value::Builtin(builtin) => call_builtin(self, builtin, arguments, line),
            Value::Function(function) => match &function.kind {
                FunctionKind::Native(native) => native.call(self, arguments, line),
                FunctionKind::Interpreted(_) => Err(GlossError::runtime(
                    line,
                    "interpreted function cannot be called by the native runtime",
                )),
            },
            other => Err(GlossError::runtime(
                line,
                format!("can only call a function, got {}", other.type_name()),
            )),
        }
    }
}

impl BuiltinHost for Runtime {
    fn print_line(&mut self, text: &str) {
        match &mut self.output {
            Some(output) => {
                output.push_str(text);
                output.push('\n');
            }
            None => println!("{text}"),
        }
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
        Runtime::call_value(self, callee, arguments, line)
    }
}

/// Gloss equality, shared by `==` and the `contains` builtin.
pub fn values_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Nil, Value::Nil) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a == b,
        (Value::Str(a), Value::Str(b)) => a == b,
        (Value::Array(a), Value::Array(b)) => Rc::ptr_eq(a, b),
        (Value::Map(a), Value::Map(b)) => Rc::ptr_eq(a, b),
        (Value::Function(a), Value::Function(b)) => Rc::ptr_eq(a, b),
        (Value::Builtin(a), Value::Builtin(b)) => a == b,
        _ => false,
    }
}

/// Evaluates a binary operation with Gloss semantics.
pub fn binary_op(
    left: Value,
    op: BinaryOp,
    right: Value,
    line: usize,
) -> Result<Value, GlossError> {
    match op {
        BinaryOp::Equal => Ok(Value::Bool(values_equal(&left, &right))),
        BinaryOp::NotEqual => Ok(Value::Bool(!values_equal(&left, &right))),
        BinaryOp::Add => match (&left, &right) {
            (Value::Number(a), Value::Number(b)) => Ok(Value::Number(a + b)),
            (Value::Str(_), _) | (_, Value::Str(_)) => {
                Ok(Value::Str(format!("{}{}", left.display(), right.display())))
            }
            _ => Err(GlossError::runtime(
                line,
                format!(
                    "'+' needs two numbers or a string, got {} and {}",
                    left.type_name(),
                    right.type_name()
                ),
            )),
        },
        BinaryOp::Subtract | BinaryOp::Multiply | BinaryOp::Divide | BinaryOp::Modulo => {
            let (a, b) = number_operands(&left, &right, op, line)?;
            match op {
                BinaryOp::Subtract => Ok(Value::Number(a - b)),
                BinaryOp::Multiply => Ok(Value::Number(a * b)),
                BinaryOp::Divide => {
                    if b == 0.0 {
                        Err(GlossError::runtime(line, "division by zero"))
                    } else {
                        Ok(Value::Number(a / b))
                    }
                }
                BinaryOp::Modulo => {
                    if b == 0.0 {
                        Err(GlossError::runtime(line, "modulo by zero"))
                    } else {
                        Ok(Value::Number(a % b))
                    }
                }
                _ => unreachable!(),
            }
        }
        BinaryOp::Less | BinaryOp::LessEqual | BinaryOp::Greater | BinaryOp::GreaterEqual => {
            let result = match (&left, &right) {
                (Value::Number(a), Value::Number(b)) => Some(compare(op, a, b)),
                (Value::Str(a), Value::Str(b)) => Some(compare_str(op, a, b)),
                _ => None,
            };
            match result {
                Some(value) => Ok(Value::Bool(value)),
                None => Err(GlossError::runtime(
                    line,
                    format!(
                        "comparison needs two numbers or two strings, got {} and {}",
                        left.type_name(),
                        right.type_name()
                    ),
                )),
            }
        }
    }
}

/// Unary minus with Gloss semantics.
pub fn negate(value: Value, line: usize) -> Result<Value, GlossError> {
    match value {
        Value::Number(number) => Ok(Value::Number(-number)),
        other => Err(GlossError::runtime(
            line,
            format!("unary '-' needs a number, got {}", other.type_name()),
        )),
    }
}

/// Reads `object[index]` with Gloss semantics.
pub fn read_index(object: Value, index: Value, line: usize) -> Result<Value, GlossError> {
    match (&object, &index) {
        (Value::Array(items), Value::Number(_)) => {
            let borrowed = items.borrow();
            let position = array_position(&index, line, borrowed.len())?;
            Ok(borrowed[position].clone())
        }
        (Value::Map(entries), Value::Str(key)) => {
            let borrowed = entries.borrow();
            Ok(borrowed.get(key).cloned().unwrap_or(Value::Nil))
        }
        (Value::Array(_), other) => Err(GlossError::runtime(
            line,
            format!("array index must be a number, got {}", other.type_name()),
        )),
        (Value::Map(_), other) => Err(GlossError::runtime(
            line,
            format!("map key must be a string, got {}", other.type_name()),
        )),
        (other, _) => Err(GlossError::runtime(
            line,
            format!("cannot index a value of type {}", other.type_name()),
        )),
    }
}

/// Writes `object[index] = value` with Gloss semantics.
pub fn assign_index(
    object: Value,
    index: Value,
    new_value: Value,
    line: usize,
) -> Result<Value, GlossError> {
    match (&object, &index) {
        (Value::Array(items), Value::Number(_)) => {
            let mut borrowed = items.borrow_mut();
            let position = array_position(&index, line, borrowed.len())?;
            borrowed[position] = new_value.clone();
            Ok(new_value)
        }
        (Value::Map(entries), Value::Str(key)) => {
            entries.borrow_mut().insert(key.clone(), new_value.clone());
            Ok(new_value)
        }
        (Value::Array(_), other) => Err(GlossError::runtime(
            line,
            format!("array index must be a number, got {}", other.type_name()),
        )),
        (Value::Map(_), other) => Err(GlossError::runtime(
            line,
            format!("map key must be a string, got {}", other.type_name()),
        )),
        (other, _) => Err(GlossError::runtime(
            line,
            format!("cannot index-assign a value of type {}", other.type_name()),
        )),
    }
}

/// Reads `object.name` (map field access) with Gloss semantics.
pub fn dot_access(object: Value, name: &str, line: usize) -> Result<Value, GlossError> {
    match &object {
        Value::Map(entries) => {
            let borrowed = entries.borrow();
            Ok(borrowed.get(name).cloned().unwrap_or(Value::Nil))
        }
        other => Err(GlossError::runtime(
            line,
            format!(
                "cannot use '.' field access on a value of type {} (only maps have fields)",
                other.type_name()
            ),
        )),
    }
}

/// Writes `object.name = value` with Gloss semantics.
pub fn dot_assign(
    object: Value,
    name: &str,
    new_value: Value,
    line: usize,
) -> Result<Value, GlossError> {
    match &object {
        Value::Map(entries) => {
            entries
                .borrow_mut()
                .insert(name.to_string(), new_value.clone());
            Ok(new_value)
        }
        other => Err(GlossError::runtime(
            line,
            format!(
                "cannot assign a field on a value of type {} (only maps have fields)",
                other.type_name()
            ),
        )),
    }
}

/// Snapshots an array for `for-in` iteration.
pub fn array_items_for(value: Value, line: usize) -> Result<Vec<Value>, GlossError> {
    match &value {
        Value::Array(items) => Ok(items.borrow().clone()),
        other => Err(GlossError::runtime(
            line,
            format!(
                "for-in can only iterate over an array, got {}",
                other.type_name()
            ),
        )),
    }
}

/// Calls one builtin function. This is the entire Gloss standard
/// library, shared by the interpreter and compiled programs.
pub fn call_builtin(
    host: &mut dyn BuiltinHost,
    builtin: Builtin,
    arguments: &[Value],
    line: usize,
) -> Result<Value, GlossError> {
    let name = builtin.name();
    match builtin {
        Builtin::Print => {
            let parts: Vec<String> = arguments.iter().map(|value| value.display()).collect();
            host.print_line(&parts.join(" "));
            Ok(Value::Nil)
        }
        Builtin::Len => {
            expect_count(name, arguments, 1, line)?;
            let length = match &arguments[0] {
                Value::Str(text) => text.chars().count(),
                Value::Array(items) => items.borrow().len(),
                Value::Map(entries) => entries.borrow().len(),
                other => {
                    return Err(GlossError::runtime(
                        line,
                        format!(
                            "len needs a string, array, or map, got {}",
                            other.type_name()
                        ),
                    ));
                }
            };
            Ok(Value::Number(length as f64))
        }
        Builtin::Push => {
            expect_count(name, arguments, 2, line)?;
            match &arguments[0] {
                Value::Array(items) => {
                    items.borrow_mut().push(arguments[1].clone());
                    Ok(Value::Nil)
                }
                other => Err(GlossError::runtime(
                    line,
                    format!(
                        "push needs an array as its first argument, got {}",
                        other.type_name()
                    ),
                )),
            }
        }
        Builtin::Type => {
            expect_count(name, arguments, 1, line)?;
            Ok(Value::Str(arguments[0].gloss_type().to_string()))
        }
        Builtin::Str => {
            expect_count(name, arguments, 1, line)?;
            Ok(Value::Str(arguments[0].display()))
        }
        Builtin::Num => {
            expect_count(name, arguments, 1, line)?;
            match &arguments[0] {
                Value::Number(number) => Ok(Value::Number(*number)),
                Value::Str(text) => match text.trim().parse::<f64>() {
                    Ok(number) => Ok(Value::Number(number)),
                    Err(_) => Err(GlossError::runtime(
                        line,
                        format!("num could not parse '{text}' as a number"),
                    )),
                },
                other => Err(GlossError::runtime(
                    line,
                    format!("num needs a string or a number, got {}", other.type_name()),
                )),
            }
        }
        Builtin::Upper => {
            expect_count(name, arguments, 1, line)?;
            let text = string_arg(name, &arguments[0], line)?;
            Ok(Value::Str(text.to_uppercase()))
        }
        Builtin::Lower => {
            expect_count(name, arguments, 1, line)?;
            let text = string_arg(name, &arguments[0], line)?;
            Ok(Value::Str(text.to_lowercase()))
        }
        Builtin::Trim => {
            expect_count(name, arguments, 1, line)?;
            let text = string_arg(name, &arguments[0], line)?;
            Ok(Value::Str(text.trim().to_string()))
        }
        Builtin::Contains => {
            expect_count(name, arguments, 2, line)?;
            match &arguments[0] {
                Value::Str(haystack) => {
                    let needle = string_arg(name, &arguments[1], line)?;
                    Ok(Value::Bool(haystack.contains(&needle)))
                }
                Value::Array(items) => {
                    let found = items
                        .borrow()
                        .iter()
                        .any(|item| values_equal(item, &arguments[1]));
                    Ok(Value::Bool(found))
                }
                other => Err(GlossError::runtime(
                    line,
                    format!(
                        "contains needs a string or an array first, got {}",
                        other.type_name()
                    ),
                )),
            }
        }
        Builtin::Split => {
            expect_count(name, arguments, 2, line)?;
            let text = string_arg(name, &arguments[0], line)?;
            let separator = string_arg(name, &arguments[1], line)?;
            let pieces: Vec<Value> = text
                .split(&separator)
                .map(|piece| Value::Str(piece.to_string()))
                .collect();
            Ok(Value::array(pieces))
        }
        Builtin::Join => {
            expect_count(name, arguments, 2, line)?;
            let items = array_items(name, &arguments[0], line)?;
            let separator = string_arg(name, &arguments[1], line)?;
            let parts: Vec<String> = items.iter().map(|item| item.display()).collect();
            Ok(Value::Str(parts.join(&separator)))
        }
        Builtin::Abs => {
            expect_count(name, arguments, 1, line)?;
            let number = number_arg(name, &arguments[0], line)?;
            Ok(Value::Number(number.abs()))
        }
        Builtin::Floor => {
            expect_count(name, arguments, 1, line)?;
            let number = number_arg(name, &arguments[0], line)?;
            Ok(Value::Number(number.floor()))
        }
        Builtin::Ceil => {
            expect_count(name, arguments, 1, line)?;
            let number = number_arg(name, &arguments[0], line)?;
            Ok(Value::Number(number.ceil()))
        }
        Builtin::Round => {
            expect_count(name, arguments, 1, line)?;
            let number = number_arg(name, &arguments[0], line)?;
            Ok(Value::Number(number.round()))
        }
        Builtin::Sqrt => {
            expect_count(name, arguments, 1, line)?;
            let number = number_arg(name, &arguments[0], line)?;
            if number < 0.0 {
                return Err(GlossError::runtime(
                    line,
                    format!("sqrt needs a non-negative number, got {number}"),
                ));
            }
            Ok(Value::Number(number.sqrt()))
        }
        Builtin::Min => {
            expect_count(name, arguments, 2, line)?;
            let a = number_arg(name, &arguments[0], line)?;
            let b = number_arg(name, &arguments[1], line)?;
            Ok(Value::Number(a.min(b)))
        }
        Builtin::Max => {
            expect_count(name, arguments, 2, line)?;
            let a = number_arg(name, &arguments[0], line)?;
            let b = number_arg(name, &arguments[1], line)?;
            Ok(Value::Number(a.max(b)))
        }
        Builtin::Range => {
            if arguments.is_empty() || arguments.len() > 2 {
                return Err(GlossError::runtime(
                    line,
                    format!("range expects 1 or 2 arguments but got {}", arguments.len()),
                ));
            }
            let start = if arguments.len() == 1 {
                0.0
            } else {
                number_arg(name, &arguments[0], line)?
            };
            let end = if arguments.len() == 1 {
                number_arg(name, &arguments[0], line)?
            } else {
                number_arg(name, &arguments[1], line)?
            };
            if start.fract() != 0.0 || end.fract() != 0.0 {
                return Err(GlossError::runtime(
                    line,
                    "range bounds must be whole numbers",
                ));
            }
            let mut values = Vec::new();
            let mut current = start as i64;
            while current < end as i64 {
                values.push(Value::Number(current as f64));
                current += 1;
            }
            Ok(Value::array(values))
        }
        Builtin::Map => {
            expect_count(name, arguments, 2, line)?;
            let items = array_items(name, &arguments[0], line)?;
            let function = arguments[1].clone();
            let mut results = Vec::new();
            for item in items {
                let mapped = host.call_value(function.clone(), &[item], line)?;
                results.push(mapped);
            }
            Ok(Value::array(results))
        }
        Builtin::Filter => {
            expect_count(name, arguments, 2, line)?;
            let items = array_items(name, &arguments[0], line)?;
            let function = arguments[1].clone();
            let mut results = Vec::new();
            for item in items {
                let keep = host.call_value(function.clone(), std::slice::from_ref(&item), line)?;
                if keep.is_truthy() {
                    results.push(item);
                }
            }
            Ok(Value::array(results))
        }
        Builtin::Reduce => {
            expect_count(name, arguments, 3, line)?;
            let items = array_items(name, &arguments[0], line)?;
            let function = arguments[2].clone();
            let mut accumulator = arguments[1].clone();
            for item in items {
                accumulator = host.call_value(function.clone(), &[accumulator, item], line)?;
            }
            Ok(accumulator)
        }
        Builtin::ReadFile => {
            expect_count(name, arguments, 1, line)?;
            let path = string_arg(name, &arguments[0], line)?;
            match std::fs::read_to_string(&path) {
                Ok(contents) => Ok(Value::Str(contents)),
                Err(error) => Err(GlossError::runtime(
                    line,
                    format!("read_file could not read '{path}': {error}"),
                )),
            }
        }
        Builtin::WriteFile => {
            expect_count(name, arguments, 2, line)?;
            let path = string_arg(name, &arguments[0], line)?;
            let content = arguments[1].display();
            match std::fs::write(&path, content) {
                Ok(()) => Ok(Value::Nil),
                Err(error) => Err(GlossError::runtime(
                    line,
                    format!("write_file could not write '{path}': {error}"),
                )),
            }
        }
        Builtin::Args => {
            expect_count(name, arguments, 0, line)?;
            let values: Vec<Value> = host
                .script_args()
                .iter()
                .map(|arg| Value::Str(arg.clone()))
                .collect();
            Ok(Value::array(values))
        }
    }
}

fn expect_count(
    name: &str,
    arguments: &[Value],
    expected: usize,
    line: usize,
) -> Result<(), GlossError> {
    if arguments.len() != expected {
        return Err(GlossError::runtime(
            line,
            format!(
                "{name} expects {expected} argument(s) but got {}",
                arguments.len()
            ),
        ));
    }
    Ok(())
}

fn number_arg(name: &str, value: &Value, line: usize) -> Result<f64, GlossError> {
    match value {
        Value::Number(number) => Ok(*number),
        other => Err(GlossError::runtime(
            line,
            format!("{name} needs a number, got {}", other.type_name()),
        )),
    }
}

fn string_arg(name: &str, value: &Value, line: usize) -> Result<String, GlossError> {
    match value {
        Value::Str(text) => Ok(text.clone()),
        other => Err(GlossError::runtime(
            line,
            format!("{name} needs a string, got {}", other.type_name()),
        )),
    }
}

fn array_items(name: &str, value: &Value, line: usize) -> Result<Vec<Value>, GlossError> {
    match value {
        Value::Array(items) => Ok(items.borrow().clone()),
        other => Err(GlossError::runtime(
            line,
            format!("{name} needs an array, got {}", other.type_name()),
        )),
    }
}

fn number_operands(
    left: &Value,
    right: &Value,
    op: BinaryOp,
    line: usize,
) -> Result<(f64, f64), GlossError> {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => Ok((*a, *b)),
        _ => Err(GlossError::runtime(
            line,
            format!(
                "operator '{op:?}' needs two numbers, got {} and {}",
                left.type_name(),
                right.type_name()
            ),
        )),
    }
}

fn compare(op: BinaryOp, a: &f64, b: &f64) -> bool {
    match op {
        BinaryOp::Less => a < b,
        BinaryOp::LessEqual => a <= b,
        BinaryOp::Greater => a > b,
        BinaryOp::GreaterEqual => a >= b,
        _ => unreachable!(),
    }
}

fn compare_str(op: BinaryOp, a: &str, b: &str) -> bool {
    match op {
        BinaryOp::Less => a < b,
        BinaryOp::LessEqual => a <= b,
        BinaryOp::Greater => a > b,
        BinaryOp::GreaterEqual => a >= b,
        _ => unreachable!(),
    }
}

fn array_position(index: &Value, line: usize, length: usize) -> Result<usize, GlossError> {
    let number = match index {
        Value::Number(number) => *number,
        other => {
            return Err(GlossError::runtime(
                line,
                format!("array index must be a number, got {}", other.type_name()),
            ));
        }
    };
    if number.fract() != 0.0 {
        return Err(GlossError::runtime(
            line,
            format!("array index must be a whole number, got {number}"),
        ));
    }
    if number < 0.0 || number as usize >= length {
        return Err(GlossError::runtime(
            line,
            format!("array index {number} out of bounds (length {length})"),
        ));
    }
    Ok(number as usize)
}

/// Builds a repeat array (`vec![value; count]`) with Gloss semantics.
pub fn repeat_value(value: Value, count: Value, line: usize) -> Result<Value, GlossError> {
    let count = match count {
        Value::Number(number) if number.fract() == 0.0 && number >= 0.0 => number as usize,
        other => {
            return Err(GlossError::runtime(
                line,
                format!(
                    "vec! repeat count must be a non-negative whole number, got {}",
                    other.display()
                ),
            ));
        }
    };
    Ok(Value::array(vec![value; count]))
}

/// The error for a `match` expression with no matching arm.
pub fn match_no_arm(line: usize) -> Result<Value, GlossError> {
    Err(GlossError::runtime(
        line,
        "no pattern matched in match expression (add a '_' arm to handle other values)",
    ))
}

//! Runtime values in Gloss.
//!
//! The dynamic `Value` type, builtins, and value operations live in
//! `gloss_runtime`, shared with compiled programs. This module adds
//! the interpreter-only payload of a function value: its parameters,
//! body, and captured environment.

use std::cell::RefCell;
use std::rc::Rc;

use crate::ast::{Param, Stmt};
use crate::environment::Environment;

pub use crate::gloss_runtime::{format_number, Builtin, FunctionKind, FunctionValue, Value};

/// A user-defined Gloss function as the interpreter stores it: its
/// code plus the environment it was defined in (its closure). It is
/// carried inside `Value::Function` as an opaque payload; see
/// `gloss_runtime::FunctionKind`.
#[derive(Debug, Clone)]
pub struct InterpretedFunction {
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
    pub closure: Rc<RefCell<Environment>>,
}

impl InterpretedFunction {
    pub fn into_value(self) -> Value {
        Value::interpreted_function(Rc::new(self))
    }
}

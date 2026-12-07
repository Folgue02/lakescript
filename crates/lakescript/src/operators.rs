//! The built-in interfaces *(see `ideas/language/classes.md`)*: the ones
//! behind the operators, so an object gets `+` by implementing `IAdd`, `==`
//! by `IEquals`..., and `IFrom`, `IValidated` and `IPrintable`, which
//! `.into()`, the commands and printing use. They can be used without `use`, like the built-in exceptions.

/// The signature of an interface's method, in words the checker reads: a
/// type parameter of the interface, `Self`, `bool`, `number`, `string`, `void` or
/// `list<string>`.
pub struct Spec {
    pub generics: &'static [&'static str],
    /// The names and types of the parameters.
    pub params: &'static [(&'static str, &'static str)],
    pub ret: &'static str,
    /// A static method, which each class writes *(i.e. `IFrom`'s `from`)*.
    pub is_static: bool,
}

const fn binary(_: &str) -> Spec {
    Spec { generics: &["R", "O"], params: &[("other", "R")], ret: "O", is_static: false }
}

/// Each interface, its only method, and the method's signature.
pub const INTERFACES: &[(&str, &str, Spec)] = &[
    ("IEquals", "equals?", Spec { generics: &[], params: &[("other", "Self")], ret: "bool", is_static: false }),
    ("IOrdered", "compare", Spec { generics: &[], params: &[("other", "Self")], ret: "number", is_static: false }),
    ("IAdd", "add", binary("+")),
    ("ISub", "sub", binary("-")),
    ("IMul", "mul", binary("*")),
    ("IDiv", "div", binary("/")),
    ("IMod", "mod", binary("%")),
    ("IPow", "pow", binary("**")),
    ("INeg", "neg", Spec { generics: &["O"], params: &[], ret: "O", is_static: false }),
    ("IIndex", "get", Spec { generics: &["K", "V"], params: &[("key", "K")], ret: "V", is_static: false }),
    ("ISetIndex", "set", Spec { generics: &["K", "V"], params: &[("key", "K"), ("value", "V")], ret: "void", is_static: false }),
    ("IContains", "contains", Spec { generics: &["T"], params: &[("value", "T")], ret: "bool", is_static: false }),
    // Not behind operators: `.into(T)` and the fields of commands use `from`, and `parse()` uses `validate`
    ("IFrom", "from", Spec { generics: &["T"], params: &[("value", "T")], ret: "Self", is_static: true }),
    ("IValidated", "validate", Spec { generics: &[], params: &[], ret: "list<string>", is_static: false }),
    // How an object prints *(see Printing in ideas/language/classes.md)*
    ("IPrintable", "toString", Spec { generics: &[], params: &[], ret: "string", is_static: false }),
];

/// The place of an interface in `INTERFACES`, and in `Class::operators`.
#[inline]
pub fn index(interface: &str) -> Option<usize> {
    INTERFACES.iter().position(|(name, ..)| *name == interface)
}

/// The place of `IEquals` in `INTERFACES`.
pub const EQUALS: usize = 0;

/// The place of `IPrintable` in `INTERFACES`.
pub const PRINTABLE: usize = INTERFACES.len() - 1;

/// The interface and method behind a binary operator on an object.
pub fn for_binary(op: crate::ast::BinaryOp) -> Option<(&'static str, &'static str)> {
    use crate::ast::BinaryOp::*;
    Some(match op {
        Add => ("IAdd", "add"),
        Sub => ("ISub", "sub"),
        Mul => ("IMul", "mul"),
        Div => ("IDiv", "div"),
        Rem => ("IMod", "mod"),
        Pow => ("IPow", "pow"),
        Lt | Gt | LtEq | GtEq => ("IOrdered", "compare"),
        Eq | NotEq => ("IEquals", "equals?"),
        In | NotIn => ("IContains", "contains"),
        _ => return None,
    })
}

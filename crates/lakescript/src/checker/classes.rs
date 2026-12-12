//! Checking classes *(see `ideas/language/classes.md`)*: their signatures are
//! made when their block starts, like functions', and their code is checked
//! where they're declared.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::types::{ClassBody, ClassRef, ClassSig, FieldSig, FnTy, MemberSig, Ty, a};
use super::{Check, Checker, Return, This};
use crate::ast::*;
use crate::token::Span;

impl Checker<'_> {
    /// Gives a class its name in the block, before any class of the block has a body.
    pub(super) fn declare_class(&mut self, decl: &ClassDecl, span: Span) -> Check<ClassRef> {
        let scope = self.scopes.last().unwrap();
        if (scope.types.contains_key(&decl.name) || scope.funcs.contains_key(&decl.name)) && !self.replacing() {
            return self.fail(format!("`{}` already exists", decl.name), span);
        }
        let is_enum = decl.kind == ClassKind::Enum;
        if is_enum && !decl.generics.is_empty() {
            return self.fail("an enum can't have type parameters", span);
        }
        let class = self.class_ref(decl);
        let depth = self.returns.len();
        let scope = self.scopes.last_mut().unwrap();
        scope.types.insert(decl.name.clone(), Ty::Object(class.clone(), Vec::new()));
        scope.pending.insert(decl.name.clone());
        scope.depth = depth;
        // A command's subcommands are types too *(i.e. `Git::Commit`)*
        for sub in &decl.subcommands {
            self.declare_class(sub, sub.span)?;
        }
        Ok(class)
    }

    /// The class of a declaration. A module's classes are kept by file, so a
    /// class is the same type wherever it's used.
    pub(super) fn class_ref(&mut self, decl: &ClassDecl) -> ClassRef {
        let make = || {
            let generics = decl.generics.iter().map(|g| Rc::from(g.as_str())).collect();
            let interface = decl.kind == ClassKind::Interface;
            let is_enum = decl.kind == ClassKind::Enum;
            ClassRef(Rc::new(ClassSig { name: Rc::from(decl.name.as_str()), interface, is_enum, command: decl.kind == ClassKind::Command, generics, body: RefCell::new(ClassBody::default()), places: Default::default() }))
        };
        let class = match &self.path {
            // Only the top level of a module: classes in functions are new every time
            Some(path) if self.scopes.len() == 2 => self.modules.classes.entry((path.clone(), decl.name.clone())).or_insert_with(make).clone(),
            _ => make(),
        };
        if !self.declaring {
            self.set_places(&class, decl);
        }
        class
    }

    /// The types of a class's fields and methods, and what calling it takes.
    pub(super) fn class_body(&mut self, decl: &ClassDecl, class: &ClassRef, span: Span) -> Check<()> {
        // In an interface's signatures, `Self` is the class that implements it
        let self_param = class.0.interface;
        self.this.push(This { class: class.clone(), self_param, is_static: false, constructor: false });
        // Its type parameters are known in its signatures
        self.push();
        self.scopes.last_mut().unwrap().generics.extend(decl.generics.iter().cloned());
        let result = self.class_body_inner(decl, class, span);
        self.pop();
        self.this.pop();
        result?;
        for sub in &decl.subcommands {
            if let Some(Ty::Object(s, _)) = self.scopes.last().unwrap().types.get(&sub.name).cloned() {
                self.class_body(sub, &s, sub.span)?;
            }
        }
        Ok(())
    }

    fn class_body_inner(&mut self, decl: &ClassDecl, class: &ClassRef, span: Span) -> Check<()> {
        let _ = span;
        let mut body = ClassBody::default();
        let interface = class.0.interface;
        // The interfaces it implements, or the ones an interface extends
        let implemented: Vec<&TypeExpr> = if interface { decl.extends.iter().collect() } else { decl.implements.iter().collect() };
        for ty in implemented {
            match self.ty(ty)? {
                // A command has no methods but `validate()` *(see ideas/language/cli.md)*
                Ty::Object(i, _) if class.0.command && &*i.0.name != "IValidated" => {
                    return self.fail(format!("a command only implements `IValidated`, for its checks, and `{}` isn't it", i.0.name), ty.span);
                }
                Ty::Object(i, args) if i.0.interface => {
                    if i.is_a(class) {
                        return self.fail(format!("`{}` can't extend itself, directly or through other interfaces", decl.name), ty.span);
                    }
                    body.interfaces.push(i);
                    body.interface_args.push(args);
                }
                other => {
                    let what = if interface { "extend" } else { "implement" };
                    return self.fail(format!("a {} can only {what} interfaces, and {} isn't one", decl.kind.word(), a(&other)), ty.span);
                }
            }
        }
        if let (false, Some(parent)) = (interface, decl.extends.first()) {
            let t = self.ty(parent)?;
            match t {
                Ty::Object(p, _) if p.0.interface => {
                    return self.fail(
                        format!("`{}` is an interface: a class implements it with an `implement {} {{ ... }}` block, or `implement {};` when it has no methods to write, it doesn't extend it", p.0.name, p.0.name, p.0.name),
                        parent.span,
                    );
                }
                Ty::Object(p, args) => {
                    if p.is_a(class) {
                        return self.fail(format!("`{}` can't extend itself, directly or through other classes", decl.name), parent.span);
                    }
                    body.exception = p.0.body.borrow().exception.clone();
                    body.parent = Some(p);
                    body.parent_args = args;
                }
                // A custom exception *(i.e. `class ConfigError extends ValueError`)*
                Ty::Exception(kind) => body.exception = Some(kind),
                other => return self.fail(format!("a class can only extend another class, and {} isn't one", a(&other)), parent.span),
            }
        }
        let inherited: Vec<FieldSig> = body.parent.as_ref().map(|p| all_fields(p, &body.parent_args)).unwrap_or_default();
        if body.parent.is_none() && body.exception.is_some() {
            // Every exception has its message, first
            body.fields.push(FieldSig { name: "message".into(), ty: Ty::Str, public: true, constant: true, has_value: true });
        }
        for member in &decl.members {
            match &member.kind {
                MemberKind::Field { constant, ty, name, value, variadic, .. } => {
                    let t = self.ty(ty)?;
                    // `flag ...string @exclude` collects into a list
                    let t = if *variadic { Ty::List(Box::new(t)) } else { t };
                    let field = FieldSig { name: name.clone(), ty: t, public: member.public, constant: *constant, has_value: value.is_some() };
                    if member.is_static {
                        if body.statics.contains_key(name) {
                            return self.fail(format!("`{}` has two static fields named `${name}`", decl.name), member.span);
                        }
                        body.statics.insert(name.clone(), field);
                    } else {
                        if body.fields.iter().chain(inherited.iter()).any(|f| f.name == *name) {
                            return self.fail(format!("`{}` already has a field named `{name}`", decl.name), member.span);
                        }
                        body.fields.push(field);
                    }
                }
                MemberKind::Method { decl: method, body: has_body } => {
                    if method.name == "into" && !member.is_static {
                        return self.fail("every value has `.into()`, which makes an object of the class it's given (i.e. `$text.into(Duration)`), so a class can't have its own: implement `IFrom` in the class it makes", member.span);
                    }
                    // How an object prints is written where it comes from *(see Printing in ideas/language/classes.md)*
                    let printable = matches!(&member.origin, Origin::Implement(TypeExpr { kind: TypeKind::Named { name, .. }, .. }) if name == "IPrintable");
                    if method.name == "toString" && !member.is_static && !interface && !printable {
                        return self.fail("every value has `.toString()`: a class that prints in its own way writes it in `implement IPrintable { string toString() = ...; }`", member.span);
                    }
                    let sig = self.method_signature(method, member.span)?;
                    // The methods of interfaces, and of the blocks that implement them, are always public
                    let public = member.public || interface || matches!(member.origin, Origin::Implement(_));
                    let entry = MemberSig { ty: Rc::new(sig), public, has_body: *has_body };
                    let table = if member.is_static { &mut body.static_methods } else { &mut body.methods };
                    if let Some(first) = table.get(&method.name).cloned() {
                        let earlier = decl
                            .members
                            .iter()
                            .find(|m| matches!(&m.kind, MemberKind::Method { decl: d, .. } if d.name == method.name) && m.origin != member.origin);
                        let interface_of = |origin: &Origin| match origin {
                            Origin::Implement(TypeExpr { kind: TypeKind::Named { name, .. }, .. }) => Some(name.clone()),
                            _ => None,
                        };
                        let (now, before) = (interface_of(&member.origin), earlier.and_then(|m| interface_of(&m.origin)));
                        let (Some(now), Some(before)) = (now, before) else {
                            return self.fail(format!("`{}` has two methods named `{}`", decl.name, method.name), member.span);
                        };
                        let same_params = first.ty.params == entry.ty.params;
                        if now == before && !same_params {
                            // The same interface with other types *(i.e. `IMul<number>` and `IMul<Vector>`)*
                            let overloads = if member.is_static { &mut body.static_overloads } else { &mut body.overloads };
                            overloads.entry(method.name.clone()).or_insert_with(|| vec![first]).push(entry);
                            continue;
                        }
                        if same_params {
                            // Like in Java: one method is the method of both interfaces
                            return self.fail(
                                format!("`{}` is already in `implement {before}`, and it counts for `{now}` too: write it once", method.name),
                                member.span,
                            );
                        }
                        return self.fail(
                            format!("`{before}` and `{now}` both have a method `{}`, with other parameters, so a class can't implement both", method.name),
                            member.span,
                        );
                    }
                    table.insert(method.name.clone(), entry);
                }
                MemberKind::Constructor(_) => {}
            }
        }
        if interface {
            *class.0.body.borrow_mut() = body;
            return Ok(());
        }
        // What calling the class takes
        let ctor = decl.members.iter().find_map(|m| match &m.kind {
            MemberKind::Constructor(d) => Some((d, m.span)),
            _ => None,
        });
        let every_field: Vec<FieldSig> = inherited.iter().chain(body.fields.iter()).cloned().collect();
        body.constructor = Some(Rc::new(match ctor {
            Some((d, ctor_span)) => {
                body.own_constructor = true;
                let mut sig = self.method_signature(d, ctor_span)?;
                for (i, p) in d.params.iter().enumerate() {
                    if p.field {
                        match every_field.iter().find(|f| f.name == p.name) {
                            Some(f) => sig.params[i] = f.ty.clone(),
                            None => return self.fail(format!("`{}` has no field named `{}`", decl.name, p.name), ctor_span),
                        }
                    }
                }
                sig.ret = class.this_type();
                sig.generics = class.0.generics.clone();
                sig
            }
            None => {
                // Every field, the superclass's first
                let required = every_field.iter().take_while(|f| !f.has_value && !matches!(f.ty, Ty::Nullable(_) | Ty::Any)).count();
                FnTy {
                    params: every_field.iter().map(|f| f.ty.clone()).collect(),
                    names: every_field.iter().map(|f| f.name.clone()).collect(),
                    required,
                    variadic: false,
                    ret: class.this_type(),
                    generics: class.0.generics.clone(),
                }
            }
        }));
        let ctor_sig = body.constructor.clone().unwrap();
        if class.0.command {
            self.command_members(decl, class, &mut body)?;
            *class.0.body.borrow_mut() = body;
            return Ok(());
        }
        if class.0.is_enum {
            self.enum_members(decl, class, &mut body)?;
            *class.0.body.borrow_mut() = body;
            return Ok(());
        }
        *class.0.body.borrow_mut() = body;
        // Calling the class is calling its constructor. It goes in the class's
        // block, below the scope of its type parameters
        let n = self.scopes.len();
        self.scopes[n - 2].funcs.insert(decl.name.clone(), ctor_sig);
        Ok(())
    }

    /// Whether a class implements `IFrom<string>`, so its objects can be made
    /// from text *(i.e. for the fields of a command)*.
    fn made_from_strings(&self, class: &ClassRef) -> bool {
        let Some(Ty::Object(from, _)) = self.scopes[0].types.get("IFrom").cloned() else { return false };
        class.ancestor_args(&[], &from).iter().any(|v| v.first() == Some(&Ty::Str))
    }

    /// The rules of a command's fields, its `subcommand` field, and `parse()` and `help()`.
    fn command_members(&mut self, decl: &ClassDecl, class: &ClassRef, body: &mut ClassBody) -> Check<()> {
        let mut shorts: Vec<char> = Vec::new();
        let mut optional_seen: Option<String> = None;
        let mut variadic_seen: Option<String> = None;
        for member in &decl.members {
            let MemberKind::Field { name, flag, variadic, value, .. } = &member.kind else { continue };
            let field = body.fields.iter().find(|f| f.name == *name).unwrap().ty.clone();
            let element = match (&field, variadic) {
                (Ty::List(e), true) => (**e).clone(),
                (t, _) => t.clone(),
            };
            let inner = match &element {
                Ty::Nullable(i) => (**i).clone(),
                t => t.clone(),
            };
            let fits = matches!(&inner, Ty::Str | Ty::Number | Ty::Bool) || matches!(&inner, Ty::Object(c, _) if c.0.is_enum || self.made_from_strings(c));
            if !fits {
                let mut message = format!("the arguments of a command are strings, numbers, bools, enums or classes with `IFrom<string>`, and `{name}` is {}", a(&field));
                if let Ty::Object(c, _) = &inner
                    && !c.0.interface
                    && !c.0.command
                {
                    message = format!("`{name}` is {}, which can't be read from the command line: implement `IFrom<string>` in `{}`, and its `from` makes one from the text", a(&field), c.0.name);
                }
                return self.fail(message, member.span);
            }
            if let Some(f) = flag {
                if f.count && inner != Ty::Number {
                    return self.fail(format!("`{name}` counts its flag, so it must be a number"), member.span);
                }
                if let Some(c) = f.short {
                    if c == 'h' {
                        return self.fail("`-h` is for `--help`, so no field can use it", member.span);
                    }
                    if shorts.contains(&c) {
                        return self.fail(format!("two fields of `{}` use the short flag `-{c}`", decl.name), member.span);
                    }
                    shorts.push(c);
                }
            }
            let positional = flag.is_none() && inner != Ty::Bool;
            if positional {
                if let Some(v) = &variadic_seen {
                    return self.fail(format!("`{v}` takes the rest of the arguments, so it must be the last one without `flag`"), member.span);
                }
                let optional = value.is_some() || matches!(element, Ty::Nullable(_));
                if *variadic {
                    variadic_seen = Some(name.clone());
                } else if optional {
                    optional_seen = Some(name.clone());
                } else if let Some(o) = &optional_seen {
                    return self.fail(format!("`{name}` is required, so it goes before `{o}`, which is optional"), member.span);
                }
            }
        }
        let this = class.this_type();
        if !decl.subcommands.is_empty() {
            // The type of the field `subcommand`: any of its subcommands
            let mut subs = Vec::new();
            for sub in &decl.subcommands {
                if let Some(Ty::Object(s, _)) = self.scopes.iter().rev().find_map(|sc| sc.types.get(&sub.name)).cloned() {
                    subs.push(s);
                }
            }
            let base = ClassRef(Rc::new(ClassSig {
                name: Rc::from(format!("{}::Subcommand", decl.name).as_str()),
                interface: true,
                is_enum: false,
                command: false,
                generics: Vec::new(),
                body: RefCell::new(ClassBody { subcommands: subs, ..ClassBody::default() }),
                places: Default::default(),
            }));
            let ty = Ty::Object(base, Vec::new());
            let ty = if decl.optional_subcommand { ty.nullable() } else { ty };
            body.fields.push(FieldSig { name: "subcommand".into(), ty, public: true, constant: true, has_value: false });
        }
        let method = |params: Vec<Ty>, names: Vec<&str>, ret: Ty| MemberSig {
            ty: Rc::new(FnTy { required: 0, params, names: names.into_iter().map(String::from).collect(), variadic: false, ret, generics: Vec::new() }),
            public: true,
            has_body: true,
        };
        body.static_methods.insert("parse".into(), method(vec![Ty::List(Box::new(Ty::Str)).nullable()], vec!["args"], this));
        body.static_methods.insert("help".into(), method(Vec::new(), Vec::new(), Ty::Str));
        Ok(())
    }

    /// The values of an enum, and the methods every enum has.
    fn enum_members(&mut self, decl: &ClassDecl, class: &ClassRef, body: &mut ClassBody) -> Check<()> {
        let this = class.this_type();
        for value in &decl.values {
            if body.values.contains(&value.name) {
                return self.fail(format!("`{}` has two values named `{}`", decl.name, value.name), value.span);
            }
            body.values.push(value.name.clone());
        }
        let method = |params: Vec<Ty>, names: Vec<&str>, ret: Ty| MemberSig {
            ty: Rc::new(FnTy { required: params.len(), params, names: names.into_iter().map(String::from).collect(), variadic: false, ret, generics: Vec::new() }),
            public: true,
            has_body: true,
        };
        let builtins = [
            ("values", method(Vec::new(), Vec::new(), Ty::List(Box::new(this.clone())))),
            ("from", method(vec![Ty::Str], vec!["name"], this.clone())),
            ("fromIgnoreCase", method(vec![Ty::Str], vec!["name"], this.clone())),
            ("fromOrdinal", method(vec![Ty::Number], vec!["ordinal"], this.clone())),
        ];
        for (name, sig) in builtins {
            if body.static_methods.contains_key(name) || body.values.iter().any(|v| v == name) {
                return self.fail(format!("every enum has `{name}()`, so `{}` can't declare it", decl.name), decl.span);
            }
            body.static_methods.insert(name.to_string(), sig);
        }
        for (name, ret) in [("name", Ty::Str), ("ordinal", Ty::Number)] {
            if body.methods.contains_key(name) {
                return self.fail(format!("every enum value has `{name}()`, so `{}` can't declare it", decl.name), decl.span);
            }
            body.methods.insert(name.into(), method(Vec::new(), Vec::new(), ret));
        }
        Ok(())
    }

    fn method_signature(&mut self, method: &FunctionDecl, span: Span) -> Check<FnTy> {
        self.push();
        self.scopes.last_mut().unwrap().generics.extend(method.generics.iter().cloned());
        let sig = self.signature(method, span);
        self.pop();
        sig
    }

    /// The code of a class, where it's declared.
    pub(super) fn class(&mut self, decl: &ClassDecl, span: Span) -> Check<()> {
        let Some(Ty::Object(class, _)) = self.scopes.last().unwrap().types.get(&decl.name).cloned() else {
            return self.fail(format!("classes can only be declared at the start of a block's statements, and `{}` isn't", decl.name), span);
        };
        self.scopes.last_mut().unwrap().pending.remove(&decl.name);
        // Its type parameters are known in its code
        self.push();
        self.scopes.last_mut().unwrap().generics.extend(decl.generics.iter().cloned());
        let result = self.class_code(decl, &class, span);
        self.pop();
        result?;
        for sub in &decl.subcommands {
            self.class(sub, sub.span)?;
        }
        // Its subcommands are what its field `subcommand` can be
        let field = class.0.body.borrow().fields.iter().find(|f| f.name == "subcommand").map(|f| f.ty.clone());
        if let Some(ty) = field {
            let base = match ty {
                Ty::Object(b, _) => Some(b),
                Ty::Nullable(inner) => match *inner {
                    Ty::Object(b, _) => Some(b),
                    _ => None,
                },
                _ => None,
            };
            if let Some(base) = base {
                for sub in base.0.body.borrow().subcommands.iter() {
                    if !sub.0.body.borrow().interfaces.contains(&base) {
                        sub.0.body.borrow_mut().interfaces.push(base.clone());
                        sub.0.body.borrow_mut().interface_args.push(Vec::new());
                    }
                }
            }
        }
        Ok(())
    }

    /// A method's signature as its class sees it, with `Self` and its type parameters.
    fn member_signature(&mut self, class: &ClassRef, method: &FunctionDecl, span: Span) -> Check<FnTy> {
        self.this.push(This { class: class.clone(), self_param: class.0.interface, is_static: false, constructor: false });
        let sig = self.method_signature(method, span);
        self.this.pop();
        sig
    }

    fn class_code(&mut self, decl: &ClassDecl, class: &ClassRef, span: Span) -> Check<()> {
        let class = class.clone();
        if !class.0.interface {
            self.check_implements(decl, &class)?;
        }
        if class.0.is_enum {
            // Each value calls the enum's constructor
            let ctor = class.0.body.borrow().constructor.clone().unwrap();
            for value in &decl.values {
                self.this.push(This { class: class.clone(), self_param: false, is_static: true, constructor: false });
                let result = self.call(&ctor, &HashMap::new(), &value.args, &value.name, value.span);
                self.this.pop();
                result?;
            }
        }
        let parent = class.0.body.borrow().parent.clone();
        // A constructor of its own is needed when the superclass has one
        let own_ctor = class.0.body.borrow().own_constructor;
        if let Some(p) = &parent {
            if !own_ctor {
                if let Some((_, owner)) = p.find(|b| b.own_constructor.then_some(())) {
                    return self.fail(
                        format!("`{}` needs its own `new`, which calls `@super(...)`, since its superclass `{}` has one", decl.name, owner.0.name),
                        span,
                    );
                }
            }
        }
        if self.recording() {
            self.note_members(decl, &class, span);
        }
        // Each member on its own: one with an error is skipped, and the next one checked
        for member in &decl.members {
            let mark = self.mark();
            let in_pub = self.in_pub;
            if let Err(error) = self.member_code(decl, &class, parent.is_some(), member) {
                self.restore(mark);
                self.in_pub = in_pub;
                self.errors.push(error);
            }
        }
        Ok(())
    }

    /// The code of one of a class's members: a field's value, a method's or
    /// constructor's body.
    fn member_code(&mut self, decl: &ClassDecl, class: &ClassRef, has_parent: bool, member: &Member) -> Check<()> {
        let class = class.clone();
        match &member.kind {
            MemberKind::Field { name, value: Some(value), .. } => {
                let ty = if member.is_static {
                    class.0.body.borrow().statics[name].ty.clone()
                } else {
                    class.0.body.borrow().fields.iter().find(|f| f.name == *name).unwrap().ty.clone()
                };
                self.this.push(This { class: class.clone(), self_param: false, is_static: member.is_static, constructor: false });
                let found = self.expr(value, Some(&ty));
                self.this.pop();
                let found = found?;
                if !self.assignable(&found, &ty) {
                    let found = self.resolve(&found);
                    return self.fail(format!("`{name}` is {}, so it can't hold {}", a(&ty), a(&found)), value.span);
                }
            }
            MemberKind::Field { .. } => {}
            MemberKind::Method { decl: method, body } => {
                if !body {
                    return Ok(());
                }
                let table = if member.is_static { "static_methods" } else { "methods" };
                let overloaded = {
                    let b = class.0.body.borrow();
                    if member.is_static { b.static_overloads.contains_key(&method.name) } else { b.overloads.contains_key(&method.name) }
                };
                let mut sig = if overloaded {
                    Rc::new(self.member_signature(&class, method, member.span)?)
                } else {
                    let b = class.0.body.borrow();
                    let t = if table == "methods" { &b.methods } else { &b.static_methods };
                    t[&method.name].ty.clone()
                };
                if class.0.interface {
                    // A default is checked with `Self` as the interface: it works for any class that implements it
                    let map = HashMap::from([(Rc::from("Self"), class.this_type())]);
                    if let Ty::Func(f) = Ty::Func(sig.clone()).substitute(&map) {
                        sig = f;
                    }
                }
                self.check_override(decl, &class, member, method)?;
                self.this.push(This { class: class.clone(), self_param: false, is_static: member.is_static, constructor: false });
                // A method that implements an interface or overrides one keeps its parameters, used or not
                let outer = std::mem::replace(&mut self.warn_params, member.origin == Origin::Own && !class.0.interface);
                let result = self.method_body(method, &sig, member.span);
                self.warn_params = outer;
                self.this.pop();
                result?;
            }
            MemberKind::Constructor(ctor) => {
                let sig = class.0.body.borrow().constructor.clone().unwrap();
                // Counted while its code is checked, so text that looks like the call isn't one
                let before = self.super_calls;
                self.this.push(This { class: class.clone(), self_param: false, is_static: false, constructor: true });
                let result = self.method_body(ctor, &sig, member.span);
                self.this.pop();
                result?;
                if has_parent && self.super_calls == before {
                    return self.fail(format!("the constructor of `{}` must call `@super(...)`, the constructor of its superclass", decl.name), member.span);
                }
            }
        }
        Ok(())
    }

    /// Notes the names of a class and of its members where they're declared.
    fn note_members(&mut self, decl: &ClassDecl, class: &ClassRef, span: Span) {
        use super::names::{Show, class_place};
        self.note_class(class, span, span.start, &decl.name);
        let name = class.0.name.clone();
        // An enum's values, where they're written
        for value in &decl.values {
            let place = class_place(class, Some(&format!("::{}", value.name)), &value.name);
            self.note(value.span, value.span.start, "", &value.name, Show::Text(format!("{name}::{}", value.name)), None, place);
        }
        for member in &decl.members {
            let s = member.span;
            match &member.kind {
                MemberKind::Field { constant, ty, name: field, .. } => {
                    let found = if member.is_static {
                        class.0.body.borrow().statics.get(field).map(|f| f.ty.clone())
                    } else {
                        class.0.body.borrow().fields.iter().find(|f| f.name == *field).map(|f| f.ty.clone())
                    };
                    let (prefix, key) = if member.is_static { ("$", format!("${field}")) } else { ("@", field.clone()) };
                    let shown = if member.is_static { format!("{name}::$") } else { "@".into() };
                    let show = Show::Field { constant: *constant, prefix: shown, name: field.clone(), ty: found.unwrap_or(Ty::Any) };
                    let needle = format!("{prefix}{field}");
                    let place = class_place(class, Some(&key), &needle);
                    self.note(s, ty.span.end, "", &needle, show, None, place);
                }
                MemberKind::Method { decl: method, .. } => {
                    let table = if member.is_static { "::" } else { "" };
                    let sig = {
                        let b = class.0.body.borrow();
                        let t = if member.is_static { &b.static_methods } else { &b.methods };
                        t.get(&method.name).map(|m| m.ty.clone())
                    };
                    let Some(sig) = sig else { continue };
                    let shown = if member.is_static { format!("{name}::{}", method.name) } else { method.name.clone() };
                    let show = Show::Func { name: shown, ty: Ty::Func(sig) };
                    let place = class_place(class, Some(&format!("{table}{}", method.name)), &method.name);
                    self.note(s, s.start, "", &method.name, show, None, place);
                }
                MemberKind::Constructor(_) => {}
            }
        }
    }

    /// A method in an `override` block must replace one of the superclass,
    /// and one outside it must not.
    fn check_override(&mut self, decl: &ClassDecl, class: &ClassRef, member: &Member, method: &FunctionDecl) -> Check<()> {
        if member.is_static {
            if member.origin == Origin::Override {
                return self.fail("static methods can't be overridden", member.span);
            }
            return Ok(());
        }
        if class.0.interface {
            return Ok(());
        }
        let parent = class.0.body.borrow().parent.clone();
        let inherited = parent.as_ref().and_then(|p| p.find(|b| b.methods.get(&method.name).cloned()));
        if member.origin == Origin::Own {
            if let Some(i) = class.all_interfaces().into_iter().find(|i| i.find_method(&method.name).is_some()) {
                return self.fail(
                    format!("`{}` is a method of `{}`, so it goes in its `implement {} {{ ... }}` block", method.name, i.0.name, i.0.name),
                    member.span,
                );
            }
        }
        match (&member.origin, inherited) {
            (Origin::Override, None) => {
                self.fail(format!("`{}` is in `override`, but the superclass of `{}` has no method with that name", method.name, decl.name), member.span)
            }
            (Origin::Own, Some((_, owner))) => self.fail(
                format!("`{}` replaces the method of `{}`, so it goes in an `override {{ ... }}` block", method.name, owner.0.name),
                member.span,
            ),
            (Origin::Override, Some((old, owner))) => {
                let new = class.0.body.borrow().methods[&method.name].ty.clone();
                let same = old.ty.params.len() == new.params.len()
                    && old.ty.params.iter().zip(new.params.iter()).all(|(o, n)| o == n)
                    && self.assignable(&new.ret, &old.ty.ret);
                if !same {
                    return self.fail(
                        format!("`{}` must take the same parameters as the method it overrides in `{}`, and return what it returns", method.name, owner.0.name),
                        member.span,
                    );
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Each `implement` block has methods of its interface, with the same
    /// signatures, and the class has every method of its interfaces without a default.
    fn check_implements(&mut self, decl: &ClassDecl, class: &ClassRef) -> Check<()> {
        for member in &decl.members {
            let (Origin::Implement(ty), MemberKind::Method { decl: method, .. }) = (&member.origin, &member.kind) else {
                continue;
            };
            let Ty::Object(interface, interface_args) = self.ty(ty)? else { continue };
            // The interface's type parameters are the types of this block, and `Self` is the class
            let mut map = interface.map(&interface_args);
            map.insert(Rc::from("Self"), class.this_type());
            let found_in = if member.is_static { static_method_of(&interface, &method.name) } else { interface.find_method(&method.name) };
            let Some((expected, owner)) = found_in else {
                let what = if member.is_static { "static method" } else { "method" };
                let mut message = format!("`{}` has no {what} `{}`, so it can't go in its `implement` block", interface.0.name, method.name);
                if !member.is_static && static_method_of(&interface, &method.name).is_some() {
                    message = format!("`{}` of `{}` is static, so it's written `static` here too", method.name, interface.0.name);
                } else if member.is_static && interface.find_method(&method.name).is_some() {
                    message = format!("`{}` of `{}` isn't static, so it isn't `static` here either", method.name, interface.0.name);
                }
                return self.fail(message, member.span);
            };
            if owner != interface {
                map.extend(interface.member_map(&interface_args, &owner));
            }
            let Ty::Func(expected) = Ty::Func(expected.ty.clone()).substitute(&map) else { unreachable!() };
            let found = self.member_signature(class, method, member.span)?;
            let same = expected.params.len() == found.params.len()
                && expected.params.iter().zip(found.params.iter()).all(|(e, f)| e == f)
                && self.assignable(&found.ret, &expected.ret);
            if !same {
                let params: Vec<String> = expected.params.iter().map(|p| p.to_string()).collect();
                return self.fail(
                    format!("`{}` must be `{} {}({})`, like in `{}`", method.name, expected.ret, method.name, params.join(", "), owner.0.name),
                    member.span,
                );
            }
        }
        // Every method without a default, of every interface it implements
        let own: Vec<ClassRef> = class.0.body.borrow().interfaces.clone();
        for interface in own {
            let mut all = vec![interface.clone()];
            all.extend(interface.all_interfaces());
            for i in all {
                // Its static methods, which each class writes *(i.e. `IFrom`'s `from`)*
                let statics: Vec<String> = i.0.body.borrow().static_methods.iter().filter(|(_, m)| !m.has_body).map(|(n, _)| n.clone()).collect();
                for name in statics {
                    let written = class.0.body.borrow().static_methods.get(&name).is_some_and(|m| m.has_body);
                    if !written {
                        return self.fail(
                            format!("`{}` implements `{}`, but it has no static method `{name}`: write it in an `implement {} {{ ... }}` block", decl.name, i.0.name, i.0.name),
                            decl.span,
                        );
                    }
                }
                let required: Vec<String> = i.0.body.borrow().methods.iter().filter(|(_, m)| !m.has_body).map(|(n, _)| n.clone()).collect();
                for name in required {
                    let found = class.find(|b| b.methods.get(&name).filter(|m| m.has_body).cloned());
                    let Some((found, _)) = found else {
                        return self.fail(
                            format!("`{}` implements `{}`, but it has no method `{name}`: write it in an `implement {} {{ ... }}` block", decl.name, i.0.name, i.0.name),
                            decl.span,
                        );
                    };
                    // Written in another interface's block, it must fit this one too
                    if class.0.body.borrow().overloads.contains_key(&name) {
                        continue;
                    }
                    let args = class.ancestor_args(&class.0.generics.iter().map(|g| Ty::Param(g.clone())).collect::<Vec<_>>(), &i);
                    let mut map = i.map(args.first().map(|a| a.as_slice()).unwrap_or(&[]));
                    map.insert(Rc::from("Self"), class.this_type());
                    let expected = i.0.body.borrow().methods[&name].ty.clone();
                    let Ty::Func(expected) = Ty::Func(expected).substitute(&map) else { unreachable!() };
                    let same = expected.params == found.ty.params && self.assignable(&found.ty.ret, &expected.ret);
                    if !same {
                        let params: Vec<String> = expected.params.iter().map(|p| p.to_string()).collect();
                        return self.fail(
                            format!("`{name}` is the method of `{}` too, so it must be `{} {name}({})`", i.0.name, expected.ret, params.join(", ")),
                            decl.span,
                        );
                    }
                }
            }
        }
        Ok(())
    }

    fn method_body(&mut self, method: &FunctionDecl, sig: &FnTy, span: Span) -> Check<()> {
        let ret = sig.ret.clone();
        self.push();
        self.scopes.last_mut().unwrap().generics.extend(method.generics.iter().cloned());
        // The parameters written as fields aren't variables
        let mut plain = method.clone();
        let mut plain_sig = FnTy {
            params: sig.params.clone(),
            names: sig.names.clone(),
            required: sig.required,
            variadic: sig.variadic,
            ret: sig.ret.clone(),
            generics: sig.generics.clone(),
        };
        let fields: Vec<usize> = plain.params.iter().enumerate().filter(|(_, p)| p.field).map(|(i, _)| i).collect();
        for i in fields.into_iter().rev() {
            let p = plain.params.remove(i);
            let t = plain_sig.params.remove(i);
            // `@name` is the field, for find references and rename
            if self.recording()
                && let Some(this) = self.this.last()
            {
                let class = this.class.clone();
                let needle = format!("@{}", p.name);
                let place = super::names::class_place(&class, Some(&p.name), &needle);
                let show = super::names::Show::Field { constant: false, prefix: "@".into(), name: p.name.clone(), ty: t.clone() };
                let around = Span { start: p.span.start.saturating_sub(1), ..p.span };
                self.note(around, around.start, "", &needle, show, None, place);
            }
            if let Some(default) = &p.default {
                let found = self.expr(default, Some(&t))?;
                if !self.assignable(&found, &t) {
                    let found = self.resolve(&found);
                    return self.fail(format!("the default of `@{}` is {}, but the field is {}", p.name, a(&found), a(&t)), default.span);
                }
            }
        }
        let is_ctor = method.name == "new";
        let declared = if is_ctor { Ty::Void } else { ret.clone() };
        let result = self.body(&plain, &plain_sig, Return::Declared(declared), span);
        self.pop();
        result?;
        if !is_ctor && ret == Ty::Never {
            return self.never_ends(&method.name, &method.body, span);
        }
        if !is_ctor && !matches!(ret, Ty::Void | Ty::Any) {
            if let FunctionBody::Block(stmts) = &method.body {
                if !self.block_terminates(stmts) {
                    return self.fail(format!("`{}` must return {} at the end", method.name, a(&ret)), span);
                }
            }
        }
        Ok(())
    }

    /// Which version of a method with several *(i.e. `mul` of `IMul<number>`
    /// and of `IMul<Vector>`)* a call means: the first whose parameters take
    /// the arguments.
    pub(super) fn pick_overload(&mut self, all: &[MemberSig], receiver: &HashMap<Rc<str>, Ty>, args: &[Arg]) -> Check<MemberSig> {
        let mut found = Vec::new();
        for arg in args {
            let t = self.expr(&arg.value, None)?;
            found.push(self.resolve(&t));
        }
        for sig in all {
            let params: Vec<Ty> = sig.ty.params.iter().map(|p| p.substitute(receiver)).collect();
            let fits = params.len() == found.len()
                && found.iter().zip(params.iter()).all(|(f, p)| match (f, p) {
                    (Ty::Any | Ty::Var(_), _) | (_, Ty::Any) => true,
                    (Ty::Object(a, _), Ty::Object(b, _)) => a.is_a(b),
                    (f, p) => f == p,
                });
            if fits {
                return Ok(sig.clone());
            }
        }
        // None fits: the first one gives the error
        Ok(all[0].clone())
    }

    /// The type an operator gives on an object, from the interface behind it
    /// *(i.e. `IAdd<R, O>` gives `O` for a right side of type `R`)*.
    pub(super) fn object_operator(&mut self, object: &Ty, interface: &str, method: &str, symbol: &str, right: Option<(&Ty, Span)>, span: Span) -> Check<Ty> {
        let Ty::Object(class, args) = object else { unreachable!("only for objects") };
        let Some(Ty::Object(iface, _)) = self.scopes[0].types.get(interface).cloned() else { unreachable!("built in") };
        let versions = class.ancestor_args(args, &iface);
        if versions.is_empty() && class.0.is_enum {
            return self.enum_operator(object, interface, symbol, right, span);
        }
        if versions.is_empty() {
            return self.fail(format!("`{}` has no `{symbol}`: implement `{interface}` to give it one", class.0.name), span);
        }
        let sig = iface.0.body.borrow().methods[method].ty.clone();
        let right = right.map(|(t, s)| (self.resolve(t), s));
        let mut accepted = Vec::new();
        for version in &versions {
            let mut map = iface.map(version);
            map.insert(Rc::from("Self"), object.clone());
            let params: Vec<Ty> = sig.params.iter().map(|p| p.substitute(&map)).collect();
            let fits = match (&right, params.first()) {
                (None, _) | (_, None) => true,
                (Some((r, _)), Some(p)) => match (r, p) {
                    (Ty::Any | Ty::Var(_), _) | (_, Ty::Any) => true,
                    (Ty::Object(a, _), Ty::Object(b, _)) => a.is_a(b),
                    (r, p) => r == p || matches!(p, Ty::Nullable(inner) if **inner == *r),
                },
            };
            if fits {
                return Ok(sig.ret.substitute(&map));
            }
            accepted.extend(params.first().cloned());
        }
        let (r, at) = right.unwrap();
        let names: Vec<String> = accepted.iter().map(|t| a(t)).collect();
        self.fail(format!("`{symbol}` on {} takes {}, not {}", a(object), names.join(" or "), a(&r)), at)
    }

    /// What every enum has without implementing the interfaces: its values are
    /// ordered by position, and `+` and `-` with a number move between them
    /// *(see Enums in ideas/language/classes.md)*.
    fn enum_operator(&mut self, object: &Ty, interface: &str, symbol: &str, right: Option<(&Ty, Span)>, span: Span) -> Check<Ty> {
        let Ty::Object(class, _) = object else { unreachable!("only for objects") };
        let right = right.map(|(t, s)| (self.resolve(t), s));
        match interface {
            "IOrdered" => {
                if let Some((r, at)) = &right
                    && !matches!(r, Ty::Any | Ty::Var(_))
                    && !matches!(r, Ty::Object(c, _) if c == class)
                {
                    return self.fail(format!("`{symbol}` compares `{}` with another value of `{}`, not {}", class.0.name, class.0.name, a(r)), *at);
                }
                Ok(Ty::Number)
            }
            "IAdd" | "ISub" => {
                if let Some((r, at)) = &right
                    && !matches!(r, Ty::Any | Ty::Var(_) | Ty::Number)
                {
                    let hint = if matches!(r, Ty::Object(c, _) if c == class) { ": the distance between two values is `$b.ordinal() - $a.ordinal()`" } else { "" };
                    return self.fail(format!("`{symbol}` on {} takes a number of positions to move, not {}{hint}", a(object), a(r)), *at);
                }
                Ok(object.clone())
            }
            _ => self.fail(format!("`{}` has no `{symbol}`: implement `{interface}` to give it one", class.0.name), span),
        }
    }

    /// The type of the value `$x[k] = v` takes on an object, from its `ISetIndex<K, V>`.
    pub(super) fn set_index_type(&mut self, object: &Ty, key: &Ty, key_span: Span, span: Span) -> Check<Ty> {
        let Ty::Object(class, args) = object else { unreachable!("only for objects") };
        let Some(Ty::Object(iface, _)) = self.scopes[0].types.get("ISetIndex").cloned() else { unreachable!("built in") };
        let versions = class.ancestor_args(args, &iface);
        if versions.is_empty() {
            return self.fail(format!("`{}` has no `[] =`: implement `ISetIndex` to give it one", class.0.name), span);
        }
        let key = self.resolve(key);
        for version in &versions {
            let fits = match (&key, version.first()) {
                (Ty::Any | Ty::Var(_), _) | (_, Some(Ty::Any)) | (_, None) => true,
                (k, Some(p)) => k == p,
            };
            if fits {
                return Ok(version.get(1).cloned().unwrap_or(Ty::Any));
            }
        }
        let names: Vec<String> = versions.iter().filter_map(|v| v.first()).map(a).collect();
        self.fail(format!("the keys of `[] =` on {} are {}, not {}", a(object), names.join(" or "), a(&key)), key_span)
    }

    /// The class a name means here: `Self` is the class being checked.
    pub(super) fn class_named(&self, name: &str) -> Option<ClassRef> {
        if name == "Self" {
            return self.this.last().map(|t| t.class.clone());
        }
        // A class of a module *(i.e. `time::Duration`)*
        if let Some((module, member)) = name.split_once("::")
            && !crate::parser::is_type_name(module)
        {
            let m = self.scopes.iter().rev().find_map(|s| s.modules.get(module))?;
            return match m.types.get(member) {
                Some(Ty::Object(c, _)) => Some(c.clone()),
                _ => None,
            };
        }
        match self.scopes.iter().rev().find_map(|s| s.types.get(name)) {
            Some(Ty::Object(c, _)) => Some(c.clone()),
            _ => None,
        }
    }

    /// Private members can only be used inside the class that declares them.
    pub(super) fn check_access(&mut self, public: bool, owner: &ClassRef, what: &str, span: Span) -> Check<()> {
        if public || self.this.iter().any(|t| t.class == *owner) {
            return Ok(());
        }
        self.fail(format!("{what} is private to `{}`: only its own code can use it. Mark it `pub` to share it", owner.0.name), span)
    }

    /// `$object.name`, or `$object?.name`, which is `null` when the object is.
    pub(super) fn field(&mut self, target: &Expr, name: &str, nullable: bool, span: Span) -> Check<Ty> {
        // `Align.LEFT`, for `Align::LEFT`
        if let ExprKind::Function(enum_name) = &target.kind
            && !name.is_empty()
            && self.class_named(enum_name).is_some_and(|c| c.0.is_enum)
        {
            return self.fail(format!("the values of an enum are reached with `::`: `{enum_name}::{name}`, not `{enum_name}.{name}`"), span);
        }
        // What a `switch` on this field proved *(i.e. `case Git::Push ->`)*
        if let Some(key) = key_of(target, name, nullable) {
            if let Some(t) = self.scopes.iter().rev().find_map(|s| s.narrowed.get(&key).cloned()) {
                self.expr(target, None)?;
                return Ok(t);
            }
        }
        let t = self.expr(target, None)?;
        self.note_receiver(target.span.end, span, &t);
        // `$point.` while it's being written
        if name.is_empty() {
            return Ok(Ty::Any);
        }
        let mut t = self.shallow(&t);
        if let (Ty::Nullable(inner), true) = (&t, nullable) {
            t = self.shallow(inner);
        }
        let ty = self.field_of(t, target, name, span)?;
        // Checked for `null` without narrowing it: errors here say why
        if let Some(key) = key_of(target, name, nullable)
            && let Some(why) = self.unnarrowed.get(&key).cloned()
        {
            self.unnarrowed_uses.insert((span.file, span.start, span.end), why);
        }
        Ok(if nullable { ty.nullable() } else { ty })
    }

    fn field_of(&mut self, t: Ty, target: &Expr, name: &str, span: Span) -> Check<Ty> {
        match t {
            Ty::Object(class, args) => {
                let Some((field, owner)) = class.find(|b| b.fields.iter().find(|f| f.name == name).cloned()) else {
                    if class.find(|b| b.methods.get(name).cloned()).is_some() {
                        return self.fail(format!("`{name}` is a method of `{}`: call it with `.{name}()`", class.0.name), span);
                    }
                    let accessible: Vec<_> = self.this.iter().map(|t| t.class.clone()).collect();
                    let fields: Vec<String> = self
                        .members_of(&Ty::Object(class.clone(), args.clone()), &accessible)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|i| i.kind == super::complete::ItemKind::Field)
                        .map(|i| i.label)
                        .collect();
                    let found = super::suggest::closest(name, &fields).map(|f| (f.clone(), format!("`.{f}`")));
                    return self.fail_unknown(format!("`{}` has no field named `{name}`", class.0.name), "", found, span);
                };
                self.check_access(field.public, &owner, &format!("the field `{name}`"), span)?;
                let ty = field.ty.substitute(&class.member_map(&args, &owner));
                if self.recording() {
                    let show = super::names::Show::Field { constant: field.constant, prefix: "@".into(), name: name.to_string(), ty: ty.clone() };
                    let place = super::names::class_place(&owner, Some(name), &format!("@{name}"));
                    // `@name` is one token, and `$object.name` has the name after the object
                    let (from, needle) = if matches!(target.kind, ExprKind::This) { (span.start, format!("@{name}")) } else { (target.span.end, name.to_string()) };
                    self.note(span, from, "", &needle, show, None, place);
                }
                Ok(ty)
            }
            Ty::Any | Ty::Var(_) => Ok(Ty::Any),
            Ty::Nullable(_) => self.fail(format!("this can be `null`, so `.{name}` can't always be read. Use `?.{name}`, or check for `null` first"), target.span),
            other => self.fail(format!("{} has no fields: `.{name}` only works on objects. Methods are called with parentheses: `.{name}()`", a(&other)), span),
        }
    }

    /// `Class::$name` or `Class::name`
    pub(super) fn static_member(&mut self, class: &str, name: &str, variable: bool, span: Span) -> Check<Ty> {
        // `Point::` while it's being written
        if name.is_empty() {
            return Ok(Ty::Any);
        }
        let Some(c) = self.class_named(class) else {
            if class == "Self" {
                return self.fail("`Self` can only be used inside a class", span);
            }
            return self.fail(format!("there's no class named `{class}`"), span);
        };
        // A class of a module *(i.e. `time::Duration`)*: the module, then the class
        match class.split_once("::").filter(|(m, _)| !crate::parser::is_type_name(m)) {
            Some((module, member)) => {
                if let Some(m) = self.lookup_module(module) {
                    self.note_module(module, &m, span);
                }
                self.note_class(&c, span, span.start + module.chars().count() + 2, member);
            }
            None => self.note_class(&c, span, span.start, class),
        }
        let lead = format!("{class}::");
        if !variable && c.0.body.borrow().values.iter().any(|v| v == name) {
            if self.recording() {
                let show = super::names::Show::Text(format!("{}::{name}", c.0.name));
                let place = super::names::class_place(&c, Some(&format!("::{name}")), name);
                self.note(span, span.start, &lead, name, show, None, place);
            }
            return Ok(Ty::Object(c, Vec::new()));
        }
        if variable {
            let field = c.0.body.borrow().statics.get(name).cloned();
            let Some(field) = field else {
                return self.fail(format!("`{}` has no static field named `${name}`", c.0.name), span);
            };
            self.check_access(field.public, &c, &format!("`{}::${name}`", c.0.name), span)?;
            if self.recording() {
                let show = super::names::Show::Field { constant: field.constant, prefix: format!("{}::$", c.0.name), name: name.to_string(), ty: field.ty.clone() };
                let place = super::names::class_place(&c, Some(&format!("${name}")), &format!("${name}"));
                self.note(span, span.start, &lead, &format!("${name}"), show, None, place);
            }
            Ok(field.ty)
        } else {
            let method = c.0.body.borrow().static_methods.get(name).cloned();
            let Some(method) = method else {
                if c.0.is_enum && !name.chars().any(|ch| ch.is_ascii_lowercase()) {
                    let values = c.0.body.borrow().values.join(", ");
                    return self.fail(format!("`{}` has no value `{name}`: it has {values}", c.0.name), span);
                }
                if c.0.body.borrow().methods.contains_key(name) {
                    return self.fail(format!("`{name}` isn't static: it's called on an object of `{}`", c.0.name), span);
                }
                return self.fail(format!("`{}` has no static method named `{name}`", c.0.name), span);
            };
            self.check_access(method.public, &c, &format!("`{}::{name}()`", c.0.name), span)?;
            if c.0.interface && !method.has_body {
                return self.fail(
                    format!("`{}::{name}()` has no code of its own: each class that implements `{}` writes it, so it's called on the class (i.e. `Duration::{name}(...)`)", c.0.name, c.0.name),
                    span,
                );
            }
            if self.recording() {
                let show = super::names::Show::Func { name: format!("{}::{name}", c.0.name), ty: Ty::Func(method.ty.clone()) };
                let place = super::names::class_place(&c, Some(&format!("::{name}")), name);
                self.note(span, span.start, &lead, name, show, None, place);
            }
            Ok(Ty::Func(method.ty))
        }
    }
}

/// A static method of an interface, or of the interfaces it extends, and
/// the interface it's in.
fn static_method_of(interface: &ClassRef, name: &str) -> Option<(MemberSig, ClassRef)> {
    std::iter::once(interface.clone())
        .chain(interface.all_interfaces())
        .find_map(|i| i.0.body.borrow().static_methods.get(name).cloned().map(|m| (m, i.clone())))
}

/// Every field of a class's objects, the superclasses' first, with the types
/// given to the class's type parameters.
fn all_fields(class: &ClassRef, args: &[Ty]) -> Vec<FieldSig> {
    let body = class.0.body.borrow();
    let map = class.map(args);
    let parent_args: Vec<Ty> = body.parent_args.iter().map(|t| t.substitute(&map)).collect();
    let mut fields = body.parent.as_ref().map(|p| all_fields(p, &parent_args)).unwrap_or_default();
    fields.extend(body.fields.iter().map(|f| FieldSig { ty: f.ty.substitute(&map), ..f.clone() }));
    fields
}

thread_local! {
    /// Made once, so the checkers of every module see the same interfaces: a
    /// class from another module implements the `IOrdered` of this one.
    static OPERATOR_INTERFACES: Vec<(String, Ty)> = make_operator_interfaces();
}

/// The interfaces behind the operators, as the checker sees them *(see `operators.rs`)*.
pub(super) fn operator_interfaces() -> Vec<(String, Ty)> {
    OPERATOR_INTERFACES.with(|all| all.clone())
}

fn make_operator_interfaces() -> Vec<(String, Ty)> {
    let mut out = Vec::new();
    for (name, method, spec) in crate::operators::INTERFACES {
        let ty = |word: &str| match word {
            "bool" => Ty::Bool,
            "number" => Ty::Number,
            "void" => Ty::Void,
            "string" => Ty::Str,
            "list<string>" => Ty::List(Box::new(Ty::Str)),
            other => Ty::Param(Rc::from(other)),
        };
        let generics: Vec<Rc<str>> = spec.generics.iter().map(|g| Rc::from(*g)).collect();
        let sig = FnTy {
            params: spec.params.iter().map(|(_, t)| ty(t)).collect(),
            names: spec.params.iter().map(|(n, _)| n.to_string()).collect(),
            required: spec.params.len(),
            variadic: false,
            ret: ty(spec.ret),
            generics: Vec::new(),
        };
        let mut body = ClassBody::default();
        let table = if spec.is_static { &mut body.static_methods } else { &mut body.methods };
        table.insert(method.to_string(), MemberSig { ty: Rc::new(sig), public: true, has_body: false });
        let class = ClassRef(Rc::new(ClassSig { name: Rc::from(*name), interface: true, is_enum: false, command: false, generics, body: RefCell::new(body), places: Default::default() }));
        out.push((name.to_string(), Ty::Object(class, Vec::new())));
    }
    out
}

/// The name a field is narrowed under *(i.e. `@part2`, or `day.part2` for `$day.part2`)*.
fn key_of(target: &Expr, name: &str, nullable: bool) -> Option<String> {
    match (&target.kind, nullable) {
        (ExprKind::Variable(v), false) => Some(format!("{v}.{name}")),
        (ExprKind::This, false) => Some(format!("@{name}")),
        _ => None,
    }
}

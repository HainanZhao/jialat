// A small source grammar. Tool calls and numeric code share an expression tree.
use anyhow::{anyhow, ensure, Context, Result};

use serde_json::Value;
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    String,
    Float,
    Array,
    Int,
    Bool,
    Document,
    Hits,
    Record(String),
    Output(BTreeMap<String, Ty>),
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Json,
    Null,
    Optional(Box<Ty>),
}
impl Ty {
    // Parser depth alone cannot bound types inferred across statements.
    pub fn check_size(&self) -> Result<()> {
        fn visit(ty: &Ty, depth: usize, left: &mut usize) -> Result<()> {
            if depth > 64 || *left == 0 {
                return Err(crate::diagnostic::type_limit());
            }
            *left -= 1;
            match ty {
                Ty::Map(k, v) => {
                    visit(k, depth + 1, left)?;
                    visit(v, depth + 1, left)?;
                }
                Ty::Optional(t) | Ty::List(t) => visit(t, depth + 1, left)?,
                Ty::Output(fields) => {
                    for child in fields.values() {
                        visit(child, depth + 1, left)?;
                    }
                }
                _ => (),
            }
            Ok(())
        }
        visit(self, 1, &mut 4096)
    }
    pub(crate) fn contains_search(&self) -> bool {
        match self {
            Self::Hits => true,
            Self::Output(fields) => fields.values().any(Self::contains_search),
            Self::Optional(t) => t.contains_search(),
            _ => false,
        }
    }
    pub fn name(&self) -> String {
        match self {
            Self::String => "string",
            Self::Float => "float64",
            Self::Array => "float64[]",
            Self::Int => "int",
            Self::Bool => "bool",
            Self::Document => "Document",
            Self::Hits => "Search",
            Self::Json => "Json",
            Self::Null => "null",
            Self::Optional(t) => return format!("{}?", t.name()),
            Self::Record(n) => return n.clone(),
            Self::Output(fields) => {
                return format!(
                    "{{ {} }}",
                    fields
                        .iter()
                        .map(|(k, t)| format!("{k}: {}", t.name()))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
            Self::Map(k, v) => return format!("Map<{}, {}>", k.name(), v.name()),
            Self::List(t) if matches!(**t, Self::Optional(_)) => {
                return format!("({})[]", t.name())
            }
            Self::List(t) => return format!("{}[]", t.name()),
        }
        .into()
    }
    pub fn list(self) -> Self {
        if self == Self::Float {
            Self::Array
        } else {
            Self::List(Box::new(self))
        }
    }
    pub fn element(&self) -> Result<Self> {
        match self {
            Self::Array => Ok(Self::Float),
            Self::List(t) => Ok(*t.clone()),
            _ => anyhow::bail!("expected a materialized array, got {}", self.name()),
        }
    }
}
pub type Fields = BTreeMap<String, (Ty, Option<Value>)>;
pub type Cases = BTreeMap<String, Vec<(String, Ty)>>;
#[derive(Default)]
pub struct Records {
    fields: BTreeMap<String, Fields>,
    pub variants: BTreeMap<String, Cases>,
    // Literal sets share exhaustive case checking, but have no constructors
    // or payload fields. Their wire representation is a plain JSON string.
    literals: std::collections::BTreeSet<String>,
}
impl std::ops::Deref for Records {
    type Target = BTreeMap<String, Fields>;
    fn deref(&self) -> &Self::Target {
        &self.fields
    }
}
impl std::ops::DerefMut for Records {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.fields
    }
}
impl Records {
    pub fn add_literals(&mut self, name: String, cases: Cases) -> Result<()> {
        ensure!(
            !self.contains_key(&name) && !self.variants.contains_key(&name),
            "duplicate or reserved type {name}"
        );
        self.literals.insert(name.clone());
        self.variants.insert(name, cases);
        Ok(())
    }
    pub fn is_literal(&self, name: &str) -> bool {
        self.literals.contains(name)
    }
    pub fn literal_type<'a>(&self, ty: &'a Ty) -> Option<&'a str> {
        match ty {
            Ty::Record(name) if self.is_literal(name) => Some(name),
            _ => None,
        }
    }
    pub fn constructor(&self, name: &str) -> Option<(&str, &[(String, Ty)])> {
        self.variants
            .iter()
            .filter(|(ty, _)| !self.is_literal(ty))
            .find_map(|(ty, cases)| {
                cases
                    .get(name)
                    .map(|fields| (ty.as_str(), fields.as_slice()))
            })
    }
}
#[derive(Debug, Clone)]
pub struct Arm {
    pub literal: bool,
    pub tag: String,
    pub names: Vec<String>,
    pub value: Expr,
}
pub type Arguments = Vec<(Option<String>, Expr)>;

// Preserve left-to-right evaluation even when argument labels reorder parameters.
pub fn positions(args: &Arguments, params: &[(String, Ty)]) -> Result<Vec<usize>> {
    let mut seen = std::collections::BTreeSet::new();
    args.iter()
        .enumerate()
        .map(|(i, (key, _))| {
            let index = if let Some(k) = key {
                params
                    .iter()
                    .position(|(name, _)| name == k)
                    .with_context(|| format!("unknown argument '{k}'"))?
            } else {
                i
            };
            ensure!(index < params.len(), "too many arguments");
            ensure!(
                seen.insert(index),
                "duplicate argument '{}'",
                params[index].0
            );
            Ok(index)
        })
        .collect()
}

pub struct Program {
    pub permissions: Option<crate::permissions::Policy>,
    pub records: Records,
    pub items: Vec<Item>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reduction {
    Count,
    Sum,
    Min,
    Max,
}

// The checker assigns each lexical name a stable frame index per function.
// Disjoint scopes can reuse the same slot. Shadowing is rejected by bind().
#[derive(Debug, Clone)]
pub struct Local(String, std::sync::OnceLock<usize>);
impl From<String> for Local {
    fn from(name: String) -> Self {
        Self(name, Default::default())
    }
}
impl From<&str> for Local {
    fn from(name: &str) -> Self {
        name.to_owned().into()
    }
}
impl std::ops::Deref for Local {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Display for Local {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl Local {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn resolve(&self, index: usize) {
        assert_eq!(*self.1.get_or_init(|| index), index);
    }
    pub fn slot(&self) -> usize {
        *self.1.get().expect("checked local")
    }
}

#[derive(Debug, Clone)]
pub enum Expr {
    Var(Local),
    Str(String),
    Num(f64),
    Int(i64),
    Bool(bool),
    Binary(String, Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Neg(Box<Expr>),
    Call(String, Arguments),
    Null,
    Get(Box<Expr>, Box<Expr>),
    Take(Box<Expr>, Box<Expr>),
    Skip(Box<Expr>, Box<Expr>),
    Map(Vec<(Expr, Expr)>),
    // The checker records the key domain for decoding the JSON object keys.
    Keys(Box<Expr>, std::sync::OnceLock<bool>),
    // Values in the order of `keys()`.
    Values(Box<Expr>, std::sync::OnceLock<bool>),
    OptionalField(Box<Expr>, String),
    Match(Box<Expr>, Vec<Arm>),
    Attempt(Box<Expr>, Vec<Arm>),
    Interpolate(Vec<Expr>),
    Catch(Box<Expr>, String, Box<Expr>),
    Method(String, String, Vec<Expr>),
    ModuleCall(String, String, Arguments),
    Decode(Ty, Box<Expr>),
    DecodeItems(Ty, Box<Expr>),
    Field(Box<Expr>, String),
    Reduce(Reduction, usize, Box<Expr>),
    Try(Box<Expr>),
    List(Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Collect(Box<Expr>, String, Box<Expr>, Option<Box<Expr>>),
    SortBy(Box<Expr>, String, Box<Expr>, Box<Expr>),
    Record(String, Vec<(String, Expr)>),
    Output(Vec<(String, Expr)>),
    Parallel(Vec<(String, Expr)>),
    ParallelMap(Box<Expr>, Box<Expr>, String, Box<Expr>),
}

pub enum ReadCall<'a> {
    Read(&'a str, &'a Expr, Option<&'a Ty>),
    Module(&'a str, &'a str, &'a Arguments),
}

impl Expr {
    pub fn parallel_call(&self) -> Result<ReadCall<'_>> {
        use Expr::*;
        fn simple(arg: &Expr) -> bool {
            match arg {
                Expr::Field(base, _) => simple(base),
                _ => matches!(
                    arg,
                    Expr::Var(_)
                        | Expr::Str(_)
                        | Expr::Int(_)
                        | Expr::Bool(_)
                        | Expr::Num(_)
                        | Expr::Null
                ),
            }
        }
        let outer = if let Try(inner) = self {
            inner.as_ref()
        } else {
            self
        };
        let (call, decode) = match outer {
            Decode(ty, input) => {
                let read = match input.as_ref() {
                    Field(inner, field) if field == "text" => inner.as_ref(),
                    other => other,
                };
                (read, Some(ty))
            }
            other => (other, None),
        };
        let call = if let Try(inner) = call {
            inner.as_ref()
        } else {
            call
        };
        match call {
            Method(name, op, args) if op == "read" && args.len() == 1 && simple(&args[0]) => {
                Ok(ReadCall::Read(name, &args[0], decode))
            }
            ModuleCall(name, op, args)
                if decode.is_none() && args.iter().all(|(_, arg)| simple(arg)) =>
            {
                Ok(ReadCall::Module(name, op, args))
            }
            _ => anyhow::bail!("parallel expects direct reads with literal or local arguments"),
        }
    }
}
#[derive(Debug)]
pub enum Statement {
    Let(Local, Option<Ty>, Expr),
    Set(Local, Expr),
    Put(Local, Expr, Expr),
    Loop(String, String, Vec<Stmt>),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    Break,
    Continue,
    Effect(Expr),
    // Append to a writable local array.
    Push(Local, Expr),
    Return(Expr),
    Ensure(Expr),
    Throw(&'static str, Expr),
}
pub type Stmt = (usize, Statement);
#[derive(Debug)]
pub struct Item {
    pub slots: std::sync::OnceLock<BTreeMap<String, usize>>,
    pub name: String,
    pub task: bool,
    pub inferred_handles: bool,
    pub returns: Option<Ty>,
    pub throws: std::collections::BTreeSet<String>,
    pub params: Vec<(String, Ty)>,
    pub defaults: BTreeMap<String, Value>,
    pub needs: BTreeMap<String, String>,
    pub body: Vec<Stmt>,
    pub result: Expr,
    pub line: usize,
}
struct Token<'a> {
    text: &'a str,
    line: usize,
}
struct Parser<'a> {
    tokens: Vec<Token<'a>>,
    aliases: BTreeMap<String, String>,
    handles: BTreeMap<String, String>,
    i: usize,
    depth: usize,
    reductions: usize,
}
fn lex(src: &str) -> Result<Vec<Token<'_>>> {
    ensure!(src.len() <= 256 * 1024, "source exceeds 256 KiB");
    let mut tokens = vec![];
    let mut line = 1;
    for (index, s) in src.lines().enumerate() {
        line = index + 1;
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let start = i;
            let c = bytes[i];
            i += 1;
            if c.is_ascii_whitespace() {
                continue;
            }
            if c == b'/' && bytes.get(i) == Some(&b'/') {
                break;
            }
            if c == b'"' {
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1
                    }
                    i += 1;
                }
                ensure!(i < bytes.len(), "line {line}: unterminated string");
                i += 1;
            } else if c.is_ascii_alphabetic() || c == b'_' {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1
                }
            } else if c.is_ascii_digit() {
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1
                }
            } else {
                ensure!(
                    b"(){{}}[],.:+-*/=<>!?|".contains(&c),
                    "line {line}: unexpected character"
                );
                if (b"+-*/=<>!".contains(&c) && bytes.get(i) == Some(&b'='))
                    || matches!(
                        (c, bytes.get(i)),
                        (b'=', Some(b'>')) | (b'?', Some(b'?' | b'.'))
                    )
                {
                    i += 1
                }
            }
            tokens.push(Token {
                text: &s[start..i],
                line,
            });
        }
    }
    tokens.push(Token { text: "", line });
    Ok(tokens)
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &'a str {
        self.tokens[self.i].text
    }
    fn line(&self) -> usize {
        self.tokens[self.i].line
    }
    fn eat(&mut self, t: &str) -> bool {
        if self.peek() == t {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn want(&mut self, t: &str) -> Result<()> {
        ensure!(self.eat(t), "expected '{t}', found '{}'", self.peek());
        Ok(())
    }
    fn ident(&mut self) -> Result<String> {
        ensure!(
            !keyword(self.peek()),
            "expected identifier, found '{}'",
            self.peek()
        );
        self.field_name()
    }
    // Field labels come from wire data and never introduce a binding.
    fn field_name(&mut self) -> Result<String> {
        let s = self.peek();
        ensure!(
            s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'),
            "expected identifier, found '{s}'"
        );
        self.i += 1;
        Ok(s.to_owned())
    }
    fn type_name(&self, name: String) -> String {
        self.aliases.get(&name).cloned().unwrap_or(name)
    }
    fn ty(&mut self) -> Result<Ty> {
        self.depth += 1;
        ensure!(self.depth <= 48, "type nested too deeply");
        let mut ty = if self.eat("(") {
            let inner = self.ty()?;
            self.want(")")?;
            inner
        } else {
            match self.ident()?.as_str() {
                "string" => Ty::String,
                "int" => Ty::Int,
                "float64" => Ty::Float,
                "bool" => Ty::Bool,
                "Json" => Ty::Json,
                "Map" => {
                    self.want("<")?;
                    let key = self.ty()?;
                    self.want(",")?;
                    let value = self.ty()?;
                    // Adjacent assignment, as in Map<string,int>={}, lexes as >=.
                    if self.peek() == ">=" {
                        self.tokens[self.i].text = "=";
                    } else {
                        self.want(">")?;
                    }
                    Ty::Map(Box::new(key), Box::new(value))
                }
                name => Ty::Record(self.type_name(name.to_owned())),
            }
        };
        for _ in 0..16 {
            if self.eat("[") {
                self.want("]")?;
                ty = ty.list();
            } else if self.eat("?") {
                ensure!(!matches!(ty, Ty::Optional(_)), "already nullable");
                ty = Ty::Optional(Box::new(ty));
            } else {
                break;
            }
        }
        self.depth -= 1;
        ty.check_size()?;
        Ok(ty)
    }
    fn literal(&mut self) -> Result<String> {
        let token = self.peek();
        ensure!(token.starts_with('"'), "expected quoted string literal");
        self.i += 1;
        match self.string(serde_json::from_str(token)?)? {
            Expr::Str(value) => Ok(value),
            _ => anyhow::bail!("literal choices cannot contain interpolation"),
        }
    }
    fn default_value(&mut self) -> Result<Option<Value>> {
        if !self.eat("=") {
            return Ok(None);
        }
        let sign = if self.eat("-") { "-" } else { "" };
        let v: Value = serde_json::from_str(&format!("{sign}{}", self.peek()))?;
        ensure!(
            v.is_null() || v.is_string() || v.is_boolean() || v.is_number(),
            "expected a scalar literal"
        );
        self.i += 1;
        Ok(Some(v))
    }
    fn permissions(&mut self) -> Result<crate::permissions::Policy> {
        let mut keys = crate::permissions::Policy::new();
        self.want("{")?;
        while !self.eat("}") {
            let handle = self.ident()?;
            self.want(".")?;
            let method = self.ident()?;
            let key = format!("{handle}.{method}");
            ensure!(keys.insert(key.clone()), "duplicate permission '{key}'");
            if !self.eat(",") {
                self.want("}")?;
                break;
            }
        }
        Ok(keys)
    }
    fn record(&mut self, records: &mut Records) -> Result<()> {
        let name = self.ident()?;
        let name = self.type_name(name);
        ensure!(
            !matches!(name.as_str(), "Json" | "Map"),
            "reserved type {name}"
        );
        ensure!(
            name.starts_with(char::is_uppercase),
            "record names start with uppercase"
        );
        self.want("=")?;
        ensure!(
            !records.contains_key(&name) && !records.variants.contains_key(&name),
            "duplicate type {name}"
        );
        if self.peek().starts_with('"') {
            let mut cases = Cases::new();
            loop {
                let value = self.literal()?;
                ensure!(
                    cases.insert(value, vec![]).is_none(),
                    "duplicate string choice in {name}"
                );
                if !self.eat("|") {
                    break;
                }
            }
            return records.add_literals(name, cases);
        }
        if !self.eat("{") {
            let mut cases = Cases::new();
            loop {
                let tag = self.ident()?;
                ensure!(
                    tag.starts_with(char::is_uppercase) && records.constructor(&tag).is_none(),
                    "invalid or ambiguous tag {tag}"
                );
                self.want("(")?;
                let mut payload = Vec::new();
                while !self.eat(")") {
                    let field = self.ident()?;
                    ensure!(
                        field != "kind" && !payload.iter().any(|(k, _)| k == &field),
                        "invalid variant field {field}"
                    );
                    self.want(":")?;
                    payload.push((field, self.ty()?));
                    if !self.eat(",") {
                        self.want(")")?;
                        break;
                    }
                }
                ensure!(
                    cases.insert(tag.clone(), payload).is_none(),
                    "duplicate variant {tag}"
                );
                if !self.eat("|") {
                    break;
                }
            }
            records.variants.insert(name, cases);
            return Ok(());
        }
        let mut fields = Fields::new();
        while !self.eat("}") {
            let key = self.field_name()?;
            self.want(":")?;
            let ty = self.ty()?;
            let default = self.default_value()?;
            ensure!(
                fields.insert(key.clone(), (ty, default)).is_none(),
                "duplicate field '{key}'"
            );
            if !self.eat(",") {
                self.want("}")?;
                break;
            }
        }
        records.insert(name, fields);
        Ok(())
    }
    fn field_values(&mut self) -> Result<Vec<(String, Expr)>> {
        let mut fields = vec![];
        while !self.eat("}") {
            let field = self.field_name()?;
            let value = if self.eat(":") {
                self.expr(0)?
            } else {
                ensure!(
                    !keyword(&field),
                    "field '{field}' requires an explicit value"
                );
                Expr::Var(field.clone().into())
            };
            fields.push((field, value));
            if !self.eat(",") {
                self.want("}")?;
                break;
            }
        }
        Ok(fields)
    }
    fn result(&mut self) -> Result<(usize, Expr)> {
        let line = self.line();
        self.want("return")?;
        ensure!(self.line() == line, "return needs a value on this line");
        let expr =
            if self.peek() == "{" && self.tokens.get(self.i + 1).is_some_and(|t| t.text == "}") {
                self.want("{")?;
                Expr::Output(self.field_values()?)
            } else {
                self.expr(0)?
            };
        Ok((line, expr))
    }
    fn script(&mut self) -> Result<Item> {
        let body = self.statements()?;
        let (line, result) = self.result()?;
        ensure!(
            self.peek().is_empty(),
            "unexpected '{}' after script",
            self.peek()
        );
        Ok(Item {
            slots: Default::default(),
            name: "$script".into(),
            task: true,
            inferred_handles: true,
            returns: None,
            throws: Default::default(),
            params: vec![],
            defaults: BTreeMap::new(),
            needs: crate::catalog::bindings(),
            body,
            result,
            line,
        })
    }
    fn item(&mut self) -> Result<Item> {
        let task = self.eat("task");
        if !task {
            self.want("function")?
        }
        let name = self.ident()?;
        self.want("(")?;
        let mut params = Vec::new();
        let mut defaults = BTreeMap::new();
        while !self.eat(")") {
            let key = self.ident()?;
            self.want(":")?;
            params.push((key.clone(), self.ty()?));
            if let Some(default) = self.default_value()? {
                defaults.insert(key, default);
            }
            if !self.eat(",") {
                self.want(")")?;
                break;
            }
        }
        let mut needs = BTreeMap::new();
        let inferred_handles = task && !self.eat("needs");
        if inferred_handles {
            needs = crate::catalog::bindings();
            for (param, _) in &params {
                needs.remove(param);
            }
        } else if task {
            loop {
                let alias = self.ident()?;
                self.want(":")?;
                let kind = self.ident()?;
                ensure!(
                    !matches!(alias.as_str(), "json" | "text")
                        && !needs.values().any(|v| v == &kind)
                        && needs.insert(alias, kind).is_none(),
                    "reserved or duplicate resource"
                );
                if !self.eat(",") {
                    break;
                }
            }
        }
        let returns = if !task && self.eat(":") {
            Some(self.ty()?)
        } else {
            None
        };
        let mut throws = std::collections::BTreeSet::new();
        if !task {
            for (alias, ty) in &params {
                if let Ty::Record(kind) = ty {
                    if crate::catalog::handles().any(|(_, h)| h == kind) {
                        ensure!(
                            !matches!(alias.as_str(), "json" | "text")
                                && !defaults.contains_key(alias)
                                && needs.insert(alias.clone(), kind.clone()).is_none(),
                            "invalid handle {alias}"
                        );
                    }
                }
            }
            if self.eat("throws") {
                loop {
                    let kind = self.ident()?;
                    ensure!(
                        matches!(
                            kind.as_str(),
                            "IOError" | "DecodeError" | "EncodeError" | "ModuleError"
                        ) && throws.insert(kind.clone()),
                        "invalid error {kind}"
                    );
                    if !self.eat("|") {
                        break;
                    }
                }
            }
        }
        self.want("{")?;
        let outer = std::mem::replace(&mut self.handles, needs);
        let body = self.statements()?;
        let (line, result) = self.result()?;
        let needs = std::mem::replace(&mut self.handles, outer);
        self.want("}")?;
        Ok(Item {
            slots: Default::default(),
            name,
            task,
            inferred_handles,
            returns,
            throws,
            params,
            defaults,
            needs,
            body,
            result,
            line,
        })
    }
    fn block(&mut self) -> Result<Vec<Stmt>> {
        self.want("{")?;
        self.depth += 1;
        ensure!(self.depth <= 48, "nesting too deep");
        let mut body = self.statements()?;
        if self.peek() == "return" {
            let (line, value) = self.result()?;
            body.push((line, Statement::Return(value)));
        }
        self.depth -= 1;
        self.want("}")?;
        Ok(body)
    }
    fn statements(&mut self) -> Result<Vec<Stmt>> {
        let mut out = Vec::new();
        while !matches!(self.peek(), "" | "}" | "return") {
            let line = self.line();
            let st = if self.eat("let") {
                let name = self.ident()?;
                let annotation = if self.eat(":") {
                    Some(self.ty()?)
                } else {
                    None
                };
                self.want("=")?;
                Statement::Let(name.into(), annotation, self.expr(0)?)
            } else if self.eat("for") {
                let it = self.ident()?;
                self.want("in")?;
                if self
                    .peek()
                    .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && self.tokens.get(self.i + 1).is_some_and(|t| t.text == "{")
                {
                    Statement::Loop(it, self.ident()?, self.block()?)
                } else {
                    // Evaluate the source once, into a name no script can use.
                    let source = format!("$for{}", self.i);
                    let value = self.expr(0)?;
                    out.push((line, Statement::Let(source.clone().into(), None, value)));
                    Statement::Loop(it, source, self.block()?)
                }
            } else if self.eat("if") {
                let condition = self.expr(0)?;
                let yes = self.block()?;
                let no = if self.eat("else") {
                    self.block()?
                } else {
                    vec![]
                };
                Statement::If(condition, yes, no)
            } else if self.eat("while") {
                Statement::While(self.expr(0)?, self.block()?)
            } else if self.eat("ensure") {
                Statement::Ensure(self.expr(0)?)
            } else if self.eat("throw") {
                let kind = match self.ident()?.as_str() {
                    "IOError" => "IOError",
                    "ModuleError" => "ModuleError",
                    "EncodeError" => "EncodeError",
                    "DecodeError" => "DecodeError",
                    other => anyhow::bail!("unknown error {other}"),
                };
                self.want("(")?;
                let message = self.expr(0)?;
                self.want(")")?;
                Statement::Throw(kind, message)
            } else if self.eat("break") {
                Statement::Break
            } else if self.eat("continue") {
                Statement::Continue
            } else if self.tokens.get(self.i + 1).is_some_and(|t| t.text == "[") {
                let name = self.ident()?;
                self.want("[")?;
                let key = self.expr(0)?;
                self.want("]")?;
                self.want("=")?;
                Statement::Put(name.into(), key, self.expr(0)?)
            } else if self.tokens.get(self.i + 1).is_some_and(|t| t.text == ".")
                && self
                    .tokens
                    .get(self.i + 2)
                    .is_some_and(|t| t.text == "push")
                && !self
                    .handles
                    .get(self.peek())
                    .is_some_and(|kind| crate::module::for_kind(kind).is_some())
            {
                let name = self.ident()?;
                self.i += 2;
                self.want("(")?;
                let value = self.expr(0)?;
                self.want(")")?;
                Statement::Push(name.into(), value)
            } else if self.peek() == "try"
                || self.tokens.get(self.i + 1).is_some_and(|t| t.text == ".")
            {
                Statement::Effect(self.expr(0)?)
            } else {
                let name = self.ident()?;
                let op = self.peek();
                ensure!(
                    matches!(op, "=" | "+=" | "-=" | "*=" | "/="),
                    "expected assignment"
                );
                self.i += 1;
                let mut rhs = self.expr(0)?;
                if op != "=" {
                    rhs = Expr::Binary(
                        op[..1].to_owned(),
                        Box::new(Expr::Var(name.clone().into())),
                        Box::new(rhs),
                    )
                }
                Statement::Set(name.into(), rhs)
            };
            ensure!(
                self.peek() == "}" || self.line() > self.tokens[self.i - 1].line,
                "statements need separate lines"
            );
            out.push((line, st));
        }
        Ok(out)
    }
    fn expr(&mut self, min: u8) -> Result<Expr> {
        self.depth += 1;
        ensure!(self.depth <= 48, "expression nested too deeply");
        let start = self.i;
        let mut lhs = self.atom()?;
        loop {
            ensure!(self.i - start < 192, "expression too long");
            let op = self.peek();
            if op == "catch" && min == 0 {
                self.i += 1;
                let binding = self.ident()?;
                self.want("=>")?;
                lhs = Expr::Catch(Box::new(lhs), binding, Box::new(self.expr(0)?));
                continue;
            }
            let prec = match op {
                "??" => 0,
                "==" | "!=" | "<" | ">" | "<=" | ">=" => 3,
                "or" => 1,
                "and" => 2,
                "+" | "-" => 4,
                "*" | "/" => 5,
                _ => break,
            };
            if prec < min {
                break;
            }
            self.i += 1;
            lhs = Expr::Binary(op.to_owned(), Box::new(lhs), Box::new(self.expr(prec + 1)?));
        }
        self.depth -= 1;
        Ok(lhs)
    }
    fn args(&mut self, receiver: &str, method: &str) -> Result<Vec<Expr>> {
        self.want("(")?;
        let mut args = Vec::new();
        // Defaults belong to the declared receiver, even when aliases
        // shadow the conventional names of other toolkit handles.
        let owner = self.handles.get(receiver).map_or(receiver, String::as_str);
        let params = crate::catalog::find(owner, method)
            .map(|m| m.args.as_slice())
            .unwrap_or_default();
        let mut labelled = false;
        while !self.eat(")") {
            let named = self.tokens.get(self.i + 1).is_some_and(|t| t.text == ":");
            if named {
                labelled = true;
                let key = self.ident()?;
                self.want(":")?;
                while let Some((label, _, default)) = params.get(args.len()) {
                    if *label == key {
                        break;
                    }
                    args.push(default.clone().ok_or_else(|| anyhow!("missing {label}"))?);
                }
                ensure!(
                    args.len() < params.len(),
                    "unknown or out-of-order argument {key}"
                );
            } else if labelled {
                anyhow::bail!("positional argument after a named argument")
            }
            args.push(self.expr(0)?);
            if !self.eat(",") {
                self.want(")")?;
                break;
            }
        }
        while let Some((_, _, Some(default))) = params.get(args.len()) {
            args.push(default.clone());
        }
        Ok(args)
    }
    fn array(&mut self) -> Result<Expr> {
        if self.eat("]") {
            return Ok(Expr::List(vec![]));
        }
        let first = self.expr(0)?;
        if self.eat("for") {
            let name = self.ident()?;
            self.want("in")?;
            let src = self.expr(0)?;
            let guard = if self.eat("if") {
                Some(Box::new(self.expr(0)?))
            } else {
                None
            };
            self.want("]")?;
            return Ok(Expr::Collect(Box::new(first), name, Box::new(src), guard));
        }
        let mut values = vec![first];
        while self.eat(",") && self.peek() != "]" {
            values.push(self.expr(0)?)
        }
        self.want("]")?;
        Ok(Expr::List(values))
    }
    fn call_args(&mut self) -> Result<Arguments> {
        self.want("(")?;
        let mut args = Vec::new();
        let mut named = false;
        while !self.eat(")") {
            let key = if self.tokens.get(self.i + 1).is_some_and(|t| t.text == ":") {
                named = true;
                let key = self.ident()?;
                self.want(":")?;
                Some(key)
            } else {
                ensure!(!named, "positional argument after named argument");
                None
            };
            args.push((key, self.expr(0)?));
            if !self.eat(",") {
                self.want(")")?;
                break;
            }
        }
        Ok(args)
    }
    fn string(&mut self, text: String) -> Result<Expr> {
        if !text.contains(['{', '}']) {
            return Ok(Expr::Str(text));
        }
        let mut parts = vec![];
        let mut rest = text.as_str();
        let mut literal = String::new();
        while let Some(at) = rest.find(['{', '}']) {
            literal.push_str(&rest[..at]);
            rest = &rest[at..];
            if rest.starts_with("{{") || rest.starts_with("}}") {
                literal.push(rest.as_bytes()[0] as char);
                rest = &rest[2..];
                continue;
            }
            ensure!(
                rest.starts_with('{'),
                "double the closing brace for a literal"
            );
            let end = rest.find('}').context("unterminated interpolation")?;
            if !literal.is_empty() {
                parts.push(Expr::Str(std::mem::take(&mut literal)));
            }
            let mut p = Parser {
                tokens: lex(&rest[1..end])?,
                aliases: self.aliases.clone(),
                i: 0,
                depth: self.depth,
                reductions: self.reductions,
                handles: self.handles.clone(),
            };
            let expr = p.expr(0)?;
            ensure!(p.peek().is_empty(), "invalid interpolation");
            // Each interpolation has its own token offsets, but shares the
            // program's reduction metadata with every other expression.
            self.reductions = p.reductions;
            parts.push(expr);
            rest = &rest[end + 1..];
        }
        literal.push_str(rest);
        if parts.is_empty() {
            return Ok(Expr::Str(literal));
        }
        if !literal.is_empty() {
            parts.push(Expr::Str(literal));
        }
        Ok(Expr::Interpolate(parts))
    }
    fn atom(&mut self) -> Result<Expr> {
        use Expr::*;
        let propagate = self.eat("try");
        let s = self.peek();
        // Keep `parallel` usable as a binding in conditions such as `if parallel { ... }`.
        let mut e = if s == "parallel"
            && self.tokens.get(self.i + 1).is_some_and(|t| t.text == "{")
            && self.tokens.get(self.i + 3).is_some_and(|t| t.text == ":")
        {
            self.i += 2;
            Parallel(self.field_values()?)
        } else if self.eat("null") {
            Null
        } else if self.eat("match") {
            // Contextual so existing matches on a binding named attempt still parse.
            let attempt = self.peek() == "attempt"
                && self.tokens.get(self.i + 2).is_some_and(|t| t.text == ".")
                && self.eat("attempt");
            let subject = self.expr(0)?;
            self.want("{")?;
            let mut arms = Vec::new();
            while !self.eat("}") {
                let literal = self.peek().starts_with('"');
                let tag = if literal {
                    self.literal()?
                } else {
                    self.ident()?
                };
                if !literal {
                    self.want("(")?;
                }
                let mut names = Vec::new();
                while !literal && !self.eat(")") {
                    names.push(self.ident()?);
                    if !self.eat(",") {
                        self.want(")")?;
                        break;
                    }
                }
                self.want("=>")?;
                arms.push(Arm {
                    literal,
                    tag,
                    names,
                    value: self.expr(0)?,
                });
                self.eat(",");
            }
            if attempt {
                Attempt(Box::new(subject), arms)
            } else {
                Match(Box::new(subject), arms)
            }
        } else if self.eat("(") {
            let v = self.expr(0)?;
            self.want(")")?;
            v
        } else if self.peek() == "{"
            && self.tokens.get(self.i + 1).is_some_and(|t| {
                t.text
                    .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            })
        {
            self.want("{")?;
            Output(self.field_values()?)
        } else if self.eat("{") {
            let mut items = Vec::new();
            while !self.eat("}") {
                let key = if self.peek().starts_with('"') {
                    Str(self.literal()?)
                } else {
                    let sign = if self.eat("-") { "-" } else { "" };
                    let n = format!("{sign}{}", self.peek())
                        .parse()
                        .context("expected string or integer map key")?;
                    self.i += 1;
                    Int(n)
                };
                self.want(":")?;
                items.push((key, self.expr(0)?));
                if !self.eat(",") {
                    self.want("}")?;
                    break;
                }
            }
            Map(items)
        } else if self.eat("[") {
            self.array()?
        } else if self.eat("not") {
            Not(Box::new(self.expr(3)?))
        } else if self.eat("-") {
            if self.eat("9223372036854775808") {
                Int(i64::MIN)
            } else {
                Neg(Box::new(self.expr(6)?))
            }
        } else if self.eat("true") {
            Bool(true)
        } else if self.eat("false") {
            Bool(false)
        } else if s.starts_with('"') {
            self.i += 1;
            self.string(serde_json::from_str(s)?)?
        } else if s.starts_with(|c: char| c.is_ascii_digit()) {
            self.i += 1;
            if s.contains('.') {
                let n = s.parse::<f64>()?;
                ensure!(n.is_finite(), "invalid number");
                Num(n)
            } else {
                Int(s.parse()?)
            }
        } else {
            let name = self.ident()?;
            if self.peek() == "(" {
                Call(name, self.call_args()?)
            } else if name.starts_with(char::is_uppercase) && self.eat("{") {
                let fields = self.field_values()?;
                Record(self.type_name(name), fields)
            } else if self.peek() == "."
                && self
                    .handles
                    .get(&name)
                    .and_then(|kind| crate::module::for_kind(kind))
                    .is_some()
            {
                self.i += 1;
                let method = self.ident()?;
                ModuleCall(name, method, self.call_args()?)
            } else if self.peek() == "."
                && self
                    .tokens
                    .get(self.i + 2)
                    .is_some_and(|t| matches!(t.text, "(" | "<"))
                && !matches!(
                    self.tokens[self.i + 1].text,
                    "count"
                        | "sum"
                        | "min"
                        | "max"
                        | "get"
                        | "take"
                        | "skip"
                        | "keys"
                        | "values"
                        | "map"
                        | "parallelMap"
                        | "filter"
                        | "sortBy"
                )
                && (self.tokens[self.i + 2].text == "("
                    || matches!(
                        self.tokens[self.i + 1].text,
                        "decode" | "json" | "jsonl" | "fetchAll"
                    ))
            {
                self.i += 1;
                let method = self.ident()?;
                if matches!(method.as_str(), "jsonl" | "fetchAll") && self.eat("<") {
                    let element = self.ty()?;
                    self.want(">")?;
                    let args = self.args(&name, &method)?;
                    DecodeItems(
                        element.list(),
                        Box::new(Try(Box::new(Method(name, method, args)))),
                    )
                } else if (name == "json" && method == "decode") || method == "json" {
                    let ty = if method == "json" && self.peek() == "(" {
                        Ty::Json
                    } else {
                        self.want("<")?;
                        let ty = self.ty()?;
                        self.want(">")?;
                        ty
                    };
                    self.want("(")?;
                    let owner = self.handles.get(&name).map(String::as_str);
                    let text = if method == "json" && owner == Some("Stdin") {
                        Try(Box::new(Method(name, "text".into(), vec![])))
                    } else {
                        let web = owner == Some("Web");
                        let value = self.expr(0)?;
                        if method == "json" {
                            let read = Try(Box::new(Method(name, "read".into(), vec![value])));
                            if web {
                                read
                            } else {
                                Field(Box::new(read), "text".into())
                            }
                        } else {
                            value
                        }
                    };
                    self.want(")")?;
                    Decode(ty, Box::new(text))
                } else {
                    let mut args = self.args(&name, &method)?;
                    // The argument count separates `text.trim(s)` from a
                    // method on a local that is itself named `text`.
                    if name != "json" && crate::catalog::text_method(&method) == Some(args.len()) {
                        args.insert(0, Var(name.into()));
                        Method("text".into(), method, args)
                    } else {
                        Method(name, method, args)
                    }
                }
            } else {
                Var(name.into())
            }
        };
        if propagate {
            e = Try(Box::new(e))
        }
        let mut chain = 0;
        while matches!(self.peek(), "." | "?." | "[") {
            chain += 1;
            ensure!(chain <= 24, "method chain too long");
            e = if self.eat("?.") {
                OptionalField(Box::new(e), self.field_name()?)
            } else if self.eat("[") {
                let index = self.expr(0)?;
                self.want("]")?;
                Index(Box::new(e), Box::new(index))
            } else {
                self.want(".")?;
                let field = self.field_name()?;
                if matches!(field.as_str(), "keys" | "values") && self.eat("(") {
                    self.want(")")?;
                    if field == "keys" {
                        Keys(Box::new(e), Default::default())
                    } else {
                        Values(Box::new(e), Default::default())
                    }
                } else if matches!(field.as_str(), "get" | "take" | "skip") && self.eat("(") {
                    let index = Box::new(self.expr(0)?);
                    self.want(")")?;
                    match field.as_str() {
                        "take" => Take(Box::new(e), index),
                        "skip" => Skip(Box::new(e), index),
                        _ => Get(Box::new(e), index),
                    }
                } else if field == "parallelMap" && self.eat("(") {
                    let workers = self.expr(0)?;
                    self.want(",")?;
                    let name = self.ident()?;
                    self.want("=>")?;
                    let body = self.expr(0)?;
                    self.want(")")?;
                    ParallelMap(Box::new(e), Box::new(workers), name, Box::new(body))
                } else if matches!(field.as_str(), "map" | "filter" | "sortBy") && self.eat("(") {
                    let name = self.ident()?;
                    self.want("=>")?;
                    let body = Box::new(self.expr(0)?);
                    let result = match field.as_str() {
                        "map" => Collect(body, name, Box::new(e), None),
                        "filter" => Collect(
                            Box::new(Var(name.clone().into())),
                            name,
                            Box::new(e),
                            Some(body),
                        ),
                        _ => {
                            let descending = if self.eat(",") {
                                self.want("descending")?;
                                self.want(":")?;
                                self.expr(0)?
                            } else {
                                Bool(false)
                            };
                            SortBy(Box::new(e), name, body, Box::new(descending))
                        }
                    };
                    self.want(")")?;
                    result
                } else if matches!(field.as_str(), "count" | "sum" | "min" | "max") && self.eat("(")
                {
                    self.want(")")?;
                    let kind = match field.as_str() {
                        "sum" => Reduction::Sum,
                        "min" => Reduction::Min,
                        "max" => Reduction::Max,
                        _ => Reduction::Count,
                    };
                    self.reductions += 1;
                    Reduce(kind, self.reductions, Box::new(e))
                } else if self.peek() == "(" {
                    let Some(count) = crate::catalog::text_method(&field) else {
                        anyhow::bail!("unknown method '{field}'")
                    };
                    let mut args = vec![e];
                    self.want("(")?;
                    while !self.eat(")") {
                        args.push(self.expr(0)?);
                        if !self.eat(",") {
                            self.want(")")?;
                            break;
                        }
                    }
                    ensure!(
                        args.len() == count + 1,
                        "{field} expects {count} argument(s), got {}",
                        args.len() - 1
                    );
                    Method("text".into(), field, args)
                } else {
                    Field(Box::new(e), field)
                }
            }
        }
        Ok(e)
    }
}
pub fn keyword(s: &str) -> bool {
    matches!(
        s,
        "let"
            | "task"
            | "function"
            | "for"
            | "in"
            | "if"
            | "return"
            | "try"
            | "needs"
            | "else"
            | "true"
            | "false"
            | "and"
            | "or"
            | "not"
            | "while"
            | "break"
            | "continue"
            | "type"
            | "match"
            | "null"
            | "catch"
            | "throws"
            | "throw"
            | "ensure"
    )
}

// Resolve aliases only at declarations, type annotations and record
// constructors. Variables, parameter names and wire keys stay untouched.
fn type_aliases(tokens: &[Token]) -> BTreeMap<String, String> {
    static NAMES: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
        let mut records = Records::default();
        crate::check::builtins(&mut records).expect("distinct built-in types");
        let names = records.keys().chain(records.variants.keys());
        names
            .map(String::as_str)
            .chain(["Document", "Hit"])
            .map(|n| (n.to_owned(), format!("My{n}")))
            .collect()
    });
    tokens
        .windows(3)
        .filter(|t| t[0].text == "type" && t[2].text == "=")
        .filter_map(|t| NAMES.get_key_value(t[1].text))
        .map(|(name, alias)| (name.clone(), alias.clone()))
        .collect()
}

pub fn parse(src: &str, inline: bool) -> Result<Program> {
    let tokens = lex(src)?;
    let mut p = Parser {
        aliases: type_aliases(&tokens),
        tokens,
        handles: crate::catalog::bindings(),
        i: 0,
        depth: 0,
        reductions: 0,
    };
    let result = (|| -> Result<Program> {
        let permissions = if !inline
            && p.peek() == "permissions"
            && p.tokens.get(1).is_some_and(|t| t.text == "{")
        {
            p.want("permissions")?;
            Some(p.permissions()?)
        } else {
            None
        };
        let mut records = Records::default();
        let mut items = vec![];
        if inline {
            let result = p.expr(0)?;
            ensure!(p.peek().is_empty(), "unexpected '{}'", p.peek());
            items.push(Item {
                slots: Default::default(),
                name: "$eval".into(),
                task: true,
                inferred_handles: true,
                returns: None,
                throws: Default::default(),
                params: vec![],
                defaults: BTreeMap::new(),
                needs: crate::catalog::bindings(),
                body: vec![],
                result,
                line: 1,
            });
        } else {
            while !p.peek().is_empty() {
                if p.eat("type") {
                    p.record(&mut records)?;
                } else if !matches!(p.peek(), "task" | "function") && items.iter().all(|i| !i.task)
                {
                    items.push(p.script()?);
                } else {
                    items.push(p.item()?)
                }
            }
        }
        ensure!(!items.is_empty(), "empty program");
        Ok(Program {
            records,
            items,
            permissions,
        })
    })();
    result.map_err(|e| crate::diagnostic::at(e, p.line()))
}

// Agents send unfinished and damaged source. Every damaged script must be
// accepted or refused with an error. A panic or a stack overflow fails here.
#[test]
fn damaged_source_is_refused_without_a_crash() {
    let mut scripts = vec![];
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/examples")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "jlt") {
            scripts.push(std::fs::read_to_string(path).unwrap().replace("\r\n", "\n"));
        }
    }
    scripts.sort();
    assert!(scripts.len() > 5);
    let try_one = |source: &str| {
        let Ok(mut program) = parse(source, false) else {
            return false;
        };
        crate::check::builtins(&mut program.records).is_ok()
            && crate::check::check(&program).is_ok()
    };
    let pieces = [
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        "<",
        ">",
        "\"",
        "{{",
        "\\",
        ",",
        ":",
        "=",
        "=>",
        "?",
        "??",
        ".",
        "\n",
        "//",
        "π",
        "\0",
        "9223372036854775808",
        "1e999",
        "-",
        "let ",
        "if ",
        "for ",
        "return ",
        "type ",
        "match ",
        "try ",
        "catch ",
        "null",
        "permissions {",
    ];
    // A fixed generator, so that a failure can be repeated on any platform.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut below = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let mut refused = 0;
    for _ in 0..20_000 {
        let source = &scripts[below(scripts.len())];
        let mut chars: Vec<char> = source.chars().collect();
        for _ in 0..=below(3) {
            let at = below(chars.len() + 1);
            let end = (at + below(12)).min(chars.len());
            match below(4) {
                0 => chars.truncate(at),
                1 => drop(chars.drain(at..end)),
                2 => {
                    let copy: Vec<_> = chars[at..end].to_vec();
                    let to = below(chars.len() + 1);
                    chars.splice(to..to, copy);
                }
                _ => drop(chars.splice(at..at, pieces[below(pieces.len())].chars())),
            }
        }
        refused += usize::from(!try_one(&String::from_iter(chars)));
    }
    assert!(refused > 5_000, "{refused}");
    for open in [
        "(",
        "[",
        "{",
        "not ",
        "-",
        "{ a: ",
        "\"{",
        "if true { ",
        "x => ",
        "f(",
        "try ",
    ] {
        for depth in [100, 10_000] {
            assert!(
                !try_one(&format!("return {}", open.repeat(depth))),
                "{open}"
            );
        }
    }
}

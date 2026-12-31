// The native ABI accepts read-only slots and one writable step counter.
// Generated loops get their bounds from the same slot as their data pointer.
use crate::{
    runtime::Data,
    syntax::{Expr, Item, Statement, Stmt, Ty},
};
use anyhow::{anyhow, ensure, Result};
use cranelift::prelude::*;
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, Linkage, Module};
use std::{
    collections::HashMap,
    mem::{offset_of, size_of},
};

#[repr(C)]
struct Slot {
    value: f64,
    ptr: *const f64,
    len: usize,
}
type Kernel = unsafe extern "C" fn(*const Slot, *mut usize) -> f64;

struct Lower<'a, 'b> {
    b: FunctionBuilder<'a>,
    budget: Value,
    vars: HashMap<&'b str, Variable>,
    arrays: HashMap<&'b str, (Value, Value)>,
}
impl<'a, 'b> Lower<'a, 'b> {
    fn bind(&mut self, n: &'b str, v: Value) {
        let var = self.b.declare_var(types::F64);
        self.b.def_var(var, v);
        self.vars.insert(n, var);
    }
    // A native trap would take down the host. Return a reserved non-finite
    // value immediately, before any later expression can hide the failure.
    fn guard(&mut self, ok: Value, failure: f64) {
        let next = self.b.create_block();
        let error = self.b.create_block();
        self.b.set_cold_block(error);
        self.b.ins().brif(ok, next, &[], error, &[]);
        self.b.switch_to_block(error);
        self.b.seal_block(error);
        let code = self.b.ins().f64const(failure);
        self.b.ins().return_(&[code]);
        self.b.switch_to_block(next);
        self.b.seal_block(next);
    }
    fn expr(&mut self, expr: &Expr) -> Value {
        match expr {
            Expr::Var(n) => self.b.use_var(self.vars[n.as_str()]),
            Expr::Int(x) => self.b.ins().f64const(*x as f64),
            Expr::Neg(x) => {
                let v = self.expr(x);
                self.b.ins().fneg(v)
            }
            Expr::Num(x) => self.b.ins().f64const(*x),
            Expr::Binary(op, l, r) => {
                let a = self.expr(l);
                let b = self.expr(r);
                let ins = self.b.ins();
                let result = match op.as_str() {
                    "+" => ins.fadd(a, b),
                    "-" => ins.fsub(a, b),
                    "*" => ins.fmul(a, b),
                    "/" => ins.fdiv(a, b),
                    ">" => ins.fcmp(FloatCC::GreaterThan, a, b),
                    "<" => ins.fcmp(FloatCC::LessThan, a, b),
                    ">=" => ins.fcmp(FloatCC::GreaterThanOrEqual, a, b),
                    "<=" => ins.fcmp(FloatCC::LessThanOrEqual, a, b),
                    "==" => ins.fcmp(FloatCC::Equal, a, b),
                    "!=" => ins.fcmp(FloatCC::NotEqual, a, b),
                    _ => unreachable!(),
                };
                if matches!(op.as_str(), "+" | "-" | "*" | "/") {
                    let abs = self.b.ins().fabs(result);
                    let max = self.b.ins().f64const(f64::MAX);
                    let ok = self.b.ins().fcmp(FloatCC::LessThanOrEqual, abs, max);
                    self.guard(ok, f64::NAN);
                }
                result
            }
            _ => unreachable!("type checker rejected non-numeric expression"),
        }
    }
    fn block(&mut self, stmts: &'b [Stmt]) {
        for (_, s) in stmts {
            match s {
                Statement::Let(n, _, expr) => {
                    let v = self.expr(expr);
                    self.bind(n, v);
                }
                Statement::Set(n, expr) => {
                    let v = self.expr(expr);
                    self.b.def_var(self.vars[n.as_str()], v);
                }
                Statement::If(expr, body, otherwise) => {
                    let no = self.b.create_block();
                    let cond = self.expr(expr);
                    let yes = self.b.create_block();
                    let end = self.b.create_block();
                    self.b.ins().brif(cond, yes, &[], no, &[]);
                    self.b.switch_to_block(yes);
                    self.b.seal_block(yes);
                    self.block(body);
                    self.b.ins().jump(end, &[]);
                    self.b.switch_to_block(no);
                    self.b.seal_block(no);
                    self.block(otherwise);
                    self.b.ins().jump(end, &[]);
                    self.b.switch_to_block(end);
                    self.b.seal_block(end);
                }
                Statement::Put(..)
                | Statement::Ensure(_)
                | Statement::Throw(..)
                | Statement::Return(..)
                | Statement::While(..)
                | Statement::Break
                | Statement::Continue
                | Statement::Push(..)
                | Statement::Effect(_) => unreachable!(),
                Statement::Loop(it, source, body) => {
                    let (ptr, len) = self.arrays[source.as_str()];
                    // Kernel loops have fixed trip counts and no early exits.
                    // Reserve once on the executed branch, outside the hot loop.
                    let before = self
                        .b
                        .ins()
                        .load(types::I64, MemFlagsData::new(), self.budget, 0);
                    let enough = self
                        .b
                        .ins()
                        .icmp(IntCC::UnsignedGreaterThanOrEqual, before, len);
                    // Evaluate the permitted prefix. A non-finite value in
                    // that prefix precedes failure on the next iteration.
                    let count = self.b.ins().umin(before, len);
                    let after = self.b.ins().isub(before, count);
                    self.b
                        .ins()
                        .store(MemFlagsData::new(), after, self.budget, 0);
                    let head = self.b.create_block();
                    let work = self.b.create_block();
                    let end = self.b.create_block();
                    self.b.append_block_param(head, types::I64);
                    let zero = self.b.ins().iconst(types::I64, 0);
                    self.b.ins().jump(head, &[zero.into()]);
                    self.b.switch_to_block(head);
                    let i = self.b.block_params(head)[0];
                    let more = self.b.ins().icmp(IntCC::UnsignedLessThan, i, count);
                    self.b.ins().brif(more, work, &[], end, &[]);
                    self.b.switch_to_block(work);
                    self.b.seal_block(work);
                    let delta = self.b.ins().imul_imm_u(i, 8);
                    let p = self.b.ins().iadd(ptr, delta);
                    let value = self.b.ins().load(types::F64, MemFlagsData::new(), p, 0);
                    self.bind(it, value);
                    self.block(body);
                    let j = self.b.ins().iadd_imm_u(i, 1);
                    self.b.ins().jump(head, &[j.into()]);
                    self.b.seal_block(head);
                    self.b.switch_to_block(end);
                    self.b.seal_block(end);
                    self.guard(enough, f64::INFINITY);
                }
            }
        }
    }
}

// Whole-function kernels use float64. Typed loop kernels are selected
// separately by the task evaluator when physical columns are available.
pub fn eligible(item: &Item) -> bool {
    fn scalar(expr: &Expr) -> bool {
        match expr {
            Expr::Var(_) | Expr::Int(_) | Expr::Num(_) => true,
            Expr::Neg(x) => scalar(x),
            Expr::Binary(_, a, b) => scalar(a) && scalar(b),
            _ => false,
        }
    }
    fn block(body: &[Stmt], nested: bool) -> bool {
        body.iter().all(|(_, s)| match s {
            Statement::Let(_, None | Some(Ty::Float), x) | Statement::Set(_, x) => scalar(x),
            Statement::Loop(_, _, body) => !nested && block(body, true),
            Statement::If(cond, a, b) => scalar(cond) && block(a, nested) && block(b, nested),
            _ => false,
        })
    }
    !item.task
        && item.returns == Some(Ty::Float)
        && item
            .params
            .iter()
            .all(|(_, ty)| matches!(ty, Ty::Float | Ty::Array))
        && scalar(&item.result)
        && block(&item.body, false)
}
pub struct Engine {
    module: JITModule,
    cache: HashMap<String, Kernel>,
    slots: crate::loops::Cache,
}
impl Engine {
    pub fn new() -> Result<Self> {
        ensure!(
            usize::BITS == 64,
            "JitUnavailable: requires a 64-bit target"
        );
        let mut flags = settings::builder();
        flags.set("opt_level", "speed")?;
        flags.set("use_colocated_libcalls", "false")?;
        flags.set("is_pic", "false")?;
        let isa = cranelift_native::builder()
            .map_err(|e| anyhow!("JitUnavailable: {e}"))?
            .finish(settings::Flags::new(flags))?;
        let module = JITModule::new(JITBuilder::with_isa(isa, default_libcall_names()));
        Ok(Self {
            module,
            cache: HashMap::new(),
            slots: Default::default(),
        })
    }
    pub(crate) fn slot_parts(&mut self) -> (&mut JITModule, &mut crate::loops::Cache) {
        (&mut self.module, &mut self.slots)
    }

    fn compile(&mut self, item: &Item) -> Result<Kernel> {
        let m = &mut self.module;
        let mut ctx = m.make_context();
        ctx.func.signature.params.push(AbiParam::new(types::I64));
        ctx.func.signature.params.push(AbiParam::new(types::I64));
        ctx.func.signature.returns.push(AbiParam::new(types::F64));
        let id = m.declare_function(
            &format!("jia_{}", item.name),
            Linkage::Local,
            &ctx.func.signature,
        )?;
        ctx.func.name = cranelift::codegen::ir::UserFuncName::user(0, id.as_u32());
        let mut fctx = FunctionBuilderContext::new();
        let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        b.seal_block(entry);
        let base = b.block_params(entry)[0];
        let budget = b.block_params(entry)[1];
        let mut lower = Lower {
            b,
            budget,
            vars: HashMap::new(),
            arrays: HashMap::new(),
        };
        for (index, (name, ty)) in item.params.iter().enumerate() {
            let mut load = |t, offset| {
                lower.b.ins().load(
                    t,
                    MemFlagsData::new(),
                    base,
                    (index * size_of::<Slot>() + offset) as i32,
                )
            };
            match ty {
                Ty::Array => {
                    let ptr = load(types::I64, offset_of!(Slot, ptr));
                    let len = load(types::I64, offset_of!(Slot, len));
                    lower.arrays.insert(name, (ptr, len));
                }
                Ty::Float => {
                    let scalar = load(types::F64, offset_of!(Slot, value));
                    lower.bind(name, scalar)
                }
                _ => unreachable!(),
            }
        }
        lower.block(&item.body);
        let result = lower.expr(&item.result);
        lower.b.ins().return_(&[result]);
        lower.b.finalize(m.target_config());
        m.define_function(id, &mut ctx)?;
        m.finalize_definitions()?;
        // SAFETY: the declared signature uses the platform C ABI with two
        // pointer-sized arguments and one f64 result. Code lives in self.module.
        Ok(unsafe { std::mem::transmute::<*const u8, Kernel>(m.get_finalized_function(id)) })
    }
    pub fn call(&mut self, item: &Item, args: &[Data], remaining: &mut usize) -> Result<f64> {
        ensure!(args.len() == item.params.len(), "invalid kernel arity");
        let mut slots = Vec::with_capacity(args.len());
        for ((_, ty), arg) in item.params.iter().zip(args) {
            slots.push(match (ty, arg) {
                (Ty::Array, Data::Array(a)) => Slot {
                    value: 0.0,
                    ptr: a.as_ptr(),
                    len: a.len(),
                },
                (Ty::Float, Data::Float(v)) => Slot {
                    value: *v,
                    ptr: std::ptr::null(),
                    len: 0,
                },
                _ => anyhow::bail!("invalid kernel argument"),
            });
        }
        // The cache is scoped to one checked program, where names are unique.
        let fun = if let Some(f) = self.cache.get(&item.name) {
            *f
        } else {
            let f = self.compile(item)?;
            self.cache.insert(item.name.clone(), f);
            f
        };
        // SAFETY: slots and the owning arguments outlive this synchronous call.
        // Generated code only loads array elements under the unsigned bounds test.
        // The second argument is an exclusive, aligned 64-bit counter valid
        // for this call. Generated code only accesses offset zero of it.
        let result = unsafe { fun(slots.as_ptr(), remaining) };
        ensure!(result != f64::INFINITY, "task iteration budget exhausted");
        ensure!(
            result.is_finite(),
            "non-finite result cannot be represented in JSON"
        );
        Ok(result)
    }
}

// Fuse a checked float comprehension with its consumer. Keep potentially
// fallible projections and effects in the interpreter. Captures are passed
// as arguments so reusing the same site never freezes a previous value.
pub fn reduction(
    id: usize,
    kind: crate::syntax::Reduction,
    body: &Expr,
    it: &str,
    guard: Option<&Expr>,
    names: &std::collections::BTreeMap<String, Ty>,
) -> Option<Item> {
    use crate::syntax::Reduction;
    use Expr::*;
    fn scalar(
        e: &Expr,
        it: &str,
        names: &std::collections::BTreeMap<String, Ty>,
        params: &mut Vec<(String, Ty)>,
        arithmetic: bool,
    ) -> bool {
        match e {
            Var(n) if n.as_str() == it => true,
            Var(n) if names.get(n.as_str()) == Some(&Ty::Float) => {
                if !params.iter().any(|(k, _)| k == n.as_str()) {
                    params.push((n.to_string(), Ty::Float));
                }
                true
            }
            Num(_) => true,
            Neg(x) => scalar(x, it, names, params, arithmetic),
            Binary(op, l, r) if arithmetic && matches!(op.as_str(), "+" | "-" | "*") => {
                scalar(l, it, names, params, true) && scalar(r, it, names, params, true)
            }
            _ => false,
        }
    }
    let mut params = vec![("$input".into(), Ty::Array)];
    let value = match kind {
        Reduction::Count if matches!(body,Var(n) if n.as_str()==it) => Num(1.0),
        Reduction::Sum if scalar(body, it, names, &mut params, true) => body.clone(),
        _ => return None,
    };
    let acc = || Var("$total".into());
    let add = Statement::Set(
        "$total".into(),
        Binary("+".into(), Box::new(acc()), Box::new(value)),
    );
    let step = if let Some(pred) = guard {
        let Binary(op, l, r) = pred else { return None };
        if !matches!(op.as_str(), ">" | "<" | ">=" | "<=" | "==" | "!=")
            || !scalar(l, it, names, &mut params, false)
            || !scalar(r, it, names, &mut params, false)
        {
            return None;
        }
        Statement::If(pred.clone(), vec![(0, add)], vec![])
    } else {
        add
    };
    Some(Item {
        slots: Default::default(),
        task: false,
        inferred_handles: false,
        returns: Some(Ty::Float),
        throws: Default::default(),
        name: format!("$reduce_{kind:?}_{id}"),
        params,
        needs: Default::default(),
        defaults: Default::default(),
        body: vec![
            (0, Statement::Let("$total".into(), None, Num(0.0))),
            (
                0,
                Statement::Loop(it.into(), "$input".into(), vec![(0, step)]),
            ),
        ],
        result: acc(),
        line: 0,
    })
}

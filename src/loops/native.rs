// Native implementation of the same checked instruction stream as the
// slot interpreter. No helper calls, side effects or arbitrary indexing.
use super::{Kind, Op, Plan, Slot, Source, Step};
use crate::jit::Engine;
use anyhow::{bail, ensure, Result};
use cranelift::prelude::*;
use cranelift_jit::JITModule;
use cranelift_module::Module;

const MAX_COLUMNS: usize = 32;
// Keep small or highly complex loops on the checked slot path.
const MIN_ROWS: usize = 131_072;
const MAX_SLOTS: usize = 256;

type Kernel = unsafe extern "C" fn(*mut i64, *const *const u8, usize, *mut usize) -> usize;

struct Compiled {
    code: Vec<Step>,
    inputs: Vec<Slot>,
    width: usize,
    errors: Vec<String>,
    run: Kernel,
}

#[derive(Default)]
pub(crate) struct Cache(Vec<Compiled>);

struct Lower<'a, 'b> {
    b: &'a mut FunctionBuilder<'b>,
    vars: Vec<Variable>,
    index: Value,
    progress: Value,
    context: Vec<usize>,
    errors: Vec<String>,
}

impl Lower<'_, '_> {
    fn guard(&mut self, bad: Value, line: usize, message: &str) {
        let mut text = String::new();
        for n in &self.context {
            text.push_str(&format!("line {n}: "));
        }
        self.errors.push(format!("{text}line {line}: {message}"));
        let ok = self.b.create_block();
        let failed = self.b.create_block();
        self.b.set_cold_block(failed);
        self.b.ins().brif(bad, failed, &[], ok, &[]);
        self.b.switch_to_block(failed);
        self.b.seal_block(failed);
        let consumed = self.b.ins().iadd_imm_u(self.index, 1);
        self.b
            .ins()
            .store(MemFlagsData::new(), consumed, self.progress, 0);
        let id = self.b.ins().iconst(types::I64, self.errors.len() as i64);
        self.b.ins().return_(&[id]);
        self.b.switch_to_block(ok);
        self.b.seal_block(ok);
    }

    fn binary(&mut self, op: Op, a: Value, b: Value, line: usize) -> Value {
        let message = "integer overflow or division by zero";
        let (value, bad) = match op {
            Op::Add => self.b.ins().sadd_overflow(a, b),
            Op::Sub => self.b.ins().ssub_overflow(a, b),
            Op::Mul => self.b.ins().smul_overflow(a, b),
            Op::Div => {
                // Both exceptional operands must be rejected before sdiv.
                let zero = self.b.ins().icmp_imm_s(IntCC::Equal, b, 0);
                let min = self.b.ins().icmp_imm_s(IntCC::Equal, a, i64::MIN);
                let minus_one = self.b.ins().icmp_imm_s(IntCC::Equal, b, -1);
                let overflow = self.b.ins().band(min, minus_one);
                let bad = self.b.ins().bor(zero, overflow);
                self.guard(bad, line, message);
                return self.b.ins().sdiv(a, b);
            }
            other => {
                let cmp = match other {
                    Op::Eq => IntCC::Equal,
                    Op::Ne => IntCC::NotEqual,
                    Op::Lt => IntCC::SignedLessThan,
                    Op::Gt => IntCC::SignedGreaterThan,
                    Op::Le => IntCC::SignedLessThanOrEqual,
                    Op::Ge => IntCC::SignedGreaterThanOrEqual,
                    _ => unreachable!(),
                };
                let v = self.b.ins().icmp(cmp, a, b);
                return self.b.ins().uextend(types::I64, v);
            }
        };
        self.guard(bad, line, message);
        value
    }

    fn block(&mut self, code: &[Step]) {
        for step in code {
            let (dst, value) = match *step {
                Step::Extra(_) | Step::Test(..) => unreachable!("interpreter operation"),
                Step::Copy(to, x) => (to, self.b.use_var(self.vars[x])),
                Step::Neg(to, x, line) => {
                    let v = self.b.use_var(self.vars[x]);
                    let bad = self.b.ins().icmp_imm_s(IntCC::Equal, v, i64::MIN);
                    self.guard(bad, line, "integer overflow");
                    (to, self.b.ins().ineg(v))
                }
                Step::Binary(to, op, x, y, line) => {
                    let a = self.b.use_var(self.vars[x]);
                    let b = self.b.use_var(self.vars[y]);
                    (to, self.binary(op, a, b, line))
                }
                Step::Branch(test, ref yes, ref no, line) => {
                    let cond = self.b.use_var(self.vars[test]);
                    let then = self.b.create_block();
                    let otherwise = self.b.create_block();
                    let merge = self.b.create_block();
                    self.b.ins().brif(cond, then, &[], otherwise, &[]);
                    if let Some(n) = line {
                        self.context.push(n);
                    }
                    for (block, body) in [(then, yes), (otherwise, no)] {
                        self.b.switch_to_block(block);
                        self.b.seal_block(block);
                        self.block(body);
                        self.b.ins().jump(merge, &[]);
                    }
                    if line.is_some() {
                        self.context.pop();
                    }
                    self.b.switch_to_block(merge);
                    self.b.seal_block(merge);
                    continue;
                }
            };
            self.b.def_var(self.vars[dst], value);
        }
    }
}

fn compile(
    module: &mut JITModule,
    width: usize,
    inputs: Vec<Slot>,
    code: &[Step],
) -> Result<Compiled> {
    let mut ctx = module.make_context();
    ctx.func
        .signature
        .params
        .extend([AbiParam::new(types::I64); 4]);
    ctx.func.signature.returns.push(AbiParam::new(types::I64));
    let id = module.declare_anonymous_function(&ctx.func.signature)?;
    ctx.func.name = cranelift::codegen::ir::UserFuncName::user(0, id.as_u32());
    let mut builder = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut ctx.func, &mut builder);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    b.seal_block(entry);
    let [slots, base, n, progress] = *b.block_params(entry).first_chunk::<4>().unwrap();
    let mut vars = Vec::with_capacity(width);
    for i in 0..width {
        let var = b.declare_var(types::I64);
        let val = b.ins().load(
            types::I64,
            MemFlagsData::new(),
            slots,
            i32::try_from(i * 8)?,
        );
        b.def_var(var, val);
        vars.push(var);
    }
    let ptrs: Vec<_> = (0..inputs.len())
        .map(|i| {
            b.ins()
                .load(types::I64, MemFlagsData::new(), base, (i * 8) as i32)
        })
        .collect();
    let head = b.create_block();
    let body = b.create_block();
    let end = b.create_block();
    b.append_block_param(head, types::I64);
    let zero = b.ins().iconst(types::I64, 0);
    b.ins().jump(head, &[zero.into()]);
    b.switch_to_block(head);
    let i = b.block_params(head)[0];
    let more = b.ins().icmp(IntCC::UnsignedLessThan, i, n);
    b.ins().brif(more, body, &[], end, &[]);
    b.switch_to_block(body);
    b.seal_block(body);
    for (slot, ptr) in inputs.iter().zip(ptrs) {
        let v = match slot.kind {
            Kind::Text => unreachable!("borrowed text is never a native input"),
            Kind::Bool => {
                let addr = b.ins().iadd(ptr, i);
                let byte = b.ins().load(types::I8, MemFlagsData::new(), addr, 0);
                b.ins().uextend(types::I64, byte)
            }
            Kind::Int => {
                let offset = b.ins().imul_imm_u(i, 8);
                let addr = b.ins().iadd(ptr, offset);
                b.ins().load(types::I64, MemFlagsData::new(), addr, 0)
            }
        };
        b.def_var(vars[slot.index], v);
    }
    let mut lower = Lower {
        b: &mut b,
        vars,
        index: i,
        progress,
        context: vec![],
        errors: vec![],
    };
    lower.block(code);
    let Lower { vars, errors, .. } = lower;
    let next = b.ins().iadd_imm_u(i, 1);
    b.ins().jump(head, &[next.into()]);
    b.seal_block(head);
    b.switch_to_block(end);
    b.seal_block(end);
    for (i, var) in vars.into_iter().enumerate() {
        let v = b.use_var(var);
        b.ins()
            .store(MemFlagsData::new(), v, slots, i32::try_from(i * 8)?);
    }
    b.ins().return_(&[zero]);
    b.finalize(module.target_config());
    module.define_function(id, &mut ctx)?;
    module.finalize_definitions()?;
    // SAFETY: Engine construction requires 64-bit targets. The four
    // pointer-sized parameters and return value use the platform C ABI.
    let run =
        unsafe { std::mem::transmute::<*const u8, Kernel>(module.get_finalized_function(id)) };
    Ok(Compiled {
        code: code.to_owned(),
        inputs,
        width,
        errors,
        run,
    })
}

#[cfg(test)]
thread_local! {
    pub(super) static FORCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn supported(plan: &Plan<'_>) -> bool {
    !plan.extended()
        && plan.columns.len() <= MAX_COLUMNS
        && plan.slots.len() <= MAX_SLOTS
        && usize::BITS == 64
}

pub(super) fn run(
    plan: &mut Plan<'_>,
    code: &[Step],
    remaining: &mut usize,
    engine: &mut Option<Engine>,
) -> Result<bool> {
    let n = plan.input.len();
    #[cfg(test)]
    let force = FORCE.get();
    #[cfg(not(test))]
    let force = false;
    if (!force && n.min(*remaining) < MIN_ROWS) || !supported(plan) {
        return Ok(false);
    }
    let mut ptrs = [std::ptr::null(); MAX_COLUMNS];
    for (ptr, (_, slot, source)) in ptrs.iter_mut().zip(&plan.columns) {
        // Verify both the physical layout and length before exposing pointers.
        *ptr = match source {
            Source::Ints(xs) if xs.len() == n && slot.kind == Kind::Int => xs.as_ptr().cast(),
            Source::Bools(xs) if xs.len() == n && slot.kind == Kind::Bool => xs.as_ptr(),
            _ => return Ok(false),
        };
    }
    if engine.is_none() {
        *engine = Some(Engine::new()?);
    }
    let (module, cache) = engine.as_mut().unwrap().slot_parts();
    let width = plan.slots.len();
    let layout = || plan.columns.iter().map(|(_, slot, _)| *slot);
    let kernel = if let Some(found) = cache
        .0
        .iter()
        .find(|k| k.width == width && k.code == code && k.inputs.iter().copied().eq(layout()))
    {
        found
    } else {
        // Bound the number of specializations held by one invocation.
        if cache.0.len() >= 64 {
            return Ok(false);
        }
        cache
            .0
            .push(compile(module, width, layout().collect(), code)?);
        cache.0.last().unwrap()
    };
    let count = n.min(*remaining);
    let mut consumed = count;
    // SAFETY: 'module' owns the selected kernel. Its exact slot layout
    // and instruction stream match this plan. Each source slice is alive
    // and immutable for the call and has at least count elements. Every
    // load is guarded by i < count. Slots and consumed are exclusive.
    let status =
        unsafe { (kernel.run)(plan.slots.as_mut_ptr(), ptrs.as_ptr(), count, &mut consumed) };
    #[cfg(test)]
    COUNT.set(COUNT.get() + 1);
    ensure!(consumed <= count, "invalid loop progress");
    *remaining -= consumed;
    if status != 0 {
        let Some(message) = kernel.errors.get(status - 1) else {
            bail!("invalid loop error")
        };
        bail!("{message}")
    }
    ensure!(count == n, "task iteration budget exhausted");
    Ok(true)
}

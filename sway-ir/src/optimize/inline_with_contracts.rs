//! Two passes that together remove checks made redundant by the caller:
//! - `inline-with-contracts` inlines calls whose callee `requires` is provably satisfied by the caller;
//! - `fold-known-cmps` folds the comparisons decided by the facts known in a function.
//!
//! They are separate because the inlined body can still contain calls to comparison functions,
//! e.g., `le`, that only become `cmp`s after the regular inliner runs.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    inline_some_function_calls, AnalysisResults, Block, Canon, ConstantContent, Context, Function,
    InstOp, IrError, KnownFacts, Module, Pass, PassMutability, Predicate, ScopedPass, Value,
    ValueDatum,
};

pub const INLINE_WITH_CONTRACTS_NAME: &str = "inline-with-contracts";

pub fn create_inline_with_contracts_pass() -> Pass {
    Pass {
        name: INLINE_WITH_CONTRACTS_NAME,
        descr: "Inline calls that provably satisfy the callee `requires`",
        deps: vec![],
        runner: ScopedPass::ModulePass(PassMutability::Transform(inline_with_contracts)),
    }
}

pub const FOLD_KNOWN_CMPS_NAME: &str = "fold-known-cmps";

pub fn create_fold_known_cmps_pass() -> Pass {
    Pass {
        name: FOLD_KNOWN_CMPS_NAME,
        descr: "Fold comparisons decided by dominating branches",
        deps: vec![],
        runner: ScopedPass::FunctionPass(PassMutability::Transform(fold_known_cmps)),
    }
}

/// Evaluates the `requires` function: returns the `(a, b)` of `a < b` with args substituted.
fn eval_requires(
    context: &Context,
    requires: Function,
    args: Vec<Canon>,
) -> Option<(Canon, Canon)> {
    if requires.num_blocks(context) != 1 {
        return None;
    }
    let entry = requires.get_entry_block(context);
    let params: Vec<Value> = entry.arg_iter(context).copied().collect();
    if params.len() != args.len() {
        return None;
    }
    let sub: FxHashMap<Value, Canon> = params.into_iter().zip(args).collect();
    let term = entry.get_terminator(context)?;
    let InstOp::Ret(v, _) = &term.op else {
        return None;
    };
    let InstOp::Cmp(pred, a, b) = &v.get_instruction(context)?.op else {
        return None;
    };
    let (a, b) = match pred {
        Predicate::LessThan => (*a, *b),
        Predicate::GreaterThan => (*b, *a),
        _ => return None,
    };
    let rf = KnownFacts::new(context, requires);
    Some((rf.canon(context, a, &sub), rf.canon(context, b, &sub)))
}

pub fn inline_with_contracts(
    context: &mut Context,
    _: &AnalysisResults,
    module: Module,
) -> Result<bool, IrError> {
    let mut modified = false;
    let functions: Vec<Function> = module.function_iter(context).collect();
    for function in functions {
        let facts = KnownFacts::new(context, function);
        let empty = FxHashMap::default();
        let mut proven: FxHashSet<Value> = FxHashSet::default();
        for (block, v) in function.instruction_iter(context) {
            let Some(InstOp::Call(callee, args)) = v.get_instruction(context).map(|i| &i.op) else {
                continue;
            };
            if *callee == function {
                continue;
            }
            let Some(req) = callee.get_entry_block(context).get_requires(context) else {
                continue;
            };
            let cargs = args
                .iter()
                .map(|a| facts.canon(context, *a, &empty))
                .collect();
            if let Some((a, b)) = eval_requires(context, req, cargs) {
                if facts.holds_lt(block, &a, &b) {
                    proven.insert(v);
                }
            }
        }
        if proven.is_empty() {
            continue;
        }
        modified |=
            inline_some_function_calls(context, &function, |_, _, call| proven.contains(call))?;
    }

    // Requires have served their purpose.
    let functions: Vec<Function> = module.function_iter(context).collect();
    for f in functions {
        let entry = f.get_entry_block(context);
        if entry.get_requires(context).is_some() {
            entry.set_requires(context, None);
            modified = true;
        }
    }
    Ok(modified)
}

pub fn fold_known_cmps(
    context: &mut Context,
    _: &AnalysisResults,
    function: Function,
) -> Result<bool, IrError> {
    let facts = KnownFacts::new(context, function);
    let empty = FxHashMap::default();
    let mut decisions: Vec<(Block, Value, bool)> = vec![];
    for (block, v) in function.instruction_iter(context) {
        let Some(InstOp::Cmp(pred, x, y)) = v.get_instruction(context).map(|i| &i.op) else {
            continue;
        };
        let cx = facts.canon(context, *x, &empty);
        let cy = facts.canon(context, *y, &empty);
        let x_lt_y = facts.holds_lt(block, &cx, &cy);
        let y_lt_x = facts.holds_lt(block, &cy, &cx);
        let r = match pred {
            Predicate::LessThan if x_lt_y => Some(true),
            Predicate::LessThan if y_lt_x => Some(false),
            Predicate::GreaterThan if y_lt_x => Some(true),
            Predicate::GreaterThan if x_lt_y => Some(false),
            Predicate::Equal if x_lt_y || y_lt_x => Some(false),
            _ => None,
        };
        if let Some(r) = r {
            decisions.push((block, v, r));
        }
    }
    let modified = !decisions.is_empty();
    for (block, v, r) in decisions {
        let content = ConstantContent::new_bool(context, r);
        let constant = crate::Constant::unique(context, content);
        v.replace(context, ValueDatum::Constant(constant));
        block.remove_instruction(context, v);
    }
    Ok(modified)
}

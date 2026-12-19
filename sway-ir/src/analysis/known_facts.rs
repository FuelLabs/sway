//! A tiny helper that proves `a < b` facts for a single function.
//!
//! Two rules only:
//! - single-store, non-escaping locals: a load dominated by the only store gives the stored value;
//! - branch facts: `cbr (cmp lt a b), T, F` with `T` having a single predecessor makes `a < b`
//!   hold in every block dominated by `T`.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    compute_dom_tree_from_po, compute_post_order, Block, ConstantValue, Context, DomTree, Function,
    InstOp, LocalVar, Predicate, Value,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Canon {
    Uint(u64),
    Bool(bool),
    Val(Value),
    Field(Box<Canon>, Vec<u64>),
}

struct SingleStore {
    store: Value,
    stored: Value,
}

pub struct KnownFacts {
    function: Function,
    dom: DomTree,
    /// pointer value -> local it derives from
    ptr_local: FxHashMap<Value, LocalVar>,
    single: FxHashMap<LocalVar, SingleStore>,
    /// (block where it starts to hold, a, b) meaning `a < b`
    facts: Vec<(Block, Canon, Canon)>,
}

impl KnownFacts {
    pub fn new(context: &Context, function: Function) -> Self {
        let po = compute_post_order(context, &function);
        let dom = compute_dom_tree_from_po(context, function, &po);
        let mut this = KnownFacts {
            function,
            dom,
            ptr_local: FxHashMap::default(),
            single: FxHashMap::default(),
            facts: vec![],
        };
        this.compute_locals(context);
        this.compute_facts(context);
        this
    }

    fn compute_locals(&mut self, context: &Context) {
        let insts: Vec<(Block, Value)> = self.function.instruction_iter(context).collect();
        for (_, v) in &insts {
            if let Some(InstOp::GetLocal(l)) = v.get_instruction(context).map(|i| &i.op) {
                self.ptr_local.insert(*v, *l);
            }
        }
        loop {
            let mut grew = false;
            for (_, v) in &insts {
                if let Some(InstOp::GetElemPtr { base, .. }) =
                    v.get_instruction(context).map(|i| &i.op)
                {
                    if let Some(l) = self.ptr_local.get(base).copied() {
                        if self.ptr_local.insert(*v, l).is_none() {
                            grew = true;
                        }
                    }
                }
            }
            if !grew {
                break;
            }
        }
        let mut escaped: FxHashSet<LocalVar> = FxHashSet::default();
        let mut stores: FxHashMap<LocalVar, Vec<(Value, Value, Value)>> = FxHashMap::default();
        for (_, v) in &insts {
            let op = &v.get_instruction(context).unwrap().op;
            match op {
                InstOp::Load(_) | InstOp::GetElemPtr { .. } | InstOp::GetLocal(_) => {}
                InstOp::Store {
                    dst_val_ptr,
                    stored_val,
                } => {
                    if let Some(l) = self.ptr_local.get(stored_val) {
                        escaped.insert(*l);
                    }
                    if let Some(l) = self.ptr_local.get(dst_val_ptr) {
                        stores
                            .entry(*l)
                            .or_default()
                            .push((*v, *dst_val_ptr, *stored_val));
                    }
                }
                other => {
                    for o in other.get_operands() {
                        if let Some(l) = self.ptr_local.get(&o) {
                            escaped.insert(*l);
                        }
                    }
                }
            }
        }
        for (l, st) in stores {
            if escaped.contains(&l) || st.len() != 1 {
                continue;
            }
            let (store, dst, stored) = st[0];
            // must write the whole local directly
            if matches!(
                dst.get_instruction(context).map(|i| &i.op),
                Some(InstOp::GetLocal(_))
            ) {
                self.single.insert(l, SingleStore { store, stored });
            }
        }
    }

    fn compute_facts(&mut self, context: &Context) {
        let mut facts = vec![];
        for block in self.function.block_iter(context) {
            let Some(term) = block.get_terminator(context) else {
                continue;
            };
            let InstOp::ConditionalBranch {
                cond_value,
                true_block,
                false_block,
            } = &term.op
            else {
                continue;
            };
            if true_block.block == false_block.block
                || true_block.block.num_predecessors(context) != 1
            {
                continue;
            }
            let Some(InstOp::Cmp(pred, a, b)) = cond_value.get_instruction(context).map(|i| &i.op)
            else {
                continue;
            };
            let (a, b) = match pred {
                Predicate::LessThan => (*a, *b),
                Predicate::GreaterThan => (*b, *a),
                _ => continue,
            };
            facts.push((
                true_block.block,
                self.canon(context, a, &FxHashMap::default()),
                self.canon(context, b, &FxHashMap::default()),
            ));
        }
        self.facts = facts;
    }

    pub fn canon(&self, context: &Context, v: Value, sub: &FxHashMap<Value, Canon>) -> Canon {
        self.canon_d(context, v, sub, 0)
    }

    fn canon_d(
        &self,
        context: &Context,
        v: Value,
        sub: &FxHashMap<Value, Canon>,
        depth: u32,
    ) -> Canon {
        if let Some(c) = sub.get(&v) {
            return c.clone();
        }
        if depth > 32 {
            return Canon::Val(v);
        }
        if let Some(c) = v.get_constant(context) {
            return match &c.get_content(context).value {
                ConstantValue::Uint(n) => Canon::Uint(*n),
                ConstantValue::Bool(b) => Canon::Bool(*b),
                _ => Canon::Val(v),
            };
        }
        let Some(InstOp::Load(ptr)) = v.get_instruction(context).map(|i| &i.op) else {
            return Canon::Val(v);
        };
        let mut p = *ptr;
        let mut idx: Vec<u64> = vec![];
        while let Some(InstOp::GetElemPtr { base, indices, .. }) =
            p.get_instruction(context).map(|i| &i.op)
        {
            let mut ix = vec![];
            for i in indices {
                match i
                    .get_constant(context)
                    .map(|c| &c.get_content(context).value)
                {
                    Some(ConstantValue::Uint(n)) => ix.push(*n),
                    _ => return Canon::Val(v),
                }
            }
            ix.extend(idx);
            idx = ix;
            p = *base;
        }
        if !matches!(
            p.get_instruction(context).map(|i| &i.op),
            Some(InstOp::GetLocal(_))
        ) {
            return Canon::Val(v);
        }
        let Some(l) = self.ptr_local.get(&p) else {
            return Canon::Val(v);
        };
        let Some(st) = self.single.get(l) else {
            return Canon::Val(v);
        };
        if !self.dom.dominates_instr(context, st.store, v) || st.store == v {
            return Canon::Val(v);
        }
        let base = self.canon_d(context, st.stored, sub, depth + 1);
        if idx.is_empty() {
            base
        } else {
            match base {
                Canon::Field(b, mut i) => {
                    i.extend(idx);
                    Canon::Field(b, i)
                }
                b => Canon::Field(Box::new(b), idx),
            }
        }
    }

    /// Facts `(a, b)` meaning `a < b` that hold in `block`.
    pub fn facts_at<'a>(
        &'a self,
        block: Block,
    ) -> impl Iterator<Item = (&'a Canon, &'a Canon)> + 'a {
        self.facts
            .iter()
            .filter(move |(t, _, _)| self.dom.dominates(*t, block))
            .map(|(_, a, b)| (a, b))
    }

    pub fn holds_lt(&self, block: Block, a: &Canon, b: &Canon) -> bool {
        self.facts_at(block).any(|(x, y)| x == a && y == b)
    }
}

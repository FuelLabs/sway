use crate::{
    decl_engine::*, engine_threading::*, language::ty::*, semantic_analysis::TypeCheckContext,
    transform::AllowDeprecatedState, type_system::*, HasChanges,
};
use serde::{Deserialize, Serialize};
use std::hash::Hasher;
use sway_error::handler::{ErrorEmitted, Handler};
use sway_types::Span;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TyCodeBlock {
    pub contents: Vec<TyAstNode>,
    pub(crate) whole_block_span: Span,
    pub requires: Option<Box<TyCodeBlock>>,
}

impl TyCodeBlock {
    pub(crate) fn check_deprecated(
        &self,
        engines: &Engines,
        handler: &Handler,
        allow_deprecated: &mut AllowDeprecatedState,
    ) {
        for n in self.contents.iter() {
            n.check_deprecated(engines, handler, allow_deprecated);
        }
    }
}

impl Default for TyCodeBlock {
    fn default() -> Self {
        Self {
            contents: Default::default(),
            whole_block_span: Span::dummy(),
            requires: None,
        }
    }
}

impl EqWithEngines for TyCodeBlock {}
impl PartialEqWithEngines for TyCodeBlock {
    fn eq(&self, other: &Self, ctx: &PartialEqWithEnginesContext) -> bool {
        self.contents.eq(&other.contents, ctx)
            && match (&self.requires, &other.requires) {
                (Some(a), Some(b)) => a.eq(b, ctx),
                (None, None) => true,
                _ => false,
            }
    }
}

impl HashWithEngines for TyCodeBlock {
    fn hash<H: Hasher>(&self, state: &mut H, engines: &Engines) {
        let TyCodeBlock {
            contents, requires, ..
        } = self;
        contents.hash(state, engines);
        if let Some(r) = requires {
            r.hash(state, engines);
        }
    }
}

impl SubstTypes for TyCodeBlock {
    fn subst_inner(&mut self, ctx: &SubstTypesContext) -> HasChanges {
        let mut c = self.contents.subst(ctx);
        if let Some(r) = self.requires.as_mut() {
            c |= r.subst(ctx);
        }
        c
    }
}

impl ReplaceDecls for TyCodeBlock {
    fn replace_decls_inner(
        &mut self,
        decl_mapping: &DeclMapping,
        handler: &Handler,
        ctx: &mut TypeCheckContext,
    ) -> Result<HasChanges, ErrorEmitted> {
        handler.scope(|handler| {
            let mut has_changes = HasChanges::No;
            for node in self.contents.iter_mut() {
                if let Ok(r) = node.replace_decls(decl_mapping, handler, ctx) {
                    has_changes |= r;
                }
            }
            if let Some(r) = self.requires.as_mut() {
                if let Ok(x) = r.replace_decls(decl_mapping, handler, ctx) {
                    has_changes |= x;
                }
            }
            Ok(has_changes)
        })
    }
}

impl UpdateConstantExpression for TyCodeBlock {
    fn update_constant_expression(
        &mut self,
        engines: &Engines,
        implementing_type: &TyDecl,
    ) -> HasChanges {
        let mut c = self.contents.iter_mut().fold(HasChanges::No, |acc, x| {
            acc | x.update_constant_expression(engines, implementing_type)
        });
        if let Some(r) = self.requires.as_mut() {
            c |= r.update_constant_expression(engines, implementing_type);
        }
        c
    }
}

impl MaterializeConstGenerics for TyCodeBlock {
    fn materialize_const_generics(
        &mut self,
        engines: &Engines,
        handler: &Handler,
        name: &str,
        value: &TyExpression,
    ) -> Result<HasChanges, ErrorEmitted> {
        let mut has_changes = HasChanges::No;
        for x in self.contents.iter_mut() {
            has_changes |= x.materialize_const_generics(engines, handler, name, value)?;
        }
        if let Some(r) = self.requires.as_mut() {
            has_changes |= r.materialize_const_generics(engines, handler, name, value)?;
        }
        Ok(has_changes)
    }
}

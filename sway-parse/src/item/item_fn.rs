use crate::{Parse, ParseResult, Parser};

use sway_ast::ItemFn;
use sway_types::Ident;

impl Parse for ItemFn {
    fn parse(parser: &mut Parser) -> ParseResult<ItemFn> {
        let fn_signature = parser.parse()?;
        let body = parser.parse()?;
        let mut requires_opt = None;
        if parser
            .peek::<Ident>()
            .map(|i| i.as_str() == "requires")
            .unwrap_or(false)
        {
            let _kw: Ident = parser.take().unwrap();
            requires_opt = Some(parser.parse()?);
        }
        Ok(ItemFn {
            fn_signature,
            body,
            requires_opt,
        })
    }
}

//! `#[summarized(path)]`: under the prover, a function's body is replaced by a call to `path` with the
//! same arguments, and the original survives as `<name>_unsummarized` for a rule to check the summary against.
//! A `certora-*` feature gates either the attribute or the whole function, so a shipped build never sees it.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{FnArg, ImplItemFn, Pat, Path, parse_macro_input};

#[proc_macro_attribute]
pub fn summarized(attr: TokenStream, item: TokenStream) -> TokenStream {
    let summary = parse_macro_input!(attr as Path);
    let original = parse_macro_input!(item as ImplItemFn);

    let mut args = Vec::new();
    for input in &original.sig.inputs {
        match input {
            FnArg::Receiver(_) => args.push(quote!(self)),
            FnArg::Typed(typed) => match &*typed.pat {
                Pat::Ident(ident) => {
                    let name = &ident.ident;
                    args.push(quote!(#name));
                }
                other => {
                    return syn::Error::new_spanned(
                        other,
                        "summarized: arguments must be plain names",
                    )
                    .to_compile_error()
                    .into();
                }
            },
        }
    }

    let mut kept = original.clone();
    kept.sig.ident = format_ident!("{}_unsummarized", original.sig.ident);
    kept.attrs.push(syn::parse_quote!(#[allow(dead_code)]));

    let mut replaced = original;
    replaced.block = syn::parse_quote!({ #summary(#(#args),*) });
    // The replacement only forwards its arguments, so it drops the `mut` bindings the original needed.
    for input in &mut replaced.sig.inputs {
        if let FnArg::Typed(typed) = input
            && let Pat::Ident(ident) = &mut *typed.pat
        {
            ident.mutability = None;
        }
    }

    quote!(#kept #replaced).into()
}

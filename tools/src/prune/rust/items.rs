// SPDX-License-Identifier: Apache-2.0

//! The items of a parsed file that prune knows how to cut, each with its
//! full byte range and the impl blocks cut with it.

use crate::prune::edit::Range;
use syn::ext::IdentExt;
use syn::spanned::Spanned;

/// An item prune may cut: its name's span, its full range, and the ranges cut with it.
pub(super) struct Item {
    pub(super) name: String,
    pub(super) kind: &'static str,
    pub(super) name_span: Range,
    pub(super) ranges: Vec<Range>,
    pub(super) risky: Option<String>,
}

fn range(s: proc_macro2::Span) -> Range {
    let r = s.byte_range();
    (r.start, r.end)
}

/// Standard-library derive traits whose expansion cannot introduce hidden cfgs.
pub(super) const STD_DERIVES: [&str; 9] = [
    "Debug",
    "Clone",
    "Copy",
    "PartialEq",
    "Eq",
    "PartialOrd",
    "Ord",
    "Hash",
    "Default",
];

/// Tool attributes (`rustfmt::*`, `clippy::*`) without a leading `::`;
/// Rust resolves them as built-in tool attributes only when unshadowed.
pub(super) fn tool_attr(a: &syn::Attribute) -> bool {
    let p = a.path();
    p.leading_colon.is_none()
        && p.segments.len() > 1
        && p.segments
            .first()
            .is_some_and(|s| s.ident == "rustfmt" || s.ident == "clippy")
}

fn plain_builtin(a: &syn::Attribute) -> bool {
    let p = a.path();
    [
        "doc",
        "allow",
        "warn",
        "deny",
        "forbid",
        "expect",
        "inline",
        "cold",
        "must_use",
        "deprecated",
        "track_caller",
        "cfg",
    ]
    .iter()
    .any(|w| p.is_ident(w))
}

/// Attributes that neither register an item nor generate code that uses it.
pub(super) fn plain_attr(a: &syn::Attribute) -> bool {
    plain_builtin(a) || tool_attr(a) || std_derive(a)
}

/// True built-in compiler attributes that cannot be shadowed by `use` or
/// proc macros (excludes `derive`, `test`, `bench`, `rustfmt::*` and `clippy::*`).
pub(super) fn compiler_attr(a: &syn::Attribute) -> bool {
    plain_builtin(a)
        || [
            "repr",
            "should_panic",
            "ignore",
            "no_mangle",
            "export_name",
            "link_name",
            "link_section",
            "used",
            "non_exhaustive",
            "no_std",
            "no_main",
            "recursion_limit",
            "macro_export",
            "automatically_derived",
            // Inert: a derive's helper and a nightly crate's feature gates.
            "default",
            "feature",
        ]
        .iter()
        .any(|w| a.path().is_ident(w))
}

/// A derive of standard traits only: any other derive is a procedural macro
/// whose output, built for this platform alone, prune cannot see.
fn std_derive(a: &syn::Attribute) -> bool {
    a.path().is_ident("derive")
        && a.parse_args_with(
            syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
        )
        .is_ok_and(|ps| ps.iter().all(|p| STD_DERIVES.iter().any(|d| p.is_ident(d))))
}

/// Makes risky each item in `items` that is not already, when the module or
/// impl block holding them carries an attribute macro.
fn inherit(items: &mut [Item], attrs: &[syn::Attribute]) {
    if let Some(why) = risky(attrs) {
        for i in items {
            i.risky.get_or_insert_with(|| why.clone());
        }
    }
}

fn risky(attrs: &[syn::Attribute]) -> Option<String> {
    attrs.iter().find(|a| !plain_attr(a)).map(|a| {
        let p = a
            .path()
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect::<Vec<_>>()
            .join("::");
        format!("behind attribute #[{p}]")
    })
}

fn is_test_mod(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            && a.meta
                .require_list()
                .is_ok_and(|l| l.tokens.to_string() == "test")
    })
}

/// The bare name an impl's self type has, or for a trait impl the trait's name,
/// without a raw `r#`: rustc reads `r#T` and `T` as one name.
fn impl_names(i: &syn::ItemImpl) -> [Option<String>; 2] {
    let ty = match &*i.self_ty {
        syn::Type::Path(p) if p.qself.is_none() && p.path.segments.len() == 1 => {
            Some(p.path.segments[0].ident.unraw())
        }
        _ => None,
    }
    // `impl<T> Tr for T` names its own type parameter, not a type `T`.
    .filter(|ty| i.generics.type_params().all(|p| p.ident.unraw() != *ty))
    .map(|ty| ty.to_string());
    // A trait path of one segment only: `impl std::error::Error` is not an
    // impl of a local `trait Error`.
    let tr = i
        .trait_
        .as_ref()
        .filter(|(p, _)| p.segments.len() == 1)
        .map(|(p, _)| p.segments[0].ident.unraw().to_string());
    [ty, tr]
}

fn item(name: &syn::Ident, kind: &'static str, whole: Range, attrs: &[syn::Attribute]) -> Item {
    Item {
        name: name.to_string(),
        kind,
        name_span: range(name.span()),
        ranges: vec![whole],
        risky: risky(attrs),
    }
}

/// Every item in `items` (recursing into inline modules other than
/// `cfg(test)` ones) that prune knows how to cut.
pub(super) fn collect(items: &[syn::Item], out: &mut Vec<Item>) {
    // This module's own items: an impl block here never names a type of a nested module.
    let mut own = Vec::new();
    for it in items {
        let whole = range(it.span());
        let found = match it {
            syn::Item::Fn(f) => item(&f.sig.ident, "function", whole, &f.attrs),
            syn::Item::Const(c) => item(&c.ident, "constant", whole, &c.attrs),
            syn::Item::Static(s) => item(&s.ident, "static", whole, &s.attrs),
            syn::Item::Struct(s) => item(&s.ident, "struct", whole, &s.attrs),
            syn::Item::Enum(e) => item(&e.ident, "enum", whole, &e.attrs),
            syn::Item::Union(u) => item(&u.ident, "union", whole, &u.attrs),
            syn::Item::Type(t) => item(&t.ident, "type alias", whole, &t.attrs),
            syn::Item::Trait(t) => item(&t.ident, "trait", whole, &t.attrs),
            syn::Item::Mod(m) if !is_test_mod(&m.attrs) => {
                let from = out.len();
                collect(m.content.as_ref().map_or(&[][..], |c| &c.1[..]), out);
                inherit(&mut out[from..], &m.attrs);
                continue;
            }
            syn::Item::Impl(i) if i.trait_.is_none() => {
                let from = out.len();
                for ii in &i.items {
                    let found = match ii {
                        syn::ImplItem::Fn(f) => {
                            Some(item(&f.sig.ident, "method", range(ii.span()), &f.attrs))
                        }
                        syn::ImplItem::Const(c) => Some(item(
                            &c.ident,
                            "associated constant",
                            range(ii.span()),
                            &c.attrs,
                        )),
                        _ => None,
                    };
                    out.extend(found);
                }
                inherit(&mut out[from..], &i.attrs);
                continue;
            }
            _ => continue,
        };
        own.push(out.len());
        out.push(found);
    }
    group_impls(items, out, &own);
}

/// Adds the impl blocks in `items` (one module) to each type or trait of
/// that module (`out[k]` for each `k` in `own`) that they name.
fn group_impls(items: &[syn::Item], out: &mut [Item], own: &[usize]) {
    for it in items {
        if let syn::Item::Impl(i) = it {
            let names = impl_names(i);
            for &k in own {
                let o = &mut out[k];
                let name = Some(o.name.trim_start_matches("r#"));
                let owner = matches!(o.kind, "struct" | "enum" | "union")
                    && names[0].as_deref() == name
                    || o.kind == "trait" && names[1].as_deref() == name;
                if owner {
                    o.ranges.push(range(it.span()));
                }
            }
        }
    }
}

/// `text` with a BOM or shebang line blanked to spaces, so byte offsets match rustc's.
pub(super) fn blank_prelude(text: &str) -> String {
    let mut t = text.to_string();
    if t.starts_with('\u{feff}') {
        t.replace_range(..3, "   ");
    }
    if t.starts_with("#!") && !t.starts_with("#![") {
        let end = t.find('\n').unwrap_or(t.len());
        t.replace_range(..end, &" ".repeat(end));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bom_or_shebang_keeps_byte_offsets() {
        assert_eq!(blank_prelude("\u{feff}fn a() {}"), "   fn a() {}");
        assert_eq!(
            blank_prelude("#!/usr/bin/env run\nfn a() {}"),
            "                  \nfn a() {}"
        );
        assert_eq!(blank_prelude("#![allow(x)]\n"), "#![allow(x)]\n");
    }

    #[test]
    fn collects_the_items_prune_can_cut_with_their_impl_blocks() {
        let src = "#[rustfmt::skip] fn f() {} #[repr(C)] struct S; impl S { m!(); const C: u8 = 0; fn g() {} } \
                   impl Tr for S {} impl Tr for &S {} trait Tr {} impl<T> Tr for Vec<T> {} impl a::Tr for u8 {} enum E {} union U { x: u8 } \
                   type A = u8; static X: u8 = 0; const K: u8 = 0; struct M; use a::b; mod decl; \
                   struct T; impl<T> Tr for T {} impl<r#T: Debug> Describe for T {} \
                   struct Handler; impl<Handler: Fn()> Service for Handler {} struct r#Raw; impl Raw {} \
                   mod inner { fn deep() {} struct S; struct M; impl M {} } #[cfg(test)] mod t { fn x() {} }";
        let mut out = Vec::new();
        collect(
            &syn::parse_str::<syn::File>(src).expect("parse").items,
            &mut out,
        );
        let got: Vec<_> = out
            .iter()
            .map(|i| (i.kind, i.name.as_str(), i.ranges.len(), i.risky.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("function", "f", 1, None),
                ("struct", "S", 3, Some("behind attribute #[repr]")),
                ("associated constant", "C", 1, None),
                ("method", "g", 1, None),
                ("trait", "Tr", 5, None),
                ("enum", "E", 1, None),
                ("union", "U", 1, None),
                ("type alias", "A", 1, None),
                ("static", "X", 1, None),
                ("constant", "K", 1, None),
                ("struct", "M", 1, None),
                // A blanket impl names its type parameter, not a type.
                ("struct", "T", 1, None),
                ("struct", "Handler", 1, None),
                // `r#Raw` and `Raw` are one name.
                ("struct", "r#Raw", 2, None),
                ("function", "deep", 1, None),
                // An impl block goes only with the type of its own module.
                ("struct", "S", 1, None),
                ("struct", "M", 2, None),
            ]
        );
    }

    #[test]
    fn custom_derives_and_attribute_macros_on_an_enclosing_module_or_impl_are_risky() {
        let src = "#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)] struct D; \
                   #[derive(Debug, serde::Serialize)] struct Ser; #[derive(Gen)] enum G {} \
                   #[gen] mod m { fn inner() {} #[repr(C)] struct Own; } \
                   #[gen] impl D { fn h() {} } #[inline] impl G { fn k() {} }";
        let mut out = Vec::new();
        collect(
            &syn::parse_str::<syn::File>(src).expect("parse").items,
            &mut out,
        );
        let got: Vec<_> = out
            .iter()
            .map(|i| (i.name.as_str(), i.risky.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("D", None),
                ("Ser", Some("behind attribute #[derive]")),
                ("G", Some("behind attribute #[derive]")),
                ("inner", Some("behind attribute #[gen]")),
                ("Own", Some("behind attribute #[repr]")),
                ("h", Some("behind attribute #[gen]")),
                ("k", None),
            ]
        );
    }
}

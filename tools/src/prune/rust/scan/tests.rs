use super::*;

fn ok(src: &str) -> bool {
    let d = tempfile::tempdir().expect("temp dir");
    let lib = d.path().join("lib.rs");
    std::fs::write(&lib, src).expect("lib");
    tree(&lib).is_ok()
}

fn why(src: &str) -> String {
    let d = tempfile::tempdir().expect("temp dir");
    let lib = d.path().join("lib.rs");
    std::fs::write(&lib, src).expect("lib");
    tree(&lib).expect_err("not followable")
}

/// Safety property: an attribute that is inert (a derive's `#[default]`, a
/// crate's `#![feature]`) does not make the package risky, and nothing
/// that can hide code does: the same derive with an unknown helper does.
#[test]
fn inert_attributes_leave_the_tree_followable() {
    assert!(ok(
        "#![feature(never_type)]\n#[derive(Default)]\nenum E { #[default] A, B }\n"
    ));
    assert!(!ok("#[derive(Default)]\nenum E { #[evil] A, B }\n"));
}

/// Safety property: `#[default]` is a derive helper, not a built-in, so an
/// attribute macro an import names `default` makes the package unfollowable
/// whilst a plain `#[default]` on a variant stays inert.
#[test]
fn an_attribute_macro_named_default_is_not_read_as_inert() {
    let live = "#[default]\npub fn live() {}\n";
    assert!(!ok(&format!("use pm::default;\n{live}")));
    assert!(!ok(&format!("use pm::attr as default;\n{live}")));
    assert!(!ok(&format!("use pm::*;\n{live}")));
    assert!(!ok(&format!("fn default() {{}}\n{live}")));
    assert!(ok("#[derive(Default)]\nenum E { #[default] A }\n"));
}

/// Safety property: the cause prune gives for a package it cannot follow
/// is the one it found, with the path as written.
#[test]
fn the_cause_named_is_the_one_found() {
    assert_eq!(
        why("include!(\"x.rs\");\n"),
        "an item-level macro call `include!`"
    );
    assert_eq!(
        why("#[pm::attr]\nfn f() {}\n"),
        "the attribute `#[pm::attr]`"
    );
    assert_eq!(
        why("#[path = \"x.rs\"]\nmod m;\n"),
        "a module attributed `#[path]`"
    );
    assert_eq!(
        why("fn f() { ::pm::call!(); }\n"),
        "the macro call `::pm::call!`"
    );
    assert_eq!(why("#[derive(Evil)]\nstruct S;\n"), "the derive `Evil`");
    assert_eq!(
        why("fn f() { assert!({ #[x] fn g() {} true }); }\n"),
        "an attribute inside a macro call's arguments"
    );
    assert_eq!(
        why("fn f() { assert!({ use a::b; true }); }\n"),
        "`use` inside a macro call's arguments"
    );
    assert_eq!(
        why("use evil::*;\nfn f() { println!(); }\n"),
        "the macro call `println!` (a glob import may shadow a standard name)"
    );
    assert_eq!(
        why("#[derive(Debug, 1)]\nstruct S;\n"),
        "a derive prune cannot read"
    );
    assert!(why("mod gone;\n").starts_with("a module file prune cannot read or parse: "));
    assert!(why("fn broken(").starts_with("a module file prune cannot read or parse: "));
}

#[test]
fn allows_std_and_clean_local_macros_and_flags_the_rest() {
    assert!(ok("macro_rules! c { ($f:ident) => { $f() }; }\n\
         use super::*;\n\
         use std::prelude::v1::*;\n\
         #[derive(Debug, core::fmt::Debug)]\n\
         struct S;\n\
         #[rustfmt::skip]\n\
         #[core::prelude::v1::test]\n\
         fn f(x: bool) { c!(g); std::println!(\"ok\"); ::core::assert!(if !(x) { true } else { false }); }\n"));
    // Custom macro call, nested macro / attr / import / raw-ident call in macro args.
    assert!(!ok("fn f() { pm::call!(); }\n"));
    assert!(!ok("fn f() { assert!(::pm::call!()); }\n"));
    assert!(!ok("fn f() { assert!({ #[pm::attr] fn h() {} true }); }\n"));
    assert!(!ok("fn f() { assert!({ use pm::x as println; true }); }\n"));
    assert!(!ok("fn f() { assert!({ r#if!(); true }); }\n"));
    // Dirty local macro_rules! (#, !, :tt, item keywords).
    assert!(!ok(
        "macro_rules! d { () => { #[allow(x)] fn g() {} }; } fn f() { d!(); }\n"
    ));
    assert!(!ok(
        "macro_rules! d { ($m:ident, $a:tt) => { $m!$a }; } fn f() { d!(x, ()); }\n"
    ));
    assert!(!ok(
        "macro_rules! d { ($m:ident, $b:tt) => { $m $b }; } fn f() { d!(x, y); }\n"
    ));
    assert!(!ok(
        "macro_rules! d { () => { use pm::x; }; } fn f() { d!(); }\n"
    ));
}

#[test]
fn flags_shadowed_derives_attrs_and_globs() {
    assert!(!ok(
        "use evil::{a, b as println};\nfn f() { println!(); }\n"
    ));
    assert!(!ok("use evil::*;\nfn f() { println!(); }\n"));
    assert!(!ok("use crate::p::*;\nfn f() { println!(); }\n"));
    assert!(!ok(
        "extern crate evil as core;\nuse core::*;\nfn f() { println!(); }\n"
    ));
    assert!(!ok(
        "extern crate evil as std;\nfn f() { ::std::println!(); }\n"
    ));
    assert!(!ok("use evil::D as Debug;\n#[derive(Debug)]\nstruct S;\n"));
    assert!(!ok("#[derive(123)]\nstruct S;\n"));
    assert!(!ok("use evil::t as test;\n#[test]\nfn f() {}\n"));
    assert!(!ok("#[pm::attr]\nfn live() {}\n"));
    assert!(!ok("#[pm::attr]\nmod ext;\n"));
    assert!(!ok("#![pm::attr]\nfn live() {}\n"));
    assert!(!ok("#[allow(x)]\nuse a::b;\n#[pm::attr]\nuse a::c;\n"));
    assert!(!ok("#[pm::attr]\nextern crate core;\n"));
    assert!(!ok("#[pm::attr]\nmacro_rules! m { () => {} }\n"));
    assert!(!ok("#[::rustfmt::skip]\nfn f() {}\n"));
    assert!(!ok("mod rustfmt {}\n#[rustfmt::skip]\nfn f() {}\n"));
    assert!(!ok(
        "use dep::core::{self};\nfn f() { core::println!(); }\n"
    ));
    assert!(!ok("use dep::*;\nfn f() { std::println!(); }\n"));
}

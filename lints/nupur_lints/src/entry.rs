//! `gvl_token_outside_entry`: the GVL's token (`rb::Ruby`) made anywhere but
//! the entries Ruby calls.
//!
//! A `Ruby` is the proof that the thread holds the GVL, and every function
//! that calls Ruby takes one (`ffi_without_gvl_proof`). It is made only by
//! `rb::method`'s private `entry_token` - the compiler holds that, not this
//! lint - for the two entries Ruby itself calls with the GVL held: a method's
//! trampoline (`rb::method::finish`, `finish_cary`) and the extension's
//! `Init_` (`rb::method::run_init`). Those are `pub`, for the macros'
//! expansion in the extension, and `unsafe fn`, so a call needs an `unsafe`
//! block - but a file that may hold one could still make a token where no
//! GVL is held. Whether Ruby called the code in is a fact about the caller,
//! which no type states, so each is held to its one place here:
//!
//! - `finish` / `finish_cary`: in the expansion of nupur's `method!` /
//!   `function!` (`__trampoline!`), the trampolines Ruby is handed (and
//!   `finish` in `finish_cary`, beside it);
//! - `run_init`: in the expansion of nupur's `init!`, the `extern "C"`
//!   function named `Init_*` Ruby calls as the extension loads - an
//!   `Init_*` written by hand could be called from anywhere else as well;
//! - `nupur_sys`'s own maker, `nupur_sys::value::Ruby::assume_gvl`, which
//!   is `pub` for Nupur: in `entry_token` alone (`GVL_ASSUMERS`).
//!
//! And the other way round, an entry Ruby calls that no trampoline guards:
//! `rb::method::Func`'s makers (`new0`..`new4`, `cary`) take any
//! `extern "C" fn` of the right shape, and are `pub` and safe for the same
//! macros. Handed one the extension wrote itself, Ruby would call it with no
//! `finish` around it - a panic not caught, a pending exit not resumed, a
//! method run after `Init_` stopped - so they too are held to the expansion
//! of `method!` / `function!` (`FUNC_MAKERS`).

use clippy_utils::diagnostics::span_lint_and_help;
use rustc_hir::Expr;
use rustc_lint::LateContext;
use rustc_span::Span;

use crate::GVL_TOKEN_OUTSIDE_ENTRY;
use crate::paths::{callee, is_extension, module_of, path_of};

const TRAMPOLINES: &[&str] = &[
    "nupur::rb::method::finish",
    "nupur::rb::method::finish_cary",
];
const RUN_INIT: &str = "nupur::rb::method::run_init";
/// `Func`'s makers, as `path_of` spells an inherent `impl`'s function: the
/// function Ruby is handed must be a trampoline.
const FUNC_MAKERS: &[&str] = &[
    "nupur::rb::method::new0",
    "nupur::rb::method::new1",
    "nupur::rb::method::new2",
    "nupur::rb::method::new3",
    "nupur::rb::method::new4",
    "nupur::rb::method::cary",
];
/// `nupur_sys`'s maker of a GVL token on the caller's word, `Ruby::assume_gvl`
/// (as `path_of` spells it: an inherent `impl` block is an unnamed part of
/// the path), and the one function that may call it: Nupur's own maker,
/// private to `rb::method`. The GC's callbacks make no token: their calls of
/// Ruby's C are `unsafe fn`s whose contract is the callback.
const GVL_ASSUME: &str = "nupur_sys::value::assume_gvl";
const GVL_ASSUMERS: &[&str] = &["nupur::rb::method::entry_token"];
/// The macros of nupur's whose expansion is a trampoline, by name: a
/// `#[macro_export]` macro is named at the crate's root but defined where it
/// is written, so it is matched by its crate and its name.
const TRAMPOLINE_MACROS: &[&str] = &["method", "function", "__trampoline"];
/// The macro whose expansion is the extension's `Init_*`.
const INIT_MACROS: &[&str] = &["init"];

pub fn check_expr<'tcx>(cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) {
    if !is_extension(cx) {
        return;
    }
    let Some(did) = callee(cx, expr) else {
        return;
    };
    let target = path_of(cx, did);
    let allowed = if TRAMPOLINES.contains(&target.as_str()) {
        /* `finish_cary` is `finish` for an arity -1 method, beside it. */
        from_nupur_macro(cx, expr.span, TRAMPOLINE_MACROS)
            || module_of(cx, expr.hir_id) == "nupur::rb::method"
    } else if FUNC_MAKERS.contains(&target.as_str()) {
        from_nupur_macro(cx, expr.span, TRAMPOLINE_MACROS)
    } else if target == RUN_INIT {
        from_nupur_macro(cx, expr.span, INIT_MACROS) && in_init_function(cx, expr)
    } else if target == GVL_ASSUME {
        GVL_ASSUMERS.contains(&enclosing_fn(cx, expr).as_str())
    } else {
        return;
    };
    if allowed {
        return;
    }
    span_lint_and_help(
        cx,
        GVL_TOKEN_OUTSIDE_ENTRY,
        expr.span.source_callsite(),
        format!("`{target}` outside the entry Ruby calls it from"),
        None,
        "a `Ruby` token is made only where Ruby calls in with the GVL held: \
         `finish` in a `method!` / `function!` trampoline, `run_init` in the \
         extension's `Init_*` made by `nupur::init!`, and `nupur_sys`'s maker in \
         `rb::method::entry_token` alone (GVL_ASSUMERS); a method Ruby calls \
         is made with `method!` / `function!`, never `Func::new*` / `cary`",
    );
}

/// Whether `span` comes from the expansion of one of nupur's `macros`, at
/// any depth.
fn from_nupur_macro(cx: &LateContext<'_>, span: Span, macros: &[&str]) -> bool {
    span.macro_backtrace().any(|expn| {
        expn.macro_def_id.is_some_and(|m| {
            path_of(cx, m).starts_with("nupur::") && macros.contains(&cx.tcx.item_name(m).as_str())
        })
    })
}

/// Whether `expr` is in the body of an `extern "C"` function named `Init_*`.
fn in_init_function(cx: &LateContext<'_>, expr: &Expr<'_>) -> bool {
    let owner = cx.tcx.hir_enclosing_body_owner(expr.hir_id).to_def_id();
    let root = cx.tcx.typeck_root_def_id(owner);
    matches!(cx.tcx.def_kind(root), rustc_hir::def::DefKind::Fn)
        && cx.tcx.item_name(root).as_str().starts_with("Init_")
        && !cx
            .tcx
            .fn_sig(root)
            .instantiate_identity()
            .skip_binder()
            .abi()
            .is_rustic_abi()
}

/// The path of the function `expr` is in - the one a closure is written in,
/// not the closure.
fn enclosing_fn(cx: &LateContext<'_>, expr: &Expr<'_>) -> String {
    let owner = cx.tcx.hir_enclosing_body_owner(expr.hir_id).to_def_id();
    path_of(cx, cx.tcx.typeck_root_def_id(owner))
}

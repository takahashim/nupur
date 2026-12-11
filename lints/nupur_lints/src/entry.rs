//! `gvl_token_outside_entry`: the GVL's token made anywhere but the entries
//! Ruby calls.
//!
//! A `Ruby` is the proof that the thread holds the GVL, and every function
//! that calls Ruby takes one (`ffi_without_gvl_proof`). `nupur_sys::entry`
//! makes it - its trampolines, which only Ruby can call (they are private,
//! handed out as a `MethodFn`), and `run_init`, the extension's `Init_`
//! body. `run_init` is `unsafe fn`: that Ruby called the code in is a fact
//! about the caller, which no type states. So it is held to its one place
//! here: nupur's `rb::method::run_init` alone calls `nupur_sys`'s, and that
//! is called only in the expansion of nupur's `init!`, the `extern "C"`
//! function named `Init_*` Ruby calls as the extension loads - an `Init_*`
//! written by hand could be called from anywhere else as well.

use clippy_utils::diagnostics::span_lint_and_help;
use rustc_hir::Expr;
use rustc_lint::LateContext;
use rustc_span::Span;

use crate::GVL_TOKEN_OUTSIDE_ENTRY;
use crate::paths::{callee, is_extension, path_of};

const RUN_INIT: &str = "nupur::rb::method::run_init";
/// `nupur_sys`'s `Init_` body, which makes the token on the caller's word,
/// and the one function that may call it.
const SYS_RUN_INIT: &str = "nupur_sys::entry::run_init";
const SYS_RUN_INIT_CALLERS: &[&str] = &["nupur::rb::method::run_init"];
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
    let allowed = if target == RUN_INIT {
        from_nupur_macro(cx, expr.span, INIT_MACROS) && in_init_function(cx, expr)
    } else if target == SYS_RUN_INIT {
        SYS_RUN_INIT_CALLERS.contains(&enclosing_fn(cx, expr).as_str())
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
         `run_init` in the extension's `Init_*` made by `nupur::init!`, and \
         `nupur_sys`'s in nupur's `rb::method::run_init` alone",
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

//! What a protected call's closure owns.
//!
//! A raise inside `rb_protect` `longjmp`s out of the closure, over its frame:
//! a value with a destructor live there is not dropped, and skipping a
//! destructor that way is undefined behaviour, not a leak alone.
//! `nupur_sys::protect::call` is `unsafe` for it; this lint holds the
//! closures the layer passes to it:
//!
//! - `drop_in_protected_call`: a value with a destructor made in the body of
//!   a closure passed to a protected call - a call's result, a struct, a
//!   tuple or an array whose type needs dropping.
//!
//! An approximation on the safe side: it reports a value made, whether or
//! not a raising call follows while it is live. Where none can, an
//! `allow(drop_in_protected_call, reason = "...")` at the site says why.
//! What is only read - a path, a field, an index, a deref - is the caller's,
//! and its owner outlives the call. A value of a generic type is a
//! forwarding wrapper's, which `needs_drop` cannot settle: the closure that
//! wrapper is passed is checked where it is written.

use clippy_utils::diagnostics::span_lint_and_help;
use core::ops::ControlFlow;
use rustc_hir::{Expr, ExprKind};
use rustc_lint::LateContext;
use rustc_middle::ty::TypeVisitableExt;

use crate::DROP_IN_PROTECTED_CALL;
use crate::paths::{callee, path_of};
use crate::raising::CALL;

/// `nupur_sys`'s own protected calls, beside nupur's ([`CALL`]).
const SYS_CALL: &[&str] = &["nupur_sys::protect::call", "nupur_sys::protect::call_with"];

pub fn check_expr<'tcx>(cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) {
    let ExprKind::Call(_, args) = expr.kind else {
        return;
    };
    let Some(did) = callee(cx, expr) else {
        return;
    };
    let path = path_of(cx, did);
    if !CALL.contains(&path.as_str()) && !SYS_CALL.contains(&path.as_str()) {
        return;
    }
    let Some(last) = args.last() else {
        return;
    };
    let ExprKind::Closure(closure) = last.kind else {
        return;
    };
    let inner = cx.tcx.hir_body(closure.body);
    let typeck = cx.tcx.typeck_body(closure.body);
    let _ = clippy_utils::visitors::for_each_expr(cx.tcx, inner.value, |e| {
        if matches!(
            e.kind,
            ExprKind::Call(..)
                | ExprKind::MethodCall(..)
                | ExprKind::Struct(..)
                | ExprKind::Tup(..)
                | ExprKind::Array(..)
                | ExprKind::Repeat(..)
        ) && typeck
            .expr_ty_opt(e)
            .is_some_and(|ty| !ty.has_param() && ty.needs_drop(cx.tcx, cx.typing_env()))
        {
            span_lint_and_help(
                cx,
                DROP_IN_PROTECTED_CALL,
                e.span.source_callsite(),
                format!("a value with a destructor made inside `{path}`'s closure"),
                None,
                "a raise longjmps over the closure without dropping it: make it outside, \
                 and pass the closure only what it reads",
            );
        }
        ControlFlow::<()>::Continue(())
    });
}

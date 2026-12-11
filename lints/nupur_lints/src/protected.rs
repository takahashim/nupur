//! What a protected call's closure owns.
//!
//! A raise inside `rb_protect` `longjmp`s out of the closure, over its frame:
//! a value with a destructor live there is not dropped, and skipping a
//! destructor that way is undefined behaviour, not a leak alone.
//! `nupur_sys::protect::call` is `unsafe` for it; this lint holds what the
//! layer runs under it:
//!
//! - `drop_in_protected_call`: a value with a destructor - a call's result,
//!   a struct, a tuple or an array whose type needs dropping - made in the
//!   body of a closure passed to a protected call (written at the call, or
//!   bound by a `let` first), or of a function that takes the protection's
//!   token (`&Protected`), which runs only inside one. A protected call
//!   passed anything else (a parameter, a closure from elsewhere), whose
//!   body no one here can read, is reported too.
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
use rustc_hir::def::{DefKind, Res};
use rustc_hir::intravisit::FnKind;
use rustc_hir::{Body, Expr, ExprKind, QPath};
use rustc_lint::LateContext;
use rustc_middle::ty::{self, TypeVisitableExt};
use rustc_span::def_id::LocalDefId;

use crate::DROP_IN_PROTECTED_CALL;
use crate::paths::{callee, is_extension, path_of};
use crate::raising::CALL;

/// `nupur_sys`'s own protected calls, beside nupur's ([`CALL`]).
const SYS_CALL: &[&str] = &["nupur_sys::protect::call", "nupur_sys::protect::call_with"];

/// The protection's token, which only a protected call lends.
const PROTECTED: &str = "nupur_sys::protect::Protected";

pub fn check_expr<'tcx>(cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) {
    if !is_extension(cx) {
        return;
    }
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
    /* A closure bound by a `let` first (`let fill = |..| ..; call(gvl, fill)`)
     * is the same closure: follow the binding to it. */
    match clippy_utils::expr_or_init(cx, last).kind {
        ExprKind::Closure(closure) => {
            check_body(
                cx,
                cx.tcx.hir_body(closure.body),
                &format!("`{path}`'s closure"),
            );
        }
        /* A function, whose body takes the token and so is checked as one
         * (`check_fn`). */
        ExprKind::Path(ref qpath) if is_function(cx, qpath, last) => {}
        _ => span_lint_and_help(
            cx,
            DROP_IN_PROTECTED_CALL,
            last.span.source_callsite(),
            format!("`{path}` is passed what is not a closure written here"),
            None,
            "pass a closure (written at the call or bound by a `let`) or a function taking \
             `&Protected`, so what it owns can be checked; a wrapper forwarding its caller's \
             closure is an `allow` with why",
        ),
    }
}

/// A function that takes the protection's token: it runs only inside a
/// protected call, so its body is held as a closure passed to one is.
pub fn check_fn<'tcx>(
    cx: &LateContext<'tcx>,
    kind: FnKind<'tcx>,
    body: &'tcx Body<'tcx>,
    did: LocalDefId,
) {
    if !is_extension(cx) || matches!(kind, FnKind::Closure) {
        return;
    }
    let sig = cx.tcx.fn_sig(did).instantiate_identity().skip_binder();
    if sig.inputs().iter().any(|t| is_protected(cx, *t)) {
        let name = path_of(cx, did.to_def_id());
        check_body(cx, body, &format!("`{name}`, which takes `&Protected`,"));
    }
}

fn is_protected<'tcx>(cx: &LateContext<'tcx>, ty: ty::Ty<'tcx>) -> bool {
    matches!(ty.peel_refs().kind(), ty::Adt(def, _) if path_of(cx, def.did()) == PROTECTED)
}

fn is_function(cx: &LateContext<'_>, qpath: &QPath<'_>, e: &Expr<'_>) -> bool {
    matches!(
        cx.qpath_res(qpath, e.hir_id),
        Res::Def(DefKind::Fn | DefKind::AssocFn, _)
    )
}

/// Reports each value with a destructor `body` makes; `what` names whose
/// body it is.
fn check_body<'tcx>(cx: &LateContext<'tcx>, body: &'tcx Body<'tcx>, what: &str) {
    let typeck = cx.tcx.typeck_body(body.id());
    /* Past analysis, so an `impl Trait` answer is seen for what it is. */
    let env = cx.typing_env().with_post_analysis_normalized(cx.tcx);
    let _ = clippy_utils::visitors::for_each_expr(cx.tcx, body.value, |e| {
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
            .is_some_and(|ty| !ty.has_param() && ty.needs_drop(cx.tcx, env))
        {
            span_lint_and_help(
                cx,
                DROP_IN_PROTECTED_CALL,
                e.span.source_callsite(),
                format!("a value with a destructor made inside {what} run under `rb_protect`"),
                None,
                "a raise longjmps over it without dropping it: make it outside, \
                 and pass the closure only what it reads",
            );
        }
        ControlFlow::<()>::Continue(())
    });
}

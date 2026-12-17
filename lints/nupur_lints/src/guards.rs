//! A guard held across a call that runs the caller's Ruby.
//!
//! The caller's Ruby may call back into the extension - a `to_json` that
//! generates again, a block that reads the object being walked - and what
//! the extension holds across the call is then taken twice: a `RefCell`
//! borrowed again panics (the trampoline turns it into an internal error),
//! a `Mutex` locked again deadlocks. So the rule `rb::call` states -
//! "hold no guard across" a call that runs the caller's Ruby - is checked:
//!
//! - `guard_across_ruby`: a call of [`runs_callers_ruby`] made while a
//!   `Ref`, `RefMut`, `MutexGuard` or `RwLock` guard (or a type the
//!   extension names in `dylint.toml`'s `guard_types`) is live: bound by a
//!   `let` and not dropped, or a temporary of the same statement evaluated
//!   before the call, or one in the scrutinee of the `match` / `if let` the
//!   call is in. A call that releases the GVL (`gvl::without_gvl`, and its
//!   cancellable kin) counts as one: the Ractor's other threads run Ruby
//!   meanwhile, which may take the same guard.
//!
//! An approximation, not a proof: it reads blocks and statements, not MIR, so
//! a guard moved into another binding or a call is taken for live until it is
//! `drop`ped by name, and one kept in a struct is not seen. Where a call
//! really is safe, `allow(guard_across_ruby, reason = "...")` at the site
//! says why. A closure's body is its own: what the enclosing code holds when
//! the closure is made says nothing of when it runs.

use clippy_utils::diagnostics::span_lint_and_help;
use clippy_utils::visitors::for_each_expr_without_closures;
use core::ops::ControlFlow;
use rustc_hir::{Block, Expr, ExprKind, HirId, Node, PatKind, StmtKind};
use rustc_lint::LateContext;
use rustc_middle::ty::{self, Ty};

use crate::GUARD_ACROSS_RUBY;
use crate::boundaries::runs_callers_ruby;
use crate::paths::{GVL_RELEASED_CALLS, callee, guard_types, is_extension, path_of};

/// The std guards, by name, in the crates that define them.
const STD_GUARDS: &[&str] = &[
    "Ref",
    "RefMut",
    "MutexGuard",
    "MappedMutexGuard",
    "RwLockReadGuard",
    "RwLockWriteGuard",
    "MappedRwLockReadGuard",
    "MappedRwLockWriteGuard",
];

pub fn check_expr<'tcx>(cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) {
    if !is_extension(cx) {
        return;
    }
    if !matches!(expr.kind, ExprKind::Call(..) | ExprKind::MethodCall(..)) {
        return;
    }
    let Some(did) = callee(cx, expr) else {
        return;
    };
    let path = path_of(cx, did);
    /* Releasing the GVL lets the Ractor's other threads run Ruby - which may
     * call into the same object - and delivers a pending interrupt (a trap
     * handler) on this one: a guard held across it is taken again as well. */
    let releases = GVL_RELEASED_CALLS.contains(&path.as_str());
    if !releases && !runs_callers_ruby(&path) {
        return;
    }
    if let Some(held) = guard_held_at(cx, expr) {
        let what = if releases {
            "releases the GVL, letting other threads' Ruby run,"
        } else {
            "runs the caller's Ruby"
        };
        span_lint_and_help(
            cx,
            GUARD_ACROSS_RUBY,
            expr.span.source_callsite(),
            format!("`{path}` {what} while {held}"),
            None,
            "the caller's Ruby may call back into this code and take the same borrow or lock \
             again (a panic, or a deadlock): end the guard before the call - take what it \
             holds out first, and `drop` it - or say why it cannot be re-entered with \
             `allow(guard_across_ruby, reason = ...)`",
        );
    }
}

/// What guard is live at `call`, described, if one is.
fn guard_held_at<'tcx>(cx: &LateContext<'tcx>, call: &'tcx Expr<'tcx>) -> Option<String> {
    let stmt_of_call = enclosing_stmt(cx, call.hir_id);
    /* A temporary of the call's own statement, evaluated before it. */
    if let Some(stmt) = stmt_of_call
        && let Some(held) = temporary_before(cx, stmt, call)
    {
        return Some(held);
    }
    let mut child = call.hir_id;
    for (id, node) in cx.tcx.hir_parent_iter(call.hir_id) {
        match node {
            /* A closure's body, an item: its own scope. */
            Node::Expr(e) if matches!(e.kind, ExprKind::Closure(_)) => return None,
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return None,
            Node::Block(block) => {
                if let Some(held) = let_bound_guard(cx, block, child) {
                    return Some(held);
                }
            }
            Node::Expr(e) => {
                if let Some(held) = scrutinee_temporary(cx, e, child) {
                    return Some(held);
                }
            }
            _ => {}
        }
        child = id;
    }
    None
}

/// The statement of the innermost block that holds `hir_id`, if any.
fn enclosing_stmt<'tcx>(cx: &LateContext<'tcx>, hir_id: HirId) -> Option<HirId> {
    let mut child = hir_id;
    for (id, node) in cx.tcx.hir_parent_iter(hir_id) {
        match node {
            Node::Stmt(_) => return Some(id),
            /* The tail expression of a block is its own "statement". */
            Node::Block(b) if b.expr.is_some_and(|e| e.hir_id == child) => return Some(child),
            Node::Expr(e) if matches!(e.kind, ExprKind::Closure(_)) => return None,
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return None,
            _ => {}
        }
        child = id;
    }
    None
}

/// A guard-typed temporary in `stmt`, evaluated before `call` and in the
/// same statement - alive until the statement's end.
fn temporary_before<'tcx>(
    cx: &LateContext<'tcx>,
    stmt: HirId,
    call: &'tcx Expr<'tcx>,
) -> Option<String> {
    let node = cx.tcx.hir_node(stmt);
    let root: &'tcx Expr<'tcx> = match node {
        Node::Stmt(s) => match s.kind {
            StmtKind::Let(local) => local.init?,
            StmtKind::Expr(e) | StmtKind::Semi(e) => e,
            StmtKind::Item(_) => return None,
        },
        Node::Expr(e) => e,
        _ => return None,
    };
    let mut found = None;
    let _ = for_each_expr_without_closures(root, |e| {
        if e.hir_id == call.hir_id {
            return ControlFlow::Break(());
        }
        /* The statement's own `let` initializer is the guard's binding, which
         * `let_bound_guard` reads. */
        if e.span.hi() <= call.span.lo()
            && is_guard(cx, cx.typeck_results().expr_ty(e))
            && enclosing_stmt(cx, e.hir_id) == Some(stmt)
            && !is_let_init(cx, e, stmt)
        {
            found = Some("a guard made earlier in the same statement is still held".to_owned());
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    });
    found
}

/// Whether `e` is the initializer of the `let` statement `stmt` itself.
fn is_let_init<'tcx>(cx: &LateContext<'tcx>, e: &Expr<'tcx>, stmt: HirId) -> bool {
    matches!(cx.tcx.hir_node(stmt), Node::Stmt(s)
        if matches!(s.kind, StmtKind::Let(l) if l.init.is_some_and(|i| i.hir_id == e.hir_id)))
}

/// A `let`-bound guard of `block`, declared before the statement that holds
/// `child` and not dropped by name in between.
fn let_bound_guard<'tcx>(
    cx: &LateContext<'tcx>,
    block: &'tcx Block<'tcx>,
    child: HirId,
) -> Option<String> {
    let at = block.stmts.iter().position(|s| s.hir_id == child).or({
        /* The call is in the tail expression. */
        if block.expr.is_some_and(|e| e.hir_id == child) {
            Some(block.stmts.len())
        } else {
            None
        }
    })?;
    for (i, stmt) in block.stmts.iter().enumerate().take(at) {
        let StmtKind::Let(local) = stmt.kind else {
            continue;
        };
        let mut bound = Vec::new();
        local.pat.each_binding(|_, hir_id, _, ident| {
            if is_guard(cx, cx.typeck_results().node_type(hir_id)) {
                bound.push((hir_id, ident.name.to_string()));
            }
        });
        if matches!(local.pat.kind, PatKind::Wild) {
            continue;
        }
        for (binding, name) in bound {
            let dropped = block.stmts[i + 1..at].iter().any(|s| drops(cx, s, binding));
            if !dropped {
                return Some(format!("the guard `{name}` is still held"));
            }
        }
    }
    None
}

/// Whether `stmt` is `drop(binding)`.
fn drops<'tcx>(cx: &LateContext<'tcx>, stmt: &rustc_hir::Stmt<'tcx>, binding: HirId) -> bool {
    let (StmtKind::Expr(e) | StmtKind::Semi(e)) = stmt.kind else {
        return false;
    };
    let ExprKind::Call(_, [arg]) = e.kind else {
        return false;
    };
    let Some(did) = callee(cx, e) else {
        return false;
    };
    if path_of(cx, did) != "core::mem::drop" {
        return false;
    }
    matches!(arg.kind, ExprKind::Path(ref q)
        if matches!(cx.qpath_res(q, arg.hir_id), rustc_hir::def::Res::Local(id) if id == binding))
}

/// A guard-typed temporary in the scrutinee of the `match` or `if let` `e`,
/// when `child` is in what it selects: the temporary lives to the end of it.
fn scrutinee_temporary<'tcx>(
    cx: &LateContext<'tcx>,
    e: &'tcx Expr<'tcx>,
    child: HirId,
) -> Option<String> {
    let scrutinee: &'tcx Expr<'tcx> = match e.kind {
        ExprKind::Match(s, ..) if s.hir_id != child => s,
        ExprKind::If(cond, ..) if cond.hir_id != child => {
            let ExprKind::Let(l) = cond.kind else {
                return None;
            };
            l.init
        }
        _ => return None,
    };
    let mut found = None;
    let _ = for_each_expr_without_closures(scrutinee, |s| {
        if is_guard(cx, cx.typeck_results().expr_ty(s)) {
            found = Some("a guard in the scrutinee of this `match` / `if let` is held".to_owned());
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    });
    found
}

/// Whether `ty` is a guard, or holds one one level down (`Option<Ref<_>>`).
fn is_guard<'tcx>(cx: &LateContext<'tcx>, ty: Ty<'tcx>) -> bool {
    let ty = ty.peel_refs();
    let ty::Adt(def, args) = ty.kind() else {
        return false;
    };
    if guard_adt(cx, def.did()) {
        return true;
    }
    args.types()
        .any(|t| matches!(t.peel_refs().kind(), ty::Adt(d, _) if guard_adt(cx, d.did())))
}

fn guard_adt(cx: &LateContext<'_>, did: rustc_hir::def_id::DefId) -> bool {
    let krate = cx.tcx.crate_name(did.krate);
    let std_guard = ["core", "std", "alloc"].contains(&krate.as_str())
        && STD_GUARDS.contains(&cx.tcx.item_name(did).as_str());
    std_guard || guard_types().iter().any(|p| *p == path_of(cx, did))
}

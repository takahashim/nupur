#![feature(rustc_private)]
#![warn(unused_extern_crates)]

//! The lints over the binding layer and an extension built on it: what
//! `nupur/src/lib.rs` promises an extension, and what a copy of the layer
//! under another extension takes with it. They name only `nupur::`,
//! `nupur_sys::` and rb-sys paths; what they know of the extension is what
//! its workspace's `dylint.toml` says ([`paths::Config`]), and its crate
//! name, which is the crate being linted unless that says otherwise.
//!
//! - `raising_call_outside_protect` and `unraising_call_in_raw`
//!   ([`raising`]): one table of the C functions that cannot raise, every
//!   other taken to, and what `nupur::raw` holds checked against it.
//! - `unguarded_no_unwind_site` ([`no_unwind_site`]): every `extern "C"`
//!   function and `Drop` runs under `no_unwind::must_not_unwind`, or a guard
//!   the extension names.
//! - `ffi_without_gvl_proof` ([`gvl_proof`]): a call into Ruby's C API from a
//!   layer function with no proof of the GVL in its signature.
//! - `gvl_token_outside_entry` ([`entry`]): the GVL's token made anywhere but
//!   the entries Ruby calls.
//! - `forgotten_handle` ([`handles`]): a handle that holds a wrapped object
//!   forgotten.
//! - `discarded_ruby_error` ([`discarded`]): an `Err` of a Ruby error thrown
//!   away rather than handled with `Error::rescue`.
//! - `ruby_value_on_heap` ([`value_on_heap`]): a Ruby value kept where Ruby's
//!   GC cannot see it.
//! - `c_integer_outside_int` ([`c_integer`]): an integer `as` cast, or a C
//!   `long` named, at the Ruby boundary outside `nupur_sys::int`.
//! - `guard_across_ruby` ([`guards`]): a `RefCell` borrow or a lock held
//!   across a call that runs the caller's Ruby.
//! - `drop_in_protected_call` ([`protected`]): a value with a destructor
//!   made inside a protected call's closure, which a raise `longjmp`s over.
//! - `stale_lint_name` ([`paths`]): a name in the tables above that its
//!   crate defines nothing at.
//! - From [`boundaries`]: `runs_callers_ruby`, `ruby_in_gvl_released_body`
//!   and `ruby_in_ruby_free_module`.
//!
//! Where a raw `VALUE` and rb-sys may be named is no lint's: only
//! `nupur_sys` depends on rb-sys, and it re-exports no `VALUE`, so Nupur
//! holds a Ruby value only as `nupur_sys`'s `Value` (or a slot's `Root`).
//!
//! An extension's own policy is its own lints', which it loads beside
//! these.
//!
//! (A lint, `converted_argument`, once checked that no registered method
//! took a type magnus would convert with the caller's Ruby. Since Nupur
//! replaced magnus, its `TryConvert` exists only for `Value`, `bool` and
//! the extension's receiver types, so such a method does not compile.)
//!
//! Their self-test is a probe in each crate linted (here
//! `nupur/src/lint_probe.rs`, `nupur/sys/src/lint_probe.rs` and the test
//! extension's `test/ext/src/lint_probe.rs`): each line ending in `//~` must be
//! reported by exactly the lints named after it.

extern crate rustc_hir;
extern crate rustc_lint;
extern crate rustc_middle;
extern crate rustc_session;
extern crate rustc_span;

mod boundaries;
mod c_integer;
mod discarded;
mod entry;
mod guards;
mod gvl_proof;
mod handles;
mod no_unwind_site;
mod paths;
mod protected;
mod raising;
mod value_on_heap;

use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::FnKind;
use rustc_hir::{Body, Expr, FnDecl, HirId, Item, LetStmt, Path};
use rustc_lint::{LateContext, LateLintPass, LintStore};
use rustc_session::{Session, declare_lint, declare_lint_pass};
use rustc_span::Span;
use std::cell::OnceCell;

dylint_linting::dylint_library!();

#[allow(clippy::no_mangle_with_rust_abi)]
#[unsafe(no_mangle)]
pub fn register_lints(sess: &Session, lint_store: &mut LintStore) {
    dylint_linting::init_config(sess);
    paths::init(sess);
    lint_store.register_lints(&[
        RUBY_VALUE_ON_HEAP,
        RUBY_IN_RUBY_FREE_MODULE,
        UNGUARDED_NO_UNWIND_SITE,
        RUBY_IN_GVL_RELEASED_BODY,
        RAISING_CALL_OUTSIDE_PROTECT,
        RUNS_CALLERS_RUBY,
        DISCARDED_RUBY_ERROR,
        FFI_WITHOUT_GVL_PROOF,
        C_INTEGER_OUTSIDE_INT,
        UNRAISING_CALL_IN_RAW,
        GVL_TOKEN_OUTSIDE_ENTRY,
        FORGOTTEN_HANDLE,
        GUARD_ACROSS_RUBY,
        DROP_IN_PROTECTED_CALL,
        STALE_LINT_NAME,
    ]);
    lint_store.register_late_lint_pass(Box::new(|_| Box::new(NupurLints)));
}

declare_lint! {
    /// ### What it does
    /// Reports a Ruby value (a type implementing Nupur's `ReprValue`) inside
    /// a heap container (`Box`, `Vec`, `VecDeque`, `HashMap`, `HashSet`,
    /// `BTreeMap`, `BTreeSet`, `Rc`, `Arc`, ...) - kept in a binding, a
    /// parameter, a return value, a field or a temporary no binding names
    /// (`f(vec![v])`) - in a `static` or `thread_local!`, or directly in the
    /// data of a wrapped Ruby object (a Nupur `Payload` type). A closure
    /// holds what it captures by value.
    ///
    /// ### Why is this bad?
    /// Ruby's GC finds values by scanning the machine stack. A value kept on
    /// the heap is not seen: it can be collected, or moved by compaction,
    /// while Rust still uses it.
    ///
    /// ### Example
    /// ```rust,ignore
    /// let kept: Vec<RString> = strings.collect();
    /// ```
    /// Use instead: keep the values on the stack, in a Ruby Array, or - in a
    /// wrapped object - in one of its slots (`TypedType`'s `roots`).
    pub RUBY_VALUE_ON_HEAP,
    Deny,
    "a Ruby value kept where Ruby's GC cannot see it"
}

declare_lint! {
    /// ### What it does
    /// Reports the layer's Ruby-free modules (`nupur::utf8_copy`,
    /// `nupur::heap`) naming anything of the Ruby layer: the layer's other
    /// modules, the extension, `rb_sys`.
    ///
    /// ### Why is this bad?
    /// Miri runs the module without a Ruby, and a GVL-released body may call
    /// it: neither may reach Ruby.
    pub RUBY_IN_RUBY_FREE_MODULE,
    Deny,
    "a Ruby-free module names something of the Ruby layer"
}

declare_lint! {
    /// ### What it does
    /// Reports an `extern "C"` function or a `Drop` whose body does not run
    /// under `no_unwind::must_not_unwind` (or a helper that does).
    ///
    /// ### Why is this bad?
    /// An unwind out of an `extern "C"` function aborts the process, as does
    /// a panic in a `Drop` the GC runs; `rake no_unwind` proves only the
    /// bodies that are sites.
    pub UNGUARDED_NO_UNWIND_SITE,
    Deny,
    "an extern \"C\" function or Drop not under must_not_unwind"
}

declare_lint! {
    /// ### What it does
    /// Reports a call, inside the closure given to `gvl::without_gvl`, to
    /// anything but a library or code known Ruby-free (the layer's
    /// `utf8_copy` and `heap`, the extension's Ruby-free crates).
    ///
    /// ### Why is this bad?
    /// With the GVL released no Ruby may run, and only code that names no
    /// Ruby is known not to.
    pub RUBY_IN_GVL_RELEASED_BODY,
    Deny,
    "a GVL-released body calls what may reach Ruby"
}

declare_lint! {
    /// ### What it does
    /// Reports a call to a C function of rb-sys outside the closure given to
    /// `nupur::raw`'s `call`, unless the function is in the table of those
    /// that cannot raise ([`raising`]): an unclassified one is taken to raise.
    ///
    /// ### Why is this bad?
    /// A raise is a longjmp over every Rust frame up to the nearest
    /// `rb_protect`, which is undefined behaviour across a `Drop`.
    pub RAISING_CALL_OUTSIDE_PROTECT,
    Deny,
    "a C call not known to raise nothing, outside raw::call"
}

declare_lint! {
    /// ### What it does
    /// Reports, in `nupur::raw`, a call of Ruby's C outside `call`, and
    /// anywhere a `call` whose closure calls nothing that can raise.
    ///
    /// ### Why is this bad?
    /// `raw` is the C calls made under `rb_protect`; a read that raises
    /// nothing belongs with the values, and a protection of nothing means the
    /// table of what raises and the code disagree.
    pub UNRAISING_CALL_IN_RAW,
    Deny,
    "a call in raw outside raw::call, or a protected call of nothing that raises"
}

declare_lint! {
    pub RUNS_CALLERS_RUBY,
    Deny,
    "a call that runs the caller's Ruby code"
}

declare_lint! {
    /// ### What it does
    /// Reports a call into Ruby's C API (`rb_sys::`) from a function of the
    /// binding layer whose signature holds no proof it runs with the GVL: a
    /// `&Ruby`, a Ruby value, or a handle made only from one.
    ///
    /// ### Why is this bad?
    /// Safe code could call such a function from a thread Ruby does not run,
    /// or with the GVL released, and Ruby's C functions touch the VM.
    pub FFI_WITHOUT_GVL_PROOF,
    Deny,
    "a call into Ruby's C API from a function that holds no proof of the GVL"
}

declare_lint! {
    /// ### What it does
    /// Reports, in the binding layer and the extension's crate outside
    /// `nupur_sys::int`, an `as` cast between integer types and any naming
    /// of `c_long` / `c_ulong`.
    ///
    /// ### Why is this bad?
    /// A C `long` is 32 bits on Windows and 64 where the code is linted, where
    /// `c_long` is `i64` itself - so a truncation there is invisible to rustc
    /// and clippy alike. The conversions are written once, in `nupur_sys::int`.
    pub C_INTEGER_OUTSIDE_INT,
    Deny,
    "an integer cast or a C long at the Ruby boundary outside nupur_sys::int"
}

declare_lint! {
    /// ### What it does
    /// Reports a call of `rb::method::run_init` outside the `Init_*` that
    /// `init!` makes, and of `nupur_sys::entry::run_init` outside nupur's.
    ///
    /// ### Why is this bad?
    /// Each makes the GVL's token, `Ruby`, which every call into Ruby takes
    /// as its proof; made where Ruby did not call in with the GVL held, the
    /// proof is false. (A method's trampoline makes one too, but it is
    /// `nupur_sys`'s own, which no Rust code can call.)
    pub GVL_TOKEN_OUTSIDE_ENTRY,
    Deny,
    "the GVL's token made outside the entries Ruby calls"
}

declare_lint! {
    /// ### What it does
    /// Reports a `typed::Typed` or `nupur_sys::typed::Obj` handed to `mem::forget`
    /// or wrapped in `ManuallyDrop`.
    ///
    /// ### Why is this bad?
    /// The handle's `Drop` is what keeps its object where the GC's stack scan
    /// sees it until after the last borrow of the object's data; forgotten,
    /// the object can be collected while its data is read.
    pub FORGOTTEN_HANDLE,
    Deny,
    "a Typed or Obj handle forgotten, so the object it holds may be collected"
}

declare_lint! {
    pub DISCARDED_RUBY_ERROR,
    Deny,
    "a Result of a Ruby error whose Err is thrown away"
}

declare_lint! {
    /// ### What it does
    /// Reports a call that runs the caller's Ruby (`runs_callers_ruby`) made
    /// while a `RefCell` borrow, a `Mutex` or `RwLock` guard - or a type
    /// the extension names in `guard_types` - is live.
    ///
    /// ### Why is this bad?
    /// The caller's Ruby may call back into the extension and take the same
    /// borrow or lock again: a `RefCell` panics, a `Mutex` deadlocks. Take
    /// what is needed out of the guard, drop it, then call.
    pub GUARD_ACROSS_RUBY,
    Deny,
    "a guard held across a call that runs the caller's Ruby"
}

declare_lint! {
    /// ### What it does
    /// Reports a value with a destructor made in the body of a closure passed
    /// to a protected call (`nupur::raw::protect::call` and its faces,
    /// `nupur_sys::protect::call`).
    ///
    /// ### Why is this bad?
    /// A raise inside `rb_protect` `longjmp`s out of the closure without
    /// running its destructors: undefined behaviour, not a leak alone. Make
    /// the value outside the closure and pass it only what it reads.
    pub DROP_IN_PROTECTED_CALL,
    Deny,
    "a value with a destructor made inside a protected call's closure"
}

declare_lint! {
    /// ### What it does
    /// Reports a name in the lints' tables of the layer's items (or in an
    /// extension's `dylint.toml`) that the crate it names defines nothing
    /// at.
    ///
    /// ### Why is this bad?
    /// A lint matches items by these names: one renamed, moved or removed
    /// matches nothing, and what the lint checked there goes unchecked,
    /// with no report to say so.
    pub STALE_LINT_NAME,
    Deny,
    "a name in the lints' tables that its crate defines nothing at"
}

declare_lint_pass!(NupurLints => [
    RUBY_VALUE_ON_HEAP,
    RUBY_IN_RUBY_FREE_MODULE,
    UNGUARDED_NO_UNWIND_SITE,
    RUBY_IN_GVL_RELEASED_BODY,
    RAISING_CALL_OUTSIDE_PROTECT,
    RUNS_CALLERS_RUBY,
    DISCARDED_RUBY_ERROR,
    FFI_WITHOUT_GVL_PROOF,
    C_INTEGER_OUTSIDE_INT,
    UNRAISING_CALL_IN_RAW,
    GVL_TOKEN_OUTSIDE_ENTRY,
    FORGOTTEN_HANDLE,
    GUARD_ACROSS_RUBY,
    DROP_IN_PROTECTED_CALL,
    STALE_LINT_NAME,
]);

impl<'tcx> LateLintPass<'tcx> for NupurLints {
    fn check_crate_post(&mut self, cx: &LateContext<'tcx>) {
        paths::check_named(cx);
    }

    fn check_item(&mut self, cx: &LateContext<'tcx>, item: &'tcx Item<'tcx>) {
        value_on_heap::check_item(cx, item);
    }

    fn check_local(&mut self, cx: &LateContext<'tcx>, local: &'tcx LetStmt<'tcx>) {
        value_on_heap::check_local(cx, local);
        discarded::check_local(cx, local);
    }

    fn check_fn(
        &mut self,
        cx: &LateContext<'tcx>,
        kind: FnKind<'tcx>,
        decl: &'tcx FnDecl<'tcx>,
        body: &'tcx Body<'tcx>,
        span: Span,
        did: LocalDefId,
    ) {
        value_on_heap::check_fn(cx, kind, decl, body, span, did);
        no_unwind_site::check_fn(cx, kind, body, span, did);
        protected::check_fn(cx, kind, body, did);
    }

    fn check_path(&mut self, cx: &LateContext<'tcx>, path: &Path<'tcx>, hir_id: HirId) {
        boundaries::check_path(cx, path, hir_id);
        c_integer::check_path(cx, path, hir_id);
    }

    fn check_expr(&mut self, cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) {
        value_on_heap::check_expr(cx, expr);
        boundaries::check_expr(cx, expr);
        discarded::check_expr(cx, expr);
        gvl_proof::check_expr(cx, expr);
        c_integer::check_expr(cx, expr);
        raising::check_expr(cx, expr);
        entry::check_expr(cx, expr);
        handles::check_expr(cx, expr);
        guards::check_expr(cx, expr);
        protected::check_expr(cx, expr);
    }
}

#[derive(Default)]
struct Traits {
    repr_value: Option<DefId>,
    wrapped: Vec<DefId>,
}

thread_local! {
    static TRAITS: OnceCell<Traits> = const { OnceCell::new() };
}

/// The traits the lint asks about, looked up once per crate:
/// `nupur::rb::ReprValue`, and the wrapped-object data trait,
/// `nupur::typed::Payload`.
pub(crate) fn traits<'tcx>(cx: &LateContext<'tcx>) -> (Option<DefId>, Vec<DefId>) {
    TRAITS.with(|cell| {
        let t = cell.get_or_init(|| {
            let mut t = Traits::default();
            for did in cx.tcx.all_traits_including_private() {
                if !paths::local_or_layer(cx, did) {
                    continue;
                }
                match paths::path_of(cx, did).as_str() {
                    paths::REPR_VALUE => t.repr_value = Some(did),
                    paths::PAYLOAD => t.wrapped.push(did),
                    _ => {}
                }
            }
            t
        });
        (t.repr_value, t.wrapped.clone())
    })
}

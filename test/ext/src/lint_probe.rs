//! What `nupur_lints` must report in an extension on the layer, and what it
//! must leave alone. Compiled only under `--cfg nupur_test_lint_probe`, by
//! `rake dylint`, which fails unless the lints report exactly the lines that
//! end in `//~`, each by the lints named after it - so a lint that has
//! stopped seeing a case cannot pass, even where another reports the line.
//! The layer's own cases are `nupur/src/lint_probe.rs`.
#![allow(dead_code, clippy::all)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use nupur::no_unwind::{must_not_unwind, Site};
use nupur::rb::{Error, RModule, RString, Ruby, Value};

struct Kept {
    values: Vec<(Value, u32)>, //~ ruby_value_on_heap
}

type Strings = Vec<RString>;

fn parameter(_: Strings) {} //~ ruby_value_on_heap

#[rustfmt::skip] // keeps the marker on the line reported
fn returned(v: Value) -> Box<Value> { //~ ruby_value_on_heap
    Box::new(v)
}

fn bindings(_v: Value) {
    let _map: HashMap<u32, Value> = HashMap::new(); //~ ruby_value_on_heap
}

fn machine_boxed(ruby: &nupur::rb::Ruby) {
    let _m = Box::new(nupur::machine::Machine::new(ruby)); //~ ruby_value_on_heap
}

fn machines_kept(ruby: &nupur::rb::Ruby) {
    let _ms = vec![nupur::machine::Machine::new(ruby)]; //~ ruby_value_on_heap
}

thread_local! {
    static LIST: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) }; //~ ruby_value_on_heap
    static ONE: Cell<Option<RString>> = const { Cell::new(None) }; //~ ruby_value_on_heap
    static COUNT: Cell<u32> = const { Cell::new(0) };
}

extern "C" fn unguarded() {} //~ unguarded_no_unwind_site

struct Probe;

impl Site for Probe {
    fn arm() -> Self {
        Probe
    }
}

extern "C" fn guarded() {
    must_not_unwind::<Probe, _>(|| ())
}

/// An `Init_` written by hand (`gvl_token_outside_entry`).
#[rustfmt::skip] // keeps each marker on the line reported
mod entry {
    /// An `Init_` written by hand, not by `init!`: a function any code of
    /// the extension could call, with or without the GVL.
    #[allow(non_snake_case)]
    extern "C" fn Init_by_hand() {
        unsafe { nupur::rb::method::run_init(check, check) } //~ gvl_token_outside_entry
    }

    fn check(_: &nupur::rb::Ruby) -> Result<(), nupur::rb::Error> {
        Ok(())
    }
}

struct Dropped;

impl Drop for Dropped {
    fn drop(&mut self) {} //~ unguarded_no_unwind_site
}

#[rustfmt::skip] // keeps each marker on the line reported
fn gvl_released(ruby: &Ruby) -> Result<(), Error> {
    let _ = nupur::gvl::without_gvl(ruby, || nupur::rb::error::type_error("x")); //~ discarded_ruby_error ruby_in_gvl_released_body
    nupur::gvl::without_gvl(ruby, || [1u8].len())?;
    let _ = nupur::gvl::without_gvl_cancellable(ruby, |_| nupur::rb::error::type_error("x")); //~ discarded_ruby_error ruby_in_gvl_released_body
    nupur::gvl::without_gvl_cancellable(ruby, |_| [1u8].len())?;
    /* A body bound by a `let` first is read as one written at the call; a
     * function named as itself is judged as a call of it. */
    let body = || nupur::rb::error::type_error("x"); //~ ruby_in_gvl_released_body
    let _ = nupur::gvl::without_gvl(ruby, body); //~ discarded_ruby_error
    let _ = nupur::gvl::without_gvl(ruby, an_error); //~ discarded_ruby_error ruby_in_gvl_released_body
    let len = || [1u8].len();
    nupur::gvl::without_gvl(ruby, len)?;
    Ok(())
}

fn an_error() -> Error {
    nupur::rb::error::type_error("x")
}

/// A String's bytes lent to a closure are held as a GVL-released body is.
fn lent_bytes(s: RString) -> usize {
    let _ = s.with_bytes(|_| nupur::rb::error::type_error("x")); //~ discarded_ruby_error ruby_in_gvl_released_body
    s.with_bytes(|b| b.len())
}

#[rustfmt::skip] // keeps each marker on the line reported
fn callers_ruby(ruby: &Ruby, m: RModule, f: nupur::rb::method::Func) {
    let _ = nupur::rb::call::call_method(ruby, m, "new", &[]); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::class::Module::const_get(m, ruby, "X"); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::method::yield_value(ruby, ruby.qnil()); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::method::yield_values(ruby, [ruby.qnil()]); //~ discarded_ruby_error runs_callers_ruby
    static TO_S: nupur::rb::call::IdConst = nupur::rb::call::IdConst::new(c"to_s");
    if let Ok(id) = TO_S.get(ruby) { //~ discarded_ruby_error
        let _ = nupur::rb::call::call_method_id(m, id, &[]); //~ discarded_ruby_error runs_callers_ruby
        let _ = nupur::rb::class::Module::const_get_id(m, id); //~ discarded_ruby_error runs_callers_ruby
        let _ = nupur::rb::call::public_method(m, id, &[]); //~ discarded_ruby_error runs_callers_ruby
        let _ = nupur::rb::call::responds_to(m, id); //~ discarded_ruby_error runs_callers_ruby
    }
    let _ = nupur::rb::class::Module::define_class(m, "X", ruby.class_object()); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::class::Module::define_data_class(m, ruby, "X", None); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::class::Module::define_error(m, "X", ruby.exception_standard_error()); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::class::Module::define_module(m, "X"); //~ discarded_ruby_error runs_callers_ruby
    let _ = ruby.define_module("X"); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::class::Module::const_set(m, ruby, "X", ruby.qnil()); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::class::Module::define_method(m, "x", f); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::class::Module::define_private_method(m, "x", f); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::class::Module::define_module_function(m, "x", f); //~ discarded_ruby_error runs_callers_ruby
    let _ = nupur::rb::class::Object::define_singleton_method(m, "x", f); //~ discarded_ruby_error runs_callers_ruby
}

fn fallible() -> Result<u32, Error> {
    Ok(1)
}

#[rustfmt::skip] // keeps each marker on the line reported
fn discards_ruby_errors() {
    let _ = fallible().ok(); //~ discarded_ruby_error
    let _ = fallible(); //~ discarded_ruby_error
    let _unread = fallible(); //~ discarded_ruby_error
    let _e = nupur::rb::error::type_error("x"); //~ discarded_ruby_error
    let _ = fallible().is_ok(); //~ discarded_ruby_error
    let _ = fallible().unwrap_or(0); //~ discarded_ruby_error
    if let Ok(_n) = fallible() {} //~ discarded_ruby_error
    if let Err(_) = fallible() {} //~ discarded_ruby_error
    let Ok(_n) = fallible() else { return }; //~ discarded_ruby_error
    match fallible() {
        Ok(_n) => {}
        Err(_) => {} //~ discarded_ruby_error
    }
    if let Err(e) = fallible() {
        drop(e); //~ discarded_ruby_error
    }
    core::mem::forget(fallible()); //~ discarded_ruby_error
}

fn passes_ruby_errors_on() -> Result<u32, Error> {
    let n = fallible()?;
    let _ = fallible().map(|_| ())?;
    if let Err(e) = fallible() {
        return Err(e);
    }
    Ok(n)
}

/// A guard held across a call that runs the caller's Ruby, in an extension.
#[rustfmt::skip] // keeps each marker on the line reported
fn guard_held(m: RModule, id: nupur::rb::Id, cell: &core::cell::RefCell<u32>) {
    let held = cell.borrow_mut();
    let _ = nupur::rb::call::call_method_id(m, id, &[]); //~ discarded_ruby_error runs_callers_ruby guard_across_ruby
    drop(held);
    let _ = nupur::rb::call::call_method_id(m, id, &[]); //~ discarded_ruby_error runs_callers_ruby
}

/// The extension's own guard, named in `dylint.toml`'s `guard_types`, held
/// across such a call: it holds its `Ref` as a field, where the lint sees
/// it only by the name.
#[rustfmt::skip] // keeps each marker on the line reported
fn named_guard_held(m: RModule, id: nupur::rb::Id, cell: &crate::document::DocCell) {
    let Ok(text) = cell.read() else { return };
    let _ = nupur::rb::call::call_method_id(m, id, &[]); //~ discarded_ruby_error runs_callers_ruby guard_across_ruby
    drop(text);
    let _ = nupur::rb::call::call_method_id(m, id, &[]); //~ discarded_ruby_error runs_callers_ruby
}

/// A guard held across the GVL's release: another thread of the Ractor may
/// call into the same object meanwhile and take the guard again.
#[rustfmt::skip] // keeps each marker on the line reported
fn guard_held_released(ruby: &Ruby, cell: &core::cell::RefCell<u32>) {
    let held = cell.borrow_mut();
    let _ = nupur::gvl::without_gvl(ruby, || [1u8].len()); //~ discarded_ruby_error guard_across_ruby
    drop(held);
    let _ = nupur::gvl::without_gvl(ruby, || [1u8].len()); //~ discarded_ruby_error
}

//! The node's files of a test that runs a press. One per thread, as the tests of a press run on
//! one.

use std::cell::RefCell;

use vam_storage::Drive9Layout;

thread_local! {
    static LAYOUT: RefCell<Option<Drive9Layout>> = const { RefCell::new(None) };
}

pub(crate) fn get() -> Option<Drive9Layout> {
    LAYOUT.with(|layout| layout.borrow().clone())
}

/// Puts `node` in place of the node's files until the next call.
pub(crate) fn set(node: Option<Drive9Layout>) {
    LAYOUT.with(|layout| *layout.borrow_mut() = node);
}

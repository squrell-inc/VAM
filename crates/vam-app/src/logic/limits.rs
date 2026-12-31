//! What one function of logic may use (full-apps FA-R286), and the allocator that holds the
//! engine to its memory.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use rquickjs::allocator::{Allocator, RustAllocator};

/// The memory of the engine.
pub const MEMORY_BYTES: usize = 32 * 1024 * 1024;
/// Once the memory is over, this much more lets the engine say so and unwind.
const SPARE_BYTES: usize = 1024 * 1024;
pub const STACK_BYTES: usize = 512 * 1024;
/// The time of one function, its SQL counted in.
pub const FUNCTION_TIME: Duration = Duration::from_secs(1);
/// The most rows that `app.all` gives (FA-R283).
pub const MAX_ROWS: usize = 10_000;
/// The most text that the rows of one call may be as JSON. What the engine makes of it takes
/// several times as much, inside its own memory.
pub const MAX_JSON_BYTES: usize = 8 * 1024 * 1024;
/// The most that reading logic may return as JSON, its list at the top already cut. VAM's values
/// of it lie outside the engine's memory and take over a hundred times as much; an answer holds
/// 256 KB anyway.
pub const MAX_RETURN_BYTES: usize = 512 * 1024;
/// The most lists and objects inside one another in what reading logic returns. The answer puts
/// more around them, and its reader takes 127 levels in all.
pub const MAX_RETURN_DEPTH: usize = 32;
/// The most values that one call takes beside its SQL, and the most bytes of all of them.
pub const MAX_PARAMS: usize = 1_000;
pub const MAX_PARAM_BYTES: usize = 4 * 1024 * 1024;

/// Rust's allocator, counted. The engine's own limit says nothing when it is met, and code can
/// catch the error that follows; this one notes it in `over`, which ends the function.
pub(super) struct Counted {
    used: usize,
    over: Rc<Cell<bool>>,
}

impl Counted {
    pub(super) fn new(over: Rc<Cell<bool>>) -> Self {
        Counted { used: 0, over }
    }

    /// Whether `more` bytes fit; notes it when they don't.
    fn fits(&mut self, more: usize) -> bool {
        let spare = if self.over.get() { SPARE_BYTES } else { 0 };
        let fits = self.used.saturating_add(more) <= MEMORY_BYTES + spare;
        if !fits {
            self.over.set(true);
        }
        fits
    }

    /// Counts what `ptr` holds. `ptr` is null or comes from [`RustAllocator`].
    fn count(&mut self, ptr: *mut u8) -> *mut u8 {
        if !ptr.is_null() {
            // SAFETY: a pointer that `RustAllocator` has just given.
            self.used += unsafe { RustAllocator::usable_size(ptr) };
        }
        ptr
    }
}

// SAFETY: every pointer is `RustAllocator`'s, which keeps the trait's promises. A null is given
// for what is over the limit, as the trait allows.
unsafe impl Allocator for Counted {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        if !self.fits(size) {
            return std::ptr::null_mut();
        }
        let ptr = RustAllocator.alloc(size);
        self.count(ptr)
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        match count.checked_mul(size) {
            Some(bytes) if self.fits(bytes) => {
                let ptr = RustAllocator.calloc(count, size);
                self.count(ptr)
            }
            _ => std::ptr::null_mut(),
        }
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8) {
        if ptr.is_null() {
            return;
        }
        self.used = self.used.saturating_sub(RustAllocator::usable_size(ptr));
        RustAllocator.dealloc(ptr);
    }

    unsafe fn realloc(&mut self, ptr: *mut u8, new_size: usize) -> *mut u8 {
        // `RustAllocator` takes neither of the two.
        if ptr.is_null() {
            return self.alloc(new_size);
        }
        if new_size == 0 {
            self.dealloc(ptr);
            return std::ptr::null_mut();
        }
        let old = RustAllocator::usable_size(ptr);
        if !self.fits(new_size.saturating_sub(old)) {
            return std::ptr::null_mut();
        }
        let new = RustAllocator.realloc(ptr, new_size);
        if !new.is_null() {
            self.used = self.used.saturating_sub(old);
        }
        self.count(new)
    }

    unsafe fn usable_size(ptr: *mut u8) -> usize {
        RustAllocator::usable_size(ptr)
    }
}

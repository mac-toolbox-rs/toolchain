//! The agent's state: statics that the driver's calls and the debugger stub share.

use core::cell::UnsafeCell;

/// A static that is read and written by value. The agent is never run by two callers at once:
/// a program's Control calls come one at a time from its main task (hostcon.c routes an MP
/// task's call through the main thread), and the debugger stub runs only while the program is
/// stopped, with the interrupts masked. No reference to the value is handed out, so a read
/// never sees a write half done.
#[repr(transparent)]
pub struct Global<T>(UnsafeCell<T>);

// SAFETY: see above: there is one caller at a time.
unsafe impl<T> Sync for Global<T> {}

impl<T: Copy> Global<T> {
    pub const fn new(value: T) -> Self {
        Global(UnsafeCell::new(value))
    }

    #[inline(always)]
    pub fn get(&self) -> T {
        // SAFETY: one caller at a time (above), and the value is copied out.
        unsafe { *self.0.get() }
    }

    #[inline(always)]
    pub fn set(&self, value: T) {
        // SAFETY: one caller at a time (above), and no reference to the value is out.
        unsafe { *self.0.get() = value }
    }
}

impl<T> Global<T> {
    /// The value itself, for a buffer.
    ///
    /// # Safety
    /// No other reference to it may be alive while this one is.
    #[cfg(target_arch = "m68k")]
    #[inline(always)]
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn borrow_mut(&self) -> &mut T {
        // SAFETY: the caller keeps it the only reference.
        unsafe { &mut *self.0.get() }
    }
}

//! The UI thread's input sequence. Plain state, no operating-system calls: Windows' window procedure
//! and macOS's event handling call in. How it fits: docs/development/kumo.md, "The native bridge".

use std::cell::Cell;

/// A mouse button, as the native bridge reads it and the drag owner compares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

/// One per UI thread. Every value it stamps is new, so two stamps never tie.
#[derive(Debug, Default)]
pub struct Input {
    last: Cell<u64>,
}

thread_local! {
    static INPUT: Input = Input::default();
}

/// This thread's [`Input`].
pub fn input<R>(f: impl FnOnce(&Input) -> R) -> R {
    INPUT.with(f)
}

impl Input {
    /// A new stamp for a native event handled directly on this UI thread.
    pub fn stamp(&self) -> u64 {
        let seq = self.last.get() + 1;
        self.last.set(seq);
        seq
    }
}

#[cfg(test)]
mod tests {
    use super::Input;

    #[test]
    fn stamps_never_repeat() {
        let input = Input::default();
        assert_eq!([(); 4].map(|()| input.stamp()), [1, 2, 3, 4]);
    }
}

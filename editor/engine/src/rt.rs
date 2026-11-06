//! Marks the code that runs on audio threads, so a test allocator can prove it never touches
//! the heap. With the `rt-check` feature, `enter`/`leave` keep a per-thread depth and
//! `in_audio_code()` reports it; a counting global allocator in the test binary (tests/rt_alloc.rs)
//! counts every allocation and free made while it is above zero. Without the feature they do
//! nothing and cost nothing.

#[cfg(feature = "rt-check")]
mod imp {
    use std::cell::Cell;
    thread_local! {
        static DEPTH: Cell<u32> = const { Cell::new(0) };
    }
    #[inline]
    pub fn enter() {
        DEPTH.with(|d| d.set(d.get() + 1));
    }
    #[inline]
    pub fn leave() {
        DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
    #[inline]
    pub fn in_audio_code() -> bool {
        DEPTH.try_with(|d| d.get() > 0).unwrap_or(false)
    }
}

#[cfg(not(feature = "rt-check"))]
mod imp {
    #[inline(always)]
    pub fn enter() {}
    #[inline(always)]
    pub fn leave() {}
    #[inline(always)]
    pub fn in_audio_code() -> bool {
        false
    }
}

pub use imp::{enter, in_audio_code, leave};

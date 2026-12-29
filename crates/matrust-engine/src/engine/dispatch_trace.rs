//! Dispatch trace: which branch of the builtin dispatch chain
//! (`Engine::profiler_builtin_call`) ended a call, as a stable label such as
//! `claims:IMAGE_DEBLUR`, `prehook:registration`, `fast:core_math` or
//! `family:econ`. tests/dispatch_dump.rs records it for every builtin name and
//! compares it with tests/fixtures/dispatch-dump.txt, so a rewrite of the chain
//! can prove "same name -> same branch".
//!
//! Off by default. Cost when off: one relaxed atomic load per builtin call
//! ([`enter`]); the label calls test a byte of the returned `Tracer`, and only
//! on the branches a call takes. No allocation and no thread-local access
//! unless some thread has called [`enable`].
//!
//! Labels: the first is the branch that ended dispatch (`label!err` when the
//! call returned an error from it); later ones, written `~label`, are branches
//! whose name pre-check matched but that let the chain fall through.

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Threads that have tracing on; the hot path reads only this.
static TRACING_THREADS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Bound on recorded outermost calls between two [`take`]s (a runaway loop
/// must not grow the log without limit).
const MAX_FRAMES: usize = 4096;
/// Bound on fall-through labels per call.
const MAX_PASSED: usize = 64;

#[derive(Default)]
struct State {
    depth: u32,
    frames: Vec<Frame>,
}

/// One outermost call of the dispatch chain on the tracing thread. Calls the
/// chain makes from inside a family (nested depth) are not recorded.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub name: String,
    /// The branch that ended dispatch; `None` when no labelled branch did.
    pub ended: Option<&'static str>,
    /// Branches whose name pre-check matched but that fell through, in order.
    pub passed: Vec<&'static str>,
    /// The chain returned an error.
    pub error: bool,
}

impl Frame {
    /// `ended[!err][,~passed...]`; `unlabelled` when no branch was labelled.
    pub fn labels(&self) -> String {
        let mut text = self.ended.unwrap_or("unlabelled").to_owned();
        if self.error {
            text.push_str("!err");
        }
        for label in &self.passed {
            text.push_str(",~");
            text.push_str(label);
        }
        text
    }
}

/// Start recording on this thread (clears what was recorded before).
#[doc(hidden)]
pub fn enable() {
    STATE.with_borrow_mut(|state| {
        if state.is_none() {
            TRACING_THREADS.fetch_add(1, Ordering::Relaxed);
        }
        *state = Some(State::default());
    });
}

/// Stop recording on this thread.
#[doc(hidden)]
pub fn disable() {
    STATE.with_borrow_mut(|state| {
        if state.take().is_some() {
            TRACING_THREADS.fetch_sub(1, Ordering::Relaxed);
        }
    });
}

/// The outermost calls recorded on this thread since the last `take`. Also
/// resets the nesting depth, so a call that unwound (panic) does not leave the
/// next one counted as nested.
#[doc(hidden)]
pub fn take() -> Vec<Frame> {
    STATE.with_borrow_mut(|state| {
        state.as_mut().map_or_else(Vec::new, |state| {
            state.depth = 0;
            std::mem::take(&mut state.frames)
        })
    })
}

const OFF: u8 = 0;
const NESTED: u8 = 1;
const TOP: u8 = 2;

/// Let expression optimizations fall back to recording the individual calls.
pub(super) fn enabled() -> bool {
    TRACING_THREADS.load(Ordering::Relaxed) != 0 && STATE.with_borrow(Option::is_some)
}

/// Handle of one dispatch-chain call; `Copy`, a single byte.
#[derive(Clone, Copy)]
pub(crate) struct Tracer(u8);

/// Entry of the dispatch chain: one relaxed atomic load when tracing is off.
#[inline(always)]
pub(crate) fn enter(name: &str) -> Tracer {
    if TRACING_THREADS.load(Ordering::Relaxed) == 0 {
        return Tracer(OFF);
    }
    enter_traced(name)
}

#[cold]
#[inline(never)]
fn enter_traced(name: &str) -> Tracer {
    STATE.with_borrow_mut(|state| {
        let Some(state) = state.as_mut() else {
            return Tracer(OFF);
        };
        state.depth += 1;
        if state.depth > 1 {
            return Tracer(NESTED);
        }
        if state.frames.len() >= MAX_FRAMES {
            return Tracer(NESTED);
        }
        state.frames.push(Frame {
            name: name.to_owned(),
            ..Frame::default()
        });
        Tracer(TOP)
    })
}

#[cold]
#[inline(never)]
fn record(label: &'static str, passed: bool) {
    STATE.with_borrow_mut(|state| {
        if let Some(frame) = state.as_mut().and_then(|s| s.frames.last_mut()) {
            if !passed {
                frame.ended = Some(label);
            } else if frame.passed.len() < MAX_PASSED {
                frame.passed.push(label);
            }
        }
    });
}

#[cold]
#[inline(never)]
fn leave_traced(top: bool, error: bool) {
    STATE.with_borrow_mut(|state| {
        if let Some(state) = state.as_mut() {
            state.depth = state.depth.saturating_sub(1);
            if top && let Some(frame) = state.frames.last_mut() {
                frame.error = error;
            }
        }
    });
}

impl Tracer {
    /// This branch ends dispatch (called before its work, so an error from the
    /// work is attributed to it). A later `hit` replaces an earlier one.
    #[inline(always)]
    pub(crate) fn hit(self, label: &'static str) {
        if self.0 == TOP {
            record(label, false);
        }
    }

    /// The branch's name pre-check matched but the chain falls through.
    #[inline(always)]
    pub(crate) fn pass(self, label: &'static str) {
        if self.0 == TOP {
            record(label, true);
        }
    }

    /// An error from `result` ends dispatch in this branch.
    #[inline(always)]
    pub(crate) fn on<T, E>(self, label: &'static str, result: Result<T, E>) -> Result<T, E> {
        if result.is_err() && self.0 == TOP {
            record(label, false);
        }
        result
    }

    /// `Some` or an error from `result` ends dispatch in this branch.
    #[inline(always)]
    pub(crate) fn opt<T, E>(
        self,
        label: &'static str,
        result: Result<Option<T>, E>,
    ) -> Result<Option<T>, E> {
        if !matches!(result, Ok(None)) && self.0 == TOP {
            record(label, false);
        }
        result
    }

    /// Exit of the dispatch chain.
    #[inline(always)]
    pub(crate) fn leave<T, E>(self, result: &Result<T, E>) {
        if self.0 != OFF {
            leave_traced(self.0 == TOP, result.is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_only_outermost_calls_on_the_enabled_thread() {
        assert!(take().is_empty());
        let off = enter("sin");
        off.hit("never");
        off.leave(&Ok::<(), ()>(()));
        enable();
        let outer = enter("foo");
        outer.pass("first");
        let inner = enter("bar");
        inner.hit("inner");
        inner.leave(&Err::<(), ()>(()));
        outer.hit("outer");
        outer.leave(&Err::<(), ()>(()));
        let frames = take();
        disable();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].name, "foo");
        assert_eq!(frames[0].labels(), "outer!err,~first");
        assert!(take().is_empty());
    }
}

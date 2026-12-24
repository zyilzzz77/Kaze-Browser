#![deny(unsafe_op_in_unsafe_fn)]
#![cfg_attr(
    not(test),
    deny(clippy::panic, clippy::unreachable, clippy::unwrap_used)
)]

//! Keeps controllers from being closed under WebView2's own feet. While a
//! completion of its runs, WebView2 still holds the entry of that request and
//! takes it out after the completion returns. Closing the view in between
//! frees the entry, and the whole browser dies on the way out.
use std::cell::Cell;
use std::marker::PhantomData;
use std::rc::Rc;
use std::time::Duration;

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Marks this thread as inside a WebView2 completion until dropped.
#[must_use]
pub(crate) struct CompletionScope(PhantomData<Rc<()>>);

impl CompletionScope {
    pub(crate) fn enter() -> Self {
        let _ = DEPTH.try_with(|depth| depth.set(depth.get().saturating_add(1)));
        Self(PhantomData)
    }
}

impl Drop for CompletionScope {
    fn drop(&mut self) {
        let _ = DEPTH.try_with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Whether a WebView2 completion is below on this thread's stack.
pub(crate) fn in_completion() -> bool {
    DEPTH.try_with(|depth| depth.get() > 0).unwrap_or(false)
}

/// Runs `task` in a later turn of this thread's message loop, once WebView2
/// has its stack back. False when it will never run.
pub(crate) fn next_turn(task: impl FnOnce() + 'static) -> bool {
    turn(Box::new(task))
}

fn turn(task: Box<dyn FnOnce()>) -> bool {
    let run = move || {
        // Building a view turns the loop as well, and that can be from inside
        // a completion: such a turn is not the one waited for.
        if in_completion() {
            turn(task);
        } else {
            task();
        }
    };
    let Some(timer) = super::schedule_browser_timeout(Duration::from_millis(1), run) else {
        return false;
    };
    // The one-shot timer owns the task until it fires. What is forgotten here
    // is only the guard that would cancel it, two numbers.
    std::mem::forget(timer);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_completion_is_told_apart_from_what_runs_after_it() {
        assert!(!in_completion());
        let outer = CompletionScope::enter();
        {
            let _inner = CompletionScope::enter();
            assert!(in_completion());
        }
        assert!(in_completion(), "a nested completion ends only itself");
        drop(outer);
        assert!(!in_completion());
    }

    /// One handler that forgets to mark itself is one that can still have its
    /// view closed under it.
    #[test]
    fn every_completion_handler_marks_itself() {
        fn sources(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.to_string_lossy().replace('\\', "/");
                if path.is_dir() {
                    sources(&path, found);
                } else if name.ends_with(".rs")
                    && !["qualification", "_control.rs", "probe", "test", "_bench.rs"]
                        .iter()
                        .any(|skip| name.contains(skip))
                {
                    found.push(path);
                }
            }
        }
        let mut files = Vec::new();
        sources(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let mut handlers = 0;
        for path in files {
            let source = std::fs::read_to_string(&path).unwrap();
            for start in [
                concat!("CompletedHandler::", "create("),
                concat!("CompletedHandler_", "Impl for "),
            ] {
                for body in source.split(start).skip(1) {
                    // Up to the handler's first statements.
                    let head: String = body.chars().take(700).collect();
                    let empty = head
                        .trim_start()
                        .strip_prefix("Box::new(")
                        .and_then(|closure| closure.split([';', '{']).next())
                        .is_some_and(|closure| closure.contains("Ok(())"));
                    if empty {
                        continue;
                    }
                    handlers += 1;
                    assert!(
                        head.contains("CompletionScope::enter()"),
                        "{} has a completion handler without a CompletionScope: {}",
                        path.display(),
                        head.lines().take(3).collect::<String>()
                    );
                }
            }
        }
        assert!(handlers >= 40, "only {handlers} handlers were found");
    }
}

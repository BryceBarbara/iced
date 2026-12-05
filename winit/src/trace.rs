//! A hook on the event loop's own steps, for comparing two hosts of
//! [`run_instance`](crate::run_instance) on the same input.
use crate::core;
use crate::core::window;

use std::sync::RwLock;

/// One step of the event loop.
#[derive(Debug)]
pub enum Trace<'a> {
    /// The loop received an event; `cause` names its kind.
    Wake {
        /// The kind of event: `init`, `resume`, `wait_cancelled`, `poll`,
        /// `window`, `redraw`, `user`, `about_to_wait`, `created`, `inject`, `exit`.
        cause: &'static str,
    },
    /// A raw window event entered the loop (a recording of the input).
    Window {
        /// The window it targets.
        id: window::Id,
        /// The event.
        event: &'a winit::event::WindowEvent,
    },
    /// An event joined the per-window queue.
    Input {
        /// The window it targets.
        id: window::Id,
        /// The event.
        event: &'a core::Event,
    },
    /// A window's batch of queued events reached its user interface.
    Batch {
        /// The window.
        id: window::Id,
        /// The number of events in the batch.
        events: usize,
    },
    /// `Program::update` ran over this many messages.
    Update {
        /// The number of messages.
        messages: usize,
    },
    /// `Program::view` ran for a window.
    View(window::Id),
    /// A window's user interface was laid out again.
    Relayout(window::Id),
    /// A window was drawn.
    Draw(window::Id),
    /// A window was presented.
    Present(window::Id),
}

static HOOK: RwLock<Option<fn(&Trace<'_>)>> = RwLock::new(None);

/// Installs the hook every [`Trace`] goes to. Process-wide.
pub fn set_hook(hook: Option<fn(&Trace<'_>)>) {
    *HOOK.write().unwrap_or_else(std::sync::PoisonError::into_inner) = hook;
}

pub(crate) fn emit(trace: Trace<'_>) {
    if let Some(hook) =
        *HOOK.read().unwrap_or_else(std::sync::PoisonError::into_inner)
    {
        hook(&trace);
    }
}

static SKIP_DRAW: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Skips `UserInterface::draw` on every redraw while set, for a host that
/// reads nothing drawn (a headless run asserting only on state). The
/// renderer then presents whatever it last recorded. Process-wide.
pub fn set_skip_draw(skip: bool) {
    SKIP_DRAW.store(skip, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn skip_draw() -> bool {
    SKIP_DRAW.load(std::sync::atomic::Ordering::Relaxed)
}

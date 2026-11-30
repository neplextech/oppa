//! Activity-aware coordination of the Android interface window.
//!
//! On Android the agent runtime is owned by the process, while the interface
//! belongs to an activity that the system may destroy and recreate at any
//! time, for example when the task is removed from Recents while the
//! foreground service keeps the process alive. Tauri, Tao and Wry key every
//! piece of native window and web view state by activity, and the system may
//! deliver the old activity's `onDestroy` *after* the new activity's
//! `onCreate` (a finishing activity that was still visible is destroyed only
//! when the next activity becomes idle). The mere existence of a Tauri window
//! therefore says nothing about whether the visible activity shows a web view.
//!
//! [`UiLifecycle`] is a pure state machine. Native activity events carry a
//! monotonically increasing *generation*, so duplicate, reordered and stale
//! events are recognized. Every activity generation gets its own window label
//! because Wry keys global IPC and asset handlers by label: a late destroy of
//! the previous activity must not remove the handlers of the new web view.
//! A window counts as restored only when its frontend reports that it is
//! ready; otherwise a bounded number of recovery attempts follow.
//!
//! The coordinator never touches the agent runtime, its gateway connection or
//! its job processor; it only decides which window operations to perform.

// Only Android drives the coordinator; tests exercise it on every host.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use std::time::Duration;

/// Label of the window created during application setup.
pub const INITIAL_WINDOW_LABEL: &str = "main";

/// How long a new window may take to report a ready frontend.
pub const READY_DEADLINE: Duration = Duration::from_secs(20);

/// Window creations attempted per activity generation, including the first.
pub const MAX_WINDOW_ATTEMPTS: u32 = 3;

/// Native activity generation, starting at 1 for the first activity of the
/// process. Larger generations are always newer.
pub type Generation = u64;

/// Input to [`UiLifecycle::handle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEvent {
    /// A new activity instance was created.
    ActivityCreated {
        /// Generation of the new activity.
        generation: Generation,
        /// The activity replaces one destroyed for a configuration change,
        /// and Wry reattaches the existing web view to it.
        restored_web_view: bool,
    },
    /// An activity instance was destroyed.
    ActivityDestroyed {
        /// Generation of the destroyed activity.
        generation: Generation,
        /// The activity is being recreated for a configuration change.
        changing_configurations: bool,
    },
    /// A requested window was built.
    WindowCreated {
        /// Generation the window was created for.
        generation: Generation,
        /// Label of the new window.
        label: String,
    },
    /// Building a requested window failed.
    WindowFailed {
        /// Generation the window was requested for.
        generation: Generation,
        /// Label of the window that could not be built.
        label: String,
    },
    /// A frontend loaded and reached the agent through IPC.
    InterfaceReady {
        /// Label of the reporting window.
        label: String,
    },
    /// A window's web view started or finished loading its page.
    PageLoad {
        /// Label of the loading window.
        label: String,
        /// `false` when loading started, `true` when it finished.
        finished: bool,
    },
    /// A readiness deadline scheduled through [`UiAction::AwaitReady`] passed.
    ReadyDeadline {
        /// Generation the deadline was scheduled for.
        generation: Generation,
        /// Window the deadline was scheduled for.
        label: String,
    },
}

/// Operation the host must perform for [`UiLifecycle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    /// Build a full-screen interface window with this label. Report the
    /// result as [`UiEvent::WindowCreated`] or [`UiEvent::WindowFailed`].
    CreateWindow {
        /// Generation the window is for.
        generation: Generation,
        /// Unique window label.
        label: String,
    },
    /// Destroy a window whose frontend never became ready.
    DestroyWindow {
        /// Window to destroy.
        label: String,
    },
    /// Report [`UiEvent::ReadyDeadline`] after [`READY_DEADLINE`].
    AwaitReady {
        /// Generation being verified.
        generation: Generation,
        /// Window being verified.
        label: String,
    },
    /// Write a concise lifecycle diagnostic.
    Log(UiLog),
}

/// Lifecycle diagnostic emitted by [`UiLifecycle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiLog {
    /// A new activity needs an interface window.
    Restoring {
        /// Generation of the new activity.
        generation: Generation,
        /// Attempt number, starting at 1.
        attempt: u32,
    },
    /// The frontend of the current activity is ready.
    Ready {
        /// Generation of the activity.
        generation: Generation,
        /// Attempts it took.
        attempt: u32,
        /// The window was created for a recreated activity.
        recreated: bool,
    },
    /// An event for an older activity was ignored.
    Stale {
        /// Generation the event referred to.
        generation: Generation,
        /// Current activity generation.
        current: Generation,
    },
    /// The interface could not be restored within the attempt budget.
    GaveUp {
        /// Generation of the activity.
        generation: Generation,
    },
    /// The web view of a window that is not ready yet changed load state.
    PageLoad {
        /// Generation of the activity.
        generation: Generation,
        /// `false` when loading started, `true` when it finished.
        finished: bool,
    },
    /// No activity remains; the agent continues without an interface.
    Detached {
        /// Generation of the last activity.
        generation: Generation,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    /// A window was requested and its build result is pending.
    Creating { label: String },
    /// The window exists; its frontend has not reported ready yet.
    Loading { label: String },
    /// The frontend reported ready.
    Ready { label: String },
    /// Recovery was exhausted.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Activity {
    generation: Generation,
    phase: Phase,
    attempts: u32,
    recreated: bool,
}

/// Tracks the live activity and the readiness of its interface window.
#[derive(Debug, Default)]
pub struct UiLifecycle {
    /// Newest generation ever reported.
    newest: Generation,
    /// The newest live activity, if any.
    current: Option<Activity>,
    /// The setup window has not been assigned to an activity yet.
    initial_window_unclaimed: bool,
    /// Window labels whose frontend reported ready before they were bound.
    early_ready: Vec<String>,
}

impl UiLifecycle {
    /// Creates a coordinator whose first activity reuses the setup window.
    pub fn new() -> Self {
        Self {
            initial_window_unclaimed: true,
            ..Self::default()
        }
    }

    /// The newest live activity generation.
    pub fn current_generation(&self) -> Option<Generation> {
        self.current.as_ref().map(|activity| activity.generation)
    }

    /// Whether the current activity shows a ready frontend.
    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        matches!(
            self.current.as_ref().map(|activity| &activity.phase),
            Some(Phase::Ready { .. })
        )
    }

    /// Applies one event and returns the operations to perform, in order.
    pub fn handle(&mut self, event: UiEvent) -> Vec<UiAction> {
        match event {
            UiEvent::ActivityCreated {
                generation,
                restored_web_view,
            } => self.activity_created(generation, restored_web_view),
            UiEvent::ActivityDestroyed {
                generation,
                changing_configurations,
            } => self.activity_destroyed(generation, changing_configurations),
            UiEvent::WindowCreated { generation, label } => self.window_created(generation, &label),
            UiEvent::WindowFailed { generation, label } => self.window_failed(generation, &label),
            UiEvent::InterfaceReady { label } => self.interface_ready(label),
            UiEvent::PageLoad { label, finished } => self.page_load(&label, finished),
            UiEvent::ReadyDeadline { generation, label } => self.ready_deadline(generation, &label),
        }
    }

    fn activity_created(&mut self, generation: Generation, restored: bool) -> Vec<UiAction> {
        if generation <= self.newest {
            // Duplicate delivery, or a replay of an activity already known.
            return Vec::new();
        }
        self.newest = generation;
        let previous = self.current.take();

        // A configuration change keeps the window and its web view; Wry
        // attaches it to the replacement activity and reloads the page.
        if restored {
            if let Some(label) = previous.as_ref().and_then(Activity::window_label) {
                return self.bind_existing(generation, label, false);
            }
        }
        // The first activity shows the window created during setup.
        if previous.is_none() && self.initial_window_unclaimed {
            self.initial_window_unclaimed = false;
            return self.bind_existing(generation, INITIAL_WINDOW_LABEL.to_owned(), false);
        }
        self.initial_window_unclaimed = false;
        self.current = Some(Activity {
            generation,
            phase: Phase::Failed,
            attempts: 0,
            recreated: true,
        });
        self.request_window()
    }

    /// Binds an already existing window to a new activity and verifies it.
    fn bind_existing(
        &mut self,
        generation: Generation,
        label: String,
        recreated: bool,
    ) -> Vec<UiAction> {
        let ready = self.take_early_ready(&label);
        let phase = if ready {
            Phase::Ready {
                label: label.clone(),
            }
        } else {
            Phase::Loading {
                label: label.clone(),
            }
        };
        self.current = Some(Activity {
            generation,
            phase,
            attempts: 1,
            recreated,
        });
        if ready {
            return vec![UiAction::Log(UiLog::Ready {
                generation,
                attempt: 1,
                recreated,
            })];
        }
        vec![UiAction::AwaitReady { generation, label }]
    }

    fn activity_destroyed(&mut self, generation: Generation, changing: bool) -> Vec<UiAction> {
        let Some(current) = self.current.as_ref() else {
            return Vec::new();
        };
        if generation != current.generation {
            // The late destroy of a replaced activity. Its window is removed
            // by Tauri; the current activity is unaffected.
            return vec![UiAction::Log(UiLog::Stale {
                generation,
                current: current.generation,
            })];
        }
        if changing {
            // The replacement reports `restored_web_view` and keeps the window.
            return Vec::new();
        }
        self.current = None;
        vec![UiAction::Log(UiLog::Detached { generation })]
    }

    fn window_created(&mut self, generation: Generation, label: &str) -> Vec<UiAction> {
        let ready = self.take_early_ready(label);
        let Some(current) = self.current_for(generation) else {
            // The activity disappeared while its window was being built.
            return Vec::new();
        };
        if !matches!(&current.phase, Phase::Creating { label: pending } if pending == label) {
            return Vec::new();
        }
        if ready {
            current.phase = Phase::Ready {
                label: label.to_owned(),
            };
            return vec![UiAction::Log(UiLog::Ready {
                generation,
                attempt: current.attempts,
                recreated: current.recreated,
            })];
        }
        current.phase = Phase::Loading {
            label: label.to_owned(),
        };
        vec![UiAction::AwaitReady {
            generation,
            label: label.to_owned(),
        }]
    }

    fn window_failed(&mut self, generation: Generation, label: &str) -> Vec<UiAction> {
        let Some(current) = self.current_for(generation) else {
            return Vec::new();
        };
        if !matches!(&current.phase, Phase::Creating { label: pending } if pending == label) {
            return Vec::new();
        }
        self.request_window()
    }

    fn interface_ready(&mut self, label: String) -> Vec<UiAction> {
        let Some(current) = self.current.as_mut() else {
            self.remember_early_ready(label);
            return Vec::new();
        };
        match &current.phase {
            Phase::Loading { label: loading } if *loading == label => {
                current.phase = Phase::Ready { label };
                vec![UiAction::Log(UiLog::Ready {
                    generation: current.generation,
                    attempt: current.attempts,
                    recreated: current.recreated,
                })]
            }
            // The frontend can answer before the build call returns.
            Phase::Creating { label: creating } if *creating == label => {
                self.remember_early_ready(label);
                Vec::new()
            }
            // Reloads of a ready window, or reports from replaced windows.
            _ => Vec::new(),
        }
    }

    /// Diagnostics only: tells "the page never loaded" apart from "the page
    /// loaded but its frontend never reported ready" while restoring.
    fn page_load(&self, label: &str, finished: bool) -> Vec<UiAction> {
        let Some(current) = self.current.as_ref() else {
            return Vec::new();
        };
        match &current.phase {
            Phase::Creating { label: pending } | Phase::Loading { label: pending }
                if pending == label =>
            {
                vec![UiAction::Log(UiLog::PageLoad {
                    generation: current.generation,
                    finished,
                })]
            }
            _ => Vec::new(),
        }
    }

    fn ready_deadline(&mut self, generation: Generation, label: &str) -> Vec<UiAction> {
        let Some(current) = self.current_for(generation) else {
            return Vec::new();
        };
        if !matches!(&current.phase, Phase::Loading { label: loading } if loading == label) {
            return Vec::new();
        }
        let mut actions = vec![UiAction::DestroyWindow {
            label: label.to_owned(),
        }];
        actions.extend(self.request_window());
        actions
    }

    /// Requests the next window attempt for the current activity, or gives up.
    fn request_window(&mut self) -> Vec<UiAction> {
        let Some(current) = self.current.as_mut() else {
            return Vec::new();
        };
        let generation = current.generation;
        if current.attempts >= MAX_WINDOW_ATTEMPTS {
            current.phase = Phase::Failed;
            return vec![UiAction::Log(UiLog::GaveUp { generation })];
        }
        current.attempts += 1;
        current.recreated = true;
        let label = window_label(generation, current.attempts);
        current.phase = Phase::Creating {
            label: label.clone(),
        };
        vec![
            UiAction::Log(UiLog::Restoring {
                generation,
                attempt: current.attempts,
            }),
            UiAction::CreateWindow { generation, label },
        ]
    }

    fn current_for(&mut self, generation: Generation) -> Option<&mut Activity> {
        self.current
            .as_mut()
            .filter(|activity| activity.generation == generation)
    }

    fn remember_early_ready(&mut self, label: String) {
        if !self.early_ready.contains(&label) {
            // Bounded: only labels of windows still being bound are kept.
            if self.early_ready.len() >= 4 {
                self.early_ready.remove(0);
            }
            self.early_ready.push(label);
        }
    }

    fn take_early_ready(&mut self, label: &str) -> bool {
        let before = self.early_ready.len();
        self.early_ready.retain(|ready| ready != label);
        self.early_ready.len() != before
    }
}

impl Activity {
    fn window_label(&self) -> Option<String> {
        match &self.phase {
            Phase::Creating { label } | Phase::Loading { label } | Phase::Ready { label } => {
                Some(label.clone())
            }
            Phase::Failed => None,
        }
    }
}

/// Unique window label for an activity generation and attempt.
///
/// Labels are never reused within a process, so a late native destroy of a
/// replaced web view cannot remove handlers registered for a newer one.
pub fn window_label(generation: Generation, attempt: u32) -> String {
    format!("{INITIAL_WINDOW_LABEL}-{generation}-{attempt}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn created(generation: Generation) -> UiEvent {
        UiEvent::ActivityCreated {
            generation,
            restored_web_view: false,
        }
    }

    fn destroyed(generation: Generation) -> UiEvent {
        UiEvent::ActivityDestroyed {
            generation,
            changing_configurations: false,
        }
    }

    fn ready(label: &str) -> UiEvent {
        UiEvent::InterfaceReady {
            label: label.to_owned(),
        }
    }

    fn window_created(generation: Generation, label: &str) -> UiEvent {
        UiEvent::WindowCreated {
            generation,
            label: label.to_owned(),
        }
    }

    fn assert_empty<T: std::fmt::Debug + PartialEq>(items: &[T]) {
        assert_eq!(items, &[] as &[T]);
    }

    fn creates(actions: &[UiAction]) -> Vec<String> {
        actions
            .iter()
            .filter_map(|action| match action {
                UiAction::CreateWindow { label, .. } => Some(label.clone()),
                _ => None,
            })
            .collect()
    }

    /// Cold start followed by a ready setup window.
    fn started() -> UiLifecycle {
        let mut ui = UiLifecycle::new();
        let actions = ui.handle(created(1));
        assert_eq!(
            actions,
            vec![UiAction::AwaitReady {
                generation: 1,
                label: INITIAL_WINDOW_LABEL.to_owned()
            }]
        );
        ui.handle(ready(INITIAL_WINDOW_LABEL));
        assert!(ui.is_ready());
        ui
    }

    #[test]
    fn first_activity_reuses_setup_window() {
        let ui = started();
        assert_eq!(ui.current_generation(), Some(1));
    }

    #[test]
    fn setup_window_ready_before_activity_event_is_not_lost() {
        let mut ui = UiLifecycle::new();
        assert_empty(&ui.handle(ready(INITIAL_WINDOW_LABEL)));
        let actions = ui.handle(created(1));
        assert!(ui.is_ready());
        assert_empty(&creates(&actions));
    }

    #[test]
    fn recreation_after_destroy_creates_a_new_labelled_window() {
        let mut ui = started();
        assert_eq!(
            ui.handle(destroyed(1)),
            vec![UiAction::Log(UiLog::Detached { generation: 1 })]
        );
        assert_eq!(ui.current_generation(), None);
        let actions = ui.handle(created(2));
        assert_eq!(creates(&actions), vec![window_label(2, 1)]);
        let actions = ui.handle(window_created(2, &window_label(2, 1)));
        assert_eq!(
            actions,
            vec![UiAction::AwaitReady {
                generation: 2,
                label: window_label(2, 1)
            }]
        );
        ui.handle(ready(&window_label(2, 1)));
        assert!(ui.is_ready());
    }

    /// The reported device failure: the replaced activity is destroyed only
    /// after its successor was created and its window requested.
    #[test]
    fn late_destroy_of_replaced_activity_does_not_detach_new_one() {
        let mut ui = started();
        let actions = ui.handle(created(2));
        assert_eq!(creates(&actions), vec![window_label(2, 1)]);
        assert_eq!(
            ui.handle(destroyed(1)),
            vec![UiAction::Log(UiLog::Stale {
                generation: 1,
                current: 2
            })]
        );
        assert_eq!(ui.current_generation(), Some(2));
        ui.handle(window_created(2, &window_label(2, 1)));
        ui.handle(ready(&window_label(2, 1)));
        assert!(ui.is_ready());
    }

    #[test]
    fn duplicate_and_reordered_creation_events_are_ignored() {
        let mut ui = started();
        ui.handle(created(3));
        assert_empty(&ui.handle(created(3)));
        assert_empty(&ui.handle(created(2)));
        assert_empty(&ui.handle(created(1)));
        assert_eq!(ui.current_generation(), Some(3));
    }

    #[test]
    fn duplicate_destroy_is_harmless() {
        let mut ui = started();
        ui.handle(destroyed(1));
        assert_empty(&ui.handle(destroyed(1)));
        assert_eq!(ui.current_generation(), None);
    }

    #[test]
    fn rapid_recreation_targets_only_newest_activity() {
        let mut ui = started();
        let first = ui.handle(created(2));
        let second = ui.handle(created(3));
        assert_eq!(creates(&first), vec![window_label(2, 1)]);
        assert_eq!(creates(&second), vec![window_label(3, 1)]);
        // Results for the superseded generation are discarded.
        assert_empty(&ui.handle(window_created(2, &window_label(2, 1))));
        assert_empty(&ui.handle(ready(&window_label(2, 1))));
        assert!(!ui.is_ready());
        ui.handle(window_created(3, &window_label(3, 1)));
        ui.handle(ready(&window_label(3, 1)));
        assert!(ui.is_ready());
        assert_eq!(
            ui.handle(destroyed(2)),
            vec![UiAction::Log(UiLog::Stale {
                generation: 2,
                current: 3
            })]
        );
        assert_eq!(ui.current_generation(), Some(3));
    }

    #[test]
    fn frontend_ready_before_build_returns_is_kept() {
        let mut ui = started();
        ui.handle(created(2));
        assert_empty(&ui.handle(ready(&window_label(2, 1))));
        let actions = ui.handle(window_created(2, &window_label(2, 1)));
        assert!(ui.is_ready());
        assert!(matches!(
            actions.as_slice(),
            [UiAction::Log(UiLog::Ready { .. })]
        ));
    }

    #[test]
    fn failed_build_retries_with_new_label_then_gives_up() {
        let mut ui = started();
        ui.handle(created(2));
        for attempt in 1..MAX_WINDOW_ATTEMPTS {
            let actions = ui.handle(UiEvent::WindowFailed {
                generation: 2,
                label: window_label(2, attempt),
            });
            assert_eq!(creates(&actions), vec![window_label(2, attempt + 1)]);
        }
        let actions = ui.handle(UiEvent::WindowFailed {
            generation: 2,
            label: window_label(2, MAX_WINDOW_ATTEMPTS),
        });
        assert_eq!(
            actions,
            vec![UiAction::Log(UiLog::GaveUp { generation: 2 })]
        );
        // A later recreation starts with a fresh budget.
        ui.handle(destroyed(2));
        assert_eq!(creates(&ui.handle(created(3))), vec![window_label(3, 1)]);
    }

    #[test]
    fn missed_ready_deadline_replaces_the_window() {
        let mut ui = started();
        ui.handle(created(2));
        ui.handle(window_created(2, &window_label(2, 1)));
        let actions = ui.handle(UiEvent::ReadyDeadline {
            generation: 2,
            label: window_label(2, 1),
        });
        assert_eq!(
            actions.first(),
            Some(&UiAction::DestroyWindow {
                label: window_label(2, 1)
            })
        );
        assert_eq!(creates(&actions), vec![window_label(2, 2)]);
    }

    #[test]
    fn deadline_after_ready_or_for_old_generation_is_ignored() {
        let mut ui = started();
        assert_empty(&ui.handle(UiEvent::ReadyDeadline {
            generation: 1,
            label: INITIAL_WINDOW_LABEL.to_owned(),
        }));
        ui.handle(created(2));
        ui.handle(window_created(2, &window_label(2, 1)));
        ui.handle(created(3));
        assert_empty(&ui.handle(UiEvent::ReadyDeadline {
            generation: 2,
            label: window_label(2, 1),
        }));
    }

    #[test]
    fn missed_setup_window_deadline_recovers() {
        let mut ui = UiLifecycle::new();
        ui.handle(created(1));
        let actions = ui.handle(UiEvent::ReadyDeadline {
            generation: 1,
            label: INITIAL_WINDOW_LABEL.to_owned(),
        });
        assert_eq!(creates(&actions), vec![window_label(1, 2)]);
    }

    #[test]
    fn page_load_is_reported_only_while_restoring_current_window() {
        let mut ui = started();
        let load = |label: &str| UiEvent::PageLoad {
            label: label.to_owned(),
            finished: true,
        };
        assert_empty(&ui.handle(load(INITIAL_WINDOW_LABEL)));
        ui.handle(created(2));
        ui.handle(window_created(2, &window_label(2, 1)));
        assert_empty(&ui.handle(load(INITIAL_WINDOW_LABEL)));
        assert_eq!(
            ui.handle(load(&window_label(2, 1))),
            vec![UiAction::Log(UiLog::PageLoad {
                generation: 2,
                finished: true
            })]
        );
        ui.handle(ready(&window_label(2, 1)));
        assert_empty(&ui.handle(load(&window_label(2, 1))));
    }

    #[test]
    fn configuration_change_keeps_existing_window() {
        let mut ui = started();
        assert_empty(&ui.handle(UiEvent::ActivityDestroyed {
            generation: 1,
            changing_configurations: true,
        }));
        let actions = ui.handle(UiEvent::ActivityCreated {
            generation: 2,
            restored_web_view: true,
        });
        assert_empty(&creates(&actions));
        assert_eq!(
            actions,
            vec![UiAction::AwaitReady {
                generation: 2,
                label: INITIAL_WINDOW_LABEL.to_owned()
            }]
        );
        ui.handle(ready(INITIAL_WINDOW_LABEL));
        assert!(ui.is_ready());
    }

    #[test]
    fn destroy_while_window_is_building_discards_result() {
        let mut ui = started();
        ui.handle(created(2));
        ui.handle(destroyed(2));
        assert_empty(&ui.handle(window_created(2, &window_label(2, 1))));
        assert_eq!(ui.current_generation(), None);
    }

    #[test]
    fn twenty_recreations_never_reuse_a_label() {
        let mut ui = started();
        let mut labels = vec![INITIAL_WINDOW_LABEL.to_owned()];
        for generation in 2..=22 {
            let actions = ui.handle(created(generation));
            let label = creates(&actions).pop().expect("window");
            // Alternate between clean and late destroy ordering.
            if generation % 2 == 0 {
                ui.handle(destroyed(generation - 1));
            }
            ui.handle(window_created(generation, &label));
            ui.handle(ready(&label));
            assert!(ui.is_ready());
            assert!(!labels.contains(&label));
            labels.push(label);
        }
    }
}

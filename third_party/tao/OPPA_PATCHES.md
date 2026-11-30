# Tao 0.35.3 with OPPA's Android event-loop patch

This directory is the unmodified `tao` 0.35.3 crate from crates.io with
one change to `src/platform_impl/android/mod.rs`. The workspace uses it
through `[patch.crates-io]` in the root `Cargo.toml`. Every other file,
including the license files, is the published crate.

**Lost user-event wake-ups.** Each pass of the Android event loop handled
a single poll result: either one lifecycle event from the NDK pipe, or,
for an `ALooper_wake`, the queue of user events. A wake that coincided
with a pipe event, which `ALooper_pollAll` reports instead, was absorbed,
and queued user events then waited for an unrelated wake-up. Tauri
creates a window's web view through such a user event. When OPPA
recreated its interface for a new activity, for example one opened from
the persistent notification while the shade collapsed, the web view could
stay uncreated, leaving a blank screen for tens of seconds.

The patch drains the user-event queue after every poll result, as the
`ALooper_pollOnce` contract requires and as upstream tao already does on
its `dev` branch (0.38). Search for `OPPA patch` to find it. Remove this
directory and the `[patch]` entry when the pinned Tauri release depends on
a tao version that includes the fix.

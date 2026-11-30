# Wry 0.55.1 with OPPA's Android lifecycle patches

This directory is the unmodified `wry` 0.55.1 crate from crates.io with
three small changes to `src/android/main_pipe.rs` and one to the Kotlin
template `src/android/kotlin/RustWebViewClient.kt`. The workspace uses it
through `[patch.crates-io]` in the root `Cargo.toml`. Every other file,
including the license files, is the published crate.

OPPA's foreground service keeps the process alive while Android destroys
and recreates the activity. Android may destroy the replaced activity only
after its successor was created. These Wry defects then break the
interface or stop the app:

1. **Main-thread self-deadlock.** The main-pipe channel was
   `bounded(8)`. The Android main thread is its only consumer, but
   `onWebviewDestroy` sends on it from that same thread. If web view work
   such as event evaluation and IPC responses fills the queue while the
   main thread is busy creating the new web view, the old activity's
   destroy blocks the main thread forever (an ANR). The channel is now
   unbounded.
2. **Panic on a removed activity.** `get_webview` unwrapped the activity
   lookup. An evaluation addressed to a web view whose activity was
   already removed panicked on the main thread and killed the process,
   including the background agent. It now returns `None`, as upstream
   `dev` does.
3. **Panic when a web view is created for a destroyed activity.** The
   `CreateWebView` handler unwrapped the same lookup. It now skips the
   update.

4. **IPC rejected as `about:blank`.** Android IPC reports the page URL
   that `RustWebViewClient` last recorded in `onPageStarted`. That
   callback is posted to the main thread, while page scripts call IPC
   from the JavaScript bridge thread. When the main thread is busy, as
   during activity recreation, the first IPC messages of the new page
   carried `about:blank` and Tauri's capability check rejected them, so
   the interface showed "Agent failed to start". The URL is now recorded
   when the main-frame request is intercepted, before its document is
   served.

Search for `OPPA patch` in `src/android` to see each change. Upstream
`dev` already contains fix 2; fixes 1, 3 and 4 are not upstream at the
time of writing. Remove this directory and the `[patch]` entry when
the pinned Tauri release depends on a Wry version that includes them.

# Releasing

This repository ships two independently versioned products:

| Product                        | Version source                                                                  | Published by                            | Result                                                                                                                |
| ------------------------------ | ------------------------------------------------------------------------------- | --------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| OPPA app (desktop and Android) | `apps/oppa/package.json` and `apps/oppa/src-tauri/tauri.conf.json` (must match) | `.github/workflows/release-desktop.yml` | GitHub release `oppa-v<version>` with installers, the signed Android APK, `latest-android.json`, and `SHA256SUMS.txt` |
| OpenPrinter libraries          | `packages/protocol`, `packages/server`, `packages/sdk` `package.json`           | `.github/workflows/publish-npm.yml`     | npm `@openprinter/protocol`, `@openprinter/server`, `openprinter`                                                     |

iOS is not distributed yet; no workflow publishes it.

## How a release is triggered

Releases are cut by pushing to the `release` branch, which always
fast-forwards to a release commit on `main`. Both workflows run on
pushes to `release`, filtered by the paths that changed in the push:

- `release-desktop.yml` runs when `apps/oppa/**`, `crates/**`,
  `products/**`, `Cargo.toml`, `Cargo.lock`, or its own scripts
  changed. Its preflight refuses a version whose GitHub release is
  already published, so an app version must be bumped for every app
  release.
- `publish-npm.yml` runs when `packages/**`, `protocol/**`, the root
  `package.json`, `pnpm-lock.yaml`, or `pnpm-workspace.yaml` changed.
  It publishes each package only when its version is not on npm yet,
  and skips the rest.

Both workflows can also be started manually (`workflow_dispatch`) on
the `release` branch.

The update server at `updates.neplex.com.np` serves the published
GitHub release artifacts; no separate step is needed for in-app
updates.

## Before any release

1. Make sure `main` contains everything to release and that the latest
   `main` commit passed **Cargo checks**, **npm package checks**, and
   **Validation**:

   ```bash
   gh run list --branch main --limit 5
   ```

2. Run the local checks from `AGENTS.md` if anything changed since CI:

   ```bash
   pnpm format:check && pnpm lint && pnpm typecheck && pnpm test
   cargo fmt --all --check
   cargo clippy --workspace --all-targets --all-features -- -D warnings
   cargo test --workspace
   ```

3. Draft the changelog entry from the commits since the last release:

   ```bash
   pnpm changelog:unreleased
   ```

   Edit it into user-facing language and add it at the top of
   `CHANGELOG.md`, under the header line. Use the existing headings
   (`Features`, `Bug Fixes`, `Documentation`, `Testing`). Run
   `pnpm format:check` afterwards; the changelog is formatted.

Version numbers follow semantic versioning: patch for fixes, minor for
features or compatible protocol additions, major for breaking changes.
Protocol changes also follow the steps in `AGENTS.md`.

## Release the app only

1. Bump the version in both manifests to the same stable version:
   - `apps/oppa/package.json` → `"version"`
   - `apps/oppa/src-tauri/tauri.conf.json` → `"version"`
2. Add a `## oppa-v<version> — <YYYY-MM-DD>` changelog entry.
3. Commit and push to `main`:

   ```bash
   git commit -am "chore(release): release OPPA <version>"
   git push origin main
   ```

4. Wait for the `main` checks on the release commit, then fast-forward
   `release`:

   ```bash
   git push origin main:release
   ```

5. Follow **Release OPPA** in GitHub Actions. It builds macOS, Linux,
   and Windows (ARM and x64) into a draft release, adds the signed
   Android APK and update manifest, uploads `SHA256SUMS.txt`, and then
   publishes the release as the latest stable release.

If the app's preflight fails with "already published", the manifests
were not bumped. A failed build leaves a draft; fix the cause on
`main`, then push to `release` again or rerun the workflow. The
preflight accepts an existing unpublished draft for the same version.

## Release the libraries only

1. Bump the version of every package that changed:
   - `packages/protocol/package.json` (`@openprinter/protocol`)
   - `packages/server/package.json` (`@openprinter/server`)
   - `packages/sdk/package.json` (`openprinter`)

   Keep dependent packages consistent; a server or SDK release that
   needs new protocol types requires a protocol release too.

2. Add a changelog entry naming each package and version, for example
   `## @openprinter/protocol 0.4.2, @openprinter/server 0.4.2 — <date>`.
3. Commit, push to `main`, wait for checks, then fast-forward
   `release`:

   ```bash
   git commit -am "chore(release): release OpenPrinter <versions>"
   git push origin main
   git push origin main:release
   ```

4. Follow **Publish npm packages**. Unchanged versions are skipped.

If `main` also holds unreleased app changes, the push to `release`
starts **Release OPPA** too. Its preflight fails on the already
published app version, which is expected and publishes nothing. To
avoid the noise, release the app as well (see below) or release the
libraries before merging app changes.

## Release the app and libraries together

1. Bump the app manifests and every changed package as described
   above.
2. Add one changelog entry covering both, for example
   `## oppa-v0.4.2, @openprinter/protocol 0.4.1, @openprinter/server 0.4.1 — <date>`.
3. Commit one release commit, push to `main`, wait for checks, then
   fast-forward `release`:

   ```bash
   git commit -am "chore(release): release OPPA <version> and OpenPrinter <versions>"
   git push origin main
   git push origin main:release
   ```

4. Both workflows run in parallel. Follow **Release OPPA** and
   **Publish npm packages** to completion.

## After a release

- Confirm the GitHub release is published (not draft) and lists the
  desktop installers, the Android APK, `latest-android.json`, and
  `SHA256SUMS.txt`.
- Confirm new package versions on npm:
  `npm view @openprinter/protocol version`.
- Do not move or reuse a published tag or npm version. Fix problems
  with a new patch release.

# Testing

Choose checks for the behavior being changed. The stable desktop interface has a small automated safety net; actual visual review covers layout, themes, window sizes and usability. Record observed results. CI does not claim visual acceptance or require a device acceptance JSON.

## Automated checks

Run the commands below locally as needed. For the Windows/macOS source checks and focused browser smoke checks in CI, use **Actions → Build and verify Fairway XMP → Run workflow**. Application verification and cache warming run only when explicitly requested; pushes and pull requests do not start them. Release candidates retain runtime, database, installer and updater acceptance checks.

```sh
npm run build
npm run test:unit
python3 -m unittest discover -s tests -v
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo test --manifest-path src-tauri/Cargo.toml --no-default-features --features cli,terminal --locked
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --locked -- -D warnings
```

Use `python` on Windows. Desktop/all-feature tests additionally need the platform's Tauri prerequisites. Network-listener, process-ownership and PostgreSQL checks need normal local socket/process access; sandbox permission failures are not evidence of an application defect.

The core regressions include stalled commands and blocked stdin, process-tree cancellation, failed port saves before and after configuration generation, export destination collisions, and cancellation during protective backups. The supervisor test verifies that desktop backup cancellation bypasses its reserved operation connection, preserves MySQL and allows retry.

For documentation website changes, run `npm run site:check`. With `npm run site:dev` serving the preview, run `npm run site:test:navigation` and `npm run site:test:theme` for browser navigation, accessibility and theme behavior. See the [website source guide](../website/README.md) for setup and screenshot capture. These checks use `website/dist/`, independently of the desktop frontend.

After staging the runtime, use a fresh isolated directory:

```sh
python3 scripts/prepare_runtime.py --verify-only
cargo run --manifest-path src-tauri/Cargo.toml --example smoke --no-default-features --locked -- /path/to/fresh-smoke
python3 scripts/check_postgres_clients.py
cargo run --manifest-path src-tauri/Cargo.toml --example php_extension_smoke --no-default-features --locked -- /path/to/fresh-extension-smoke
cargo run --manifest-path src-tauri/Cargo.toml --example php_settings_smoke --no-default-features --locked -- /path/to/fresh-settings-smoke
```

The service smoke checks real PHP/Composer, Nginx, MySQL, mail, backup restoration, process recovery and every bundled PHP version. The PostgreSQL check starts its own disposable cluster using external server binaries and checks both PHP APIs through CLI and web requests. Set `PGBIN` or pass `--postgres-bin` when needed. It does not stop or modify an existing PostgreSQL service. See [PostgreSQL clients](postgres-client-support.md).

The extension smoke checks `sockets`, SOAP and LDAP initialization/options/escaping through generated CLI/web configuration on every PHP branch, plus Unix CLI signals and child exit status using `pcntl`/`posix`. It requires local socket/process access but no external service. It does not authenticate against an LDAP directory. See [PHP clients and workers](php-client-support.md).

The PHP settings smoke checks each branch through generated CLI/web configuration, multipart uploads with session progress disabled, upload-size enforcement, restart persistence, inactive-version edits, failed-save rollback, reset, unlimited execution and a quiet 65-second response that exceeds Nginx’s former 60-second timeout. `php-settings-native.spec.ts` adds one focused production UI check for real persistent settings through the Rust backend. Review per-version forms and running-service controls visually when they change.

The settings smoke verifies the identity of the loaded `php.ini` before checking values. Its Windows fixture uses an ASCII data-directory name because PHP startup requires an ANSI-compatible configuration path or existing NTFS short aliases; the runner's workspace volume need not provide those aliases. Project paths remain Unicode. Other platforms also exercise Unicode application-data paths.

Database engine upgrade fixtures and installed-lifecycle baselines remain automated compatibility tests. Their old version names identify test inputs, not current development restrictions. Installer lifecycle scripts modify profiles only in disposable GitHub-hosted accounts; do not run them against a personal account.

## Minimal UI smoke checks and visual review

Add a UI test only for a distinct, consequential frontend failure that lower-level tests and visual review cannot reliably catch. Prefer extending an existing check or testing logic below the browser. New features and cosmetic changes do not automatically need new UI tests. Detailed validation, exact values, cancellation, rollback and process safety belong in unit and native integration tests.

`npm run test:ui` runs five browser journeys in Chromium: production preview isolation, stale database-response rejection, failed-workspace recovery without replacing a sibling terminal, explicit recovery from a failed lazy chunk, and the production mail CSP/sandbox boundary. Only mail isolation and lazy-chunk recovery repeat in WebKit, for seven browser executions. Both engines use one normal desktop size; there is no automated minimum-size matrix or screenshot tour.

`npm run dev` is a disabled browser preview. `npm run dev:ui` enables an explicitly labeled in-memory backend for service/error/update scenarios; no native files, services or settings are changed.

```sh
npx playwright install chromium webkit
npm run test:ui
npm run test:ui:report
```

Failure screenshots and traces support diagnosis. CI rejects tests that pass only on retry; retries are diagnostic, not a passing result. Passing tests do not collect scenario screenshots, and the HTML report is not visual acceptance. The reusable `ui-smoke.yml` workflow runs these checks during explicitly dispatched verification and release candidates at the same source commit as native CI.

`npm run test:ui:native` selects `playwright.native.config.ts` and runs four normal-size Chromium journeys: terminal input reaches a real PTY and bundled PHP/Composer, MySQL editing reaches the real database, SQLite edits the original project file with MySQL stopped, and PHP settings persist through the real backend. Build the `terminal_bridge` example and set `FAIRWAY_TEST_RUNTIME` to the staged runtime first; missing native prerequisites are errors rather than skipped coverage. This separate configuration serves only the production frontend and builds it for local runs. Candidate workflows set `FAIRWAY_NATIVE_ONLY=1` to reuse already-built production assets. The bridge uses isolated data, communicates over stdio, and opens no database HTTP endpoint. Default Playwright discovery runs only browser smoke checks.

```sh
cargo build --manifest-path src-tauri/Cargo.toml --no-default-features --features terminal --example terminal_bridge --locked
FAIRWAY_TEST_RUNTIME="$PWD/src-tauri/resources/runtime" npm run test:ui:native
```

In PowerShell, set `$env:FAIRWAY_TEST_RUNTIME` before running the npm command. Use actual visual review for Light/Dark themes, 1080×760 and 820×650 windows, long content, empty/busy/error states, navigation and ordinary forms. Check the installed macOS/Windows app for native WebView, picker, tray, focus and terminal behavior. This human review is separate from automated candidate completion; it adds no publication checklist or acceptance-file gate.

## Node and fnm verification

Native selection regression tests verify rollback of existing and absent defaults, failed fnm selection, and process-tree cancellation. Review Node install/use/uninstall controls and download feedback visually when changing that interface.

Node/fnm checks are noninteractive and use isolated stores. Policy tests cover external-manager detection after Fairway launchers, shell-exported custom storage, ownership-bound mutations, read-only listing and activation handover without invoking fnm. On macOS run `cargo run --manifest-path src-tauri/Cargo.toml --example node_tools_smoke --no-default-features --features terminal --locked -- /path/to/fresh-fnm-check`; on Windows use `node_tools_windows_smoke`. The examples install Node into scratch storage, test version selection and native startup scripts, and preserve personal profiles/installations. Mac/Windows candidate jobs run the appropriate example after staging fnm.

On Linux, after preparing the runtime, run `python3 tests/linux_fnm_smoke.py --runtime src-tauri/resources/runtime --install-node`. It checks the bundled native fnm and downloads Node LTS into a temporary home/store, then verifies Node/npm/npx without editing personal shell profiles. Omit `--install-node` to check fnm without a Node download. See [Node tools](node-tools.md).

## Isolated development profiles

For a debug desktop build on macOS:

```sh
export FAIRWAY_DEV_HOME="$PWD/.runtime-work/test-home"
export FAIRWAY_DEV_DATA="$PWD/.runtime-work/test-data"
export ZDOTDIR="$FAIRWAY_DEV_HOME"
mkdir -p "$FAIRWAY_DEV_HOME" "$FAIRWAY_DEV_DATA"
npm run tauri -- dev
```

On Windows PowerShell, set `$env:FAIRWAY_DEV_HOME` and `$env:FAIRWAY_DEV_DATA` to fresh local directories before launching. These overrides are debug-only. Standalone installed/signature test apps can use the normal profile: quit the installed app first and use a disposable OS account when changing hosts or trust.

To verify PHP switching, stop services, select each bundled version in Settings, and compare a served `<?php echo PHP_VERSION;` page with the app-owned PHP/Composer launcher. Reopen the app and verify the selection persists. Linux uses `fairway stop all`, `fairway php-version VERSION`, `fairway php --version` and `fairway start all`. Read expected patch versions from `runtime-manifest.json`.

## Optional platform checks

Use these when the changed behavior warrants them, without treating unperformed cases as release blockers:

- Install/update/uninstall/reinstall while preserving projects, rows, sites, ports, selected PHP, backups and CLI integration. Verify unrelated services and shell settings remain untouched.
- Exercise tray/menu-bar controls, window hiding/reopening, Quit during work, and both choices after failed shutdown. On macOS, closing must hide the Dock icon while keeping the menu bar and services running; Show Fairway XMP and relaunching must restore the window and Dock icon. Check repeated close/reopen cycles and that minimizing keeps the Dock icon. Use real PTYs/ConPTY for terminal interruption, resize, clipboard and cleanup behavior.
- Check Data browser native pickers, Unicode paths, large values, clipboard failures and MySQL/SQLite source switching. Detailed database scenarios are in [Data browser](data-browser.md).
- Verify registered `.test` addresses through the OS resolver and a normal browser, not only `curl --resolve`, `--cacert` or `-k`. Check direct files, front controllers, custom ports, removal and preserved unrelated hosts entries. Malformed saved site lists should surface errors without replacing them.
- On macOS, test fresh background-helper approval in System Settings, explicit recheck/continuation, cancellation, password fallback, focus return and helper reuse. Hosts authorization and user-keychain HTTPS trust are separate operations; a biometric check alone does not grant hosts-write permission. Prompt count and available authentication methods depend on macOS/account state.
- For HTTPS, enable a first site, reuse trust for another, disable the last site, cancel trust removal and retry. Test root replacement cancellation/recovery and actual DNS/IP/subordinate-chain rejection in the platform verifier. See [Security boundaries](security-boundaries.md).
- Check a subsequent-version signed update and restart when investigating updater behavior. The automated same-version reinstall drill has a narrower scope; neither result implies the other was performed.

Before moving/deleting a standalone Mac helper test app, quit it and run its own executable with `--remove-native-hosts-helper`. This unregisters that helper without deleting projects or rewriting sites. Avoid running multiple app copies against the same data/helper registration while diagnosing approval state.

## Shared supervisor and management CLI

Build debug entry points with `cargo build --manifest-path src-tauri/Cargo.toml --bin fairway --bin fairway-cli --locked`. With the native runtime staged, run `python3 tests/shared_cli_smoke.py --cli src-tauri/target/debug/fairway-cli --peer src-tauri/target/debug/fairway --runtime src-tauri/resources/runtime` (append `.exe` to both binaries on Windows). The smoke rejects release binaries using build identity before changing anything; it uses isolated debug home/data paths and temporary ports. It never edits system hosts, certificate trust or PATH integration. Native macOS/Windows build workflows run it after runtime staging. Rust CLI tests exercise controller reservations, disconnect recovery, shutdown ordering and installation exclusion.

Add `--output .runtime-work/shared-cli-smoke` to retain per-command arguments, UTF-8 output and service logs. Each command reports its start, completion and elapsed time; timeouts use bounded process cleanup. Windows test descendants stay in a test-owned job until cleanup, and its CI smoke step has a separate 10-minute limit with failure diagnostics uploaded as an artifact.

The Windows `php_settings_smoke` also generates PHP/Composer batch launchers from canonical resource/data paths and runs them through CMD with delayed expansion enabled in the caller. It verifies every PHP branch, managed configuration, stderr and failure exit status without editing user PATH or profiles, then repeats after stopping services and dropping the manager. The disposable Windows installer lifecycle checks installed `php -v` and `composer --version` in CMD and PowerShell with a spaced installation path and no desktop running.

## Desktop startup preferences (macOS and Windows)

Rust tests cover default-off and preserved per-service selections, invalid-file
preservation, supervisor serialization, shutdown/reconnection persistence and the
absence of automatic starts from CLI status. For interactive device testing,
launch the built app, enable one service's Run on start switch, quit and reopen;
only that service should start (Nginx includes PHP/phpMyAdmin). Manual Stop must
not change the switch. Test Launch Fairway XMP at login independently, approval
or disabling in OS settings, login background launch, and uninstall cleanup.
Windows compilation and interactive device checks may be performed separately;
Linux has no startup preference controls.

## Classroom and recovery checks for 1.0.0

Use disposable profiles. Both native database examples take a fresh test directory as the first argument and an optional prepared runtime directory as the second. Omit the runtime argument to exercise the packaged runtime. The SQLite example covers all PHP branches present in that runtime.

```sh
cargo run --locked --manifest-path src-tauri/Cargo.toml --no-default-features --example data_browser_smoke -- ./artifacts/mysql-class-check
cargo run --locked --manifest-path src-tauri/Cargo.toml --no-default-features --example sqlite_browser_smoke -- ./artifacts/sqlite-class-check
```

The MySQL check exercises separate grants for similarly named databases, denied cross-project reads and imports, a trial import on a separate server, scheduling, verification, restore with services stopped, and a read through restored views and routines. It also verifies the trigger effect and disabled event. The Rust recovery unit tests simulate a failed directory switch, an interrupted move, a damaged file and a mismatched MySQL family. The browser suite exercises application state against simulated IPC.

For each packaged platform, check the following before distribution.

1. Open a real assignment folder in a fresh profile. Confirm the suggested site, repair a port conflict, and time the first successful PHP response. Reopen it and check the existing database.
2. Compare first-page and table-change median and p95 click-to-rows latency. Include a 50-row BLOB fixture. Confirm one browse request on table selection and verify that stale edits are blocked after another writer changes the tail of a field.
3. Leave Terminal visible and hidden for a minute each. Count idle reads, check key-to-echo latency and verify that a large build drains without dropped output or unbounded memory.
4. On Windows, repeat mixed-script backup and restore with both system code-page settings. Verify publisher identity if configured and verify updater signatures on the final installer. On macOS, test the signed application with the system WebView and confirm pending site-address approval still resumes.

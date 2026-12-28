# Developing Update Check

```
cargo run
cargo test
cargo clippy --all-targets
cargo fmt
cargo deny check
```

`--features developer` builds the download for developers, which also shows the biggest folders and offers file
extensions. Run the tests with it too.

It builds with stable Rust (edition 2024) and either Windows toolchain; [.cargo/config.toml](.cargo/config.toml)
explains the linker the GNU one needs and why the MSVC one links the C runtime in. Either way the .exe needs
nothing but Windows. The window is drawn with egui on Direct3D 12. Every `unsafe` block says in a `SAFETY`
comment why it is sound; clippy warns about one that doesn't.

A debug build never updates itself or registers with Windows startup on its own, and doesn't ask about the
reminder on its first start; the footer switch still works. For testing the window without disturbing the
desktop, `UPDATE_CHECK_WINDOW_POS=x,y` opens it at that position without taking the focus (for example
`-20000,-20000`, off screen; `last` opens it where it was last), `UPDATE_CHECK_DATA` uses a different state file
and `UPDATE_CHECK_TAB` opens a tab by its name (`Apps`, `PC info`), or a page: `Settings`, `Changes`, `Privacy`,
`Devices`, `Usb`, or `Folders` in the developer build.

`UPDATE_CHECK_SANDBOX=<folder>` lets a debug build try out turning things off without touching the PC
(`src/sandbox.rs`). HKEY_CURRENT_USER is then a registry file in that folder, filled once with the keys the app
reads. The temp folder, `state.json` and an `AppData` folder for what Free up space cleans up are in there too,
the folders with the user's files are in `Profile`, a drive they are moved to is a folder in `Drives`,
steps as administrator and removing apps are only pretended, and nothing else is opened. It runs beside a copy that
is already open. Delete the folder to start over. Text values under `Software\UpdateCheck-sandbox` pretend what this PC
isn't: `winget` can be `missing`, `not to be had`, `switched off`, `old` (App Installer has to be got from the Store
first) or `offline` (and that fails without a connection), `store` can be `missing`, and `app list` says why Windows
can't list the apps. `windows version` is an edition, a build and an update, such as `Professional 19045 7846`, and
`last update` the day that update came, such as `2026-09-10`.

The tests marked `#[ignore]` read this PC (its apps, devices, temp folder, what starts with Windows and
what the setup would offer), ask Windows Update, Microsoft Store or NVIDIA's lookup, or run the USB reset
script for a disk that doesn't exist, so it stops at its first check. Run one by name, for example
`cargo test dry_run -- --ignored`.

The icon, [icon.ico](assets/icon.ico), is drawn by `uv run --no-project --with pillow python tools/make_icon.py`.
[build.rs](build.rs) embeds it in the .exe with the version information and the application manifest,
without a resource compiler.

The .exe is often run from Downloads, where a file named like one of Windows' DLLs may lie next to it.
So it loads DLLs from System32 only: the ones it links to through a flag build.rs gives the MSVC linker,
and all others through `load_dlls_from_system32_only` in [system.rs](src/system.rs), which runs first thing.

Installing a graphics driver takes the device away that the window is drawn with, and egui panics without it.
`open_window` in [app.rs](src/app.rs) catches that, waits for changes still being made and starts the app again.

## How the app reads Windows

- **What's waiting.** winget prints its table in the PC's own language and Windows Update answers only
  through COM; neither has a machine-readable count. Both are read defensively, and a step says nothing
  rather than guess. One Windows Update search serves both of its steps and the PC info tab.
- **Graphics drivers.** The latest NVIDIA driver comes from the undocumented lookup behind NVIDIA's driver
  search. AMD and Intel offer no such lookup.
- **PC info** is read from the registry, the firmware's tables and Windows itself, in milliseconds and
  without admin rights.
- **Updates.** At most once a day the .exe asks GitHub for the latest release of `Zorakidd/UpdateCheck`
  (`GITHUB_REPO` in [updater.rs](src/updater.rs)). If its tag is a newer version and has this build's .exe attached,
  the app downloads it, checks its size and the SHA-256 digest GitHub publishes for it (a download without one
  isn't installed), swaps it in for the running .exe and restarts with the same arguments. Failures are
  logged and never stop the app; a repository without any release yet is no failure.

## How turning off and cleaning up works

- [tidy.rs](src/tidy.rs) holds the areas: Free up space and Firewall, which the checklist shows on their steps, and
  Privacy and the developer build's Big folders, which have a page each. An area reads its items from a module of
  its own, such as [options.rs](src/options.rs) or [firewall.rs](src/firewall.rs), and
  [tidy_page.rs](src/app/tidy_page.rs) draws the pages.
- A click only asks. `tidy::points` writes the question: what happens, what it brings, what you lose, the way
  back or that there is none, and whether Windows will ask for permission. `tidy::run` does it in the background.
- Everything goes through the journal in [changes.rs](src/changes.rs), which keeps the exact earlier value before
  anything is written. Undo puts back that value, and only where nobody has changed it since.
- Settings are written the way Windows' own Settings writes them, never as policies, which would lock the
  switch in Settings.
- Virus protection, the firewall itself, security updates and drivers get no switch.

## Versions and releases

- **The version counts up by itself.** [build.rs](build.rs) takes the major and minor version from
  `Cargo.toml` and makes the number of commits the patch version, so each commit is one version higher than
  the one before, and a build of a commit has the same version on every PC. Raise the major or minor version
  in `Cargo.toml` only for a big change.
- **Every push to `main` that changes the app is released.** The [release workflow](.github/workflows/release.yml)
  checks the formatting, runs clippy and the tests, builds both .exe files and publishes them as the release
  `v<version>`, which the copies people run install within a day. A push that changes only documentation or notes
  releases nothing.
- The build job can only read the repository; a second job, which runs none of its code, publishes. It
  refuses a version that isn't higher than the latest release, since the copies only ever look at the
  latest one. The actions it uses are pinned to commits.
- A copy updates itself to its own kind, `UpdateCheck.exe` or `UpdateCheckDeveloper.exe`, so a release only goes
  public once both are attached. Older versions take the first .exe, which has to be `UpdateCheck.exe`.
- The repository has to stay public, since the updater doesn't authenticate, and the README's download
  button points at the latest release's `UpdateCheck.exe`.
- `cargo build --release` builds the same .exe locally, at `target/release/UpdateCheck.exe`.

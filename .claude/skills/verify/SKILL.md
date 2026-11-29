---
name: verify
description: Prove that a change to Claude Code Usage Monitor works, with the strongest evidence the change allows. Use before committing, merging or opening a pull request, and when a pull request claims something works.
---

# Verify a change

A claim that a change works needs evidence the reader can check. Pick the
strongest rung below that fits the change, run it, and report what ran, what it
showed and what was not checked. Never report a check as passed without
running it, and never accept a pull request's claim without rerunning it.

## 1. The checks every change runs

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
./tests/Test-Repository.ps1
```

Add `./scripts/Build-Release.ps1` when behavior or dependencies change,
`./tests/Test-Dependencies.ps1` after a `Cargo.lock` change,
`./tests/Test-ReleaseTools.ps1` when `scripts/ReleaseTools.psm1` changes, and
`./tests/Test-ContributionTools.ps1` when `scripts/ContributionTools.psm1` or
the guard hook changes. Report existing warnings separately from new failures.

## 2. A test that fails without the change

For logic (parsing, polling, limits, settings, localization), the best evidence
is a unit or fixture test that fails before the change and passes after it.
Show both: stash or revert the fix, run the test, restore it, run it again.
Provider responses belong in fixtures under `tests/fixtures/`, with accounts,
ids and tokens replaced by obvious fakes.

## 3. Pictures for anything visible

- **Themes and widget surfaces.** The theme snapshot tests in
  `tests/snapshots/themes/` (CONTRIBUTING.md, Theme changes). Render one theme
  without starting the app:
  `./target/debug/claude-code-usage-monitor.exe --render-theme <id or file> --out <scratch folder> --appearance both --scale 1.5 | Out-Host`.
  Use `--scale 1`, `1.5` and `2` for DPI and `--fixture` for edge cases
  (several accounts, long values, exhausted limits).
- **Dashboard and Theme Studio.** The UI snapshot tests in
  `tests/snapshots/ui/` (CONTRIBUTING.md, Dashboard changes); add a page to
  `src/studio_app/tests/ui_snapshots.rs` when the change needs one.
- When snapshots change, open every changed image and its `-diff.png` and say
  what changed and why it is intended before updating the references.
- Long labels: check German and Russian, and one CJK locale, for clipping.

## 4. The running app

- `--dashboard` opens the dashboard on start; `--no-poll` runs without network
  requests; `--diagnose` writes a log to `%TEMP%`. Close this repository's
  running release executable first if the build needs it.
- Take screenshots of the widget, tray icon and dashboard on the surfaces the
  change touches (AGENTS.md, Every surface), and say which were not checked.
- Read the `--diagnose` log for errors, and check it contains no token, cookie
  or account id.

## 5. The Windows VM lab

For startup, update, install, taskbar, Explorer restart, display and locale
behavior, run the lab against the executable under test (docs/windows-vm-testing.md,
USER_GUIDE.md). It needs Hyper-V rights (an elevated shell or the Hyper-V
Administrators group) and a configured lab:

```powershell
.\tests\windows-vm\Invoke-Lab.ps1 -Suite smoke -PlanOnly -ConfigPath <lab.json>
.\tests\windows-vm\Invoke-Lab.ps1 -Suite smoke -ConfigPath <lab.json> -CandidateExe <exe> -Credential (Import-Clixml <credential.clixml>)
```

Use `-Suite regression` for taskbar, display, theme and locale changes and
`-Suite update` for the updater and packaging. If the lab is not available,
say so and list the cases that would have covered the change.

## 6. Footprint

For dependency, rendering or polling changes, compare with `main`:

```powershell
./tests/Test-Footprint.ps1 -Output <scratch>/before.json   # on main
./tests/Test-Footprint.ps1 -Baseline <scratch>/before.json # with the change
```

Explain growth over 5%. Growth over 20% needs the maintainer's
`footprint-approved` label; agents never add it.

## Report

List each check with its result, the pictures or logs produced (paths), and
the surfaces and cases not checked. "Not checked" is an acceptable answer;
an unproven "works" is not.

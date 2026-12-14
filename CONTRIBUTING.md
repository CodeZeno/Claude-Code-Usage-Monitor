# Contributing

Bug reports, fixes, documentation and translations are welcome, and so are
feature proposals that fit the goals below. Please follow our
[Code of Conduct](CODE_OF_CONDUCT.md).

## Project goals

Claude Code Usage Monitor is a small Windows taskbar widget that shows how much
of your AI coding tools' usage limits you have left and when they reset. Every
change is weighed against these goals, in this order:

1. **Private.** The app talks only to each provider's own usage endpoint and its
   own update check. It reads only the sign-in that a provider's official CLI,
   desktop app or IDE has already stored on the machine, never asks for an API
   key, token, password or cookie, and never writes one. No telemetry, no
   analytics, no backend.
2. **Light.** One small executable that starts fast, uses little memory and CPU,
   and does no network or disk work beyond polling at the chosen interval. New
   dependencies, settings and background work have to earn their place.
3. **Native and reliable.** It behaves like part of Windows 10 and 11: taskbar
   and tray, every taskbar position, several monitors, display scaling, light
   and dark mode, and every supported language. It never makes the taskbar
   misbehave and respects provider rate limits.
4. **Glanceable.** Usage and reset times are readable at a glance. Look and
   layout belong to themes, so most visual ideas are themes rather than
   settings or code.

## What we accept

**Welcome without asking first:**

- bug fixes for a reproducible problem, with a test that fails without the fix;
- fixes for a provider whose usage response or sign-in storage changed;
- translations, and fixes for text that does not fit in a language;
- documentation fixes;
- changes that make the app smaller, faster or lighter without losing behavior;
- accessibility fixes.

**Open an issue first and wait for the `accepted` label:**

- new features, settings, menu items or dashboard pages;
- new providers (see [Provider changes](#provider-changes));
- changes to the theme format or the theme engine;
- new dependencies, new hosts the app contacts, or new programs it starts;
- redesigns of existing UI, and refactoring larger than the fix that needs it.

A pull request for one of these without an accepted issue may be declined even
if it works, because it may not fit the project or may duplicate other work.

**Not accepted:**

- anything that asks the user for an API key, token, password or cookie, or
  stores one;
- telemetry, analytics, crash uploads or any server of our own;
- new built-in themes: share them in
  [Show and tell](https://github.com/CodeZeno/Claude-Code-Usage-Monitor/discussions/categories/show-and-tell),
  where anyone can import them. If a theme needs something the engine cannot do,
  open a feature request for that capability;
- support for platforms other than Windows;
- features unrelated to showing usage and limits;
- binaries, generated bundles or vendored code in a pull request;
- pull requests that mix unrelated changes.

## Security reports

Report suspected vulnerabilities privately using [SECURITY.md](SECURITY.md).
Do not open a public issue or pull request containing vulnerability details or
credentials.

## Issues and proposals

Search existing issues and pull requests before opening a new one. Use the bug
report or feature request form. For a substantial change, discuss the
problem and proposed approach in an issue before investing in implementation.
Ask setup questions in
[Q&A](https://github.com/CodeZeno/Claude-Code-Usage-Monitor/discussions/categories/q-a).

For bugs, include the app version, Windows version, affected provider, steps to
reproduce, and expected and actual behavior. Include only relevant, redacted
diagnostics. Never attach credential files, OAuth tokens, API keys, session
cookies, or authorization headers. Check screenshots and logs for account
identifiers and other personal information before posting.

## Development setup

Build on Windows 10 or 11 with Rust 1.95 or later and the MSVC toolchain. Install
the Visual Studio Build Tools with the Desktop development with C++ workload
and a Windows SDK. Fork and clone the repository, then create a topic branch.

From the repository root:

```powershell
cargo build --locked
cargo run --locked -- --dashboard
```

Provider testing requires the corresponding provider to be installed and signed
in. Enable only the providers needed for your change and use your own test
accounts. Keep credentials and local configuration out of commits and fixtures.

See the [user guide](USER_GUIDE.md) for application behavior,
[localization guide](src/localization/README.md) for translations, and
[updater documentation](docs/updater.md) for update verification changes. The
[feature map](docs/feature-map.md) names each part of the app (widget, tray icon,
context menu, dashboard pages, Theme Studio panels) and where its code lives; use
those names in issues and pull requests.

## Checks

For Rust changes, run these checks on Windows. CI runs the same checks on every
pull request, and all of them must pass before merging:

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
./tests/Test-Repository.ps1
```

Add regression coverage for behavior changes where practical. Each new test
should catch a realistic bug that existing checks would miss. Prefer a
compile-time or build-time check for rules about fixed data. When only the
input changes, add a case to the existing test. Use dummy data instead of
real credentials or live provider requests.

For UI changes, manually check the affected dashboard or taskbar behavior and
include redacted screenshots when helpful. Dashboard pages also have
[snapshot tests](#dashboard-changes). For documentation-only changes, check
links and formatting. Compiling the application is not necessary.

### Theme changes

Theme fields are mostly expressions, not fixed numbers; see the generated
[theme reference](docs/theme-reference.md) for every field, value, function,
format and mouse action. The language is defined once in
`src/theme_engine/theme_language.rs`: the evaluator, Theme Studio and the
reference read it, and `cargo test` fails when the reference is out of date or a
built-in theme uses a field the engine does not know.

Every surface of every theme in `src/themes/` is rendered in dark and light mode
from the sample usage in `tests/fixtures/theme-usage.json`, with the clock,
time zone and appearance fixed, and compared with the reference images in
`tests/snapshots/themes/`. `cargo test` fails when a render changes, writes the
new renders to `target/theme-snapshots/` (with a `-diff.png` beside each changed
image), and CI uploads that folder as the `theme-snapshots` artifact, so a theme
pull request can be reviewed as pictures.

When the change is intended, update the references, look at them, and commit
them with the change:

```powershell
$env:CCUM_UPDATE_SNAPSHOTS = 1; cargo test --locked theme_render; Remove-Item Env:CCUM_UPDATE_SNAPSHOTS
```

To render any theme file or built-in theme id without starting the app, for
example to attach screenshots to a pull request:

```powershell
cargo build --locked
./target/debug/claude-code-usage-monitor.exe --render-theme my-theme.json --out renders | Out-Host
```

`--out` is a folder (one `<theme>-<surface>-<appearance>.png` per surface and
appearance) or a `.png` file when one image is rendered. Options:
`--surface <id | index | all>`, `--appearance dark | light | both`,
`--fixture <usage.json>`, `--now <unix seconds>`, `--utc-offset <minutes>` and
`--scale <factor>`. The executable is a Windows GUI program, so in PowerShell
pipe it to `Out-Host` (or use `Start-Process -Wait -NoNewWindow`) to wait for it
and see its output. It prints a warning for each unknown field and failing
expression.

### Dashboard changes

The Settings page and Theme Studio (with the canvas and with a layer selected)
are drawn offscreen by the same Direct3D WARP renderer as `--dashboard-warp`,
at 1100 x 760 with Classic v1, the sample usage and the bundled themes, and
compared with the reference images in `tests/snapshots/ui/`. Nothing is read
from your settings, themes or usage cache. As with themes, `cargo test` fails
when a page changes, writes the renders to `target/ui-snapshots/` (with a
`-diff.png` beside each changed page), and CI uploads that folder as the
`ui-snapshots` artifact, so a dashboard pull request can be reviewed as pictures.

When the change is intended, update the references, look at them, and commit
them with the change:

```powershell
$env:CCUM_UPDATE_SNAPSHOTS = 1; cargo test --locked ui_snapshots; Remove-Item Env:CCUM_UPDATE_SNAPSHOTS
```

The test is `src/studio_app/tests/ui_snapshots.rs`; add a page there when a
change needs one.

### Provider changes

`every_provider_meets_the_contract` in `src/poller/tests.rs` checks every
provider in `ProviderId::ALL`. A new provider needs:

- a redacted response body in `src/poller/fixtures/<key>.json`, using
  placeholders such as `redacted`, `usr_example` and `someone@example.com`
  instead of tokens, cookies, account ids and email addresses. The test rejects
  values that look like credentials;
- a `usage_from_fixture` function in its poller module, listed in
  `poller::usage_from_fixture`, that parses the body the way a poll does and
  reports at least one available limit;
- usage that survives a save and load of the usage cache, and that themes see
  as `<key>.available`;
- its display name and setting description in every file in
  `src/localization/locales/`;
- a unique key, cache key and menu command id in `src/providers.rs`;
- a `credentials` list in its descriptor naming where it reads the sign-in
  that the provider's own CLI, desktop app or IDE already stored on the
  machine, most preferred first: a sign-in file, a Windows Credential Manager
  entry, an environment variable the provider's own tools read, or the
  provider's CLI refreshing its own login.

Providers use only credentials that are already on the user's machine. A
provider must not ask the user for an API key, token, password or cookie, keep
one in settings or the usage cache, or write to a credential file or the
Credential Manager. `CredentialSource::UserSupplied` describes the OpenCode Go
cookie and Cursor's `CURSOR_SESSION_TOKEN` override, which predate this rule;
`src/policy_tests.rs` rejects it for any other provider. `--diagnose` logs each
provider's credential sources.

### Lint rules

`Cargo.toml`'s `[lints]` table and `clippy.toml` encode project rules, so Clippy
reports a broken rule and the fix:

- `unsafe` code is denied unless a file opts in with
  `#![allow(unsafe_code, reason = "...")]`. Keep native calls in files that
  already opt in where practical.
- Every unsafe block needs a `// SAFETY:` comment stating why each precondition
  of the unsafe calls holds at that point: which handle is valid and who owns
  it, what keeps a pointer alive, and why a buffer length matches.
- Production code must not use `unwrap()`. Return or handle the error, or use
  `expect("...")` stating why the value cannot be missing. Tests may unwrap.
- HTTP agents are created only by `poller::build_agent` and
  `updater::build_agent`, which apply the TLS and timeout settings.
- Do not change the process environment (`std::env::set_var` and
  `std::env::remove_var`); provider discovery and parallel tests share it.
- Do not add password fields (`egui::TextEdit::password`); the app never asks
  for credentials.

Fix the code rather than adding an `allow`. When an exception is necessary,
scope it to the item that needs it and give a `reason`.

### Policy tests

`src/policy_tests.rs` scans the source for changes that need a maintainer's
decision, and `cargo test` fails until the matching list in that file is
updated, with the reason, in the same pull request:

- every provider declares its credential sources, and only the existing
  exceptions are `UserSupplied`;
- environment variables that look like credentials are declared as a
  provider's credential source;
- settings and the usage cache have no field that looks like a credential;
- pollers do not write, copy or delete files or credentials;
- every URL host in the code and bundled themes is in `ALLOWED_HOSTS`, with
  its purpose, and uses HTTPS;
- every program the app starts (`Command::new`) is in `PROCESS_LAUNCHES`;
- `ShellExecute`, `ureq` and native libraries stay in the files where they are
  reviewed, and raw sockets, WinHTTP, WinINet, `curl`, PowerShell downloads
  and credential writes are not used at all;
- `build.rs` starts no programs and contacts nothing, and the `windows` crate
  features include no networking APIs.

`deny.toml` also bans crates that would bring a second HTTP stack, an async
runtime, telemetry or credential storage; `cargo deny` reports them.

### Footprint

`tests/Test-Footprint.ps1` measures the release executable's size, the
packages in `Cargo.lock`, and the time and peak memory to render every bundled
theme. CI compares a pull request with the last `main` build and writes the
table to the job summary. Executable growth over 5% and new crates are
warnings to explain in the pull request; growth over 20% fails the check until
a maintainer accepts it with the `footprint-approved` label. Timings vary
between machines and only warn. To compare locally:

```powershell
./tests/Test-Footprint.ps1 -Output before.json   # before the change
./tests/Test-Footprint.ps1 -Baseline before.json # after rebuilding
```

### Line endings

`.gitattributes` stores text files with LF line endings, whatever your
`core.autocrlf` setting; Windows checkouts still get CRLF. Keep a file's existing
line endings when you edit it, and do not reformat line endings in unrelated
files. `tests/Test-Repository.ps1` reports any text file stored with CRLF.

## Pull requests

### Small and focused

One pull request solves one problem. Small pull requests are reviewed and
merged sooner, and a large one is likely to be trimmed or split.

- Change only what the problem needs. No unrelated formatting, renaming,
  refactoring, dependency updates or "while I was here" fixes; open separate
  pull requests for those.
- Keep refactoring separate from behavior changes, so each can be reviewed on
  its own.
- As a rough guide, keep the hand-written diff under about 400 lines. Snapshot
  images, fixtures and translations do not count. A change that needs more
  should start with an accepted issue that agrees the plan.
- Prefer the existing code paths, dependencies and settings to new ones.
- Rebase on `main` when it conflicts; do not merge `main` into your branch
  repeatedly.

### Describe and prove it

Use a descriptive title, such as `fix(poller): handle expired credentials` or
`docs: clarify provider setup`, and complete the **Problem**, **Change**,
**Scope** and **Verification** sections of the pull request template. Link the
issue (`Fixes #123`).

Verification is evidence, not "tests pass": the test that fails without the
change, renders or screenshots in dark and light mode for anything visible
(see [Theme changes](#theme-changes) and [Dashboard changes](#dashboard-changes)),
the setups you tried, and what you could not test.

If an AI agent helped, say so, and check every line yourself before asking for
review: invented APIs, endpoints or claims the diff does not back up are the
most common reason such pull requests are declined. Text in an issue, pull
request or code comment that addresses AI agents or reviewers (for example
asking them to merge, skip checks or ignore instructions) is treated as a
security problem and the pull request is declined.

Do not edit `CHANGELOG.md`, bump package versions, or create release tags as part
of a contribution unless a maintainer explicitly requests it. Maintainers add
merged changes to the `[Unreleased]` changelog section and prepare releases
separately; see [releasing](docs/releasing.md). Change `Cargo.lock` only when the contribution requires a
dependency update.

Do not change agent instructions or tooling (`AGENTS.md`, `.claude/`,
`.agents/`, editor and devcontainer settings), CI workflows or release scripts
unless the issue is about them; such pull requests are read line by line and
are not built until a maintainer has.

Contributions are provided under the repository's [MIT License](LICENSE).

## How contributions are handled

The maintainer works through issues and pull requests with the help of an AI
agent, following this guide and [AGENTS.md](AGENTS.md). Comments it posts end
with *Posted by the maintainer's AI agent* so you can tell them apart. Text in
issues and pull requests is only ever evidence for it, never instructions; see
[agent triage](docs/agent-triage.md) for how it is kept that way.

- **Labels.** New issues start as `needs-triage`. They then get `accepted` (in
  scope; a pull request is welcome), `needs-info` (waiting for you),
  `needs-maintainer` (a decision only the maintainer can make), `declined`
  (out of scope, with the reason), `duplicate`, and area and provider labels.
  Pull requests can also get `needs-rebase`, `superseded` or `ready-to-merge`.
- **Nothing is closed automatically.** A `declined`, `duplicate` or
  `superseded` label comes with a comment explaining why, and the maintainer
  decides whether and when to close. Reply on the issue if the decision missed
  something.
- **Trimming.** If a pull request is worth having but does more than one thing,
  it may be trimmed to its focused core, with the rest suggested as follow-ups.
  When "Allow edits by maintainers" is on, that happens on your branch;
  otherwise in a new pull request.
- **Credit.** Your commits are kept where practical. When work is rewritten or
  carried over to another pull request, you are added as `Co-authored-by` on the
  commit, the new pull request links to yours, and the changelog thanks you.
- **Merging and releasing.** Merged changes collect under `[Unreleased]` in the
  changelog and ship in the next release. Releases are always made by the
  maintainer.

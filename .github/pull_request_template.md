<!--
For suspected vulnerabilities, email contact@codezeno.com.au before opening a
public PR. See SECURITY.md. Never include credential files, OAuth tokens, API
keys, session cookies, or authorization headers in code, fixtures, or attachments.
Redact personal information from logs and screenshots.
-->

## Problem

<!-- What is wrong or missing, for whom, and how to reproduce it. Link the issue
(Fixes #123). New features need an issue labelled accepted first. -->

## Change

<!-- What the app does differently now, and why this is the right fix. -->

## Scope

<!-- What this deliberately leaves out. One problem per pull request: list any
follow-ups instead of including them. -->

## Verification

<!-- Evidence that it works: the test that fails without the change, renders or
screenshots for anything visible (dark and light), the setups you tried
(Windows version, scaling, taskbar position, providers, accounts) and what you
could not test. "Tests pass" alone is not evidence. -->

## Checklist

- [ ] I have read CONTRIBUTING.md (including What we accept) and CODE_OF_CONDUCT.md.
- [ ] The change is focused on one problem and contains no credentials or sensitive data.
- [ ] Behavior changes have a test that fails without them; docs and translations are updated where users see the change.
- [ ] Theme changes: I have updated `tests/snapshots/themes` and checked the new images
      (see CONTRIBUTING.md, Theme changes).
- [ ] New providers: `every_provider_meets_the_contract` passes with a redacted fixture,
      and the provider reads only a sign-in that its own CLI, app or IDE already stored;
      it does not ask the user for a key, token or cookie (see CONTRIBUTING.md,
      Provider changes).
- [ ] New hosts, programs, native libraries or crates are explained above, and any
      footprint warning from CI is explained (see CONTRIBUTING.md, Policy tests and
      Footprint).
- [ ] If an AI agent wrote part of this, I have read and checked every line and say so above.
- [ ] I have left changelog and version changes to maintainers unless requested.

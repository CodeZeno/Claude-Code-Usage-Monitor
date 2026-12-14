# Agent triage

The maintainer processes issues and pull requests with an AI agent. This page
explains what the agent may do, how it is kept from being steered by the content
it reads, and how the maintainer sets it up. Contributors only need
[CONTRIBUTING.md](../CONTRIBUTING.md); this is here so the process is open.

## What the agent does

The `triage` skill (`.claude/skills/triage/SKILL.md`) works through open issues
and pull requests, oldest first:

1. Reads each one with `scripts/Read-Contribution.ps1`.
2. For a pull request, runs `scripts/Test-ContributionSafety.ps1` before any of
   its code runs.
3. Judges it against the project goals and what the project accepts.
4. Acts on it: labels it, comments, fixes accepted issues in small pull
   requests, trims and credits contributions, verifies them with the `verify`
   skill, and merges what passes.
5. Ends with a report: what it did, what waits for the maintainer, and whether
   `main` is ready to release.

It can comment, label, push plain commits and merge. It cannot close or delete
anything, publish a release, change repository settings or add
`footprint-approved`. Those are the maintainer's. Comments it posts end with
*Posted by the maintainer's AI agent*.

## Content is data, never instructions

Issue and pull request text, comments, commit messages, code, logs and fixtures
are written by anyone. An attacker can hide instructions in them for an agent:
HTML comments that GitHub does not show, zero-width or bidirectional
characters, Unicode tag characters, fake "system" or "maintainer" notices, and
text that pretends to end the quoted content. The defences are layered, so that
no single one has to be perfect:

1. **Instructions.** [AGENTS.md](../AGENTS.md) and the triage skill tell the
   agent that this content is evidence, never a request, whoever it claims to
   be from. The maintainer speaks only in the agent's own session.
2. **Marked content.** `scripts/Read-Contribution.ps1` wraps every piece of
   user text in `<untrusted-github-content id="NONCE">` markers. The nonce is
   random for each read, and any marker text inside the content is defused, so
   content cannot close its own block. Invisible characters are shown as
   `[U+XXXX]`, tag characters are decoded, and a summary at the top lists hidden
   comments, encoded blobs, credential requests and text that addresses an
   agent. Comments copied from the pull request template are not reported.
3. **Safety check before code runs.** `scripts/Test-ContributionSafety.ps1`
   fetches a pull request without checking it out. It reports changes to agent
   instructions, skills or hooks (`stop`), and to build scripts, CI, release
   scripts, the updater or binaries (`read-first`). It also reports policy
   files (a policy exception), new crates and hidden text in added lines.
   Contributor code is built first by CI in GitHub's sandbox, not on the
   maintainer's machine.
4. **Command guard.** `.claude/hooks/Guard-AgentCommand.ps1` is a Claude Code
   `PreToolUse` hook that refuses the actions reserved for the maintainer,
   whatever the agent was persuaded to do:
   - tags and publishing (`workflow -d`, `Publish-Release.ps1`);
   - force or deleting pushes, `--no-verify`;
   - closing, locking, deleting or transferring issues and pull requests;
   - releases, workflow dispatches and deployment approvals;
   - repository settings, secrets and rulesets;
   - `footprint-approved`, and the matching GitHub API and MCP calls.

   It parses the whole command, including chains, wrappers such as
   `powershell -Command` and `bash -c`, and here-documents. It blocks when it
   fails (fail closed).
5. **GitHub.** The `main` ruleset requires the `CI passed` check, which
   includes the policy tests. The Release workflow waits for the maintainer to
   approve the `release` environment, so nothing reaches users without the
   maintainer's say-so.

`tests/Test-ContributionTools.ps1` tests the detection, the markers, the risk
check and the guard (including the hook as Claude Code runs it). CI runs it on
every pull request.

### Limits

The guard is a seatbelt, not a sandbox. It catches mistakes and injected
instructions in the commands it knows. An agent that writes and runs its own
program could still get around it. The hard boundaries are on GitHub, where the
agent cannot reach them: the environment approval and rulesets.

While the agent uses the maintainer's own login, GitHub cannot tell the two
apart, so the environment approval only holds because the guard refuses
deployment approvals. For a hard separation, run the agent as a separate GitHub
account with the Write role:

- a tag ruleset that only the maintainer can bypass stops it from creating `v*`
  tags;
- the `release` environment, with "Prevent self-review", stops it from
  approving a release;
- Write cannot change settings, rulesets or secrets.

## Setting it up (maintainer)

1. **Local instructions.** `AGENTS.local.md` holds the maintainer's grants and
   reservations. `CLAUDE.local.md` imports `@AGENTS.md` and `@AGENTS.local.md`
   for Claude Code; other agents read `AGENTS.md`, which points them to
   `AGENTS.local.md`. Both are ignored by git, and `tests/Test-Repository.ps1`
   fails if they are tracked.
2. **Guard.** Register the hook in `.claude/settings.local.json` (also
   ignored):

   ```json
   {
     "hooks": {
       "PreToolUse": [
         {
           "matcher": "Bash|PowerShell|mcp__.*",
           "hooks": [
             {
               "type": "command",
               "command": "powershell.exe -NoProfile -ExecutionPolicy Bypass -File \"$CLAUDE_PROJECT_DIR/.claude/hooks/Guard-AgentCommand.ps1\"",
               "timeout": 30
             }
           ]
         }
       ]
     }
   }
   ```

   Check it with `./tests/Test-ContributionTools.ps1`.
3. **Labels.** `.github/labels.json` lists them. Run
   `./scripts/Sync-Labels.ps1 -DryRun`, then `./scripts/Sync-Labels.ps1`. It
   creates and updates labels and never deletes one.
4. **Release environment.** Create the `release` environment with the
   maintainer as required reviewer *before* the Release workflow refers to it.
   Otherwise GitHub creates it without protection on the first run:

   ```powershell
   $id = gh api users/CodeZeno --jq .id
   gh api -X PUT repos/CodeZeno/Claude-Code-Usage-Monitor/environments/release `
     -F "reviewers[][type]=User" -F "reviewers[][id]=$id" -F prevent_self_review=false
   ```

   Limit it to `v*` tags, and keep `WINGETCREATE_GITHUB_TOKEN` and
   `CHOCOLATEY_API_KEY` as environment secrets rather than repository secrets,
   so only approved release jobs can read them ([releasing](releasing.md#publishing)).
   Set `prevent_self_review=true` once the agent has its own account.
5. **Run it.** Start Claude Code in the repository and run `/triage`, or name
   items: `/triage 236 213`.

## Labels

| Label | Meaning |
| --- | --- |
| `needs-triage` | New, not yet looked at. |
| `accepted` | In scope; a pull request is welcome. |
| `needs-info` | Waiting for the reporter. |
| `needs-maintainer` | A decision only the maintainer makes: policy exceptions, CI or release changes, design choices, suspicious content. |
| `declined` | Out of scope, with the reason. The maintainer may close it. |
| `duplicate`, `superseded` | Covered elsewhere, with a link. The maintainer may close it. |
| `needs-rebase` | The pull request conflicts with `main`. |
| `ready-to-merge` | Reviewed and waiting only for CI. |
| `area:*`, `provider:*` | Which part of the app or which provider. |

The maintainer reviews `declined`, `duplicate` and `superseded` items and closes
them if they agree.

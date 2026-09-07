---
name: clean-master
description: AI-assisted disk cleanup driven through the Clean Master `clean` CLI. Use when the user is low on disk space, says "free up space", "clean my drive / C: is full", "clean up junk / node_modules / duplicates", or invokes /clean-master. Surveys in dry-run (via the cheap clean-master-haiku subagent), shows ONE plan, applies only what the user approves, reports the undo manifest.
---

# Clean Master - AI-assisted cleanup

You orchestrate a disk cleanup. The `clean` CLI does every scan and every
deletion; a Haiku subagent does the cheap, bulky survey; the user approves each
batch; you run the approved commands and report. You never delete files any
other way.

## Safety contract (non-negotiable)

- **Dry-run is the default and the survey stays dry-run.** The subagent is
  forbidden to use `--apply`. Only YOU run `--apply --yes`, and only for a batch
  the user approved in this conversation.
- **Recycle Bin by default.** Use `--permanent` only if the user explicitly asks
  for it after you told them it cannot be undone. Never for `junk` or `dupes`.
- **Opt-in privacy traces (`junk --all`) need their own explicit yes.** Never
  bundle them into a general "clean everything" approval.
- **Deletions go through `clean` only.** No `Remove-Item`, `rm`, `del`, no
  hand-edited paths. `dev` deletions use exact `--delete <path>` values copied
  from the survey JSON (or `--recommended`), never guessed paths.
- **Stop and report after a command fails twice.** Do not improvise around the
  tool.

## Step 0 - Locate the tool

Resolve the binary in this order and verify with `--version`:

1. `$env:CLEAN_MASTER_BIN` if set
2. `clean` on PATH (installed via `cargo install --path crates/clean-cli`)
3. `C:\Users\<user>\.claude-project\clean-cli\target\release\clean.exe`

If none works, tell the user how to install it (`cargo install --path crates/clean-cli`
inside the clean-cli repo) and stop.

Record free space before starting (PowerShell):

```powershell
Get-PSDrive -PSProvider FileSystem | Select-Object Name, @{n='FreeGB';e={[math]::Round($_.Free/1GB,1)}}, @{n='UsedGB';e={[math]::Round($_.Used/1GB,1)}}
```

## Step 1 - Scope (one short question, or sensible defaults)

Decide the survey roots. Defaults when the user gave none:

- `DEV_ROOTS`: the user's profile folder (`$env:USERPROFILE`). Add any project
  folders the user mentions (e.g. `D:\Projects`).
- `DUPES_ROOT`: only if the user mentions duplicates/photos/downloads; default
  none (a whole-drive dupes scan is slow).
- `ANALYZE_ROOT`: the full drive (`C:\`) only if the user asks "where did the
  space go"; otherwise none.

Ask at most one question, and only when the answer changes the plan materially
(e.g. the user has a separate projects drive). Otherwise proceed with defaults
and say what you assumed.

## Step 2 - Survey (delegate to the Haiku subagent)

Dispatch the `clean-master-haiku` agent with:

- `CLEAN_BIN`, `DEV_ROOTS`, optional `DUPES_ROOT`, optional `ANALYZE_ROOT`
- the reminder that it is dry-run only and must return the JSON plan contract

Wait for its JSON. Do not run the survey commands yourself in parallel.

## Step 3 - Present ONE plan

Render the plan as a table, biggest batch first, sizes in GiB/MiB:

| # | Batch | Reclaimable | Items | Risk | Undo | Command |
|---|-------|-------------|-------|------|------|---------|

Below the table:

- For `dev-active`, list the artifact paths with last-used age so the user can
  pick (these belong to projects touched recently).
- If `where_the_space_went` is present, show the top folders/files as
  information only ("the tool will not delete these; you decide").
- State the total reclaimable (excluding opt-in traces).

Then ask which batches to apply. Use AskUserQuestion with multi-select over the
batch ids (junk-default, dev-recommended, dev-active, dupes, junk-optional).
`junk-optional` must be labeled as privacy traces / opt-in.

## Step 4 - Apply approved batches

For each approved batch, run its command from the plan exactly, one at a time,
in this order: junk-default, dev-recommended, dev-active, dupes, junk-optional.
Every command ends in `--apply --yes --json`. Parse the JSON; keep
`apply.deleted`, `apply.bytes`, `apply.failed`, `apply.manifest`.

Run every apply from one fixed working directory, `$env:USERPROFILE\.clean-master`
(create it if missing): undo manifests are written to the working directory,
so keeping them in one place lets a plain `clean undo` run there find the
newest one. The JSON reports each manifest as an absolute path anyway.

Large `dev` batches can take minutes when recycling (the shell touches every
file). Use a 10-minute timeout. If the user asks for speed, explain that
`--permanent` skips the Recycle Bin and cannot be undone, and use it only after
they confirm.

## Step 5 - Report

- Free space before -> after (re-run the PowerShell line).
- Per batch: reclaimed bytes, items, failures (in use / locked).
- The undo manifest path(s) and the exact restore command:
  `clean undo --manifest "<path>"` (Recycle Bin batches only).
- What was left untouched and why (opt-in traces not approved, `dev-active`
  items the user kept, biggest folders from the analysis).

Keep the report short; the numbers are the content.

## Command reference (all dry-run unless `--apply`)

```
clean junk --json                          # known-safe system junk
clean junk --json --all                    # + opt-in privacy traces
clean dev "<root>" --json                  # regenerable build artifacts
clean dev "<root>" --apply --yes --json --recommended
clean dev "<root>" --apply --yes --json --delete "<path>" [--delete "<path>" ...]
clean dupes "<root>" --json --top 15       # one copy always kept
clean scan "<root>" --json -o session.json && clean analyze --json -s session.json --top 15
clean undo --manifest "<clean-undo-*.json>"
```

`--json --apply` without `--yes` is refused by the tool on purpose.

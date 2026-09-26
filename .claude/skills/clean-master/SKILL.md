---
name: clean-master
description: AI-assisted disk cleanup driven through the Clean Master `clean` CLI. Use when the user is low on disk space, says "free up space", "clean my drive / C: is full", "clean up junk / caches / node_modules / installers / duplicates", or invokes /clean-master. Surveys in dry-run (via the cheap clean-master-haiku subagent), shows ONE plan, applies only what the user approves, reports free space before/after and the undo manifest.
---

# Clean Master - AI-assisted cleanup

You orchestrate a disk cleanup. The `clean` CLI does every scan and every
deletion; a Haiku subagent does the cheap, bulky survey; the user approves each
batch; you run the approved commands and report. You never delete files any
other way.

## Safety contract (non-negotiable)

- **The survey stays dry-run.** The subagent is forbidden every apply flag.
  Only YOU run `--apply --yes`, and only for batches approved in this
  conversation.
- **Irreversible actions are named as such before approval.** Caches are
  removed permanently (their owners rebuild them); `dev --permanent` cannot be
  undone; emptying the Recycle Bin is permanent AND ends undo for every
  earlier recycled cleanup. Everything else goes to the Recycle Bin.
- **Opt-in batches need their own explicit yes**: privacy traces
  (`junk --all`), expensive caches (models, browsers, Maven/Go/NuGet repos),
  emptying the Recycle Bin. Never bundle them into "clean everything".
- **Deletions go through `clean` only.** No `Remove-Item`, `rm`, `del`.
  `dev` deletions use exact `--delete <path>` values from the survey JSON
  (or `--recommended`); `caches` uses `--only <ids>` from the survey.
- **One heavy command at a time, and no probing while it runs.** On
  2026-09-20 a junk apply and a dev apply ran in parallel while recursive
  `Get-ChildItem` probes enumerated the Recycle Bin: the machine stopped
  responding and the dev batch deleted nothing. Run applies strictly one
  after another; check progress only by waiting for the command to finish.
- **The user's whitelist is honored by the tool** (`clean whitelist`); report
  whitelisted items as skipped, never work around them.
- **Stop and report after a command fails twice.**

## Step 0 - Locate the tool

Resolve and verify with `--version`: `$env:CLEAN_MASTER_BIN`, then `clean` on
PATH, then `<repo>\target\release\clean.exe`. If none works, tell the user to
run `cargo install --path crates/clean-cli` in the clean-cli repo and stop.

Record free space:

```powershell
Get-PSDrive -PSProvider FileSystem | Where-Object Free | Select-Object Name, @{n='FreeGB';e={[math]::Round($_.Free/1GB,1)}}
```

If free space is under ~2 GB, say so first: the fastest safe wins are then
the Recycle Bin (if it holds data) and caches, which need no rescan.

## Step 1 - Scope (one short question, or defaults)

- `DEV_ROOTS`: `$env:USERPROFILE` plus any project folders the user names.
- `DUPES_ROOT`: only if the user mentions duplicates/photos/downloads.
- `ANALYZE_ROOT`: only if the user asks where the space went.

Ask at most one question, and only when it changes the plan materially.

## Step 2 - Survey (delegate to the Haiku subagent)

Dispatch `clean-master-haiku` with `CLEAN_BIN`, `DEV_ROOTS`, optional roots,
and `SCRATCH` (your scratchpad directory). Wait for its JSON plan. Do not run
survey commands yourself in parallel.

## Step 3 - Present ONE plan

Table, biggest batch first, sizes in GiB/MiB:

| # | Batch | Reclaimable | Items | Undo | Command |
|---|-------|-------------|-------|------|---------|

Below it:

- `caches-default` / `caches-optin`: list the cache ids with sizes and the
  cleaner (tool command or direct removal) and each opt-in cache's note.
- `dev-active`: the artifact paths with last-used age.
- Dev batches over 50,000 files: explain the choice - `--permanent` (minutes,
  regenerable, no undo) or `--recycle` (can take an hour or more on this kind
  of machine, and the data keeps using disk until the bin is emptied).
- `system_report` (hibernation file, Windows.old, update caches, WinSxS):
  information only - the user runs those elevated commands if they want.
- Total reclaimable excluding opt-in batches.

Ask with AskUserQuestion (multi-select) which batches to apply; label opt-in
and permanent batches as such. For big dev batches ask the permanent/recycle
question in the same prompt.

## Step 4 - Apply approved batches

From the fixed working directory `$env:USERPROFILE\.clean-master` (create it),
strictly one at a time, in this order:

1. junk-default  2. caches-default  3. dev-recommended  4. dev-active
5. installers  6. dupes  7. caches-optin  8. junk-optional
9. recycle-bin (last: it ends undo for everything recycled above)

Use each batch's command exactly, add `--permanent` or `--recycle` to dev
commands per the user's answer. Every command ends in `--json`. Parse
`apply.deleted`, `apply.bytes`, `apply.failed`, `apply.skipped`,
`apply.manifest`, `apply.free_after` (caches: `apply.results[]`,
`apply.reclaimed_bytes`). Allow up to 10 minutes per command.

## Step 5 - Report

- Free space before -> after (the tool's `free_before`/`free_after`, or the
  PowerShell line).
- Per batch: reclaimed bytes, items, failures (in use) and skips (whitelisted,
  protected by Git, app busy).
- Recycle Bin batches: the undo manifest and `clean undo --manifest "<path>"`.
- What was left and why, plus the system report commands if relevant.
- `clean history` shows the log of every cleanup afterwards.

## Command reference (all dry-run unless `--apply` / `--empty-recycle-bin`)

```
clean junk --json [--all]
clean caches --json [--all] [--only id1,id2]
clean installers --json [--older-than 7] [--delete <path>]...
clean sys --json                         # report; --empty-recycle-bin --yes to empty
clean dev "<root>" --json
clean dev "<root>" --apply --yes --json (--recommended | --delete "<path>"...) [--permanent | --recycle]
clean dupes "<root>" --json --top 15
clean scan "<root>" --json -o session.json && clean analyze --json -s session.json --top 15
clean undo [--manifest "<clean-undo-*.json>"]   # newest restorable by default
clean history [--json]
clean whitelist [--add <path-or-glob>] [--remove <entry>]
```

`--json --apply` without `--yes` is refused by the tool on purpose.

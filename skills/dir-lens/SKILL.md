---
name: dir-lens
description: Explain Windows disk space usage, software registration changes, directory purposes and growth using DirLens (dir-lens-cli). Use when the user asks what is using space, what changed between snapshots, or what to check before managing caches, downloads, AI models or developer artifacts.
---

# DirLens Skill (Windows)

DirLens analyzes Everything index snapshots, Windows software registrations, Known Folders and rules. The CLI reads existing data. Neither the desktop app nor the CLI modifies the files being analyzed.

## 1. Safety and evidence

- When the user asks about freeing space, explain what each directory contains and what could be lost. Include maintenance commands only when provided for that item, along with their prerequisites.
- Treat a partial size as a lower bound and an unindexed size as unknown.
- Use Everything through DirLens or a published snapshot. Never walk drives, enumerate directories, or probe paths in bulk to fill missing index data. Use `explain` only for a specific user-selected item.
- Report unknowns, conflicts and incomplete process checks. Keep rule and registration evidence separate from inference. Never execute maintenance commands or delete or move analyzed files.
- Use snapshot attributes for compatibility links. A path-only `explain` cannot identify reparse points. Never infer that credentials exist from a directory name or read secrets to verify a rule.
- Treat `bytes` as logical size. Do not infer reclaimable space from cloud flags or compressed, sparse, offline or reparse-point entries. Do not add nested directory totals or overlapping reports.

## 2. Preflight Check

Run `dir-lens-cli status --json` first (read-only; safe even while `dir-lens.exe` GUI is open):
- If `dbExists` is `false` or a target drive has no `"complete"` snapshot, ask the user to open **DirLens 目录镜**, ensure **Everything** is running, and click **「采集快照」** on that drive.
- Note: `dir-lens-cli explain <path>` and `dir-lens-cli rules` work **without** a snapshot database.

## 3. Command Routing

| User asks | Run first | Notes |
|---|---|---|
| "What drives/snapshots are available?" | `dir-lens-cli status --json` | Read-only check of data dir, drive free space, and snapshot history |
| "What can I safely clean / free up space?" | `dir-lens-cli insights --drive <C:\> --json` | Lists four categories, hotspots and download matches. Check both download statuses and warnings. |
| "What is using my disk / inside folder X?" | `dir-lens-cli analyze --drive <C:\> --path "<DIR>" --json` | Sorted largest-first from snapshot with `attributeFlags` and rule attributions |
| "What is this folder / can I delete it?" | `dir-lens-cli explain "<PATH>" [--file] --json` | Returns rule explanation, risk level, active owner processes and maintenance suggestions without reading the target |
| "Which dev projects use the most space?" | `dir-lens-cli dev-projects --drive <C:\> --json` | Non-overlapping parent grouping of `node_modules`, `target`, `.venv`, `dist`, etc. |
| "What filled up my disk recently?" | `dir-lens-cli growth --drive <C:\> --json` | Compares the two latest complete same-volume snapshots |
| "Any leftovers from uninstalled apps?" | `dir-lens-cli residue --drive <C:\> --json` | Reports missing registration matches and live process or service hints. A name change can also explain a missing match. |
| "Search DirLens knowledge base" | `dir-lens-cli rules --search "<TERM>" --json` | Searches built-in and user rules. Check `builtinTotal` for the running version. |

## 4. Interpreting categories

Use the supplied `title`, `purpose`, `precondition` and `riskLevel`. The four legacy tier IDs and their display order are stable for client compatibility. A category or a file's age alone cannot establish that it is safe to remove.

1. **Browser caches** include specific code and GPU caches. Confirm the owner has exited and review the item conditions.
2. **Other caches, logs and builds** may include dependency stores, temporary files and diagnostic history. Logs and crash dumps can be irreplaceable.
3. **Review downloads** matched by indexed modification date. The two groups cover `.msi` candidates at least 14 days old and downloads at least 90 days old. Both exclude `.exe`. File extensions alone cannot verify installers.
4. **Use dedicated tools** for Windows.old, WSL and container disks, or local AI model stores. Never recommend removing the underlying directories or virtual disks directly.

See [references/windows.md](references/windows.md) for full CLI flags and JSON schemas.

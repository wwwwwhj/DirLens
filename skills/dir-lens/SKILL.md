---
name: dir-lens
description: Read-only Windows disk space analysis, explanation, growth audit, and regret-ranked cleanup recommendations using DirLens (dir-lens-cli). Use when the user asks what is using disk space, whether a folder/cache/AI directory can be safely cleaned, what grew between snapshots, or which developer artifacts and old installers can be removed safely.
---

# DirLens Skill (Windows)

DirLens is a **100% read-only** Windows disk analyzer and maintenance advisor powered by Everything index snapshots, Windows software registrations, Known Folders, and built-in rules.

## 1. Strict Safety Boundaries

1. **Read-only guarantee**: Neither `dir-lens.exe` nor `dir-lens-cli.exe` deletes, moves, recycles, or modifies user files. Never claim that DirLens deleted anything.
2. **Never delete silently**: When the user asks to clean space, present DirLens's regret-ranked recommendations, active process checks, and official tool commands (`pnpm store prune`, `uv cache clean`, `docker system prune`, `dism`, etc.) for explicit user confirmation first.
3. **Verify before quoting reclaimable space**:
   - Check `sizeState`: `"partial"` or `"not_indexed"` is a lower bound or unknown, not total usage.
## 1. Safety and evidence

- Use Everything through DirLens or a published snapshot. Never walk drives, enumerate directories, or probe paths in bulk to fill missing index data. Use `explain` only for a specific user-selected item.
- Report unknowns, conflicts and incomplete process checks. Keep rule and registration evidence separate from inference. Never execute maintenance commands or delete or move analyzed files.
- Use snapshot attributes for compatibility links. A path-only `explain` cannot identify reparse points. Never infer that credentials exist from a directory name or read secrets to verify a rule.
- Treat `bytes` as logical size. Do not infer reclaimable space from cloud flags or compressed, sparse, offline or reparse-point entries. Do not add nested directory totals or overlapping reports.

## 2. Preflight Check

Run `dir-lens-cli status --json` first (read-only; safe even while `dir-lens.exe` GUI is open):
- If `dbExists` is `false` or a target drive has no `"complete"` snapshot, ask the user to open **DirLens 目录镜**, ensure **Everything** is running, and click **「采集目录」** on that drive.
- Note: `dir-lens-cli explain <path>` and `dir-lens-cli rules` work **without** a snapshot database.

## 3. Command Routing

| User asks | Run first | Notes |
|---|---|---|
| "What drives/snapshots are available?" | `dir-lens-cli status --json` | Read-only check of data dir, drive free space, and snapshot history |
| "What can I safely clean / free up space?" | `dir-lens-cli insights --drive <C:\> --json` | Returns four review tiers, hotspots and indexed download candidates. Check both report statuses and warnings. |
| "What is using my disk / inside folder X?" | `dir-lens-cli analyze --drive <C:\> --path "<DIR>" --json` | Sorted largest-first from snapshot with `attributeFlags` and rule attributions |
| "What is this folder / can I delete it?" | `dir-lens-cli explain "<PATH>" [--file] --json` | Returns rule explanation, risk level, active owner processes and maintenance suggestions without reading the target |
| "Which dev projects use the most space?" | `dir-lens-cli dev-projects --drive <C:\> --json` | Non-overlapping parent grouping of `node_modules`, `target`, `.venv`, `dist`, etc. |
| "What filled up my disk recently?" | `dir-lens-cli growth --drive <C:\> --json` | Compares the two latest complete same-volume snapshots |
| "Any leftovers from uninstalled apps?" | `dir-lens-cli residue --drive <C:\> --json` | Compares registration baseline + live process/service hints (advisory only) |
| "Search DirLens knowledge base" | `dir-lens-cli rules --search "<TERM>" --json` | Searches built-in and user rules. Check `builtinTotal` for the running version. |

## 4. Regret-Based Decision Hierarchy

Use `rank`, `title`, `precondition` and `riskLevel`. Legacy tier IDs are stable for client compatibility.

1. **Low-risk local caches** include explicitly identified browser code and GPU caches. Confirm the owner has exited and review the item conditions.
2. **Check prerequisites** for dependency stores, build outputs, temporary files and diagnostic history. Logs and crash dumps can be irreplaceable. Only show a maintenance command when `explain` supplies it for that item. Include its scope and conditions.
3. **Review downloads** matched by indexed modification date. The two groups cover `.msi` candidates at least 14 days old and downloads at least 90 days old. Both exclude `.exe`. File extensions alone cannot verify installers.
4. **Use dedicated tools** for Windows.old, WSL and container disks, or local AI model stores. Never recommend removing the underlying directories or virtual disks directly.

See [references/windows.md](references/windows.md) for full CLI flags and JSON schemas.

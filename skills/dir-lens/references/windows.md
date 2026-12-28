# DirLens CLI Reference (Windows)

`dir-lens-cli.exe` is a read-only Windows console companion bundled alongside `dir-lens.exe`. A single read transaction keeps the snapshot data in each response consistent. SQLite may create WAL sidecar files. The CLI never modifies analyzed files or executes maintenance commands.

## Global Options

| Flag | Description |
|---|---|
| `--drive <C:\>` | Target drive root (`C`, `C:`, or `C:\`). Defaults to `C:\` or the first drive with a complete snapshot. |
| `--data-dir <PATH>` | Override the configuration directory. Otherwise use `DIR_LENS_DATA_DIR` when set, then the portable executable's adjacent `data` folder or the installed app's `%LOCALAPPDATA%\DirLens`. The CLI follows the published `storage.json` pointer and checks the destination identity. |
| `--json` | Emit compact JSON (default). |
| `--pretty` | Emit pretty-printed JSON. |
| `-h`, `--help` | Print help text and exit `0`. |
| `-V`, `--version` | Print version and exit `0`. |

## Exit Codes

- `0`: Success.
- `1`: Runtime/data error (e.g., `database_missing`, `snapshot_missing`, `insufficient_snapshots`, `node_missing`). Error JSON `{ "error": { "code", "detail" } }` is written to `stderr`.
- `2`: Invalid CLI arguments (`cli_args`).

## Subcommands & JSON Outputs

### `status`
```powershell
dir-lens-cli status --json
```
Returns `{ version, readonly: true, configDir, dataDir, isDefaultDataDir, dbExists, drives: [{ drive, snapshots }] }`.

### `analyze`
```powershell
dir-lens-cli analyze --drive C:\ [--path "C:\Users\Me\AppData\Local"] [--limit 50] --json
```
Returns `{ scanStatus: "complete" | "partial", snapshot, parentPath, entries: [{ id, name, path, bytes, sizeState, modified, attributes, attributeFlags, attribution, ... }] }`.
- Use an absolute local drive path. A conflicting `--drive` or a UNC path returns a structured error. Snapshot commands require the currently mounted volume identity.
- `--limit` is clamped to `1..=200` (default `50`).

### `explain`
```powershell
dir-lens-cli explain "C:\Users\Me\.local\share\claude\versions" [--file] --json
```
Works even without a snapshot DB. Returns:
- `attribution`: rule match, software candidates, `systemScope`, `junkClass`, `deletability`, `riskLevel`, `summary`, `impact`, `precondition`, `evidence`.
- `runtime`: `{ attributes, allocatedBytes, msiVerified, cacheDirTag, activeProcesses, processCheckIncomplete, commands }`.
  - `existsOnDisk`, `runtime.allocatedBytes`, `runtime.msiVerified` and `runtime.cacheDirTag` are `null`. The command never opens the target or its ancestors. Without indexed attributes, `attributes.raw` is `null` and no flags can be confirmed.
  - `processCheckIncomplete` means absence of an active process cannot be confirmed.

### `insights`
```powershell
dir-lens-cli insights --drive C:\ --json
```
Returns `{ snapshotId, scope, generatedAt, sizeBasis, warnings, regretTiers[4], hotspots[], oldInstallers, oldDownloads }`.
- Download reports use the snapshot file list when available. Only a current snapshot covering Downloads without a complete file list falls back to the live index. This requires the adjacent `vendor/everything/Everything64.dll` and an available Everything instance. No directory traversal or bulk file checks are performed.
- Check `oldInstallers.status`, `oldDownloads.status` and `warnings` before interpreting counts. `complete` includes a valid empty result, `partial` includes truncation or incomplete indexed fields, and `skipped` or `failed` gives no reliable total.
- Both reports exclude `.exe`. Indexed `.msi` candidates use a 14-day modification cutoff without reading file headers. Historical downloads use 90 days. `knownBytes` is logical size. `localBytes` estimates local usage excluding cloud placeholders and can be `null`.
- Snapshot-based tiers and hotspots remain available when live checks are unavailable. Tier IDs are stable. Directory items may include a `purpose` field. Use the supplied titles and conditions for display. A group label or a byte total cannot establish whether a file is safe to remove.

### `dev-projects`
```powershell
dir-lens-cli dev-projects --drive C:\ [--limit 50] --json
```
Returns `{ snapshotId, scope, projects: [{ path, node, count, incomplete, bytes }] }`.

### `growth`
```powershell
dir-lens-cli growth --drive C:\ [--search <term>] --json
```
Compares the two most recent complete same-volume snapshots. Returns `{ before, after, comparison: { volumeDeltaBytes, directoryNetBytes, rootFileNetBytes, unexplainedBytes, rootFiles, directoryGrowth, directoryDecline, visibleOnce, softwareGrowth, softwareDecline, coverage } }`.

Check `rootFiles` for changes such as `pagefile.sys`. Entries include the full path in `name` and an optional `systemFile` label. A file visible only once contributes its signed listed size. A change in index coverage can also explain one-sided visibility. If either manifest is incomplete, `rootFiles` and its net are null. The residual subtracts the directory and root-file nets from the volume delta and is null if any input is unknown. Search filters rows only.

### `residue`
```powershell
dir-lens-cli residue --drive C:\ [--no-process-check] --json
```
Uses the previous complete snapshot from the same volume and source. Candidates have an earlier registration, no match in the current catalog and directories in the current snapshot. A missing match can reflect a name change or a shared component. An incomplete catalog suppresses candidates. Returns `{ snapshotId, baselineSnapshotId, catalogIncomplete, hintsIncomplete, candidates: [{ id, name, directoryCount, bytes, pathOnly, runningProcess, matchingService }] }`.

### `rules`
```powershell
dir-lens-cli rules [--search <term>] [--category <category>] [--limit 100] --json
```
Returns `{ ruleVersion, builtinTotal, customTotal, matchedBuiltin, matchedCustom }`.

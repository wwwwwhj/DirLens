# DirLens CLI Reference (Windows)

`dir-lens-cli.exe` is a read-only Windows console companion bundled alongside `dir-lens.exe`. A single read transaction keeps the snapshot data in each response consistent. SQLite may create WAL sidecar files. The CLI never modifies analyzed files or executes maintenance commands.

## Global Options

| Flag | Description |
|---|---|
| `--drive <C:\>` | Target drive root (`C`, `C:`, or `C:\`). Defaults to `C:\` or the first drive with a complete snapshot. |
| `--data-dir <PATH>` | Override DirLens config/data directory (defaults to `%USERPROFILE%\.dir-lens` or `DIR_LENS_DATA_DIR`, following the published `storage.json` pointer and checking the destination identity). |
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
  - `attributes.cloudPlaceholder` is `true` when `RECALL_ON_OPEN` (`0x40000`) or `RECALL_ON_DATA_ACCESS | OFFLINE` (`0x401000`) is set.
  - `allocatedBytes` is available only for a selected sparse or compressed file with a verified allocation. Unknown, cloud and reparse-point cases return `null`.
  - `msiVerified` records an optional header check for the selected `.msi` file. A verified header does not establish safety.
  - `processCheckIncomplete` means absence of an active process cannot be confirmed.
  - `cacheDirTag` checks `CACHEDIR.TAG` signature `8a477f597d28d172789f06886806bc55` without following symlinks.

### `insights`
```powershell
dir-lens-cli insights --drive C:\ --json
```
Returns `{ snapshotId, scope, generatedAt, sizeBasis, warnings, regretTiers[4], hotspots[], oldInstallers, oldDownloads }`.
- Live download reports require the adjacent `vendor/everything/Everything64.dll`, an available Everything index and a current snapshot covering Downloads. No directory traversal or bulk file checks are performed.
- Check `oldInstallers.status`, `oldDownloads.status` and `warnings` before interpreting counts. `complete` includes a valid empty result, `partial` includes truncation or incomplete indexed fields, and `skipped` or `failed` gives no reliable total.
- Both reports exclude `.exe`. Indexed `.msi` candidates use a 14-day modification cutoff without reading file headers. Historical downloads use 90 days. `knownBytes` is logical size. `localBytes` estimates local usage excluding cloud placeholders and can be `null`.
- Snapshot-based tiers and hotspots remain available when live checks are unavailable. Tier IDs are stable. Use the supplied titles and conditions for display.

### `dev-projects`
```powershell
dir-lens-cli dev-projects --drive C:\ [--limit 50] --json
```
Returns `{ snapshotId, scope, projects: [{ path, node, count, incomplete, bytes }] }`.

### `growth`
```powershell
dir-lens-cli growth --drive C:\ [--search <term>] --json
```
Compares the two most recent complete same-volume snapshots. Returns `{ before, after, comparison: { directoryNetBytes, directoryGrowth, directoryDecline, visibleOnce, softwareGrowth, softwareDecline, coverage } }`.

### `residue`
```powershell
dir-lens-cli residue --drive C:\ [--no-process-check] --json
```
Compares current vs prior same-volume snapshot software registrations. Returns `{ snapshotId, baselineSnapshotId, catalogIncomplete, hintsIncomplete, candidates: [{ id, name, directoryCount, bytes, pathOnly, runningProcess, matchingService }] }`.

### `rules`
```powershell
dir-lens-cli rules [--search <term>] [--category <category>] [--limit 100] --json
```
Returns `{ ruleVersion, builtinTotal, customTotal, matchedBuiltin, matchedCustom }`.

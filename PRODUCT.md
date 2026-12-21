# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Windows x64 power users, developers, and technical operators who manage local disk space across system and data volumes. They use the tool periodically when drives fill up, when auditing unfamiliar application/AI-model caches, or when comparing disk growth over time, expecting immediate scanability and safe, transparent cleanup decisions.

## Product Purpose

「DirLens 目录镜」(dir-lens, formerly 目录说明器 / Folder Inspector) is a local Windows x64 disk-usage analyzer that offers maintenance advice. It reads directories and direct child files from Everything's existing index and pairs them with Windows software registrations, Known Folders, and 564 built-in rules (plus user-authored custom rules) to explain each directory's origin, purpose, deletion risk, Win32 file attributes (cloud placeholders, sparse/compressed allocation, reparse points), active owner processes, `CACHEDIR.TAG` markers, and copyable official cleanup commands—turning raw storage sizes into trustworthy decisions. It also ships a read-only JSON CLI (`dir-lens-cli`) and Agent Skill (`skills/dir-lens/`).

## Positioning

DirLens 目录镜 explains why a folder exists and how to maintain it. It covers developer and AI tool layouts and tracks logical growth across snapshots. Users can open a directory in Windows File Explorer to inspect it, keep only a minimal bootstrap pointer on the system drive while migrating settings, custom rules, snapshot databases, logs, and WebView2 caches together to another local drive, and filter same-size large-file candidates from Everything's index. The app never runs selected files or moves, recycles, or deletes analyzed content.

## Operating Context

- Offline Windows x64 desktop application built with Tauri 2 (WebView2), React 19, TypeScript, Vite, TanStack Query/Virtual, and Ant Design 6.
- Default window size `1400×880`, minimum `760×580`.
- Strict local CSP (`default-src 'self' tauri:; connect-src ipc: http://ipc.localhost; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; frame-src 'none'`) — zero external network requests, CDN fonts or remote assets.
- Six analysis views: 目录树 (Directory Tree), 垃圾与缓存 (Junk & Cache), 按软件 (By Software), 开发环境 (Development), 空间分析 (Explore), 快照对比 (Snapshot Growth), plus 设置 (Settings, integrating 软件解释 Rules Manager) and a toggleable Detail Inspector with maintenance advice.
- High-density desktop usage across both dark and light ambient environments; users switch between themes freely and inspect thousands of virtualized rows with keyboard and mouse.

## Capabilities and Constraints

- Preserve all existing backend Rust/Tauri IPC contracts (`src-tauri/`), data semantics, keyboard shortcuts, and core workspace views.
- Both dark and light themes must be equally crafted with strong contrast and cohesive component styling.
- UI layout, navigation hierarchy, toolbar density, component shells (including replacing or restyling mismatched Ant Design controls), and motion language may be substantially refactored to eliminate stacked-bar clutter and visual fragmentation.
- Use only the Everything index and its snapshots to discover entries and aggregate sizes. Never walk a volume or probe individual paths in bulk to fill gaps. Report missing sizes as unknown (`--`).
- Download reports use indexed names and modification dates. Verify a file header, local allocation, or cache marker only on explicit selection. Keep diagnostic history out of the low-risk cache tier. Present the scope and prerequisites of maintenance commands without running them.

## Brand Commitments

- Product name: DirLens 目录镜 (`dir-lens`).
- Character: Professional precision workbench — high information density, disciplined data order, restrained tactile finish, crisp feedback, and calm authority across both dark and light themes.

## Evidence on Hand

- Production frontend in `src/` (`main.tsx`, `Inventory.tsx`, `Inspector.tsx`, `Explore.tsx`, `GrowthView.tsx`, `RulesManager.tsx`, `SettingsPage.tsx`, `WindowControls.tsx`, `style.css`, `zh.ts`).
- Production Rust backend in `src-tauri/src/` (including `dir-lens-cli` in `src-tauri/src/bin/dir-lens-cli.rs`), 564 built-in rules in `rules/`, Agent Skill in `skills/dir-lens/`, and Scoop/WinGet manifests in `packaging/`.
- Verification documentation in `docs/verification/windows.md` and progress log in `docs/progress.md`.

## Product Principles

1. **Clarity before action:** Provenance, risk level, and maintenance prerequisites must be immediately scannable alongside the File Explorer shortcut.
2. **Maximum data viewport:** Chrome, filters, and navigation stay compact and structured so the virtualized directory tree and comparison tables own the screen.
3. **Unified tactile craft:** Every control—buttons, selects, pills, trees, meters, drawers, modals—speaks one cohesive visual and motion vocabulary with zero stock-library clash.
4. **Purposeful motion only:** Transitions clarify spatial continuity, disclosure, loading state, and interaction feedback without slowing down routine operation.
5. **Honest offline precision:** Zero remote dependencies, crisp tabular numerics, deterministic states, and accessible contrast in both themes.

## Accessibility & Inclusion

- Full keyboard navigation in the virtualized treegrid (arrow keys, expand/collapse, selection, focus-visible indicators).
- Minimum WCAG AA contrast (≥4.5:1 body text, ≥3:1 large text and UI indicators) across both dark and light themes.
- Respect `prefers-reduced-motion` by toning down spatial travel while preserving meaningful state feedback.

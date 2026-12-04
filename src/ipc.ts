import {invoke} from '@tauri-apps/api/core';

export type Purpose = 'program' | 'configuration' | 'user_data' | 'dependency_store' |
  'build_output' | 'cache' | 'log' | 'temporary' | 'installer_recovery' | 'mixed' | 'unknown';
export type Level = 'strong_evidence' | 'supported' | 'heuristic' | 'conflicting' | 'unknown';
export type Strategy = 'protected' | 'official_tool_only' | 'manual_review' | 'explain_only';
export type ApiError = {code: string; detail: string};
export type Provider = {state: string; sdkLoaded: boolean; version: string | null; folderSize: boolean | null; attributes: boolean | null; dbLoaded: boolean | null; instance: string; error: ApiError | null};
export type Snapshot = {id: number; scope: string; started: number; finished: number | null; source: string; state: string; count: number; revision: number; sizeIndexed: boolean; attributesIndexed: boolean; current: boolean};
export type Job = {id: number; kind: string; state: string; scope: string | null; started: number; finished: number | null; snapshotId: number | null; downloaded: number; listedTotal: number | null; firstBatchMs: number | null; error: ApiError | null};
export type Evidence = {kind: string; source: string; version: string | null; observed: number; explanation: string; scope: string};
export type Candidate = {id: string; name: string; level: Level};
export type Directory = {id: number; name: string; path: string; bytes: string | null; sizeState: string; attributes: number | null; hasChildren: boolean; attribution: {ownerLevel: Level; purposeLevel: Level; purpose: Purpose; strategy: Strategy; candidates: Candidate[]; evidence: Evidence[]; conflicts: string[]}};
export type Annotation = {note: string; owner: string; purpose: Purpose | null; ignored: boolean};
export type SavedAnnotation = {annotation: Annotation; revision: number; observed: number; needsConfirmation: boolean};
export type Detail = {directory: Directory; annotation: SavedAnnotation | null; observed: number; access: string};
export type View = {parent: number | null; search: string; sort: 'name' | 'largest'; mode: 'branch' | 'all' | 'unexplained'; purpose: Purpose | null; software: string | null; missingSize: boolean};
export type Cursor = {snapshotId: number; revision: number; view: View; offset: number};
export type Page = {snapshot: Snapshot; rows: Directory[]; next: Cursor | null};
export type Summary = {snapshot: Snapshot; groups: [string, string, number][]; coverage: string};
export type SoftwarePage = {observed: number; records: {id: string; name: string; publisher: string | null; version: string | null; installation: string | null; sources: string[]}[]; total: number; limitations: string[]};
export type AppData = {path: string; cacheBytes: string; logBytes: string; managedBytes: string; complete: boolean};
export type Export = {path: string; count: number};

export const api = {
  provider: () => invoke<Provider>('get_provider_status'),
  start: (scope: string) => invoke<number>('start_inventory', {scope}),
  snapshots: (scope: string) => invoke<Snapshot[]>('list_snapshots', {scope}),
  job: (jobId: number) => invoke<Job>('get_job_status', {jobId}),
  cancel: (jobId: number) => invoke<Job>('cancel_job', {jobId}),
  page: (snapshot: Snapshot, view: View, cursor: Cursor | null, limit = 200) =>
    invoke<Page>('query_directories', {snapshotId: snapshot.id, revision: snapshot.revision, view, cursor, limit}),
  detail: (snapshotId: number, nodeId: number) => invoke<Detail>('get_directory_detail', {snapshotId, nodeId}),
  summary: (snapshotId: number, software: boolean) => invoke<Summary>('get_summary', {snapshotId, software}),
  software: (offset: number, search: string) => invoke<SoftwarePage>('list_software', {offset, search}),
  refreshSoftware: () => invoke<number>('refresh_software_catalog'),
  annotation: (snapshotId: number, nodeId: number, expectedRevision: number, annotation: Annotation) =>
    invoke<SavedAnnotation>('set_user_annotation', {snapshotId, nodeId, expectedRevision, annotation}),
  export: (snapshot: Snapshot, selection: number[], format: 'json' | 'csv') =>
    invoke<Export | null>('export_report', {snapshotId: snapshot.id, revision: snapshot.revision, selection, format}),
  data: () => invoke<AppData>('get_app_data_status'),
  clear: () => invoke<void>('clear_analysis_cache'),
};

export const branchView = (parent: number | null): View => ({parent, search: '', sort: 'name', mode: 'branch', purpose: null, software: null, missingSize: false});

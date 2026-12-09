import {invoke} from '@tauri-apps/api/core';

export type Purpose = 'program' | 'configuration' | 'user_data' | 'dependency_store' |
  'build_output' | 'cache' | 'log' | 'temporary' | 'installer_recovery' | 'mixed' | 'unknown';
export type Level = 'strong_evidence' | 'supported' | 'heuristic' | 'conflicting' | 'unknown';
export type Strategy = 'protected' | 'official_tool_only' | 'manual_review' | 'explain_only';
export type ApiError = {code: string; detail: string};
export type Provider = {state: string; sdkLoaded: boolean; version: string | null; folderSize: boolean | null; fileSize: boolean | null; attributes: boolean | null; dbLoaded: boolean | null; instance: string; error: ApiError | null};
export type DriveInfo = {scope: string; letter: string; label: string; driveType: 'fixed' | 'removable' | 'network' | 'other'; totalBytes: string | null; freeBytes: string | null; usedBytes: string | null};
export type Snapshot = {id: number; scope: string; started: number; finished: number | null; source: string; state: string; count: number; revision: number; sizeIndexed: boolean; attributesIndexed: boolean; current: boolean; volumeTotalBytes: string | null; volumeUsedBytes: string | null; sizeSource: 'everything_folder_index' | 'everything_file_rollup' | 'none'};
export type SizeState = 'indexed' | 'rolled_up' | 'not_indexed';
export type FileSort = 'SIZE_DESC' | 'NAME_ASC';
export type FileEntry = {name: string; path: string; bytes: string | null; sizeState: SizeState; attributes: number | null; attribution: Attribution};
export type FilePage = {parentPath: string; totalCount: number; pageBytes: string | null; rows: FileEntry[]; nextOffset: number | null};
export type Job = {id: number; kind: string; state: string; scope: string | null; started: number; finished: number | null; snapshotId: number | null; downloaded: number; listedTotal: number | null; firstBatchMs: number | null; error: ApiError | null};
export type Evidence = {kind: string; source: string; version: string | null; observed: number; explanation: string; scope: string};
export type Candidate = {id: string; name: string; level: Level};
export type SystemScope = 'system_core' | 'system_component' | 'third_party' | 'user_content' | 'unknown';
export type JunkClass = 'core_data' | 'program_files' | 'user_content' | 'junk' |
  'suspected_junk' | 'rebuildable_cache' | 'log_temp' | 'unknown';
export type Deletability = 'do_not_delete' | 'deletable' | 'conditional_delete' | 'official_tool_only' | 'unknown';
export type RiskLevel = 'none' | 'low' | 'medium' | 'high' | 'critical';
export type SoftwareCategory = 'system' | 'browser' | 'communication' | 'office' | 'development' | 'media' | 'game' | 'driver' | 'security' | 'cloud_drive' | 'utility' | 'other' | 'unknown';
export type Attribution = {
  ownerLevel: Level; purposeLevel: Level; purpose: Purpose; strategy: Strategy; candidates: Candidate[]; evidence: Evidence[]; conflicts: string[];
  systemScope: SystemScope; junkClass: JunkClass; deletability: Deletability; riskLevel: RiskLevel; softwareCategory: SoftwareCategory;
  summary: string; impact: string; precondition: string | null;
};
export type Directory = {id: number; parentId: number | null; parentBytes: string | null; name: string; path: string; bytes: string | null; sizeState: SizeState; attributes: number | null; hasChildren: boolean; attribution: Attribution};
export type Annotation = {note: string; owner: string; purpose: Purpose | null; ignored: boolean};
export type SavedAnnotation = {annotation: Annotation; revision: number; observed: number; needsConfirmation: boolean};
export type Detail = {
  directory: Directory; annotation: SavedAnnotation | null; observed: number; access: string;
  cleanupPolicy: string | null;
};
export type View = {parent: number | null; search: string; sort: 'name' | 'largest'; mode: 'branch' | 'all' | 'junk' | 'unexplained'; purpose: Purpose | null; software: string | null; missingSize: boolean; systemOnly?: boolean; systemScope?: SystemScope | null; junkClass?: JunkClass | null; deletability?: Deletability | null};
export type Cursor = {snapshotId: number; revision: number; view: View; offset: number};
export type Page = {snapshot: Snapshot; rows: Directory[]; next: Cursor | null};
export type Summary = {snapshot: Snapshot; groups: [string, string, number][]; coverage: string};
export type ClassificationSummary = {
  snapshot: Snapshot; systemScope: [SystemScope, number][]; junkClass: [JunkClass, number][]; deletability: [Deletability, number][];
  topCandidateBytes: string | null; topCandidateCount: number; topCandidatesMissingSize: number;
};
export type SoftwarePage = {observed: number; records: {id: string; name: string; publisher: string | null; version: string | null; installation: string | null; sources: string[]}[]; total: number; limitations: string[]};
export type AppData = {path: string; cacheBytes: string; logBytes: string; managedBytes: string; complete: boolean};
export type Export = {path: string; count: number};
export type CleanupPlan = {
  id: number; snapshotId: number; snapshotRevision: number; policyVersion: string; createdAt: number;
  expiresAt: number; logicalBytes: string; allocationBytes: string | null;
  sources: string[]; conditions: string[]; skips: Record<string, number>;
  items: {path: string; nodeId: number; ruleId: string; logicalBytes: string; modifiedAt: number;
    createdAt: number; attributes: number; identity: {volumeId: string; fileId: string}}[];
};
export type ConfirmationReceipt = {
  receiptId: string; planId: number; snapshotRevision: number; expiresAt: number;
};
export type CleanupItemState = 'recycled_verified' | 'skipped' | 'failed' | 'cancelled' | 'unknown';
export type CleanupResult = {
  items: {path: string; state: CleanupItemState; reason: string; recycledBytes: string;
    recycleItem: string | null}[];
  recycledBytes: string; anyAborted: boolean; recovery: string;
};

export const api = {
  provider: () => invoke<Provider>('get_provider_status'),
  drives: () => invoke<DriveInfo[]>('list_drives'),
  files: (snapshotId: number, nodeId: number | null, sort: FileSort, offset = 0, limit = 200) =>
    invoke<FilePage>('query_directory_files', {snapshotId, nodeId, sort, offset, limit}),
  rollupSizes: (snapshotId: number) => invoke<number>('rollup_sizes_from_everything', {snapshotId}),
  start: (scope: string) => invoke<number>('start_inventory', {scope}),
  snapshots: (scope: string) => invoke<Snapshot[]>('list_snapshots', {scope}),
  job: (jobId: number) => invoke<Job>('get_job_status', {jobId}),
  cancel: (jobId: number) => invoke<Job>('cancel_job', {jobId}),
  page: (snapshot: Snapshot, view: View, cursor: Cursor | null, limit = 200) =>
    invoke<Page>('query_directories', {snapshotId: snapshot.id, revision: snapshot.revision, view, cursor, limit}),
  detail: (snapshotId: number, nodeId: number) => invoke<Detail>('get_directory_detail', {snapshotId, nodeId}),
  summary: (snapshotId: number, software: boolean) => invoke<Summary>('get_summary', {snapshotId, software}),
  classificationSummary: (snapshotId: number) => invoke<ClassificationSummary>('get_classification_summary', {snapshotId}),
  software: (offset: number, search: string) => invoke<SoftwarePage>('list_software', {offset, search}),
  refreshSoftware: () => invoke<number>('refresh_software_catalog'),
  annotation: (snapshotId: number, nodeId: number, expectedRevision: number, annotation: Annotation) =>
    invoke<SavedAnnotation>('set_user_annotation', {snapshotId, nodeId, expectedRevision, annotation}),
  export: (snapshot: Snapshot, selection: number[], format: 'json' | 'csv') =>
    invoke<Export | null>('export_report', {snapshotId: snapshot.id, revision: snapshot.revision, selection, format}),
  data: () => invoke<AppData>('get_app_data_status'),
  clear: () => invoke<void>('clear_analysis_cache'),
  cleanupPreview: (snapshotId: number, nodeId: number) =>
    invoke<CleanupPlan>('build_cleanup_plan', {snapshotId, nodeIds: [nodeId], policyVersion: 'auto'}),
  confirmCleanup: (planId: number, expectedRevision: number) =>
    invoke<ConfirmationReceipt>('confirm_cleanup_plan', {planId, expectedRevision}),
  executeCleanup: ({planId, receiptId}: ConfirmationReceipt) =>
    invoke<number>('execute_cleanup_plan', {planId, receiptId}),
  cleanupResult: (jobId: number) => invoke<CleanupResult>('get_cleanup_result', {jobId}),
};

export const branchView = (parent: number | null): View => ({parent, search: '', sort: 'name', mode: 'branch', purpose: null, software: null, missingSize: false});

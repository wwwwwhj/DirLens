import {invoke} from '@tauri-apps/api/core';

export type Purpose = 'program' | 'configuration' | 'user_data' | 'dependency_store' |
  'build_output' | 'cache' | 'log' | 'temporary' | 'installer_recovery' | 'mixed' | 'unknown';
export type Level = 'strong_evidence' | 'supported' | 'heuristic' | 'conflicting' | 'unknown';
export type Strategy = 'protected' | 'official_tool_only' | 'manual_review' | 'explain_only';
export type ApiError = {code: string; detail: string};
export type Provider = {state: string; sdkLoaded: boolean; version: string | null; folderSize: boolean | null; fileSize: boolean | null; attributes: boolean | null; dateModified: boolean | null; dbLoaded: boolean | null; instance: string; error: ApiError | null};
export type DriveInfo = {volumeId: string; scope: string; letter: string; label: string; driveType: 'fixed' | 'removable' | 'network' | 'other'; totalBytes: string | null; freeBytes: string | null; usedBytes: string | null};
export type Snapshot = {volumeId: string; id: number; scope: string; started: number; finished: number | null; source: string; state: string; count: number; revision: number; sizeIndexed: boolean; attributesIndexed: boolean; current: boolean; volumeTotalBytes: string | null; volumeUsedBytes: string | null; sizeSource: 'everything_folder_index' | 'everything_file_rollup' | 'none'; missingSizeCount: number};
export type SnapshotChange = {key: string; name: string; beforeBytes: string | null; afterBytes: string | null;
  deltaBytes: string | null; state: 'compared' | 'only_before' | 'only_after'};
export type SnapshotComparison = {
  directoryNetBytes: string | null;
  directoryGrowth: SnapshotChange[]; directoryDecline: SnapshotChange[]; visibleOnce: SnapshotChange[];
  softwareGrowth: SnapshotChange[]; softwareDecline: SnapshotChange[];
  coverage: {onlyBefore: number; onlyAfter: number; missingSize: number; differentSizeBasis: number;
    ownerChanged: number; ambiguousPath: number};
};
export type SizeState = 'indexed' | 'rolled_up' | 'partial' | 'not_indexed';
export type FileSort = 'SIZE_DESC' | 'SIZE_ASC' | 'NAME_ASC' | 'NAME_DESC' | 'DATE_MODIFIED_DESC' | 'DATE_MODIFIED_ASC';
export type FileEntry = {name: string; path: string; bytes: string | null; sizeState: SizeState; attributes: number | null; modified: number | null; attribution: Attribution};
export type LargeFileItem = {path: string; bytes: string; modified: number | null; attributes: number | null};
export type AttributeFlags = {
  raw: number | null; cloudPlaceholder: boolean; cloudPartial: boolean; sparse: boolean;
  compressed: boolean; reparsePoint: boolean; offline: boolean; hidden: boolean; system: boolean; readonly: boolean;
};
export type CacheDirTagInfo = {valid: boolean; creator: string | null};
export type MaintenanceCommand = {label: string; command: string; note: string; needsAdmin: boolean; readonly: boolean};
export type EntryRuntimeInspect = {
  attributes: AttributeFlags; allocatedBytes: string | null; msiVerified: boolean | null; cacheDirTag: CacheDirTagInfo | null;
  activeProcesses: string[]; processCheckIncomplete: boolean; commands: MaintenanceCommand[];
};
export type InsightEntry = {
  nodeId: number | null; path: string; name: string; bytes: string | null; sizeState: SizeState;
  modified: number | null; attributes: AttributeFlags; reason: string; precondition: string | null;
  deletability: Deletability; riskLevel: RiskLevel; commands: MaintenanceCommand[];
};
export type RegretTier = {
  id: string; rank: number; title: string; description: string;
  itemCount: number; knownBytes: string | null; missingSizeCount: number; items: InsightEntry[];
};
export type HotspotCard = {
  id: string; title: string; category: string; path: string; nodeId: number | null;
  bytes: string | null; sizeState: SizeState; note: string; attributes: AttributeFlags; commands: MaintenanceCommand[];
};
export type OldInstallerItem = {
  path: string; name: string; bytes: string; modified: number | null; ageDays: number;
  msiVerified: boolean; attributes: AttributeFlags;
};
export type CheckStatus = 'complete' | 'partial' | 'skipped' | 'failed';
export type OldInstallerReport = {
  status: CheckStatus;
  downloadsPath: string | null; minAgeDays: number; excludedExeNote: string;
  truncated: boolean; totalBytes: string; items: OldInstallerItem[];
};
export type OldDownloadItem = {
  path: string; name: string; bytes: string; modified: number | null; ageDays: number; attributes: AttributeFlags;
};
export type OldDownloadsReport = {
  status: CheckStatus;
  downloadsPath: string | null; minAgeDays: number; fileCount: number; knownBytes: string;
  localBytes: string | null; cloudPlaceholderCount: number; truncated: boolean; items: OldDownloadItem[];
};
export type StorageInsights = {
  snapshotId: number; scope: string; generatedAt: number; sizeBasis: string; warnings: string[];
  regretTiers: RegretTier[]; hotspots: HotspotCard[];
  oldInstallers: OldInstallerReport; oldDownloads: OldDownloadsReport;
};
export type FilePage = {parentPath: string; totalCount: number; pageBytes: string | null; rows: FileEntry[]; nextOffset: number | null};
export type Job = {id: number; kind: string; state: string; scope: string | null; started: number; finished: number | null; snapshotId: number | null; downloaded: number; listedTotal: number | null; firstBatchMs: number | null; error: ApiError | null};
// SDK 事件、查询和取消响应可能乱序。同一任务的终态和已确认阶段不可回退。
export function latestJob(previous: Job | undefined, next: Job): Job {
  if (!previous || previous.id !== next.id) return next;
  if (previous.finished !== null) return previous;
  if (next.finished !== null) return next;
  if (previous.state === 'publishing' && next.state !== 'publishing') return previous;
  if (previous.state === 'cancelling' && next.state !== 'cancelling' && next.state !== 'publishing') return previous;
  if (next.state === previous.state && next.downloaded < previous.downloaded) return previous;
  return next;
}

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
export type Directory = {pathEvidence: boolean; id: number; parentId: number | null; parentBytes: string | null; name: string; path: string; bytes: string | null; sizeState: SizeState; attributes: number | null; modified: number | null; hasChildren: boolean; attribution: Attribution};
export type Annotation = {note: string; owner: string; purpose: Purpose | null; ignored: boolean};
export type SavedAnnotation = {annotation: Annotation; revision: number; observed: number; needsConfirmation: boolean};
export type Detail = {
  directory: Directory; annotation: SavedAnnotation | null; observed: number;
};
export type Sort = 'largest' | 'smallest' | 'name' | 'name_desc' | 'deletability' | 'newest' | 'oldest';
export type Unit = 'auto' | 'GB' | 'MB' | 'KB' | 'B';
export type PercentBasis = 'parent' | 'volume';
export type AppSettings = {
  theme: 'light' | 'dark' | 'system'; unit: Unit; percentBasis: PercentBasis; defaultSort: Sort;
  showFiles: boolean; inspectorOpen: boolean; snapshotsPerDrive: number; pathSoftwareInference: boolean;
};
type RuleExplanation = Pick<Attribution, 'purpose' | 'systemScope' | 'junkClass' | 'deletability' |
  'riskLevel' | 'softwareCategory' | 'summary' | 'impact' | 'precondition'>;
export type MatchType = 'root_path' | 'path_segment' | 'path_prefix';
export type CustomRule = RuleExplanation & {
  id: string; enabled: boolean; softwareName: string; matchType: MatchType;
  root: string | null; pattern: string; applyToChildren: boolean; updatedAt: number;
};
export type BuiltinRuleView = RuleExplanation & {
  id: string; root: string; parts: string[]; mode: 'exact' | 'wildcard' | 'prefix' | 'explain_subtree';
  file: boolean; windowsCleanup: boolean; owner: string | null; strategy: Strategy; source: string;
};
export type ExplanationRulesPayload = {
  builtin: BuiltinRuleView[]; custom: CustomRule[]; userRulesPath: string; ruleVersion: string;
};
export type View = {parent: number | null; search: string; sort: Sort; mode: 'branch' | 'development' | 'all' | 'junk'; purpose: Purpose | null; software: string | null; missingSize: boolean; systemOnly?: boolean; systemScope?: SystemScope | null; junkClass?: JunkClass | null; deletability?: Deletability | null};
export type Cursor = {snapshotId: number; revision: number; view: View; offset: number};
export type Page = {snapshot: Snapshot; rows: Directory[]; next: Cursor | null};
export type GroupBytes = [string, string, number, string | null];
export type PurposeUsage = [Purpose, number, string | null];
export type Summary = {
  registered: Record<string, string[]>; snapshotRegistered: string[]; catalogIncomplete: boolean;
  softwarePurposes: Record<string, PurposeUsage[]>; snapshot: Snapshot; groups: [string, string, number][]; groupBytes: GroupBytes[]; pathOnly: string[]; coverage: string};
export type ClassificationSummary = {
  snapshot: Snapshot; systemScope: [SystemScope, number][]; junkClass: [JunkClass, number][]; deletability: [Deletability, number][];
  topCandidateBytes: string | null; topCandidateCount: number; topCandidatesMissingSize: number;
};
export type SoftwarePage = {observed: number; records: {id: string; groupId: string | null; name: string; publisher: string | null; version: string | null; installation: string | null; sources: string[]}[]; total: number; limitations: string[]};
export type AppData = {
  settingsBackup: string | null; configPath: string; path: string; isDefaultDataDir: boolean;
  isFallback: boolean; pendingDataDir: string | null; migrationNotice: string | null; migrationError: string | null;
  cacheBytes: string; logBytes: string;
};
export type DataDirProposal = {
  targetPath: string; currentPath: string; requiredBytes: string; freeBytes: string; isDefault: boolean;
};
export const api = {
  provider: () => invoke<Provider>('get_provider_status'),
  drives: () => invoke<DriveInfo[]>('list_drives'),
  checkResidue: (snapshotId: number) =>
    invoke<{processes: string[]; services: string[]; incomplete: boolean}>('check_residue', {snapshotId}),
  projects: (snapshot: Snapshot) =>
    invoke<{path: string; node: number; count: number; incomplete: boolean; bytes: string | null}[]>('project_usage',
      {snapshotId: snapshot.id, revision: snapshot.revision}),
  largeFiles: (snapshotId: number) => invoke<LargeFileItem[]>('query_large_files', {snapshotId}),
  storageInsights: (snapshotId: number) => invoke<StorageInsights>('query_storage_insights', {snapshotId}),
  inspectEntryRuntime: (params: {
    snapshotId: number; nodeId?: number; filePath?: string; fileBytes?: string | null; fileAttrs?: number | null;
  }) => invoke<EntryRuntimeInspect>('inspect_entry_runtime', params),
  files: (snapshotId: number, nodeId: number | null, sort: FileSort, offset = 0, limit = 200) =>
    invoke<FilePage>('query_directory_files', {snapshotId, nodeId, sort, offset, limit}),
  rollupSizes: (snapshotId: number) => invoke<number>('rollup_sizes_from_everything', {snapshotId}),
  start: (scope: string) => invoke<number>('start_inventory', {scope}),
  snapshots: (scope: string) => invoke<Snapshot[]>('list_snapshots', {scope}),
  compareSnapshots: (before: Snapshot, after: Snapshot, search = '') => invoke<SnapshotComparison>('compare_snapshots', {
    search, before: {id: before.id, revision: before.revision}, after: {id: after.id, revision: after.revision},
  }),
  job: (jobId: number) => invoke<Job>('get_job_status', {jobId}),
  cancel: (jobId: number) => invoke<Job>('cancel_job', {jobId}),
  page: (snapshot: Snapshot, view: View, cursor: Cursor | null, limit = 200) =>
    invoke<Page>('query_directories', {snapshotId: snapshot.id, revision: snapshot.revision, view, cursor, limit}),
  findDirectory: (snapshotId: number, path: string) => invoke<Directory>('find_directory_by_path', {snapshotId, path}),
  detail: (snapshotId: number, nodeId: number) => invoke<Detail>('get_directory_detail', {snapshotId, nodeId}),
  summary: (snapshotId: number, software: boolean) => invoke<Summary>('get_summary', {snapshotId, software}),
  classificationSummary: (snapshotId: number) => invoke<ClassificationSummary>('get_classification_summary', {snapshotId}),
  software: (offset: number, search: string) => invoke<SoftwarePage>('list_software', {offset, search}),
  refreshSoftware: () => invoke<number>('refresh_software_catalog'),
  annotation: (snapshotId: number, nodeId: number, expectedRevision: number, annotation: Annotation) =>
    invoke<SavedAnnotation>('set_user_annotation', {snapshotId, nodeId, expectedRevision, annotation}),
  data: () => invoke<AppData>('get_app_data_status'),
  pickDataDirectory: () => invoke<DataDirProposal | null>('pick_data_directory'),
  scheduleDataDirMigration: (targetPath: string | null, copyExisting: boolean) =>
    invoke<AppData>('schedule_data_dir_migration', {targetPath, copyExisting}),
  cancelDataDirMigration: () => invoke<AppData>('cancel_data_dir_migration'),
  restartApp: () => invoke<void>('restart_app'),
  clear: () => invoke<void>('clear_analysis_cache'),
  settings: () => invoke<AppSettings>('get_settings'),
  saveSettings: (settings: AppSettings) => invoke<AppSettings>('save_settings', {settings}),
  explanationRules: () => invoke<ExplanationRulesPayload>('list_explanation_rules'),
  saveCustomRule: (rule: CustomRule) => invoke<CustomRule>('save_custom_rule', {rule: {
    ...rule, root: rule.matchType === 'root_path' ? rule.root : null,
    precondition: rule.precondition?.trim() || null,
  }}),
  deleteCustomRule: (id: string) => invoke<void>('delete_custom_rule', {id}),
  importCustomRules: (json: string, replace: boolean) =>
    invoke<{imported: number; total: number}>('import_custom_rules', {json, replace}),
  exportCustomRules: () => invoke<string>('export_custom_rules'),
  testPathExplanation: (path: string, isFile: boolean) =>
    invoke<Attribution>('test_path_explanation', {path, isFile}),
  reclassifySnapshot: (snapshotId: number) => invoke<number>('reclassify_snapshot', {snapshotId}),
  openDirectory: (snapshotId: number, nodeId: number | null) =>
    invoke<void>('open_directory', {snapshotId, nodeId}),
  removeSnapshot: (snapshot: Snapshot) =>
    invoke<void>('remove_snapshot', {snapshotId: snapshot.id, revision: snapshot.revision}),
};

export const branchView = (parent: number | null): View => ({parent, search: '', sort: 'name', mode: 'branch', purpose: null, software: null, missingSize: false});

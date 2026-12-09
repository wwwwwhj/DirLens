import {
  Button, Checkbox, ConfigProvider, Input, Modal, Segmented, Select, Switch, message, theme,
} from 'antd';
import zhCN from 'antd/locale/zh_CN';
import {useEffect, useState} from 'react';
import {createRoot} from 'react-dom/client';
import {QueryClient, QueryClientProvider, useQuery, useQueryClient} from '@tanstack/react-query';
import {
  api, branchView, type Annotation, type ClassificationSummary, type Directory, type DriveInfo,
  type Job, type Provider, type Snapshot, type View,
} from './ipc';
import {Icon, Pill, TreeGrid, type Expansion, type GridItem} from './Inventory';
import {Inspector} from './Inspector';
import {
  count, date, errorText, formatBytes, formatPercent, label, percentWidth, zh,
  type PercentBasis, type Unit,
} from './zh';
import './style.css';

const queryClient = new QueryClient({defaultOptions: {queries: {
  retry: false, gcTime: 45_000, staleTime: 8_000, refetchOnWindowFocus: false,
}}});
const navigation = [
  {id: 'directory', text: '目录树', icon: 'tree'},
  {id: 'junk', text: '垃圾与缓存', icon: 'layers'},
  {id: 'software', text: '按软件', icon: 'apps'},
  {id: 'unknown', text: '待解释', icon: 'info'},
] as const;
type Tab = typeof navigation[number]['id'];
const filters = [
  {id: 'junk', text: '垃圾', view: {junkClass: 'junk'}},
  {id: 'suspected_junk', text: '疑似垃圾', view: {junkClass: 'suspected_junk'}},
  {id: 'deletable', text: '可清理', view: {deletability: 'deletable'}},
  {id: 'do_not_delete', text: '不可删除', view: {deletability: 'do_not_delete'}},
  {id: 'system', text: '系统文件', view: {systemOnly: true}},
  {id: 'unknown', text: '未知', view: {junkClass: 'unknown'}},
] as const satisfies ReadonlyArray<{id: string; text: string; view: Partial<View>}>;
type Filter = typeof filters[number]['id'];
const defaultScope = 'C:\\';
const units: {label: string; value: Unit}[] = [
  {label: '自动', value: 'auto'},
  ...(['GB', 'MB', 'KB', 'B'] as const).map((value) => ({label: value, value})),
];

function App() {
  const [driveChoice, setDriveChoice] = useState<string>();
  const [tab, setTab] = useState<Tab>('directory');
  const [jobId, setJobId] = useState<number | null>(null);
  const [starting, setStarting] = useState(false);
  const [snapshotChoice, setSnapshotChoice] = useState<number | null>(null);
  const [diagnostic, setDiagnostic] = useState(false);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [unit, setUnit] = useState<Unit>('auto');
  const [basis, setBasis] = useState<PercentBasis>('parent');
  const [dark, setDark] = useState(() => localStorage.getItem('workbench-theme') === 'dark');
  const [issue, notify] = message.useMessage();
  const client = useQueryClient();
  const provider = useQuery({queryKey: ['provider'], queryFn: api.provider});
  const drives = useQuery({queryKey: ['drives'], queryFn: api.drives});
  const scope = driveChoice ?? (drives.data?.some((drive) => drive.scope === defaultScope) ?
    defaultScope : drives.data?.[0]?.scope ?? defaultScope);
  const job = useQuery({
    queryKey: ['job', jobId], queryFn: () => api.job(jobId!), enabled: jobId !== null,
    refetchInterval: (query) => query.state.data?.finished ? false : 300,
  });
  const active = starting || (jobId !== null && !job.data?.finished && !job.error);
  const snapshots = useQuery({queryKey: ['snapshots', scope], queryFn: () => api.snapshots(scope),
    refetchInterval: ({state}) => {
      if (!active) return false;
      const current = job.data;
      return current?.kind === 'inventory' && current.scope === scope &&
        !state.data?.find((item) => item.id === current.snapshotId)?.count ? 100 : 600;
    }});
  const activePreview = active && job.data?.scope === scope ? job.data.snapshotId : null;
  const snapshot = snapshots.data?.find((item) => item.id === (snapshotChoice ?? activePreview)) ??
    snapshots.data?.find((item) => item.current) ?? snapshots.data?.[0];
  const ready = provider.data?.state === 'ready' || provider.data?.state === 'fixture';
  const fixture = provider.data?.state === 'fixture' || snapshot?.source.includes('合成');
  const run = async (work: () => Promise<unknown>) => {
    try {await work();} catch (error) {void issue.error(errorText(error));}
  };
  const startJob = (work: () => Promise<number>) => void run(async () => {
    setStarting(true);
    try {setJobId(await work());} finally {setStarting(false);}
  });
  useEffect(() => {
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
    localStorage.setItem('workbench-theme', dark ? 'dark' : 'light');
  }, [dark]);
  useEffect(() => {
    if (!job.data?.finished) return;
    for (const key of ['snapshots', 'catalog', 'app-data', 'drives']) {
      void client.invalidateQueries({queryKey: [key]});
    }
    if (job.data.kind === 'cleanup') void client.invalidateQueries({queryKey: ['grid-files']});
    if (job.data.state === 'complete' && job.data.kind === 'inventory') setSnapshotChoice(null);
  }, [client, job.data?.finished, job.data?.state, job.data?.kind]);
  const currentDrive = drives.data?.find((drive) => drive.scope === scope);
  const volumeUsed = snapshot ? snapshot.volumeUsedBytes : currentDrive?.usedBytes ?? null;
  const snapshotState = snapshot ? `${count(snapshot.count)} 个目录 · ` +
    label(zh.state, snapshot.state) : snapshots.isError ? '采集记录读取失败' : '尚无采集记录';
  const rollupAvailable = snapshot?.state === 'complete' && snapshot.sizeSource === 'none' &&
    provider.data?.fileSize === true;
  return <ConfigProvider locale={zhCN} theme={{algorithm: dark ? theme.darkAlgorithm :
    theme.defaultAlgorithm, token: {colorPrimary: dark ? '#b7bff5' : '#18181b',
    colorTextLightSolid: dark ? '#171821' : '#ffffff',
    colorBgContainer: dark ? '#141519' : '#ffffff',
    colorTextPlaceholder: dark ? '#9ca3af' : '#6b7280',
    colorBorder: dark ? '#353943' : '#e1e3e9', borderRadius: 7, fontSize: 13,
    fontFamily: 'Segoe UI, Microsoft YaHei UI, system-ui, sans-serif'}}}>
    {notify}
    <div className="app">
      <aside className="rail" aria-label="导航与驱动器">
        <div className="brand"><span className="brand-icon"><Icon name="folder" /></span>
          <strong>目录说明器</strong></div>
        <nav aria-label="视图" className="rail-nav">
          {navigation.map((item) => <button key={item.id} type="button"
            aria-current={tab === item.id ? 'page' : undefined} onClick={() => setTab(item.id)}>
            <Icon name={item.icon} /><span>{item.text}</span>
          </button>)}
        </nav>
        <section className="drive-section" aria-label="驱动器">
          <h2>驱动器</h2>
          {drives.isPending ? <p className="secondary rail-hint">正在读取卷信息…</p> :
            !drives.data?.length && <p className="secondary rail-hint" role="status">
              {drives.error ? errorText(drives.error) : '未发现可用驱动器'}
            </p>}
          {drives.data?.map((drive) => <DriveCard key={drive.scope} drive={drive} unit={unit}
            active={scope === drive.scope} select={() => {
              setDriveChoice(drive.scope); setSnapshotChoice(null);
            }} />)}
        </section>
        <section className="snapshot-picker" aria-label="采集记录">
          <label htmlFor="snapshot">采集记录</label>
          <Select id="snapshot" aria-label="采集记录" value={snapshot?.id}
            placeholder="尚无记录" popupMatchSelectWidth={false} onChange={setSnapshotChoice}
            options={(snapshots.data ?? []).map((entry) => ({value: entry.id,
              label: `${date(entry.finished ?? entry.started)}${entry.current ? ' · 当前' :
                entry.state === 'complete' ? '' : ` · ${label(zh.state, entry.state)}`}`}))} />
        </section>
        <div className="rail-bottom">
          <button className="connection" onClick={() => setDiagnostic(true)}>
            <span className="status-dot" data-ready={ready} />
            <span>{provider.data?.state === 'ready' ? 'Everything 已连接' : provider.data ?
              label(zh.provider, provider.data.state) : 'Everything 连接检测'}</span>
          </button>
          <button className="icon-button" aria-label="切换深色模式" aria-pressed={dark}
            title={dark ? '切换浅色模式' : '切换深色模式'} onClick={() => setDark(!dark)}>
            <Icon name={dark ? 'sun' : 'moon'} />
          </button>
        </div>
      </aside>
      <div className="workbench">
        <header className="work-header">
          <div className="workspace-title">
            <h1>{navigation.find((item) => item.id === tab)?.text}</h1>
            <div className="workspace-caption"><strong className="numbers">{scope}</strong>
              <span>{snapshotState}</span>
              {fixture && <Pill value="fixture">合成数据</Pill>}
            </div>
          </div>
          <div className="workspace-actions">
            {rollupAvailable && <Button className="rollup" disabled={active || !ready}
              onClick={() => startJob(() => api.rollupSizes(snapshot.id))}>
              补算目录大小（不扫盘）
            </Button>}
            <Button type="primary" data-action="inventory" disabled={active || !ready}
              onClick={() => {setSnapshotChoice(null); startJob(() => api.start(scope));}}>
              采集目录
            </Button>
            <button className="icon-button panel-toggle" aria-label="详情面板" aria-controls="details"
              title={inspectorOpen ? '收起详情面板' : '展开详情面板'} aria-pressed={inspectorOpen}
              onClick={() => setInspectorOpen(!inspectorOpen)}><Icon name="panel" /></button>
          </div>
        </header>
        {(active || job.data?.error || job.error) && <JobProgress
          job={starting ? undefined : job.data} active={active}
          error={job.error ? errorText(job.error) : undefined} cancel={() => void run(async () => {
            if (jobId !== null) client.setQueryData(['job', jobId], await api.cancel(jobId));
          })} />}
        <Workspace key={`${scope}:${snapshot?.id ?? 'empty'}`} snapshot={snapshot} scope={scope}
          tab={tab} ready={ready} active={active} unit={unit} basis={basis} setUnit={setUnit}
          setBasis={setBasis} volumeUsed={volumeUsed}
          showInspector={inspectorOpen} closeInspector={() => setInspectorOpen(false)} run={run}
          refresh={() => startJob(api.refreshSoftware)} directoryTab={() => setTab('directory')}
          success={(text) => void issue.success(text)} trackJob={setJobId} />
        <footer><span>{zh.coverage}</span>{snapshot &&
          <span>{zh.sizeSource[snapshot.sizeSource]}</span>}</footer>
      </div>
    </div>
    {diagnostic && <Diagnostics provider={provider.data} pending={provider.isFetching} unit={unit}
      refresh={() => {void provider.refetch(); void drives.refetch();}} active={active}
      clear={() => run(async () => {
        await api.clear();
        setSnapshotChoice(null);
        await client.invalidateQueries();
      })}
      close={() => setDiagnostic(false)} />}
  </ConfigProvider>;
}

function DriveCard({drive, active, unit, select}: {
  drive: DriveInfo; active: boolean; unit: Unit; select: () => void;
}) {
  const usage = formatPercent(drive.usedBytes, drive.totalBytes);
  const driveName = {fixed: '本地卷', removable: '可移动卷', network: '网络卷', other: '无卷标'};
  return <button className="drive-card" data-drive={drive.letter} aria-pressed={active}
    onClick={select}
    title={`${drive.letter}: · ${drive.label || '无卷标'} · 已用 ${formatBytes(drive.usedBytes, 'B')}`}>
    <span className="drive-name"><Icon name="drive" />
      <strong className="numbers">{drive.letter}:</strong>
      <span>{drive.label || driveName[drive.driveType]}</span></span>
    <span className="drive-usage numbers"><span>{formatBytes(drive.usedBytes, unit)}</span>
      <span> / {formatBytes(drive.totalBytes, unit)}</span></span>
    <span className="meter" role="img" aria-label={`卷已用 ${usage}`}>
      <span style={{width: `${percentWidth(drive.usedBytes, drive.totalBytes)}%`}} />
    </span>
  </button>;
}

function JobProgress({job, active, cancel, error}: {
  job?: Job; active: boolean; cancel: () => void; error?: string;
}) {
  const task = job?.kind === 'cleanup' ? '正在移入 Windows 回收站' :
    job?.kind === 'rollup' ? '正在从文件索引补算目录大小' :
    job?.kind === 'software' ? '正在读取软件登记' : '正在采集目录';
  const state = job?.state === 'cancelling' ? '正在请求取消' :
    job?.state === 'publishing' ? '正在发布快照' : job ? task : '正在启动任务…';
  const problem = job?.state === 'cancelled' ? '任务已取消' : job?.error?.detail ?? error;
  const total = job?.listedTotal ?? null;
  return <div className="job-strip" data-error={Boolean(problem && job?.state !== 'cancelled')}
    role="status">
    <span>{problem ?? state}</span>
    {active && job?.kind !== 'software' && <>
      <span className="numbers">
        {count(job?.downloaded ?? 0)}{total !== null ? ` / ${count(total)}` : ''}
      </span>
      {total !== null && <span className="meter" aria-hidden="true"><span style={{
        width: `${percentWidth(String(job?.downloaded ?? 0), String(total))}%`,
      }} /></span>}
    </>}
    {active && <Button size="small" disabled={!job || job.finished !== null ||
      job.state === 'cancelling' ||
      job.state === 'publishing'} onClick={cancel}>取消任务</Button>}
  </div>;
}

type WorkspaceProps = {
  snapshot?: Snapshot; scope: string; tab: Tab; ready: boolean; active: boolean; unit: Unit;
  basis: PercentBasis; setUnit: (unit: Unit) => void; setBasis: (basis: PercentBasis) => void;
  volumeUsed: string | null; showInspector: boolean; closeInspector: () => void;
  run: (work: () => Promise<unknown>) => Promise<void>; refresh: () => void;
  directoryTab: () => void; success: (message: string) => void;
  trackJob: (jobId: number) => void;
};
function Workspace({snapshot, scope, tab, ready, active, unit, basis, setUnit, setBasis, volumeUsed,
  showInspector, closeInspector, run, refresh, directoryTab, success, trackJob}: WorkspaceProps) {
  const client = useQueryClient();
  const [showFiles, setShowFiles] = useState(true);
  const [expanded, setExpanded] = useState<Expansion>(new Map());
  const [focus, setFocus] = useState<Directory>();
  const [selected, setSelected] = useState<GridItem>();
  const [search, setSearch] = useState('');
  const [term, setTerm] = useState('');
  const [quick, setQuick] = useState<{tab: Tab; value: Filter}>();
  const [sortChoice, setSortChoice] = useState<Partial<Record<Tab, View['sort']>>>({});
  const sort = sortChoice[tab] ??
    (tab === 'junk' && snapshot?.sizeIndexed ? 'largest' : 'name');
  const [software, setSoftware] = useState<string | null>(null);
  const [report, setReport] = useState(false);
  const [reportAll, setReportAll] = useState(false);
  const [exporting, setExporting] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setTerm(search.trim()), 170);
    return () => clearTimeout(timer);
  }, [search]);
  const filter = quick?.tab === tab ? quick.value : undefined;
  const chooseFilter = (value: Filter) => setQuick(filter === value ? undefined : {tab, value});
  const hierarchical = tab === 'directory' && !term && !filter;
  const mode = tab === 'junk' ? 'junk' : tab === 'unknown' ? 'unexplained' : 'all';
  const view: View = {
    ...branchView(hierarchical ? focus?.id ?? null : null), search: term, sort,
    mode: hierarchical ? 'branch' : mode, software: tab === 'software' ? software : null,
    ...filters.find((item) => item.id === filter)?.view,
  };
  const detailId = selected?.kind === 'directory' ? selected.entry.id : null;
  const detail = useQuery({queryKey: ['detail', snapshot?.id, detailId, snapshot?.revision],
    queryFn: () => api.detail(snapshot!.id, detailId!),
    enabled: Boolean(snapshot && showInspector && detailId !== null)});
  const fileParentId = selected?.kind === 'file' ? selected.parentId : null;
  const fileParent = useQuery({
    queryKey: ['detail', snapshot?.id, fileParentId, snapshot?.revision],
    queryFn: () => api.detail(snapshot!.id, fileParentId!),
    enabled: Boolean(snapshot && showInspector && fileParentId !== null),
  });
  const inspected = selected?.kind === 'file' && fileParent.data ?
    {...selected, parentBytes: fileParent.data.directory.bytes} : selected;
  const focused = useQuery({
    queryKey: ['detail', snapshot?.id, focus?.id, snapshot?.revision],
    queryFn: () => api.detail(snapshot!.id, focus!.id),
    enabled: Boolean(snapshot && focus && hierarchical),
  });
  const summary = useQuery({queryKey: ['classification', snapshot?.id, snapshot?.revision],
    queryFn: () => api.classificationSummary(snapshot!.id),
    enabled: snapshot?.state === 'complete'});
  const bySoftware = useQuery({
    queryKey: ['software-summary', snapshot?.id, snapshot?.revision],
    queryFn: () => api.summary(snapshot!.id, true),
    enabled: Boolean(snapshot && tab === 'software'),
  });
  const toggle = (entry: Directory) => setExpanded((prior) => {
    if (!prior.has(entry.id)) return new Map(prior).set(entry.id, entry);
    const closed = new Set([entry.id]);
    const remaining: Expansion = new Map();
    // The parent is always opened before its descendants.
    for (const [id, item] of prior) {
      if (id === entry.id || (item.parentId !== null && closed.has(item.parentId))) closed.add(id);
      else remaining.set(id, item);
    }
    return remaining;
  });
  const save = (revision: number, annotation: Annotation) => run(async () => {
    if (!snapshot || detailId === null) return;
    await api.annotation(snapshot.id, detailId, revision, annotation);
    await client.invalidateQueries({queryKey: ['snapshots', scope]});
    await client.invalidateQueries({queryKey: ['detail', snapshot.id, detailId]});
    success('已保存本机标注');
  });
  const scopeSnapshot = tab === 'software' && software === null ? undefined : snapshot;
  const canExport = Boolean(snapshot && snapshot.state !== 'collecting' &&
    (detailId !== null || snapshot.state === 'complete'));
  const clearFilter = () => {setQuick(undefined); setSearch(''); setTerm('');};
  function jump(directory?: Directory) {
    directoryTab();
    setFocus(directory);
    setExpanded(new Map());
    clearFilter();
  }
  return <div className="workspace" data-inspector={showInspector}>
    <main className="main-pane" aria-label="目录工作区">
      <div className="view-tools">
        <div className="view-tools-primary">
          <Input className="search" aria-label="搜索目录" prefix={<Icon name="search" />} allowClear
            placeholder="搜索目录名或路径" value={search} maxLength={256}
            onChange={(event) => setSearch(event.target.value)} />
          <Select aria-label="排序" value={sort}
            onChange={(sort) => setSortChoice({...sortChoice, [tab]: sort})} options={[
            {value: 'name', label: '按名称'}, {value: 'largest', label: '按大小'},
          ]} />
          <div className="tree-actions">
            <label className="file-switch"><Switch size="small" aria-label="显示文件"
              checked={showFiles} onChange={setShowFiles} /><span>显示文件</span></label>
            <button className="icon-button" aria-label="全部收起" title="全部收起"
              disabled={!expanded.size || !hierarchical} onClick={() => setExpanded(new Map())}>
              <Icon name="collapse" />
            </button>
          </div>
          <Button className="report-button" icon={<Icon name="export" />} disabled={!canExport}
            onClick={() => {setReportAll(detailId === null); setReport(true);}}>导出报告</Button>
        </div>
        <div className="view-tools-display">
          <Segmented<Unit> size="small" aria-label="占用单位" title="1 GB = 1024 MB · 1 MB = 1024 KB"
            value={unit} onChange={setUnit} options={units} />
          <Segmented<PercentBasis> size="small" aria-label="百分比口径" value={basis} onChange={setBasis}
            options={[{label: '占父目录 %', value: 'parent'}, {label: '占磁盘已用 %', value: 'volume'}]} />
        </div>
      </div>
      {tab === 'software' && <SoftwareCatalog active={active} refresh={refresh}
        chosen={software} choose={setSoftware} groups={bySoftware.data?.groups ?? []} />}
      {summary.data ? <Classifications info={summary.data} unit={unit} /> :
        tab === 'junk' && snapshot && <div className="summary-strip" role="status">{
          summary.error ? errorText(summary.error) : snapshot.state === 'complete' ? '正在汇总分类…' :
            '采集完成后显示清理候选估算'}</div>}
      <div className="filter-line">
        {hierarchical && focus && <nav className="breadcrumb" aria-label="聚焦路径">
          <button onClick={() => jump()}>{scope}</button><Icon name="chevron" />
          <span title={focus.path}>{focus.name}</span>
        </nav>}
        <div className="quick-filters" aria-label="快捷筛选">
          {filters.map((item) => <button key={item.id} data-filter={item.id}
            className="filter-chip" aria-pressed={filter === item.id}
            disabled={tab === 'junk' && item.id === 'unknown'}
            onClick={() => chooseFilter(item.id)}>{item.text}</button>)}
          {(filter || search) && <button className="clear-filter" onClick={clearFilter}>
            清除筛选
          </button>}
        </div>
      </div>
      <TreeGrid snapshot={scopeSnapshot} scope={scope} view={view} hierarchical={hierarchical}
        showFiles={showFiles} canFetchFiles={ready && !active} expanded={expanded} toggle={toggle}
        selected={selected?.key} select={setSelected} unit={unit} basis={basis} used={volumeUsed}
        focus={focus ? focused.data?.directory ?? focus : undefined}
        empty={!snapshot ? '采集目录后可浏览索引结果' : tab === 'software' && software === null ?
          '选择一项软件查看关联目录' : hierarchical ? '当前范围没有可显示的目录或文件' :
            '没有符合条件的目录'} />
    </main>
    {showInspector && <Inspector item={inspected} detail={detail.data} snapshot={snapshot}
      pending={detail.isFetching} issue={detail.error ? errorText(detail.error) : undefined}
      unit={unit} used={volumeUsed} scope={scope} close={closeInspector} save={save} trackJob={trackJob}
      focus={() => {
        if (selected?.kind === 'directory') jump(detail.data?.directory ?? selected.entry);
      }} />}
    <Modal title="导出目录报告" open={report} onCancel={() => setReport(false)} footer={null}>
      <p>报告包括本机路径、分类、证据和已保存的标注。</p>
      <Checkbox disabled={detailId === null || snapshot?.state !== 'complete'} checked={reportAll}
        onChange={(event) => setReportAll(event.target.checked)}>导出整个完整快照</Checkbox>
      <div className="modal-actions">{(['json', 'csv'] as const).map((format) =>
        <Button key={format} loading={exporting} onClick={() => void run(async () => {
          if (!snapshot) return;
          setExporting(true);
          try {
            const selection = reportAll || detailId === null ? [] : [detailId];
            const result = await api.export(snapshot, selection, format);
            if (result) {setReport(false); success(`已导出 ${count(result.count)} 项`);}
          } finally {setExporting(false);}
        })}>{format.toUpperCase()}</Button>)}</div>
    </Modal>
  </div>;
}

function Classifications({info, unit}: {info: ClassificationSummary; unit: Unit}) {
  const groups = new Map(info.junkClass);
  const categories = ['junk', 'suspected_junk', 'rebuildable_cache', 'log_temp'] as const;
  return <section className="summary-strip" aria-label="分类汇总">
    <div className="summary-counts">{categories
      .map((name) => <div key={name}><Pill value={name}>{zh.junkClass[name]}</Pill>
        <strong className="numbers">{count(groups.get(name) ?? 0)}</strong></div>)}</div>
    <div className="summary-size" title={formatBytes(info.topCandidateBytes, 'B')}>
      <span>顶层候选估算</span>
      <strong className="numbers">{formatBytes(info.topCandidateBytes, unit)}</strong>
      {info.topCandidatesMissingSize > 0 && <small>
        {count(info.topCandidatesMissingSize)} 项大小未知
      </small>}
    </div>
  </section>;
}

function SoftwareCatalog({active, refresh, chosen, choose, groups}: {
  active: boolean; refresh: () => void; chosen: string | null; choose: (id: string | null) => void;
  groups: [string, string, number][];
}) {
  const [offset, setOffset] = useState(0);
  const [search, setSearch] = useState('');
  const catalog = useQuery({
    queryKey: ['catalog', offset, search], queryFn: () => api.software(offset, search),
  });
  return <section className="catalog" aria-label="软件登记">
    <div className="catalog-tools">
      <Input aria-label="搜索软件登记" placeholder="搜索软件登记" value={search} maxLength={256}
        onChange={(event) => {setOffset(0); setSearch(event.target.value);}} />
      <Button size="small" disabled={active} onClick={refresh}>刷新软件清单</Button>
      <Select aria-label="选择关联软件" placeholder="快照关联软件" value={chosen ?? undefined}
        allowClear showSearch={{optionFilterProp: 'label'}}
        onChange={(value) => choose(value ?? null)}
        options={groups.map(([value, name, n]) => ({value, label: `${name} · ${count(n)} 项`}))} />
    </div>
    <div className="catalog-list">
      {catalog.data?.records.map((entry) => <button key={entry.id}
        title={[entry.publisher, entry.version, entry.installation].filter(Boolean).join(' · ')}
        aria-pressed={chosen === entry.id} onClick={() => choose(entry.id)}>{entry.name}</button>)}
      {!catalog.data?.records.length && <span className="secondary">{catalog.error ?
        errorText(catalog.error) : catalog.isPending ? '正在读取软件登记…' : '没有符合条件的登记'}</span>}
    </div>
    <div className="catalog-pages"><span>{count(catalog.data?.total ?? 0)} 条登记</span>
      <Button size="small" disabled={!offset} onClick={() => setOffset(offset - 80)}>上一组</Button>
      <Button size="small" disabled={offset + 80 >= (catalog.data?.total ?? 0)}
        onClick={() => setOffset(offset + 80)}>下一组</Button>
    </div>
  </section>;
}

function Diagnostics({provider, pending, unit, refresh, active, clear, close}: {
  provider?: Provider; pending: boolean; unit: Unit; refresh: () => void; active: boolean;
  clear: () => Promise<void>; close: () => void;
}) {
  const data = useQuery({queryKey: ['app-data'], queryFn: api.data});
  const [confirm, setConfirm] = useState(false);
  const indexed = (value?: boolean | null) => value == null ? '未知' : value ? '已索引' : '未索引';
  return <Modal title="连接与本机数据" open onCancel={close} footer={null}>
    <dl className="diagnostic-data">
      <dt>连接状态</dt><dd>{provider ? label(zh.provider, provider.state) : '检测中'}</dd>
      <dt>Everything 版本</dt><dd>{provider?.version ?? '--'}</dd>
      <dt>目录大小</dt><dd>{indexed(provider?.folderSize)}</dd>
      <dt>文件大小</dt><dd>{indexed(provider?.fileSize)}</dd>
      <dt>目录属性</dt><dd>{indexed(provider?.attributes)}</dd>
      <dt>分析缓存</dt><dd>{formatBytes(data.data?.cacheBytes ?? null, unit)}</dd>
      <dt>应用日志</dt><dd>{formatBytes(data.data?.logBytes ?? null, unit)}</dd>
      <dt>数据目录</dt><dd className="path">{data.data?.path ?? '--'}</dd>
    </dl>
    {provider?.error && <p className="notice">{provider.error.detail}</p>}
    {data.error && <p className="notice">{errorText(data.error)}</p>}
    <div className="modal-actions">
      <Button loading={pending} onClick={refresh}>重新诊断</Button>
      <Button disabled={active} danger onClick={() => setConfirm(true)}>清除分析缓存</Button>
    </div>
    <Modal title="清除分析缓存？" open={confirm} okText="清除缓存" cancelText="返回"
      onCancel={() => setConfirm(false)} onOk={async () => {await clear(); setConfirm(false);}}>
      <p>清除目录快照，保留本地标注。</p>
    </Modal>
  </Modal>;
}

createRoot(document.getElementById('root')!).render(
  <QueryClientProvider client={queryClient}><App /></QueryClientProvider>,
);

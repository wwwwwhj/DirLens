import {
  Button, Checkbox, ConfigProvider, Input, Modal, Segmented, Select, Switch, message, theme,
} from 'antd';
import zhCN from 'antd/locale/zh_CN';
import {Component, useMemo, useCallback, useEffect, useRef, useState, type CSSProperties} from 'react';
import {createPortal} from 'react-dom';
import {createRoot} from 'react-dom/client';
import {getCurrentWindow} from '@tauri-apps/api/window';
import {SidebarToggle, WindowControls} from './WindowControls';
import {version} from '../package.json';
import {QueryClient, QueryClientProvider, useQuery, useQueryClient} from '@tanstack/react-query';
import {
  api, branchView, type Annotation, type AppSettings, type ClassificationSummary, type CustomRule,
  type Directory, type DriveInfo, type GroupBytes, type ProgramEvidence, type Purpose, type PurposeUsage, type Job, type Snapshot, type Sort, type View,
} from './ipc';
import {Icon, Pill, TreeGrid, WidthHandle, UsageMeter, directoryKey, type Expansion, type GridItem} from './Inventory';
import {Inspector, type AnnotationDrafts} from './Inspector';
import {Explore} from './Explore';
import {GrowthView} from './GrowthView';
import {RulesManager, ruleDraft} from './RulesManager';
import {SettingsPage, defaultSettings} from './SettingsPage';
import {
  count, date, errorText, formatBytes, formatPercent, label, options, percentHint, percentWidth, zh,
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
  {id: 'development', text: '开发环境', icon: 'folderOpen'},
  {id: 'explore', text: '空间分析', icon: 'drive'},
  {id: 'growth', text: '快照对比', icon: 'growth'},
] as const;
const maintenance = [
  {id: 'rules', text: '软件解释', icon: 'rules'},
  {id: 'settings', text: '设置', icon: 'settings'},
] as const;
const navSections = [['浏览与分析', navigation], ['维护与配置', maintenance]] as const;
type AnalysisTab = typeof navigation[number]['id'];
type BrowseTab = Exclude<AnalysisTab, 'growth' | 'explore'>;
type Tab = AnalysisTab | typeof maintenance[number]['id'];
const categories = ['junk', 'suspected_junk', 'rebuildable_cache', 'log_temp'] as const;
const quickFilters = [
  {id: 'deletable', text: '可清理', view: {deletability: 'deletable'}},
  {id: 'do_not_delete', text: '不可删除', view: {deletability: 'do_not_delete'}},
  {id: 'system', text: '系统文件', view: {systemOnly: true}},
  {id: 'unknown', text: '分类未知', view: {junkClass: 'unknown'}},
] as const satisfies ReadonlyArray<{id: string; text: string; view: Partial<View>}>;
const filters = [...categories.map((id) => ({id, text: zh.junkClass[id], view: {junkClass: id}})), ...quickFilters];
type Filter = typeof filters[number]['id'];
const defaultScope = 'C:\\';
const units = options(zh.unit);
const panelDuration = 260;
const isCurrent = (snapshot?: Snapshot) =>
  snapshot?.current === true && snapshot.state === 'complete' && Boolean(snapshot.volumeId);
const canRollup = (snapshot?: Snapshot) =>
  Boolean(snapshot && isCurrent(snapshot) && (snapshot.sizeSource === 'none' || snapshot.missingSizeCount > 0));
type JumpRequest =
  | {id: number; kind: 'directory'; snapshotId: number; nodeId: number}
  | {id: number; kind: 'software'; snapshotId: number; softwareId: string};

function App() {
  const [driveChoice, setDriveChoice] = useState<string>();
  const [tab, setTab] = useState<Tab>('directory');
  const [collapsed, setCollapsed] = useState(false);
  const [closeWarning, setCloseWarning] = useState(false);
  const [browseTab, setBrowseTab] = useState<BrowseTab>('directory');
  const [draft, setDraft] = useState<CustomRule>();
  const [jumpRequest, setJumpRequest] = useState<JumpRequest>();
  const jumpSeq = useRef(0);
  const clearJump = useCallback(() => setJumpRequest(undefined), []);
  const [connectionRequest, setConnectionRequest] = useState(0);
  const [jobId, setJobId] = useState<number | null>(null);
  const [starting, setStarting] = useState(false);
  const [snapshotChoice, setSnapshotChoice] = useState<number | null>(null);
  const annotationDrafts = useRef<AnnotationDrafts>(new Map());
  const [reviewDrafts, setReviewDrafts] = useState(false);
  const startingJob = useRef(false);
  const completedJob = useRef<number>(undefined);
  const consideredInventory = useRef<number>(undefined);
  const autoRollups = useRef(new Set<string>());
  const [desiredSettings, setDesiredSettings] = useState<AppSettings>();
  const queuedSettings = useRef<AppSettings>(undefined);
  const settingsQueue = useRef(Promise.resolve());
  const [systemDark, setSystemDark] = useState(() => window.matchMedia('(prefers-color-scheme: dark)').matches);
  const [reportTarget, setReportTarget] = useState<HTMLSpanElement | null>(null);
  const panelToggle = useRef<HTMLButtonElement>(null);
  const [issue, notify] = message.useMessage({maxCount: 2});
  const client = useQueryClient();
  const preferences = useQuery({queryKey: ['settings'], queryFn: api.settings, staleTime: Infinity});
  const settings = desiredSettings ?? preferences.data ?? defaultSettings;
  const {inspectorOpen, unit, percentBasis: basis} = settings;
  const dark = settings.theme === 'dark' || settings.theme === 'system' && systemDark;
  const provider = useQuery({queryKey: ['provider'], queryFn: api.provider});
  const drives = useQuery({queryKey: ['drives'], queryFn: api.drives, refetchOnWindowFocus: 'always'});
  const validDriveChoice = driveChoice && (!drives.data?.length || drives.data.some((drive) => drive.scope === driveChoice))
    ? driveChoice : undefined;
  const scope = validDriveChoice ?? (drives.data?.some((drive) => drive.scope === defaultScope) ?
    defaultScope : drives.data?.[0]?.scope ?? defaultScope);
  const job = useQuery({
    queryKey: ['job', jobId], queryFn: () => api.job(jobId!), enabled: jobId !== null,
    refetchInterval: (query) => query.state.status === 'error' || query.state.data?.finished ? false : 300,
  });
  const active = starting || (jobId !== null && !job.data?.finished && !job.error);
  const snapshots = useQuery({queryKey: ['snapshots', scope], queryFn: () => api.snapshots(scope), refetchOnWindowFocus: 'always',
    refetchInterval: ({state}) => {
      if (!active) return false;
      const current = job.data;
      return current?.kind === 'inventory' && current.scope === scope &&
        !state.data?.find((item) => item.id === current.snapshotId)?.count ? 100 : 600;
    }});
  const activePreview = active && job.data?.kind === 'inventory' && job.data.scope === scope ? job.data.snapshotId : null;
  const snapshot = snapshots.data?.find((item) => item.id === (snapshotChoice ?? activePreview)) ??
    snapshots.data?.find((item) => item.current) ?? snapshots.data?.[0];
  const ready = provider.data?.state === 'ready' || provider.data?.state === 'fixture';
  const connectionLabel = provider.data?.state === 'ready' ? 'Everything 已连接' : provider.data ?
    label(zh.provider, provider.data.state) : provider.error ? 'Everything 检测失败' : 'Everything 连接检测';
  const fixture = provider.data?.state === 'fixture' || snapshot?.source.includes('合成');
  const run = useCallback(async (work: () => Promise<unknown>) => {
    try {await work();} catch (error) {void issue.error(errorText(error));}
  }, [issue]);
  const startJob = useCallback((work: () => Promise<number>) => void run(async () => {
    if (startingJob.current) return;
    startingJob.current = true;
    setStarting(true);
    try {setJobId(await work());} finally {startingJob.current = false; setStarting(false);}
  }), [run]);
  const changeSettings = (patch: Partial<AppSettings>) => {
    const base = queuedSettings.current ?? client.getQueryData<AppSettings>(['settings']);
    if (!base) return;
    const next = {...base, ...patch};
    queuedSettings.current = next;
    setDesiredSettings(next);
    // Send full settings in order so rapid changes cannot overwrite one another.
    settingsQueue.current = settingsQueue.current.then(async () => {
      try {
        const stored = await api.saveSettings(next);
        client.setQueryData(['settings'], stored);
        if (patch.pathSoftwareInference !== undefined) {
          void client.invalidateQueries({queryKey: ['grid-files']});
          void client.invalidateQueries({queryKey: ['software-summary']});
        }
      } catch (error) {void issue.error(errorText(error));}
      finally {
        if (queuedSettings.current === next) {
          queuedSettings.current = undefined;
          setDesiredSettings(undefined);
        }
      }
    });
  };
  useEffect(() => {
    const preference = window.matchMedia('(prefers-color-scheme: dark)');
    const update = () => setSystemDark(preference.matches);
    preference.addEventListener('change', update);
    return () => preference.removeEventListener('change', update);
  }, []);
  useEffect(() => {
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  }, [dark]);
  useEffect(() => {
    const done = job.data;
    if (!done?.finished || completedJob.current === done.id) return;
    completedJob.current = done.id;
    const keys = ['snapshots', 'catalog', 'app-data', 'drives'];
    if (done.kind === 'rollup' || done.kind === 'reclassify') {
      keys.push('grid', 'grid-files', 'detail', 'classification', 'software-summary');
    }
    if (done.kind === 'software') keys.push('software-summary');
    if (done.kind === 'software') keys.push('grid-files');
    for (const key of keys) {
      void client.invalidateQueries({queryKey: [key]});
    }
    if (done.state === 'complete') {
      if (done.kind === 'inventory' && done.scope === scope) setSnapshotChoice(null);
      if (done.kind === 'reclassify' || done.kind === 'rollup') {
        void issue.success(done.kind === 'reclassify' ? '快照已使用最新规则重新识别' : '目录大小补算完成');
      }
    }
  }, [client, issue, job.data, scope]);
  useEffect(() => {
    const done = job.data;
    if (active || !done?.finished || done.kind !== 'inventory' || done.state !== 'complete' ||
      !done.scope || done.snapshotId === null || !preferences.data || provider.isPending ||
      consideredInventory.current === done.id) return;
    if (!settings.autoRollupSizes || provider.data?.fileSize !== true) {
      consideredInventory.current = done.id;
      return;
    }
    const jobScope = done.scope;
    let obsolete = false;
    void run(async () => {
      const refreshed = await client.fetchQuery({
        queryKey: ['snapshots', jobScope], queryFn: () => api.snapshots(jobScope), staleTime: 0,
      });
      const collected = refreshed.find(({id}) => id === done.snapshotId);
      if (obsolete) return;
      consideredInventory.current = done.id;
      if (!collected || !canRollup(collected)) return;
      const generation = `${collected.id}:${collected.revision}`;
      if (autoRollups.current.has(generation)) return;
      autoRollups.current.add(generation);
      startJob(() => api.rollupSizes(collected.id));
    });
    return () => {obsolete = true;};
  }, [active, client, job.data, preferences.data, provider.data?.fileSize, provider.isPending, run,
    settings.autoRollupSizes, startJob]);
  const currentDrive = drives.data?.find((drive) => drive.scope === scope);
  const latest = snapshots.data?.find(s => s.current && s.state === 'complete');
  // 节点 ID 只对所属快照有效。其他卷的草稿不应阻止当前卷采集。
  const pendingDrafts = () => [...annotationDrafts.current].filter(([, value]) => value.snapshotId === latest?.id);
  const lastAttempt = useRef<{enabledAt: number; time: number}>(undefined);
  useEffect(() => {
    const plan = preferences.data?.schedule;
    if (!plan || desiredSettings || active || !ready || snapshots.isPending || snapshots.isError ||
        plan.scope !== scope || currentDrive?.driveType !== 'fixed' || currentDrive.volumeId !== plan.volumeId ||
        (snapshot && !isCurrent(snapshot)) || tab === 'growth' || tab === 'explore') return;
    const tick = () => {
      if ([...annotationDrafts.current.values()].some(d => d.snapshotId === latest?.id) || startingJob.current) return;
      const now = Date.now();
      // 取消或失败后等到下个周期，避免每次轮询重复发起采集。
      const attempt = lastAttempt.current;
      const since = Math.max(plan.enabledAt, latest?.finished ?? 0,
        attempt?.enabledAt === plan.enabledAt ? attempt.time : 0);
      if (now - since < plan.hours * 3600000) return;
      lastAttempt.current = {enabledAt: plan.enabledAt, time: now};
      startJob(() => api.start(scope, plan.volumeId));
    };
    const initial = window.setTimeout(tick, 5000);
    const timer = window.setInterval(tick, 30000);
    return () => {window.clearTimeout(initial); window.clearInterval(timer);};
  }, [preferences.data, desiredSettings, active, ready, snapshots.isPending, snapshots.isError, scope,
    currentDrive, snapshot, latest, tab, startJob]);
  const volumeUsed = snapshot ? snapshot.volumeUsedBytes : currentDrive?.usedBytes ?? null;
  const snapshotState = snapshot ? `${count(snapshot.count)} 个目录 · ` +
    label(zh.state, snapshot.state) : snapshots.isPending ? '正在读取采集记录…' :
    snapshots.isError ? '采集记录读取失败' : '尚无采集记录';
  const rollupAvailable = Boolean(snapshot && canRollup(snapshot) && provider.data?.fileSize === true);
  const browsing = tab !== 'rules' && tab !== 'settings' && tab !== 'growth' && tab !== 'explore';
  const comparing = tab === 'growth';
  const navigate = (next: Tab) => {
    if (next !== 'rules' && next !== 'settings' && next !== 'growth' && next !== 'explore') setBrowseTab(next);
    if (next === 'rules' && tab !== 'rules') setDraft(undefined);
    if (next === 'settings' && tab !== 'settings') setConnectionRequest(0);
    setTab(next);
  };
  const refreshSoftware = () => startJob(api.refreshSoftware);
  const collect = () => {
    if (pendingDrafts().length) {
      setReviewDrafts(true);
      return;
    }
    setSnapshotChoice(null);
    startJob(() => api.start(scope));
  };
  const reviewAnnotation = (nodeId: number) => {
    if (!latest) return;
    setReviewDrafts(false);
    setSnapshotChoice(latest.id);
    navigate('directory');
    if (!inspectorOpen) changeSettings({inspectorOpen: true});
    setJumpRequest({id: ++jumpSeq.current, kind: 'directory', snapshotId: latest.id, nodeId});
  };
  const diagnose = () => {void provider.refetch(); void drives.refetch();};
  const openConnection = () => {
    setTab('settings'); setConnectionRequest((request) => request + 1);
  };
  const reclassify = () => {
    if (snapshot && isCurrent(snapshot)) startJob(() => api.reclassifySnapshot(snapshot.id));
  };
  const success = (text: string) => void issue.success(text);
  const appTheme = useMemo(() => ({algorithm: dark ? theme.darkAlgorithm : theme.defaultAlgorithm,
    token: {
      colorPrimary: dark ? '#0A84FF' : '#007AFF',
      colorPrimaryHover: dark ? '#409CFF' : '#0066D6',
      colorPrimaryActive: dark ? '#0070E0' : '#0055B3',
      colorPrimaryText: dark ? '#78BAFF' : '#005BBF',
      colorPrimaryBg: dark ? 'rgba(10, 132, 255, 0.20)' : 'rgba(0, 122, 255, 0.11)',
      colorTextLightSolid: '#FFFFFF',
      colorBgContainer: dark ? '#161618' : '#FFFFFF',
      colorBgElevated: dark ? '#2B2B2F' : '#FFFFFF',
      colorBorder: dark ? 'rgba(255, 255, 255, 0.14)' : 'rgba(0, 0, 0, 0.12)',
      colorBorderSecondary: dark ? 'rgba(255, 255, 255, 0.075)' : 'rgba(0, 0, 0, 0.065)',
      colorText: dark ? '#F5F5F7' : '#1D1D1F',
      colorTextSecondary: dark ? '#A5A5AA' : '#626268',
      colorTextTertiary: dark ? '#A5A5AA' : '#626268',
      colorTextPlaceholder: dark ? '#A5A5AA' : '#626268',
      colorLink: dark ? '#78BAFF' : '#005BBF',
      colorLinkHover: dark ? '#A8D4FF' : '#0055B3',
      borderRadius: 9, fontSize: 13,
      fontFamily: 'var(--font-sans)',
      motionDurationFast: '140ms', motionDurationMid: '220ms', motionDurationSlow: '320ms',
      motionEaseOut: 'cubic-bezier(0.22, 1, 0.36, 1)',
      motionEaseInOut: 'cubic-bezier(0.25, 0.1, 0.25, 1)',
    },
    components: {
      Select: {optionSelectedFontWeight: 600},
      Segmented: {itemHoverColor: 'var(--text)', itemHoverBg: 'var(--bg-hover)'},
      Table: {rowHoverBg: 'var(--bg-hover)', headerBorderRadius: 12},
      Pagination: {itemActiveColor: 'var(--accent-ink)', itemActiveColorHover: 'var(--accent-ink)'},
    },
  }), [dark]);
  const closeWindow = () => void run(() => getCurrentWindow().close());
  const sidebarToggle = <SidebarToggle collapsed={collapsed} toggle={() => setCollapsed(value => !value)} />;
  return <ConfigProvider locale={zhCN} theme={appTheme}>
    {notify}
    <Modal title="确认关闭目录说明器？" open={closeWarning} okText="关闭窗口" cancelText="留在应用"
      onCancel={() => setCloseWarning(false)} onOk={closeWindow}>
      {annotationDrafts.current.size > 0 && <p>关闭将丢失 {annotationDrafts.current.size} 条未保存的标注草稿。</p>}
      {active && <p>后台任务尚未完成，关闭会中断任务。</p>}
    </Modal>
    <div className="app" data-collapsed={collapsed}>
      <aside id="sidebar" className="rail" aria-label="导航与驱动器" inert={collapsed}>
        <div className="brand" title={'目录说明器 ' + version} data-tauri-drag-region="deep">
          <Icon name="folderOpen" /><strong>目录说明器</strong>
          {!collapsed && sidebarToggle}
        </div>
        <div className="rail-scroll">
          <nav aria-label="视图" className="rail-nav">
            {navSections.map(([title, items]) => (
              <div className="rail-nav-group" key={title} role="group" aria-label={title}>
                <h2>{title}</h2>
                {items.map((item) => <button key={item.id} type="button"
                  aria-current={tab === item.id ? 'page' : undefined} onClick={() => navigate(item.id)}>
                  <Icon name={item.icon} /><span>{item.text}</span>
                </button>)}
              </div>
            ))}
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
                void drives.refetch();
                void client.invalidateQueries({queryKey: ['snapshots', drive.scope]});
              }} />)}
          </section>
        </div>
        {!comparing && <section className="snapshot-picker" aria-label="采集记录">
          <label htmlFor="snapshot">采集记录</label>
          <Select id="snapshot" aria-label="采集记录" value={snapshot?.id}
            placeholder="尚无记录" popupMatchSelectWidth={false} onChange={setSnapshotChoice}
            options={(snapshots.data ?? []).map((entry) => ({value: entry.id,
              label: `${date(entry.finished ?? entry.started)}${entry.volumeId === '' ? ' · 旧版·卷未核验' : entry.current ? ' · 当前' :
                entry.state === 'complete' ? '' : ` · ${label(zh.state, entry.state)}`}`}))} />
        </section>}
        <div className="rail-bottom">
          <button className="connection" title={connectionLabel} onClick={openConnection}>
            <span className="status-dot" data-ready={ready} data-live={provider.data?.state === 'ready'} aria-hidden="true" />
            <span>{connectionLabel}</span>
          </button>
          <button className="icon-button theme-toggle" aria-label="切换深色模式" aria-pressed={dark} disabled={!preferences.data}
            title={dark ? '切换浅色模式' : '切换深色模式'} onClick={() => changeSettings({theme: dark ? 'light' : 'dark'})}>
            <span className="theme-icons"><Icon name="moon" /><Icon name="sun" /></span>
          </button>
        </div>
      </aside>
      <div className="workbench">
        <Modal title="请先处理未保存的标注" open={reviewDrafts} onCancel={() => setReviewDrafts(false)} footer={null}>
          <p>重新采集会将当前快照转为只读。请选择目录，在详情中保存或放弃草稿后再采集。</p>
          {pendingDrafts().map(([id, draft]) =>
            <button className="draft-path" key={id} onClick={() => reviewAnnotation(id)}>{draft.path}</button>)}
        </Modal>
        <header className="work-header" data-tauri-drag-region="deep">
          {collapsed && sidebarToggle}
          <div className="workspace-title" data-tauri-drag-region="deep">
            <h1>{[...navigation, ...maintenance].find((item) => item.id === tab)?.text}</h1>
            <div className="workspace-caption"><strong className="scope-pill numbers">{scope}</strong>
              <span className="snapshot-caption" title={comparing ? undefined : snapshotState}>{comparing ?
                `${count(snapshots.data?.filter((item) => item.state === 'complete' && item.volumeId !== '').length ?? 0)} 份完整快照` :
                snapshotState}</span>
              {fixture && <Pill value="fixture">合成数据</Pill>}
            </div>
          </div>
          {(browsing || comparing || tab === 'explore') && <div className="workspace-actions" data-tauri-drag-region="false">
            {(browsing || tab === 'explore') && rollupAvailable && snapshot && <Button className="rollup" disabled={active || !ready}
              title={snapshot.missingSizeCount ? `${count(snapshot.missingSizeCount)} 个目录缺少完整大小` : undefined}
              onClick={() => startJob(() => api.rollupSizes(snapshot.id))}>
              补算目录大小{snapshot.missingSizeCount > 0 && ` (${count(snapshot.missingSizeCount)})`}
            </Button>}
            {browsing && snapshot && <span className="report-slot" ref={setReportTarget} />}
            <Button type={snapshot || comparing ? 'primary' : 'default'} data-action="inventory" disabled={active || !ready || snapshots.isPending || snapshots.isError}
              title={!ready ? connectionLabel : undefined} onClick={collect}>
              采集目录
            </Button>
            {browsing && snapshot && <button ref={panelToggle} className="icon-button panel-toggle" aria-label="选中时显示详情面板" aria-controls="details"
              title={inspectorOpen ? '关闭自动显示详情' : '选中时显示详情'} aria-pressed={inspectorOpen}
              disabled={!preferences.data}
              onClick={() => changeSettings({inspectorOpen: !inspectorOpen})}><Icon name="panel" /></button>}
          </div>}
          <WindowControls run={run} close={() => annotationDrafts.current.size || active ? setCloseWarning(true) : closeWindow()} />
        </header>
        {(active || job.data?.error || job.error) && <JobProgress
          dismiss={() => setJobId(null)} job={starting ? undefined : job.data} active={active}
          error={job.error ? errorText(job.error) : undefined} cancel={() => void run(async () => {
            if (jobId !== null) client.setQueryData(['job', jobId], await api.cancel(jobId));
          })} />}
        {!snapshot && tab === 'software' && <SoftwareRegistration active={active} refresh={refreshSoftware} />}
        {!snapshot && browsing && <main className="inventory-start">
          <div role="status">
            <span className="item-symbol"><Icon name={ready ? 'drive' : 'info'} /></span>
            {snapshots.isPending ? <h2>{snapshotState}</h2> : snapshots.error ? <>
              <h2>无法读取 {scope} 的采集记录</h2>
              <p>{errorText(snapshots.error)}</p>
              <Button loading={snapshots.isFetching} onClick={() => void snapshots.refetch()}>重新读取</Button>
            </> : active ? <h2>正在等待任务结果…</h2> : provider.isPending ?
              <h2>正在检测 Everything 连接…</h2> : ready ? <>
                <h2>开始分析 {scope}</h2>
                <p>从 Everything 索引读取目录，查看占用和删除风险。<br />采集不会更改文件。</p>
                <Button type="primary" onClick={collect}>采集 {scope} 目录</Button>
              </> : <>
                <h2>暂时无法采集 {scope}</h2>
                <p>{connectionLabel}。{provider.data?.state === 'disconnected' ?
                  '请启动 Everything 完整版的默认实例，等索引加载完成后重新检测。' :
                  '请在连接诊断中查看 Everything 的索引和组件状态。'}</p>
                <div className="panel-actions">
                  <Button type="primary" loading={provider.isFetching} onClick={diagnose}>重新检测</Button>
                  <Button onClick={openConnection}>连接诊断</Button>
                </div>
              </>}
          </div>
        </main>}
        {snapshot && <Workspace key={`${scope}:${snapshot.id}`} snapshot={snapshot} scope={scope}
          annotationDrafts={annotationDrafts.current} tab={browseTab} visible={browsing} ready={ready} active={active} settings={settings}
          settingsLoaded={Boolean(preferences.data)} changeSettings={changeSettings} volumeUsed={volumeUsed}
          run={run} refresh={refreshSoftware} directoryTab={() => navigate('directory')}
          jumpRequest={jumpRequest} clearJump={clearJump}
          reportTarget={reportTarget} restorePanelFocus={() => panelToggle.current?.focus({preventScroll: true})}
          success={success} maintain={(item, fromUnexplained) => {
            setDraft(ruleDraft(item, fromUnexplained));
            setTab('rules');
          }} />}
        {tab === 'explore' && (snapshot?.state === 'complete' ?
          <Explore key={snapshot.id} snapshot={snapshot} snapshots={snapshots.data ?? []}
            unit={unit} active={active} refresh={refreshSoftware}
            directory={(nodeId) => {
              navigate('directory');
              setJumpRequest({id: ++jumpSeq.current, kind: 'directory', snapshotId: snapshot.id, nodeId});
            }}
            software={(softwareId) => {
              navigate('software');
              setJumpRequest({id: ++jumpSeq.current, kind: 'software', snapshotId: snapshot.id, softwareId});
            }} /> : <main className="maintenance">请选择完整快照或采集目录。</main>)}
        {comparing && <GrowthView key={scope} snapshots={snapshots.data ?? []} unit={unit} busy={active}
          pending={snapshots.isPending} issue={snapshots.error ? errorText(snapshots.error) : undefined}
          refresh={() => void snapshots.refetch()}
          openDirectory={(snapshotId, nodeId) => {
            setSnapshotChoice(snapshotId);
            navigate('directory');
            setJumpRequest({id: ++jumpSeq.current, kind: 'directory', snapshotId, nodeId});
          }}
          openSoftware={(snapshotId, softwareId) => {
            setSnapshotChoice(snapshotId);
            navigate('software');
            setJumpRequest({id: ++jumpSeq.current, kind: 'software', snapshotId, softwareId});
          }} />}
        {tab === 'rules' && <RulesManager initial={draft} active={active} canReclassify={isCurrent(snapshot)}
          reclassify={reclassify} run={run} success={success} />}
        {tab === 'settings' && <SettingsPage drive={currentDrive} latest={latest} attempt={lastAttempt.current}
          paused={!ready ? '等待 Everything 就绪' : active ? '正在执行其他任务' :
            snapshot && !isCurrent(snapshot) ? '当前为只读快照' : undefined}
          draftCount={pendingDrafts().length} review={() => setReviewDrafts(true)} settings={settings} change={changeSettings}
          loaded={Boolean(preferences.data)} saving={Boolean(desiredSettings)}
          issue={preferences.error ? errorText(preferences.error) : undefined} retry={() => void preferences.refetch()}
          provider={provider.data} diagnosing={provider.isFetching}
          providerIssue={provider.error ? errorText(provider.error) : undefined}
          diagnose={diagnose}
          connectionRequest={connectionRequest} active={active} canReclassify={isCurrent(snapshot)}
          history={(snapshots.data ?? []).filter((entry) => !entry.current && entry.state !== 'collecting')}
          remove={async (entry) => {
            await api.removeSnapshot(entry);
            setSnapshotChoice((id) => id === entry.id ? null : id);
            await client.invalidateQueries({queryKey: ['snapshots', entry.scope]});
            await client.invalidateQueries({queryKey: ['app-data']});
            success('已移除所选快照，磁盘上的文件和已保存的标注均保留');
          }}
          refreshSoftware={refreshSoftware} reclassify={reclassify} clear={async () => {
            await api.clear();
            annotationDrafts.current.clear();
            setSnapshotChoice(null);
            await client.invalidateQueries({queryKey: ['snapshots']});
            await client.invalidateQueries({queryKey: ['app-data']});
            success('分析缓存已清除');
          }} />}
        {browsing && <footer><span>{zh.coverage}</span>{snapshot &&
          <span>{zh.sizeSource[snapshot.sizeSource]}</span>}</footer>}
      </div>
    </div>
  </ConfigProvider>;
}

function DriveCard({drive, active, unit, select}: {
  drive: DriveInfo; active: boolean; unit: Unit; select: () => void;
}) {
  const usage = formatPercent(drive.usedBytes, drive.totalBytes).replace(/\.00%$/, '%');
  const percent = percentWidth(drive.usedBytes, drive.totalBytes);
  const driveName = {fixed: '本地卷', removable: '可移动卷', network: '网络卷', other: '无卷标'};
  return <button className="drive-card" data-drive={drive.letter} aria-pressed={active}
    onClick={select}
    title={`${drive.letter}: · ${drive.label || '无卷标'} · 已用 ${formatBytes(drive.usedBytes, 'B')} / 总容量 ${formatBytes(drive.totalBytes, 'B')}`}>
    <span className="drive-name">
      <strong className="drive-letter numbers">{drive.letter}:</strong>
      <span className="drive-label">{drive.label || driveName[drive.driveType]}</span>
      <strong className="drive-percent numbers">{usage}</strong>
    </span>
    <span className="drive-usage numbers"><span>{formatBytes(drive.usedBytes, unit)}</span>
      <span> / {formatBytes(drive.totalBytes, unit)}</span></span>
    <span className="meter drive-meter" data-band={percent >= 90 ? 'high' : percent >= 75 ? 'mid' : 'low'}
      role="img" aria-label={`卷已用 ${usage}`}>
      <span style={{width: `${percent}%`}} />
    </span>
  </button>;
}

function JobProgress({job, active, cancel, error, dismiss}: {
  dismiss: () => void;
  job?: Job; active: boolean; cancel: () => void; error?: string;
}) {
  const task = job?.kind === 'rollup' ? '正在从文件索引补算目录大小' :
    job?.kind === 'reclassify' ? '正在使用最新规则重新识别快照' :
    job?.kind === 'software' ? '正在读取软件登记' : '正在采集目录';
  const state = job?.state === 'cancelling' ? '正在请求取消' :
    job?.state === 'publishing' ? '正在发布快照' : job ? task : '正在启动任务…';
  const problem = job?.state === 'cancelled' ? '任务已取消' : job?.error?.detail ?? error;
  const total = job?.listedTotal ?? null;
  return <div className="job-strip" data-error={Boolean(problem && job?.state !== 'cancelled')}
    role="status">
    <span className="job-label">{problem ?? state}</span>
    {!active && <Button size="small" onClick={dismiss}>关闭</Button>}
    {active && <>
      <span className="meter job-meter" aria-hidden="true">{total !== null && <span style={{
        width: `${percentWidth(String(job?.downloaded ?? 0), String(total))}%`,
      }} />}</span>
      {job?.kind !== 'software' && <span className="job-count numbers">
        {count(job?.downloaded ?? 0)}{total !== null ? ` / ${count(total)}` : ''}
      </span>}
    </>}
    {active && <Button size="small" disabled={!job || job.finished !== null ||
      job.state === 'cancelling' ||
      job.state === 'publishing'} onClick={cancel}>取消任务</Button>}
  </div>;
}

type WorkspaceProps = {
  annotationDrafts: AnnotationDrafts; snapshot: Snapshot; scope: string; tab: BrowseTab; visible: boolean; ready: boolean; active: boolean;
  settings: AppSettings; settingsLoaded: boolean; changeSettings: (patch: Partial<AppSettings>) => void;
  volumeUsed: string | null;
  run: (work: () => Promise<unknown>) => Promise<void>; refresh: () => void;
  directoryTab: () => void; success: (message: string) => void;
  jumpRequest?: JumpRequest; clearJump: () => void;
  reportTarget: HTMLElement | null; restorePanelFocus: () => void;
  maintain: (item: GridItem, fromUnexplained?: boolean) => void;
};
function Workspace({annotationDrafts, snapshot, scope, tab, visible, ready, active, settings, settingsLoaded,
  changeSettings, volumeUsed, run, refresh, directoryTab, jumpRequest, clearJump, reportTarget, restorePanelFocus,
  success, maintain}: WorkspaceProps) {
  const client = useQueryClient();
  const {unit, percentBasis: basis} = settings;
  const showFiles = settings.showFiles && isCurrent(snapshot);
  const [selected, setSelected] = useState<GridItem>();
  const [sortChoice, setSortChoice] = useState<Partial<Record<BrowseTab, Sort>>>({});
  const sort = sortChoice[tab] ?? ((tab === 'unknown' || tab === 'development') ? 'largest' : settings.defaultSort);
  const [selectionTab, setSelectionTab] = useState(tab);
  const [selectionSort, setSelectionSort] = useState(sort);
  // 导出和打开目录都依赖当前选中项，切换结果集时不能沿用上一页的目录。
  if (selectionTab !== tab || selectionSort !== sort) {
    setSelectionTab(tab);
    setSelectionSort(sort);
    setSelected(undefined);
  } else if (!showFiles && selected?.kind === 'file') {
    setSelected(undefined);
  }
  const showInspector = visible && settings.inspectorOpen && Boolean(selected);
  const [retainInspector, setRetainInspector] = useState(showInspector);
  useEffect(() => {
    if (showInspector) {
      setRetainInspector(true);
      return;
    }
    // Keep the content present during the exit, then reset the panel's local forms.
    const timer = window.setTimeout(() => setRetainInspector(false), panelDuration);
    return () => window.clearTimeout(timer);
  }, [showInspector]);
  const [rowHeight, setRowHeight] = useState(() => {
    const saved = Number(localStorage.getItem('treeRowHeight'));
    return [28, 36, 48].includes(saved) ? saved : 36;
  });
  const [expanded, setExpanded] = useState<Expansion>(new Map());
  // 折叠分支不再参与查询，重新打开时再恢复其内部展开的目录。
  const folded = useRef(new Map<number, Directory[]>());
  const resetTree = () => {
    folded.current.clear();
    setExpanded(new Map());
  };
  const [focus, setFocus] = useState<Directory>();
  const [search, setSearch] = useState('');
  const [term, setTerm] = useState('');
  const [quick, setQuick] = useState<{tab: BrowseTab; value: Filter}>();
  const sortBy = (value: Sort) => setSortChoice((prior) => ({...prior, [tab]: value}));
  const bySoftware = useQuery({
    queryKey: ['software-summary', snapshot?.id, snapshot?.revision],
    queryFn: () => api.summary(snapshot!.id, true),
    enabled: Boolean(snapshot && tab === 'software'),
  });
  const [softwareId, setSoftware] = useState<string | null>(null);
  const [purpose, setPurpose] = useState<Purpose | null>(null);
  const products = bySoftware.data?.groupBytes ?? [];
  const currentProduct = products.find(([id]) => id === softwareId) ?? products[0];
  const software = currentProduct?.[0] ?? null;
  const registration = bySoftware.data?.registered;
  const catalogIncomplete = bySoftware.data?.catalogIncomplete;
  const snapshotRegistered = bySoftware.data?.snapshotRegistered;
  const reviewIds = useMemo(() => new Set(!registration || catalogIncomplete ? [] :
    snapshotRegistered?.filter((id) => !Object.hasOwn(registration, id))), [registration, catalogIncomplete, snapshotRegistered]);
  const selectedPurpose = softwareId === software ? purpose : null;
  const chooseProduct = useCallback((id: string) => {
    setSoftware(id);
    setPurpose(null);
    setSelected(undefined);
  }, []);
  const [groupUnexplained, setGroupUnexplained] = useState(true);
  const [unexplainedSoftware, setUnexplainedSoftware] = useState<{value: string; label: string}>();
  const [report, setReport] = useState<{item?: GridItem; all: boolean}>();
  if (report?.item?.kind === 'file' && !showFiles) setReport(undefined);
  const [exporting, setExporting] = useState(false);
  const clearSelection = useCallback(() => {
    setSelected(undefined);
    setReport((current) => current?.all ? {all: true} : undefined);
  }, []);
  const locationRequest = useRef(0);
  const mainPane = useRef<HTMLElement>(null);
  useEffect(() => {
    const next = search.trim();
    if (next === term) return;
    const timer = setTimeout(() => {setTerm(next); setSelected(undefined);}, 170);
    return () => clearTimeout(timer);
  }, [search, term]);
  const filter = quick?.tab === tab ? quick.value : undefined;
  const chooseFilter = (value: Filter) => {
    setSelected(undefined);
    setQuick(filter === value ? undefined : {tab, value});
  };
  const hierarchical = tab === 'directory' && !term && !filter;
  const [toolsOpen, setToolsOpen] = useState(false);
  const [projectsOpen, showProjects] = useState(false);
  const [devPurpose, setDevPurpose] = useState<Purpose | null>(null);
  const projects = useQuery({
    queryKey: ['project-usage', snapshot.id, snapshot.revision],
    queryFn: () => api.projects(snapshot),
    enabled: visible && tab === 'development' && projectsOpen && snapshot.state === 'complete',
  });
  const mode = tab === 'development' ? 'development' : tab === 'junk' ? 'junk' : tab === 'unknown' ? 'unexplained' : 'all';
  const view: View = {
    ...branchView(hierarchical ? focus?.id ?? null : null), search: term, sort,
    mode: hierarchical ? 'branch' : mode, software: tab === 'software' ? software : null,
    ...(tab === 'development' ? {purpose: devPurpose} : {}),
    ...(tab === 'software' ? {purpose: selectedPurpose} : {}),
    ...(tab === 'unknown' && groupUnexplained ? {groupUnexplained: true} : {}),
    ...(tab === 'unknown' && unexplainedSoftware ? {unexplainedSoftware: unexplainedSoftware.value} : {}),
    ...filters.find((item) => item.id === filter)?.view,
  };
  const groupView: View = {...view, sort: 'name', groupUnexplained: undefined, unexplainedSoftware: undefined};
  const unexplainedGroups = useQuery({
    queryKey: ['unexplained-software', snapshot?.id, snapshot?.revision, groupView],
    queryFn: () => api.unexplainedSoftware(snapshot!, groupView),
    enabled: Boolean(snapshot && visible && tab === 'unknown'),
  });
  const detailId = selected?.kind === 'directory' ? selected.entry.id : null;
  const detail = useQuery({queryKey: ['detail', snapshot?.id, detailId, snapshot?.revision],
    queryFn: () => api.detail(snapshot!.id, detailId!),
    enabled: Boolean(snapshot && visible && (showInspector || tab === 'unknown') && detailId !== null)});
  const detailedDirectory = detail.data?.directory;
  const draftUnexplained = selected?.kind === 'directory' && detailedDirectory?.id === selected.entry.id ?
    () => maintain({...selected, entry: detailedDirectory}, true) : undefined;
  const fileParentId = selected?.kind === 'file' ? selected.parentId : null;
  const fileParent = useQuery({
    queryKey: ['detail', snapshot?.id, fileParentId, snapshot?.revision],
    queryFn: () => api.detail(snapshot!.id, fileParentId!),
    enabled: Boolean(snapshot && showInspector && fileParentId !== null),
  });
  const inspected = selected?.kind === 'file' && fileParent.data ?
    {...selected, parentBytes: fileParent.data.directory.sizeState === 'partial' ? null : fileParent.data.directory.bytes} : selected;
  const lastInspected = useRef<GridItem | undefined>(undefined);
  const lastDetail = useRef<typeof detail.data>(undefined);
  if (showInspector && inspected) {
    lastInspected.current = inspected;
    lastDetail.current = detail.data;
  } else if (!retainInspector) {
    lastInspected.current = undefined;
    lastDetail.current = undefined;
  }
  const focused = useQuery({
    queryKey: ['detail', snapshot?.id, focus?.id, snapshot?.revision],
    queryFn: () => api.detail(snapshot!.id, focus!.id),
    enabled: Boolean(snapshot && focus && hierarchical),
  });
  const showSummary = (tab === 'directory' || tab === 'junk') && snapshot.state === 'complete';
  const summary = useQuery({queryKey: ['classification', snapshot.id, snapshot.revision],
    queryFn: () => api.classificationSummary(snapshot.id), enabled: showSummary});
  const classifications = showSummary ? summary.data : undefined;
  const visibleFilters = (classifications ? quickFilters : filters)
    .filter(({id}) => tab !== 'junk' || id !== 'unknown');
  const selectDirectory = (entry: Directory) => ({key: directoryKey(entry.id), kind: 'directory' as const, entry});
  const toggle = (entry: Directory) => {
    const next = new Map(expanded);
    if (next.delete(entry.id)) {
      setSelected((current) => current && withinDirectory(current.entry.path, entry.path) ?
        selectDirectory(entry) : current);
      const descendants: Directory[] = [];
      // The parent is always opened before its descendants.
      const closed = new Set([entry.id]);
      for (const [id, item] of next) {
        if (item.parentId !== null && closed.has(item.parentId)) {
          closed.add(id);
          descendants.push(item);
          next.delete(id);
        }
      }
      folded.current.set(entry.id, descendants);
    } else {
      next.set(entry.id, entry);
      for (const child of folded.current.get(entry.id) ?? []) next.set(child.id, child);
      folded.current.delete(entry.id);
    }
    setExpanded(next);
  };
  const save = (revision: number, annotation: Annotation) => run(async () => {
    if (!snapshot || detailId === null) return;
    try {
      await api.annotation(snapshot.id, detailId, revision, annotation);
    } catch (error) {
      if ((error as {code?: string})?.code === 'annotation_conflict') {
        await client.invalidateQueries({queryKey: ['detail', snapshot.id, detailId]});
      }
      throw error;
    }
    if (annotationDrafts.get(detailId)?.annotation === annotation) annotationDrafts.delete(detailId);
    await client.invalidateQueries({queryKey: ['snapshots', scope]});
    await client.invalidateQueries({queryKey: ['detail', snapshot.id, detailId]});
    success('已保存本机标注');
  });
  const scopeSnapshot = tab === 'software' && software === null ? undefined : snapshot;
  const canExport = search.trim() === term && snapshot.state !== 'collecting' &&
    (detailId !== null || snapshot.state === 'complete');
  const reportItem = report?.item;
  const wholeReport = report?.all === true;
  const reportingFile = !wholeReport && reportItem?.kind === 'file';
  const clearFilter = () => {
    setSelected(undefined);
    setPurpose(null); setDevPurpose(null); setQuick(undefined); setSearch(''); setTerm(''); setUnexplainedSoftware(undefined);
  };
  type Place = {
    directory?: Directory; target?: Directory; search?: string; filter?: Filter;
    expanded?: Expansion; folded?: Map<number, Directory[]>;
  };
  const [past, setPast] = useState<Place[]>([]);
  const [future, setFuture] = useState<Place[]>([]);
  const [reveal, setReveal] = useState<Directory>();
  const finishReveal = useCallback(() => setReveal(undefined), []);
  const currentPlace = (): Place => ({
    directory: focus, expanded, folded: new Map(folded.current),
    search: tab === 'directory' ? term : '', filter: tab === 'directory' ? filter : undefined,
    target: tab === 'directory' && selected?.kind === 'directory' ? selected.entry : undefined,
  });
  function visit(place: Place) {
    locationRequest.current += 1;
    directoryTab();
    setSelectionTab('directory');
    setSelectionSort(sortChoice.directory ?? settings.defaultSort);
    setFocus(place.directory);
    setExpanded(place.expanded ?? new Map());
    folded.current = new Map(place.folded);
    setSearch(place.search ?? '');
    setTerm(place.search ?? '');
    setQuick(place.filter ? {tab: 'directory', value: place.filter} : undefined);
    setUnexplainedSoftware(undefined);
    const item = place.target ?? (place.search || place.filter ? undefined : place.directory);
    setSelected(item ? selectDirectory(item) : undefined);
    setReveal(place.target?.id === place.directory?.id ? undefined : place.target);
    requestAnimationFrame(() => mainPane.current?.querySelector<HTMLElement>('.treegrid')?.focus({preventScroll: true}));
  }
  function jump(directory?: Directory, target?: Directory) {
    const place = currentPlace();
    setPast((history) => [...history.slice(-49), place]);
    setFuture([]);
    visit({directory, target});
  }
  const previous = past.length ? () => {
    setFuture([...future, currentPlace()]);
    setPast(past.slice(0, -1));
    visit(past[past.length - 1]);
  } : undefined;
  const next = future.length ? () => {
    setPast([...past, currentPlace()]);
    setFuture(future.slice(0, -1));
    visit(future[future.length - 1]);
  } : undefined;
  useEffect(() => () => {locationRequest.current += 1;}, [tab, visible, snapshot.revision]);
  // 列表会缩短超过 640 个字符的路径，复制和编写规则必须使用完整值。
  const fullDirectory = async (entry: Directory) => entry.path.endsWith('…') ?
    (await api.detail(snapshot.id, entry.id)).directory : entry;
  function locateDirectory(entry: Directory) {
    const request = ++locationRequest.current;
    void run(async () => {
      const parent = entry.parentId === null ? undefined : (await api.detail(snapshot.id, entry.parentId)).directory;
      if (request === locationRequest.current) jump(parent, entry);
    });
  }
  useEffect(() => {
    if (!jumpRequest || jumpRequest.snapshotId !== snapshot.id) return;
    clearJump();
    if (jumpRequest.kind === 'software') {
      chooseProduct(jumpRequest.softwareId);
      return;
    }
    const request = ++locationRequest.current;
    void run(async () => {
      const target = (await api.detail(snapshot.id, jumpRequest.nodeId)).directory;
      if (request !== locationRequest.current) return;
      const parent = target.parentId === null ? undefined : (await api.detail(snapshot.id, target.parentId)).directory;
      if (request === locationRequest.current) jump(parent, target);
    });
  }, [jumpRequest, snapshot.id, clearJump, chooseProduct, run]);
  const copyText = (text: string | Promise<string>) => void run(async () => {
    await navigator.clipboard.writeText(await text);
    success('已复制到剪贴板');
  });
  const openDirectory = isCurrent(snapshot) && !snapshot.source.includes('合成') ?
    (item: GridItem) => void run(() => api.openDirectory(snapshot.id,
      item.kind === 'directory' ? item.entry.id : item.parentId)) : undefined;
  const menuFor = (item: GridItem) => [
    ...(openDirectory ? [{key: 'explorer', label: item.kind === 'directory' ? '打开目录' : '打开所在目录',
      onClick: () => openDirectory(item)}] : []),
    ...(item.kind === 'directory' ? [
      {key: 'enter', label: '进入目录', onClick: () => jump(item.entry)},
      {key: 'locate', label: '在目录树中定位', onClick: () => locateDirectory(item.entry)},
    ] : [{key: 'parent', label: '进入所在目录', onClick: () => goToPath(parentPath(item.entry.path, scope))}]),
    {key: 'name', label: '复制名称', onClick: () => copyText(item.entry.name)},
    {key: 'path', label: '复制完整路径', onClick: () => copyText(item.kind === 'directory' ? fullDirectory(item.entry).then((entry) => entry.path) : item.entry.path)},
    {key: 'summary', label: '复制用途说明', onClick: () => copyText(item.entry.attribution.summary)},
    ...(item.kind === 'directory' ? [{key: 'rule', label: '编写目录规则', onClick: () => void run(async () => maintain({...item, entry: await fullDirectory(item.entry)}, tab === 'unknown'))}] : []),
  ];
  const focusedDirectory = focused.data?.directory ?? focus;
  const located = hierarchical && focusedDirectory ? selectDirectory(focusedDirectory) : inspected;
  const location = located?.kind === 'file' ? parentPath(located.entry.path, scope) : located?.kind === 'directory' && detail.data?.directory.id === located.entry.id ?
    detail.data.directory.path : located?.entry.path ?? scope;
  const goToPath = (input: string) => {
    const raw = input.trim().replace(/^"(.*)"$/, '$1').replaceAll('/', '\\');
    const path = raw.replace(/\\+$/, '') + (/^[a-z]:\\*$/i.test(raw) ? '\\' : '');
    if (!path.toLowerCase().startsWith(scope.toLowerCase())) {
      void run(async () => {throw new Error('请输入当前磁盘的完整目录路径。');});
      return;
    }
    if (path.toLowerCase() === scope.toLowerCase()) {jump(); return;}
    const known = [...expanded.values(), fileParent.data?.directory].find((entry) => entry?.path === path);
    if (known) {jump(known); return;}
    if (!snapshot) return;
    const request = ++locationRequest.current;
    void run(async () => {
      const parentId = located?.kind === 'file' ? located.parentId : located?.entry.parentId;
      if (parentId != null && (located?.kind === 'file' ? location : parentPath(location, scope)) === path) {
        const parent = await api.detail(snapshot.id, parentId);
        if (request === locationRequest.current) jump(parent.directory);
        return;
      }
      const entry = await api.findDirectory(snapshot.id, path);
      if (request === locationRequest.current) jump(entry);
    });
  };
  const goBack = hierarchical && focusedDirectory ?
    () => goToPath(parentPath(focusedDirectory.path, scope)) : undefined;
  const collapseAll = () => {
    if (selected) {
      const ancestor = [...expanded.values()].find((entry) => withinDirectory(selected.entry.path, entry.path));
      if (ancestor) setSelected(selectDirectory(ancestor));
    }
    resetTree();
  };
  return <div className="workspace" data-software={tab === 'software'} hidden={!visible} data-inspector={showInspector}
    style={{'--panel-duration': `${panelDuration}ms`} as CSSProperties}>
    {visible && reportTarget && createPortal(
      <Button className="report-button" aria-label="导出报告" title="导出报告" icon={<Icon name="export" />} disabled={!canExport}
        onClick={() => setReport({item: selected, all: !selected})}>导出报告</Button>, reportTarget,
    )}
    <div className="control-deck" data-tools={toolsOpen}>
      <div className="view-tools">
        <div className="view-tools-primary">
          <Input className="search" aria-label="搜索目录" prefix={<Icon name="search" />} allowClear
            placeholder="搜索目录名或路径" value={search} maxLength={256}
            onChange={(event) => setSearch(event.target.value)} />
          <Select<Sort> aria-label="排序" value={sort} onChange={sortBy} options={options(zh.sort)} />
          {tab === 'development' && <Select<Purpose | 'all'> aria-label="开发目录用途" value={devPurpose ?? 'all'}
            options={[{value: 'all', label: '全部开发用途'}, ...options(zh.purpose)]}
            onChange={value => {setSelected(undefined); setDevPurpose(value === 'all' ? null : value);}} />}
          <Button className="display-options" aria-expanded={toolsOpen} onClick={() => setToolsOpen(!toolsOpen)}>显示选项</Button>
          {tab === 'directory' && <div className="tree-actions">
            <Select<number> aria-label="目录行高" className="row-density" value={rowHeight} disabled={!hierarchical}
              options={[{value: 28, label: '紧凑'}, {value: 36, label: '标准'}, {value: 48, label: '舒适'}]}
              onChange={(height) => {setRowHeight(height); localStorage.setItem('treeRowHeight', String(height));}} />
            {isCurrent(snapshot) ? <label className="file-switch" title={hierarchical ? undefined : '清除筛选后可在目录树中显示文件'}>
              <Switch size="small" aria-label="显示文件" disabled={!settingsLoaded || !hierarchical}
                checked={showFiles} onChange={(showFiles) => changeSettings({showFiles})} /><span>显示文件</span>
            </label> : <span className="secondary" title="实时文件不属于历史快照">仅显示目录</span>}
            <Button className="collapse-all" icon={<Icon name="collapse" />}
              disabled={!expanded.size || !hierarchical} onClick={collapseAll}>
              收起全部 ({count(hierarchical ? expanded.size : 0)})
            </Button>
          </div>}
        </div>
        <div className="view-tools-display">
          <Segmented<Unit> size="small" aria-label="占用单位" title="1 GB = 1024 MB · 1 MB = 1024 KB"
            disabled={!settingsLoaded} value={unit} onChange={(unit) => changeSettings({unit})} options={units} />
          <Segmented<PercentBasis> size="small" aria-label="百分比口径" value={basis} disabled={!settingsLoaded}
            onChange={(percentBasis) => changeSettings({percentBasis})}
            options={[{label: '占父目录 %', value: 'parent'}, {label: '占磁盘已用 %', value: 'volume'}]} />
        </div>
      </div>
      {tab === 'development' && <div className="classification-status analysis-line">
        <Button size="small" disabled={snapshot.state !== 'complete'} onClick={() => showProjects(true)}>项目占用排行</Button>
        开发工具、依赖仓库与构建产物可能包含共享数据。
      </div>}
      <Modal title="项目占用排行" open={visible && tab === 'development' && projectsOpen}
        onCancel={() => showProjects(false)} footer={null} width={680}>
        <p>按依赖和构建目录的直接父路径分组，展示整个快照前 100 项。已排除嵌套子目录，未排除硬链接。≥ 表示大小不完整。点击定位首个关联目录。</p>
        {projects.error ? <p role="alert">{errorText(projects.error)} <Button onClick={() => void projects.refetch()}>重试</Button></p> :
          projects.isPending ? '正在汇总…' : !projects.data.length ? '快照中没有识别到依赖或构建目录。' :
          <div className="project-ranking">{projects.data.map(project =>
            <button key={project.node} className="draft-path" onClick={() => void run(async () => {
              const target = (await api.detail(snapshot.id, project.node)).directory;
              const parent = target.parentId === null ? undefined : (await api.detail(snapshot.id, target.parentId)).directory;
              showProjects(false);
              jump(parent, target);
            })}>
              <span>{project.path}</span><span>{project.count} 项</span>
              <strong>{project.incomplete && project.bytes !== null && '≥ '}{formatBytes(project.bytes, unit)}</strong>
            </button>)}</div>}
      </Modal>
      {classifications ? <Classifications info={classifications} unit={unit} filter={filter} choose={chooseFilter} /> :
        tab === 'junk' && <div className="classification-status" role="status">{
          summary.error ? errorText(summary.error) : snapshot.state === 'complete' ? '正在汇总分类…' :
            '采集完成后显示待核对目录占用'}</div>}
      <div className="context-strip">
        <Breadcrumb previous={previous} next={next} active={visible} scope={scope} path={location} go={goToPath} back={goBack} />
        <div className="quick-filters" role="group" aria-label="快捷筛选">
          {visibleFilters.map((item) => <button key={item.id} data-filter={item.id}
            className="filter-chip" aria-pressed={filter === item.id}
            onClick={() => chooseFilter(item.id)}>{item.text}</button>)}
          {(filter || search || (tab === 'development' && devPurpose) || (tab === 'software' && selectedPurpose) || (tab === 'unknown' && unexplainedSoftware)) && <button className="clear-filter" onClick={clearFilter}>
            清除筛选
          </button>}
        </div>
      </div>
    </div>
      {tab === 'software' && <SoftwareCatalog active={active} refresh={refresh}
        chosen={software} choose={chooseProduct} groups={products} reviewIds={reviewIds} pathOnly={bySoftware.data?.pathOnly ?? []}
        status={bySoftware.error ? errorText(bySoftware.error) : snapshot && bySoftware.isPending ?
          '正在汇总软件占用…' : '当前快照没有关联软件'}
        unit={unit} basis={basis} used={volumeUsed} />}
    <main ref={mainPane} className="main-pane" aria-label="目录工作区">
      {tab === 'software' && currentProduct && <SoftwareBreakdown group={currentProduct}
        programs={bySoftware.data?.localPrograms?.[currentProduct[0]] ?? []}
        versions={registration?.[currentProduct[0]]} review={reviewIds.has(currentProduct[0])}
        incomplete={Boolean(bySoftware.data?.catalogIncomplete)}
        items={bySoftware.data?.softwarePurposes?.[currentProduct[0]] ?? []} selected={selectedPurpose}
        unit={unit} inferred={bySoftware.data?.pathOnly?.includes(currentProduct[0]) ?? false}
        choose={(value) => {setSoftware(currentProduct[0]); setPurpose(value); setSelected(undefined);}} />}
      <TreeGrid menuFor={menuFor} reveal={reveal} finishReveal={finishReveal} rowHeight={rowHeight} snapshot={scopeSnapshot} scope={scope} view={view} hierarchical={hierarchical}
        showFiles={showFiles} canFetchFiles={visible && ready && !active} expanded={expanded} toggle={toggle}
        selected={selected} select={setSelected} clearSelection={clearSelection} unit={unit} basis={basis} used={volumeUsed}
        focus={focusedDirectory} sortBy={sortBy} enter={jump} back={goBack}
        unexplained={tab === 'unknown' ? {
          group: (group) => {setGroupUnexplained(group); setSelected(undefined);}, draft: draftUnexplained,
          software: unexplainedSoftware,
          chooseSoftware: (group) => {setUnexplainedSoftware(group); setSelected(undefined);},
          softwareOptions: (unexplainedGroups.data ?? []).map(([value, name]) => ({
            value, label: value === 'unknown' ? '归属不明' : value === 'conflicting' ? '归属冲突' : name,
          })),
          softwareLoading: unexplainedGroups.isFetching,
          softwareRetry: unexplainedGroups.isError ? () => void unexplainedGroups.refetch() : undefined,
          issue: detail.error ? errorText(detail.error) : undefined,
          retry: () => void detail.refetch(),
          pending: detail.isFetching,
        } : undefined}
        empty={tab === 'software' && software === null ?
          '选择一项软件查看关联目录' : hierarchical ? '当前范围没有可显示的目录或文件' :
            tab === 'development' ? '没有匹配的开发工具、依赖仓库或构建产物' :
            tab === 'unknown' ? (term || filter || unexplainedSoftware ? '没有符合筛选条件的待解释目录' : '当前快照没有待解释目录') :
              '没有符合条件的目录'} />
    </main>
    <div className="inspector-shell" inert={!showInspector}>
      <WidthHandle panel />
      {visible && (showInspector || retainInspector) ? <Inspector locked={active} item={showInspector ? inspected : lastInspected.current}
        detail={showInspector ? detail.data : lastDetail.current} snapshot={snapshot}
        pending={detail.isFetching} issue={detail.error ? errorText(detail.error) : undefined}
        unit={unit} basis={basis} used={volumeUsed} scope={scope} close={() => {
          if (window.matchMedia('(max-width: 960px)').matches) {
            setSelected(undefined);
            mainPane.current?.querySelector<HTMLElement>('.treegrid')?.focus({preventScroll: true});
          } else {
            restorePanelFocus();
            changeSettings({inspectorOpen: false});
          }
        }}
        drafts={annotationDrafts} save={save} openDirectory={openDirectory} maintain={tab === 'unknown' ? draftUnexplained : maintain}
        focus={() => {
          if (selected?.kind === 'directory') jump(detail.data?.directory ?? selected.entry);
        }} /> : <div id="details" hidden />}
    </div>
    <Modal className="export-modal" title={reportingFile ? '导出文件报告' : '导出目录报告'}
      open={visible && Boolean(report)} onCancel={() => {if (!exporting) setReport(undefined);}} footer={null}>
      <p>{reportingFile ? '仅导出这个文件的路径、索引大小和分类信息，不含文件内容。' :
        wholeReport ? '包含此快照中所有目录的路径、分类、证据和已保存的标注，不受当前筛选限制。' :
          '仅导出这个目录的路径、分类、证据和已保存的标注。'}</p>
      <div className="export-scope">
        <p><strong>{wholeReport ? '整个快照' : reportingFile ? '所选文件' : '所选目录'}</strong>
          <span className="numbers">{wholeReport ? scope + ' · ' + count(snapshot.count) + ' 个目录' : reportItem?.entry.path}</span></p>
        {reportItem && snapshot.state === 'complete' && <Checkbox disabled={exporting} checked={wholeReport}
          onChange={(event) => setReport({item: reportItem, all: event.target.checked})}>导出整个快照</Checkbox>}
      </div>
      <div className="modal-actions">{(['json', 'csv'] as const).map((format) =>
        <Button key={format} type={format === 'json' ? 'primary' : 'default'} icon={<Icon name="export" />}
          loading={exporting} onClick={() => void run(async () => {
          if (!report || exporting) return;
          // 只有明确选择整份快照时才发送空数组，选中项失效时不能放大导出范围。
          const selection = wholeReport ? [] : !reportItem ? undefined : reportItem.kind === 'file' ? {
            parentId: reportItem.parentId, path: reportItem.entry.path, sort: reportItem.sort, offset: reportItem.offset,
          } : [reportItem.entry.id];
          if (!selection) return;
          setExporting(true);
          try {
            const result = await api.export(snapshot, selection, format);
            if (result) {setReport(undefined); success(`已导出 ${count(result.count)} 项`);}
          } finally {setExporting(false);}
        })}>{format.toUpperCase()}</Button>)}</div>
    </Modal>
  </div>;
}

function withinDirectory(path: string, directory: string) {
  return path.toLowerCase().startsWith(`${directory.replace(/\\+$/, '').toLowerCase()}\\`);
}

function parentPath(path: string, scope: string) {
  const directory = path.replace(/\\+$/, '');
  return path.slice(0, Math.max(scope.length, directory.lastIndexOf('\\')));
}

function Breadcrumb({scope, path, go, back, previous, next, active}: {
  previous?: () => void; next?: () => void; active: boolean;
  scope: string; path: string; go: (path: string) => void; back?: () => void;
}) {
  const rail = useRef<HTMLDivElement>(null);
  const [editing, setEditing] = useState(false);
  useEffect(() => {
    if (!active) return;
    const shortcut = (event: KeyboardEvent) => {
      if (event.target instanceof HTMLElement && event.target.closest('input, textarea, [contenteditable=true]')) return;
      if (event.defaultPrevented || document.querySelector('.ant-modal-wrap:not([style*="display: none"])')) return;
      if (event.ctrlKey && event.key.toLowerCase() === 'l') setEditing(true);
      else if (event.altKey && event.key === 'ArrowLeft' && previous) previous();
      else if (event.altKey && event.key === 'ArrowRight' && next) next();
      else if (event.altKey && event.key === 'ArrowUp' && back) back();
      else return;
      event.preventDefault();
    };
    window.addEventListener('keydown', shortcut);
    return () => window.removeEventListener('keydown', shortcut);
  }, [active, previous, next, back]);
  useEffect(() => {
    if (rail.current) rail.current.scrollLeft = rail.current.scrollWidth;
  }, [path]);
  const segments = path.slice(scope.length).split('\\').filter(Boolean);
  return <nav className="breadcrumb" aria-label="当前位置">
    <button type="button" disabled={!previous} onClick={previous} aria-label="后退" title="后退 · Alt + ←"><Icon name="back" /></button>
    <button type="button" disabled={!next} onClick={next} aria-label="前进" title="前进 · Alt + →"><Icon name="enter" /></button>
    {back && <button type="button" className="breadcrumb-back" aria-label="返回上一级" onClick={back} title="返回上一级 · Backspace">
      <Icon name="back" />
    </button>}
    {editing ? <input className="path-input" autoFocus aria-label="输入目录路径" defaultValue={path}
      onFocus={(event) => event.target.select()} onBlur={() => setEditing(false)}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return;
        if (event.key === 'Enter') {go(event.currentTarget.value); setEditing(false);}
        if (event.key === 'Escape') setEditing(false);
      }} /> : <div ref={rail} className="breadcrumb-path">
      {segments.length ? <button className="numbers" onClick={() => go(scope)}>{scope}</button> :
        <span className="numbers" aria-current="location">{scope}</span>}
      {segments.map((part, index) => {
        const target = `${scope}${segments.slice(0, index + 1).join('\\')}`;
        return <span className="breadcrumb-part" key={target}><Icon name="chevron" />
          {index === segments.length - 1 ? <span aria-current="location" title={path}>{part}</span> :
            <button onClick={() => go(target)} title={target}>{part}</button>}
        </span>;
      })}
    </div>}
    {!editing && <button type="button" className="edit-path" onClick={() => setEditing(true)}
      title="输入目录路径 · Ctrl + L">输入路径</button>}
  </nav>;
}

function Classifications({info, unit, filter, choose}: {
  info: ClassificationSummary; unit: Unit; filter?: Filter; choose: (value: Filter) => void;
}) {
  const groups = new Map(info.junkClass);
  return <section className="classification-ribbon" aria-label="分类汇总">
    <div className="classification-breakdown">
      <ul className="classification-legend" aria-label="清理分类目录数">
        {categories.map((name) => <li key={name} data-category={name}>
          <button type="button" data-filter={name} aria-pressed={filter === name}
            title={`筛选${zh.junkClass[name]} · 快照共 ${count(groups.get(name) ?? 0)} 个目录`}
            onClick={() => choose(name)}>
            <span className="category-dot" aria-hidden="true" />{zh.junkClass[name]}
            <strong className="numbers">{count(groups.get(name) ?? 0)}</strong>
          </button>
        </li>)}
      </ul>
      <div className="classification-bar" aria-hidden="true">
        {categories.map((name) => <span key={name} data-category={name}
          style={{flexGrow: groups.get(name) ?? 0}} />)}
      </div>
    </div>
    <div className="classification-size" title={`整个快照中不重复的顶层候选目录合计 · ${formatBytes(info.topCandidateBytes, 'B')}，仅供核对，不代表可释放空间`}>
      <span>待核对目录占用</span>
      <strong className="numbers">{formatBytes(info.topCandidateBytes, unit)}</strong>
      {info.topCandidatesMissingSize > 0 && <small>
        {count(info.topCandidatesMissingSize)} 项大小未知
      </small>}
    </div>
  </section>;
}

function SoftwareBreakdown({group, items, selected, choose, unit, inferred, versions, review, incomplete, programs}: {
  programs: ProgramEvidence[];
  versions?: string[]; review: boolean; incomplete: boolean;
  group: GroupBytes; items: PurposeUsage[]; selected: Purpose | null; choose: (value: Purpose | null) => void;
  unit: Unit; inferred: boolean;
}) {
  const [, name, n, total] = group;
  return <section className="purpose-panel" aria-label="软件用途占用">
    <div className="purpose-title">
      <strong title={name}>{name}</strong>
      {inferred && <span>路径推测</span>}
      <span>{count(n)} 个目录</span>
      <b className="numbers">{formatBytes(total, unit)}</b>
    </div>
    <div className="registration-evidence" data-review={review}>
      {group[0] === 'shared:review' ? '多个产品的归属证据同等可信。占用只在这里计算一次，详情中可查看全部候选。' :
        versions ? '本机登记' + (versions.length ? ' · ' + versions.join('、') : ' · 未提供版本') :
        incomplete ? '本机清单读取不完整，暂无法核对登记。' :
        review ? '登记待核对 · 快照曾匹配软件登记，当前清单未匹配。请核对改名、迁移或卸载情况，勿据此删除。' :
        '未匹配本机登记 · 便携软件和独立组件也可能没有登记。'}
    </div>
    {programs.length > 0 && <div className="registration-evidence local-programs"
      title="最近一次本机清单中匹配到的程序。签名仅使用本机信任数据，未联网检查吊销状态。">
      {programs.map(({version, signer, shortcut}, index) => <span key={index}>
        {['本机 EXE', version, shortcut && '快捷方式指向', signer && '签名者 ' + signer].filter(Boolean).join(' · ')}
      </span>)}
    </div>}
    <div className="purpose-options" role="group" aria-label="按用途筛选目录">
      <button aria-pressed={!selected} onClick={() => choose(null)}>全部用途</button>
      {items.map(([key, amount, bytes]) => <button key={key} aria-pressed={selected === key}
        title={zh.purpose[key] + ' · ' + count(amount) + ' 个目录 · ' + formatBytes(bytes, 'B')}
        onClick={() => choose(selected === key ? null : key)}>
        <span>{key === 'unknown' ? '用途未知' : zh.purpose[key]}</span>
        <b className="numbers">{formatBytes(bytes, unit)}</b>
        <UsageMeter label="软件占用" part={bytes} total={total} />
      </button>)}
    </div>
    <small>占用已跨软件去重，父项扣除已归属子项。下方目录大小包含子项，不能直接相加。</small>
  </section>;
}

function SoftwareCatalog({active, refresh, chosen, choose, groups, pathOnly, status, unit, basis, used, reviewIds}: {
  reviewIds: Set<string>;
  active: boolean; refresh: () => void; chosen: string | null; choose: (id: string) => void;
  groups: GroupBytes[]; pathOnly: string[]; status: string; unit: Unit; basis: PercentBasis; used: string | null;
}) {
  const [order, setOrder] = useState<'bytes' | 'count' | 'review'>('bytes');
  const sorted = useMemo(() => order === 'review' ?
    [...groups].sort((a, b) => Number(reviewIds.has(b[0])) - Number(reviewIds.has(a[0]))) :
    order === 'bytes' ? groups : [...groups].sort((a, b) => b[2] - a[2]), [groups, order, reviewIds]);
  const inferred = useMemo(() => new Set(pathOnly), [pathOnly]);
  const list = useRef<HTMLDivElement>(null);
  const [start, setStart] = useState(0);
  const pageSize = 40;
  const last = Math.max(0, Math.ceil(sorted.length / pageSize) - 1) * pageSize;
  const offset = Math.min(start, last);
  useEffect(() => {
    const index = sorted.findIndex(([id]) => id === chosen);
    setStart(index < 0 ? 0 : Math.floor(index / pageSize) * pageSize);
  }, [chosen, sorted]);
  useEffect(() => {
    list.current?.querySelector('[data-selected="true"]')?.scrollIntoView({block: 'nearest'});
  }, [chosen, offset, order]);
  const basisLabel = basis === 'volume' ? '磁盘已用' : '已统计软件合计';
  const total = useMemo(() => basis === 'volume' ? used : groups.some((group) => group[3] !== null) ?
    String(groups.reduce((sum, group) => sum + BigInt(group[3] ?? 0), 0n)) : null, [basis, used, groups]);
  return <section className="catalog" aria-label="软件占用">
    <div className="catalog-tools">
      <Select aria-label="选择关联软件" placeholder="搜索软件" value={chosen ?? undefined}
        showSearch={{optionFilterProp: 'label'}} onChange={choose}
        options={sorted.map(([value, name, n]) => ({value, label: `${name}${inferred.has(value) ? '（路径推测）' : ''} · ${count(n)} 项`}))} />
      <Segmented<'bytes' | 'count' | 'review'> size="small" aria-label="软件排序" value={order === 'review' && !reviewIds.size ? 'bytes' : order}
        onChange={(value) => {
          setOrder(value);
          const first = groups.find(([id]) => reviewIds.has(id));
          if (value === 'review' && first) choose(first[0]);
        }}
        options={[{label: '总占用', value: 'bytes'}, {label: '目录数', value: 'count'},
          ...(reviewIds.size ? [{label: '待核对 ' + reviewIds.size, value: 'review' as const}] : [])]} />
    </div>
    {last > 0 && <div className="catalog-pages">
        <Button size="small" disabled={!offset} onClick={() => setStart(offset - pageSize)}>上一页</Button>
        <span className="numbers">{offset / pageSize + 1} / {last / pageSize + 1}</span>
        <Button size="small" disabled={offset >= last} onClick={() => setStart(offset + pageSize)}>下一页</Button>
    </div>}
    <div ref={list} key={offset} className="software-groups" aria-label="软件占用与目录数">
      {sorted.slice(offset, offset + pageSize).map(([id, name, n, bytes]) => <button type="button" key={id} className="software-group"
        data-selected={chosen === id} aria-pressed={chosen === id}
        onClick={() => choose(id)} title={`${name} · ${formatBytes(bytes, 'B')}`}>
        <span className="software-group-name">{reviewIds.has(id) && <small>待核对 · </small>}{inferred.has(id) && <small>路径推测 · </small>}{name}</span>
        <span className="software-usage numbers" title={percentHint(bytes, total, basisLabel)}>
          <span><b>{formatBytes(bytes, unit)}</b><span>{formatPercent(bytes, total)}</span></span>
          <UsageMeter part={bytes} total={total} label={basisLabel} />
        </span>
        <span className="numbers">{count(n)} 个目录</span>
      </button>)}
      {!sorted.length && <p className="secondary" role="status">{status}</p>}
    </div>
    <SoftwareRegistration active={active} refresh={refresh} chosen={chosen} choose={choose} groups={groups} />
  </section>;
}

function SoftwareRegistration({active, refresh, chosen, choose, groups}: {
  groups?: GroupBytes[];
  active: boolean; refresh: () => void; chosen?: string | null; choose?: (id: string) => void;
}) {
  const [offset, setOffset] = useState(0);
  const [search, setSearch] = useState('');
  const [open, setOpen] = useState(false);
  const [term, setTerm] = useState('');
  useEffect(() => {
    const timer = setTimeout(() => {setOffset(0); setTerm(search);}, 250);
    return () => clearTimeout(timer);
  }, [search]);
  const catalog = useQuery({
    queryKey: ['catalog', offset, term], queryFn: () => api.software(offset, term), enabled: open,
  });
  return <details className="catalog-registration" onToggle={(event) => setOpen(event.currentTarget.open)}>
    <summary>本机软件登记</summary>
    <div className="catalog-tools">
      <Input aria-label="搜索软件登记" placeholder="搜索软件登记" value={search} maxLength={256}
        onChange={(event) => setSearch(event.target.value)} />
      <Button size="small" disabled={active} onClick={refresh}>刷新软件清单</Button>
    </div>
    <div className="catalog-list">
      {catalog.data?.records.map((entry) => <button key={entry.id}
        title={[entry.publisher, entry.version, entry.installation].filter(Boolean).join(' · ')}
        disabled={!choose || !entry.groupId || !groups?.some(([id]) => id === entry.groupId)} aria-pressed={chosen === entry.groupId} onClick={() => entry.groupId && choose?.(entry.groupId)}>{entry.name}</button>)}
      {!catalog.data?.records.length && <span className="secondary">{catalog.error ?
        errorText(catalog.error) : catalog.isPending ? '正在读取软件登记…' : '没有符合条件的登记'}</span>}
    </div>
    <div className="catalog-pages"><span>{count(catalog.data?.total ?? 0)} 条登记</span>
      <Button size="small" disabled={!offset} onClick={() => setOffset(offset - 80)}>上一组</Button>
      <Button size="small" disabled={offset + 80 >= (catalog.data?.total ?? 0)}
        onClick={() => setOffset(offset + 80)}>下一组</Button>
    </div>
  </details>;
}

class ErrorBoundary extends Component<{children: React.ReactNode}> {
  state = {failed: false};
  static getDerivedStateFromError() {return {failed: true};}
  render() {
    return this.state.failed ? <main role="alert">界面加载异常，重新加载会丢失未保存的修改。
      <Button onClick={() => window.location.reload()}>重新加载</Button>
    </main> : this.props.children;
  }
}

createRoot(document.getElementById('root')!).render(
  <QueryClientProvider client={queryClient}><ErrorBoundary><App /></ErrorBoundary></QueryClientProvider>,
);

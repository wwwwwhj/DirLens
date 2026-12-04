import {Button, ConfigProvider, Input, Modal, Select, Checkbox, Tag, message} from 'antd';
import zhCN from 'antd/locale/zh_CN';
import {useEffect, useState} from 'react';
import {createRoot} from 'react-dom/client';
import {QueryClient, QueryClientProvider, useQuery, useQueryClient} from '@tanstack/react-query';
import {api, type Annotation, type Cursor, type Directory, type Purpose, type Snapshot, type View} from './ipc';
import {Rows, Tree, Virtual} from './Inventory';
import {Inspector} from './Inspector';
import {bytes, count, date, errorText, label, zh} from './zh';
import './style.css';

const queryClient = new QueryClient({defaultOptions: {queries: {retry: false, gcTime: 45_000, staleTime: 8_000, refetchOnWindowFocus: false}}});
type Tab = 'directory' | 'software' | 'unknown';
const tabs: [Tab, string][] = [['directory', '目录'], ['software', '软件'], ['unknown', '待解释']];
const defaultScope = 'C:\\';

function App() {
  const [scope, setScope] = useState(defaultScope);
  const [drive, setDrive] = useState('C');
  const [tab, setTab] = useState<Tab>('directory');
  const [jobId, setJobId] = useState<number | null>(null);
  const [snapshotChoice, setSnapshotChoice] = useState<number | null>(null);
  const [diagnostic, setDiagnostic] = useState(false);
  const [issue, notify] = message.useMessage();
  const client = useQueryClient();
  const provider = useQuery({queryKey: ['provider'], queryFn: api.provider});
  const job = useQuery({queryKey: ['job', jobId], queryFn: () => api.job(jobId!), enabled: jobId !== null, refetchInterval: (query) => query.state.data?.finished ? false : 350});
  const active = jobId !== null && !job.data?.finished && !job.error;
  const snapshots = useQuery({queryKey: ['snapshots', scope], queryFn: () => api.snapshots(scope), refetchInterval: active ? 650 : false});
  const activePreview = job.data?.scope === scope && active ? job.data.snapshotId : null;
  const snapshot = snapshots.data?.find((item) => item.id === (snapshotChoice ?? activePreview)) ?? snapshots.data?.find((item) => item.current) ?? snapshots.data?.[0];
  const fixture = provider.data?.state === 'fixture' || snapshot?.source.includes('合成');
  const ds = useQuery({queryKey: ['app-data'], queryFn: api.data, enabled: diagnostic});
  const run = async (fn: () => Promise<unknown>) => {
    try { await fn(); } catch (error) { void issue.error(errorText(error)); }
  };
  useEffect(() => {
    if (job.data?.finished) {
      void client.invalidateQueries({queryKey: ['snapshots']});
      void client.invalidateQueries({queryKey: ['catalog']});
      void client.invalidateQueries({queryKey: ['app-data']});
      if (job.data.state === 'complete' && job.data.kind === 'inventory') setSnapshotChoice(null);
    }
  }, [client, job.data?.finished, job.data?.state, job.data?.kind]);
  return <div className="app">
    {notify}
    <header className="masthead">
      <div className="brand"><div className="brand-mark"><span className="folder-icon"/></div><div><h1>目录说明器</h1><span>Windows · 只读分析</span></div></div>
      <nav aria-label="视图">{tabs.map(([id, text]) => <button key={id} onClick={() => setTab(id)} aria-current={tab === id ? 'page' : undefined}>{text}</button>)}</nav>
      <Button className="diagnostic-link" onClick={() => setDiagnostic(true)}><span className={`status-dot ${provider.data?.state === 'ready' ? 'ready' : ''}`}/>{provider.data ? label(zh.provider, provider.data.state) : provider.error ? '诊断失败' : '检测 Everything'}</Button>
    </header>
    {fixture && <div className="fixture-banner">开发模式 · 合成测试数据</div>}
    <div className="scope-strip">
      <form onSubmit={(event) => {event.preventDefault(); if (/^[a-z]$/i.test(drive)) {setScope(`${drive.toUpperCase()}:\\`); setSnapshotChoice(null);} }}>
        <label htmlFor="drive">索引范围</label><Input id="drive" value={drive} maxLength={1} prefix="盘符" suffix=":\" onChange={(e) => setDrive(e.target.value.toUpperCase())}/>
        <Button htmlType="submit" disabled={!/^[a-z]$/i.test(drive)}>切换</Button>
      </form>
      <div className="scope-now" aria-live="polite"><strong>{scope}</strong><span>{snapshot ? `${count(snapshot.count)} 个目录 · ${label(zh.state, snapshot.state)}` : '当前范围无快照'}</span></div>
      <Button type="primary" disabled={active || !['ready', 'fixture'].includes(provider.data?.state ?? '')} onClick={() => void run(async () => {setSnapshotChoice(null); setJobId(await api.start(scope));})}>采集目录</Button>
      {active && <Button disabled={job.data?.state === 'cancelling' || job.data?.state === 'publishing'} onClick={() => void run(async () => {client.setQueryData(['job', jobId], await api.cancel(jobId!));})}>取消任务</Button>}
    </div>
    {job.data && (active || job.data.error) && <div className={`job-strip ${job.data.error ? 'job-error' : ''}`} role="status">
      <span>{job.data.error?.detail ?? ({cancelling: '正在请求取消', publishing: '正在发布快照'}[job.data.state] || (job.data.kind === 'inventory' ? '正在采集目录' : '正在读取 Windows 软件登记'))}</span>
      {job.data.kind === 'inventory' && <span className="numbers">{count(job.data.downloaded)}{job.data.listedTotal !== null && ` / ${count(job.data.listedTotal)}`}</span>}
    </div>}
    <Workspace key={`${scope}:${snapshot?.id ?? 'empty'}`} snapshot={snapshot} snapshots={snapshots.data ?? []} scope={scope} tab={tab} choose={setSnapshotChoice} run={run} active={active} providerState={provider.data?.state} refresh={() => void run(async () => {setJobId(await api.refreshSoftware());})} success={(msg) => void issue.success(msg)} />
    <footer><span>{zh.coverage}</span><span>V0.1</span></footer>
    <Modal title="数据源与本机占用" open={diagnostic} onCancel={() => setDiagnostic(false)} footer={null}>
      <dl className="detail-grid diagnostic-grid">
        <dt>连接状态</dt><dd>{provider.data ? label(zh.provider, provider.data.state) : '检测中'}</dd>
        <dt>SDK 资源</dt><dd>{provider.data?.sdkLoaded ? 'Everything SDK2 · x64' : '未加载 / 未检测'}</dd>
        <dt>客户端</dt><dd>{provider.data?.version ?? '版本未知'} · 默认实例</dd>
        <dt>索引数据库</dt><dd>{provider.data?.dbLoaded === true ? '已就绪' : provider.data?.dbLoaded === false ? '正在加载' : '未知'}</dd>
        <dt>目录大小</dt><dd>{provider.data?.folderSize === true ? '已索引' : provider.data?.folderSize === false ? '未索引' : '未知'}</dd>
        <dt>目录属性</dt><dd>{provider.data?.attributes === true ? '已索引' : provider.data?.attributes === false ? '未索引' : '未知'}</dd>
      </dl>
      {provider.data?.error && <p className="conflicts">{provider.data.error.detail}</p>}
      <p className="muted">目录大小由 Everything 的「工具 → 选项 → 索引 → 索引文件夹大小」提供。启用由用户在 Everything 中决定。</p>
      <Button loading={provider.isFetching} onClick={() => void provider.refetch()}>重新诊断连接</Button>
      <h3>本机数据</h3>
      {ds.data ? <><p className="path">{ds.data.path}</p><dl className="detail-grid diagnostic-grid"><dt>SQLite 与事务文件</dt><dd>{bytes(ds.data.cacheBytes)}</dd><dt>应用日志</dt><dd>{bytes(ds.data.logBytes)}</dd><dt>应用数据目录</dt><dd>{bytes(ds.data.managedBytes)}{!ds.data.complete && '（部分统计）'}</dd></dl></> : <p>{ds.error ? errorText(ds.error) : '正在核算占用…'}</p>}
      <p className="muted">统计为逻辑大小，包含应用数据目录内的 WebView 文件。日志最多保留两份，每份约 128 KiB。分析缓存保留最多四份完整快照。</p>
      <Button disabled={active} onClick={() => Modal.confirm({title: '清除本应用的分析缓存？', content: '清除目录快照，保留用户标注。', okText: '清除缓存', cancelText: '返回', onOk: () => run(async () => {await api.clear(); setSnapshotChoice(null); await client.invalidateQueries();})})}>清除分析缓存</Button>
    </Modal>
  </div>;
}

type WorkspaceProps = {snapshot?: Snapshot; snapshots: Snapshot[]; scope: string; tab: Tab; choose: (id: number | null) => void; run: (fn: () => Promise<unknown>) => Promise<void>; active: boolean; providerState?: string; refresh: () => void; success: (msg: string) => void};
function Workspace({snapshot, snapshots, scope, tab, choose, run, active, providerState, refresh, success}: WorkspaceProps) {
  const client = useQueryClient();
  const [parent, setParent] = useState<Directory | null>(null);
  const [expanded, setExpanded] = useState<number[]>([]);
  const [selected, setSelected] = useState<number | null>(null);
  const [search, setSearch] = useState('');
  const [term, setTerm] = useState('');
  const [sort, setSort] = useState<View['sort']>('name');
  const [purpose, setPurpose] = useState<Purpose | null>(null);
  const [missing, setMissing] = useState(false);
  const [software, setSoftware] = useState<string | null>(null);
  const [cursorStack, setCursorStack] = useState<Cursor[]>([]);
  const [report, setReport] = useState(false);
  const [reportAll, setReportAll] = useState(false);
  useEffect(() => {const timer = setTimeout(() => setTerm(search.trim()), 220); return () => clearTimeout(timer);}, [search]);
  const view: View = {parent: tab === 'directory' && !term ? parent?.id ?? null : null, search: term, sort, mode: tab === 'unknown' ? 'unexplained' : tab === 'software' || term ? 'all' : 'branch', purpose, software: tab === 'software' ? software : null, missingSize: missing};
  const savedCursor = cursorStack.at(-1);
  const cursor = savedCursor && savedCursor.revision === snapshot?.revision && JSON.stringify(savedCursor.view) === JSON.stringify(view) ? savedCursor : null;
  const page = useQuery({queryKey: ['directories', scope, snapshot?.id, snapshot?.revision, view, cursor?.offset], queryFn: () => api.page(snapshot!, view, cursor), enabled: Boolean(snapshot) && (tab !== 'software' || software !== null)});
  const detail = useQuery({queryKey: ['detail', scope, snapshot?.id, snapshot?.revision, selected], queryFn: () => api.detail(snapshot!.id, selected!), enabled: Boolean(snapshot) && selected !== null});
  const bySoftware = useQuery({queryKey: ['software-summary', scope, snapshot?.id, snapshot?.revision], queryFn: () => api.summary(snapshot!.id, true), enabled: Boolean(snapshot) && tab === 'software'});
  const selectBranch = (entry: Directory | null) => {setParent(entry); setSearch(''); setTerm(''); setCursorStack([]); if (entry) setSelected(entry.id);};
  const save = (revision: number, annotation: Annotation) => run(async () => {
    if (!snapshot || selected === null) return;
    await api.annotation(snapshot.id, selected, revision, annotation);
    await client.invalidateQueries({queryKey: ['snapshots', scope]});
    await client.invalidateQueries({queryKey: ['detail', scope, snapshot.id]});
    success('已保存本机标注');
  });
  const rows = page.data?.rows ?? [];
  const emptyMessage = snapshot ? (view.mode === 'branch' ? '此分支没有已索引的子目录' : '没有符合条件的目录') : '当前范围尚未采集';
  const expired = snapshot && (!snapshot.current || snapshots.some((entry) => entry.id > snapshot.id && entry.state !== 'complete') || Date.now() - (snapshot.finished ?? snapshot.started) > 86_400_000) && snapshot.state === 'complete';
  return <div className="workspace">
    <aside className="sidebar">
      <div className="panel-heading"><h2>范围与快照</h2></div>
      <div className="snapshot-picker">
        <label htmlFor="snapshot">采集记录</label>
        <Select id="snapshot" value={snapshot?.id} placeholder="尚无采集记录" onChange={choose} options={snapshots.map((s) => ({value: s.id, label: `${s.finished ? date(s.finished) : date(s.started)}${s.current ? ' · 当前' : ''}${s.state !== 'complete' ? ` · ${label(zh.state, s.state)}` : ''}`}))} />
        {snapshot && <><div className="snapshot-source">{snapshot.source} · 第 {snapshot.id} 代</div>{expired && <Tag color="gold">过期快照</Tag>}{providerState && providerState !== 'ready' && providerState !== 'fixture' && <p className="compact-hint">连接未就绪，正在浏览缓存。</p>}</>}
      </div>
      <Tree snapshot={snapshot} current={parent?.id ?? null} expanded={expanded} select={selectBranch} toggle={(id) => setExpanded((existing) => existing.includes(id) ? existing.filter((n) => n !== id) : [...existing.slice(-11), id])} />
    </aside>
    <main className="results">
      <div className="panel-heading results-heading"><div><h2>{tab === 'directory' ? '目录浏览' : tab === 'unknown' ? '待解释目录' : '软件清单'}</h2><p title={parent?.path}>{tab === 'directory' && !term ? parent?.path ?? scope : tab === 'software' ? 'Windows 安装登记与当前用户应用包' : `${scope} · 已索引目录`}</p></div>
      <Button disabled={!snapshot || snapshot.state === 'collecting' || (selected === null && snapshot.state !== 'complete')} onClick={() => {setReportAll(selected === null); setReport(true);}}>导出报告</Button></div>
      {tab === 'software' && <SoftwareCatalog refresh={refresh} active={active} />}
      <div className="result-tools">
        {tab === 'software' && <Select aria-label="按关联软件筛选目录" placeholder="选择软件查看关联目录" value={software ?? undefined} allowClear showSearch={{optionFilterProp: 'label'}} onChange={(value) => {setSoftware(value ?? null); setCursorStack([]);}} options={(bySoftware.data?.groups ?? []).map(([id, name, n]) => ({value: id, label: `${name} · ${count(n)} 项`}))} />}
        {tab !== 'software' && <><Input aria-label="搜索目录" placeholder="搜索当前范围的目录名或路径" allowClear value={search} maxLength={256} onChange={(e) => {setSearch(e.target.value); setCursorStack([]);}} />
        <Select aria-label="筛选用途" placeholder="全部用途" value={purpose ?? undefined} onChange={(value) => {setPurpose(value ?? null); setCursorStack([]);}} allowClear options={Object.entries(zh.purpose).map(([value, label]) => ({value: value as Purpose, label}))} />
        <Select aria-label="目录排序" value={sort} onChange={(value) => {setSort(value); setCursorStack([]);}} options={[{value: 'name', label: '按名称'}, {value: 'largest', label: '按大小'}]} />
        <Checkbox checked={missing} onChange={(e) => {setMissing(e.target.checked); setCursorStack([]);}}>仅大小未知</Checkbox></>}
      </div>
      {rows.length > 0 ? <Rows key={cursor?.offset ?? 0} rows={rows} selected={selected} select={(row) => setSelected(row.id)} /> : <div className="results-empty" role="status"><div className="folder-medallion"><span className="folder-icon"/></div><h3>{page.error ? '目录结果暂不可用' : page.isFetching ? '正在读取目录' : tab === 'software' && !software ? '选择关联软件' : emptyMessage}</h3><p>{page.error ? errorText(page.error) : snapshot ? (tab === 'software' ? '选择归属候选即可查看快照中的关联目录。' : '可调整筛选条件，或从左侧切换分支。') : '连接 Everything 后，点击「采集目录」开始。'}</p></div>}
      <div className="pagination"><span>{rows.length ? `${count((cursor?.offset ?? 0) + 1)}–${count((cursor?.offset ?? 0) + rows.length)} 项` : '0 项'}</span><Button disabled={!cursor} onClick={() => setCursorStack((stack) => stack.slice(0, -1))}>上一页</Button><Button disabled={!page.data?.next} onClick={() => setCursorStack((stack) => [...(cursor ? stack : []), page.data!.next!])}>下一页</Button></div>
    </main>
    {detail.error && <div className="detail-error">{errorText(detail.error)}</div>}
    <Inspector detail={detail.data} pending={detail.isFetching} save={save} openBranch={() => detail.data && selectBranch(detail.data.directory)} />
    <Modal title="导出目录报告" open={report} onCancel={() => setReport(false)} footer={null}>
      <p>报告含本机路径、观察时间、证据和已保存标注。请选择本地文件名。</p>
      <Checkbox disabled={!selected || snapshot?.state !== 'complete'} checked={reportAll} onChange={(event) => setReportAll(event.target.checked)}>导出整个完整快照（包括未显示的目录）</Checkbox>
      <div className="modal-actions">{(['json', 'csv'] as const).map((format) => <Button key={format} onClick={() => void run(async () => {if (!snapshot) return; const result = await api.export(snapshot, reportAll || selected === null ? [] : [selected], format); if (result) {setReport(false); success(`已导出 ${count(result.count)} 项`);}})}>{format.toUpperCase()}</Button>)}</div>
    </Modal>
  </div>;
}
function SoftwareCatalog({refresh, active}: {refresh: () => void; active: boolean}) {
  const [offset, setOffset] = useState(0);
  const [search, setSearch] = useState('');
  const [picked, setPicked] = useState<string>();
  const catalog = useQuery({queryKey: ['catalog', offset, search], queryFn: () => api.software(offset, search)});
  const entries = catalog.data?.records ?? [];
  const selected = entries.find((item) => item.id === picked);
  return <section className="catalog" aria-label="Windows 软件登记">
    <div className="catalog-top"><Input aria-label="搜索软件清单" placeholder="搜索软件登记" value={search} maxLength={256} onChange={(event) => {setOffset(0); setSearch(event.target.value);}}/><Button disabled={active} onClick={refresh}>刷新软件清单</Button></div>
    <p className="compact-hint">{catalog.error ? errorText(catalog.error) : catalog.data ? `${count(catalog.data.total)} 条登记 · ${date(catalog.data.observed)}` : '正在读取安装信息…'}</p>
    <Virtual items={entries} height={31} row={(entry) => <button title={entry.installation ?? '登记未提供安装路径'} onClick={() => setPicked(entry.id)} className="catalog-item"><strong>{entry.name}</strong><span>{entry.publisher ?? '发布者未知'}</span><span>{entry.version ?? '版本未知'}</span></button>} />
    <div className="catalog-bottom"><Button size="small" disabled={!offset} onClick={() => setOffset((n) => n - 80)}>上一组</Button><Button size="small" disabled={offset + 80 >= (catalog.data?.total ?? 0)} onClick={() => setOffset((n) => n + 80)}>下一组</Button><details><summary>清单范围与限制</summary>{catalog.data?.limitations.map((line) => <p key={line}>{line}</p>)}</details></div>
    <Modal open={Boolean(selected)} onCancel={() => setPicked(undefined)} title={selected?.name} footer={null}>{selected && <><p className="path">{selected.installation ?? '登记未提供安装路径'}</p><ul>{selected.sources.map((s) => <li key={s}>{s}</li>)}</ul></>}</Modal>
  </section>;
}

createRoot(document.getElementById('root')!).render(<QueryClientProvider client={queryClient}><ConfigProvider locale={zhCN} theme={{token: {colorPrimary: '#087766', borderRadius: 6, fontFamily: 'Segoe UI, Microsoft YaHei UI, system-ui, sans-serif'}}}><App /></ConfigProvider></QueryClientProvider>);

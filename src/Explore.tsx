import {useEffect, useRef, useState} from 'react';
import {Button, Checkbox, Input, Segmented, Select, Table} from 'antd';
import {useQuery} from '@tanstack/react-query';
import {api, branchView, type Directory, type Snapshot, type Unit} from './ipc';
import {date, decodeAttributeFlags, errorText, formatBytes, shortDate, zh} from './zh';

type Props = {
  snapshot: Snapshot; snapshots: Snapshot[]; unit: Unit; active: boolean;
  directory: (id: number) => void; software: (id: string) => void; refresh: () => void;
};

type Tile = {id: string; name: string; size: number; label: string; color: number};

// 沿长边按接近一半的权重切分，保持面积与大小成比例。
function partition(items: Tile[], x = 0, y = 0, w = 100, h = 100): (Tile & {
  x: number; y: number; w: number; h: number;
})[] {
  const positive = items.filter((item) => item.size > 0);
  if (!positive.length) return [];
  if (positive.length === 1) return [{...positive[0], x, y, w, h}];
  const total = positive.reduce((sum, item) => sum + item.size, 0);
  if (total <= 0) return [];
  let split = 1, sum = positive[0].size;
  while (split < positive.length - 1 && sum + positive[split].size / 2 < total / 2) {
    sum += positive[split++].size;
  }
  const fraction = sum / total;
  const left = positive.slice(0, split), right = positive.slice(split);
  if (w * 2 > h) {
    const cut = w * fraction;
    return [...partition(left, x, y, cut, h), ...partition(right, x + cut, y, w - cut, h)];
  }
  const cut = h * fraction;
  return [...partition(left, x, y, w, cut), ...partition(right, x, y + cut, w, h - cut)];
}

export function AreaMap({items, select, selected}: {items: Tile[]; select: (id: string) => void; selected?: string}) {
  const list = useRef<HTMLDivElement>(null);
  const validItems = items.filter((item) => item.size > 0);
  const sum = validItems.reduce((total, item) => total + item.size, 0);
  const share = (size: number) => sum <= 0 ? '--' : size / sum < 0.001 ? '<0.1%' : (size / sum * 100).toFixed(1) + '%';
  useEffect(() => {
    const row = list.current?.querySelector<HTMLElement>('[aria-pressed=true]');
    if (row && list.current) {
      const box = list.current.getBoundingClientRect();
      const bounds = row.getBoundingClientRect();
      if (bounds.top < box.top || bounds.bottom > box.bottom) list.current.scrollTop += bounds.top - box.top;
    }
  }, [selected]);
  return <div className="area-layout">
    <div className="area-map">{partition(validItems).map(item =>
      <button key={item.id} title={item.name + ' · ' + item.label} aria-label={item.name + ' · ' + item.label}
        aria-pressed={selected === undefined ? undefined : selected === item.id}
        onClick={() => select(item.id)} style={{left: item.x + '%', top: item.y + '%', width: item.w + '%',
          height: item.h + '%', background: 'hsl(' + item.color + ' 46% 34%)'}}>
        <strong>{item.name}</strong><span>{item.label} · {share(item.size)}</span>
      </button>)}</div>
    <div className="area-ranking">
      <div className="area-caption"><strong>图中占比</strong><span>{validItems.length} 项</span></div>
      <div className="area-rows" ref={list}>{validItems.map(item =>
        <button key={item.id} title={item.name} onClick={() => select(item.id)}
          aria-pressed={selected === undefined ? undefined : selected === item.id}>
          <i style={{background: 'hsl(' + item.color + ' 46% 40%)'}} />
          <span>{item.name}</span><strong>{item.label}</strong>
          <small>{share(item.size)}</small>
        </button>)}</div>
    </div>
  </div>;
}

function DirectoryHistory({snapshot, snapshots, path, unit}: Pick<Props, 'snapshot' | 'snapshots' | 'unit'> & {path: string}) {
  const [open, setOpen] = useState(false);
  const entries = snapshots.filter(s => s.volumeId && s.volumeId === snapshot.volumeId &&
    s.source === snapshot.source && s.state === 'complete' && s.id <= snapshot.id &&
    s.sizeSource === snapshot.sizeSource).slice(0, 12).reverse();
  const history = useQuery({
    queryKey: ['path-history', path, entries.map(s => [s.id, s.revision])],
    enabled: open && entries.length > 1,
    queryFn: async ({signal}) => {
      // 依次查找，避免历史查询占满本地数据库队列。
      const points = [];
      for (const entry of entries) {
        signal.throwIfAborted();
        const item = await api.findDirectory(entry.id, path).catch(() => undefined);
        const exact = item?.path === path && item.sizeState !== 'partial';
        points.push({entry, bytes: exact ? item.bytes : null});
      }
      return points;
    },
  });
  if (entries.length < 2 || path.endsWith('…') || path.includes('�')) return null;
  const peak = Math.max(1, ...(history.data ?? []).map(p => Number(p.bytes)));
  return <details onToggle={event => setOpen(event.currentTarget.open)}>
    <summary>查看同路径历史占用 · 最近 {entries.length} 份同口径快照</summary>
    <p className="secondary">按采集顺序显示。未找到精确路径、读取失败或大小不完整时留空。</p>
    {open && history.isPending ? '正在读取…' : history.data?.map(({entry, bytes}) =>
      <div className="path-history" key={entry.id}>
        <span>{date(entry.finished ?? entry.started)}</span>
        <div><i style={{width: Number(bytes) / peak * 100 + '%'}} /></div>
        <strong>{formatBytes(bytes, unit)}</strong>
      </div>)}
  </details>;
}

function DirectoryMap({snapshot, snapshots, unit, directory}: Props) {
  const [trail, setTrail] = useState<Directory[]>([]);
  const parent = trail.at(-1);
  const [selected, choose] = useState<number>();
  const query = useQuery({
    queryKey: ['directory-map', snapshot.id, snapshot.revision, parent?.id],
    queryFn: () => api.page(snapshot, {...branchView(parent?.id ?? null), sort: 'largest'}, null, 100),
  });
  const rows = query.data?.rows ?? [];
  const focus = rows.find(row => row.id === selected) ?? rows[0];
  const colors = {core_data: 255, program_files: 211, user_content: 185, junk: 15,
    suspected_junk: 32, rebuildable_cache: 158, log_temp: 193, unknown: 216};
  const tiles = rows.filter(row => Number(row.bytes) > 0).map(row => ({
    id: String(row.id), name: row.name, size: Number(row.bytes), color: colors[row.attribution.junkClass] ?? 216,
    label: (row.sizeState === 'partial' ? '≥ ' : '') + formatBytes(row.bytes, unit),
  }));
  return <>
    <div className="analysis-line">
      <Button disabled={!parent} onClick={() => {choose(parent?.id); setTrail(trail.slice(0, -1));}}>上一级</Button>
      <nav className="area-crumbs" aria-label="目录分布路径">
        <button onClick={() => {choose(trail[0]?.id); setTrail([]);}}>{snapshot.scope}</button>
        {trail.map((row, index) => <button key={row.id} title={row.path}
          aria-current={row === parent ? 'page' : undefined}
          onClick={() => {choose(trail[index + 1]?.id); setTrail(trail.slice(0, index + 1));}}>{row.name}</button>)}
      </nav>
    </div>
    <span className="secondary">面积按本层前 100 个子目录中已知的正值计算，不含直属文件。≥ 表示大小不完整。颜色按目录分类区分，比例仅针对图中项目。</span>
    {query.error ? <div role="alert">{errorText(query.error)} <Button onClick={() => void query.refetch()}>重试</Button></div> : query.isPending ? '正在读取目录…' :
      tiles.length ? <AreaMap items={tiles} selected={String(focus?.id)} select={id => choose(Number(id))} /> :
        '本层没有可绘制的子目录。若大小未知，可补算目录大小。'}
    {focus && <>
      <div className="analysis-line">
        <Select aria-label="选中目录" showSearch={{optionFilterProp: 'label'}} value={focus.id} onChange={choose}
          options={rows.map(row => ({value: row.id, label: row.name}))} />
        <strong>{focus.sizeState === 'partial' && '≥ '}{formatBytes(focus.bytes, unit)}</strong>
        <Button disabled={!focus.hasChildren} onClick={() => {setTrail([...trail, focus]); choose(undefined);}}>进入子目录</Button>
        <Button type="primary" onClick={() => directory(focus.id)}>在目录树定位</Button>
      </div>
      <div>{zh.junkClass[focus.attribution.junkClass]} · 风险{zh.riskLevel[focus.attribution.riskLevel]} · {focus.attribution.summary}</div>
      <DirectoryHistory key={focus.id} snapshot={snapshot} snapshots={snapshots} path={focus.path} unit={unit} />
    </>}
  </>;
}

const types = [
  ['模型', 'gguf safetensors onnx pt ckpt'],
  ['虚拟磁盘', 'vhd vhdx vmdk vdi'],
  ['安装包与镜像', 'exe msi msix iso'],
  ['压缩包', 'zip rar 7z tar gz'],
  ['媒体', 'mp4 mkv mov avi wav'],
  ['日志与转储', 'log dmp'],
];

function LargeFiles({snapshot, unit, active, directory}: Props) {
  const [parentPath, setParentPath] = useState('');
  const parent = useQuery({queryKey: ['file-parent', snapshot.id, snapshot.revision, parentPath],
    enabled: !!parentPath && snapshot.current, queryFn: () => api.findDirectory(snapshot.id, parentPath)});
  const located = parent.data;
  const [term, search] = useState('');
  const [type, filter] = useState('全部类型');
  const [groupBytes, pickGroup] = useState<string>();
  const [same, toggle] = useState(false);
  const live = snapshot.current && !!snapshot.volumeId;
  const query = useQuery({queryKey: ['large-files', snapshot.id, snapshot.revision],
    enabled: live && !active, queryFn: () => api.largeFiles(snapshot.id)});
  if (!live) return <p>文件来自实时索引，请切换到当前完整快照。</p>;
  const counts = new Map<string, number>();
  const files = (query.data ?? []).map(({path, bytes, modified, attributes}) => {
    counts.set(bytes, (counts.get(bytes) ?? 0) + 1);
    const ext = path.split('.').pop()?.toLowerCase() ?? '';
    const kind = types.find(([, list]) => list.split(' ').includes(ext))?.[0] ?? '其他';
    return {path, bytes, modified, attributes, kind, badges: decodeAttributeFlags(attributes).badges};
  });
  const groups = [...counts].filter(([, count]) => count > 1);
  const rows = files.filter(file => (!same || !groupBytes || file.bytes === groupBytes) && (type === '全部类型' || file.kind === type) &&
    (!same || counts.get(file.bytes)! > 1) && file.path.toLowerCase().includes(term.trim().toLowerCase()));
  return <>
    <div className="analysis-line">
      <Input aria-label="搜索文件路径" allowClear placeholder="搜索文件路径" value={term} onChange={e => search(e.target.value)} />
      <Select aria-label="文件类型" value={type} onChange={filter} options={['全部类型', ...types.map(t => t[0]), '其他'].map(value => ({value}))} />
      <Checkbox aria-label="仅看同大小候选" checked={same} onChange={e => {toggle(e.target.checked); pickGroup(undefined);}}>仅看同大小候选</Checkbox>
      {same && <Select aria-label="同大小候选分组" value={groupBytes} allowClear
        placeholder={`全部候选 · ${groups.length} 组`} onChange={pickGroup}
        options={groups.map(([bytes, total]) => ({value: bytes, label: `${formatBytes(bytes, 'B')} · ${total} 项`}))} />}
      <Button disabled={active} loading={query.isFetching} onClick={() => {
        pickGroup(undefined); setParentPath(''); void query.refetch();
      }}>刷新索引结果</Button>
    </div>
    <span className="secondary">当前索引返回 {files.length} 项（最多 1,000 项），匹配 {rows.length} 项。仅展示已知正值。同大小按筛选前的列表统计。大小相同仅供筛选，无法据此判断内容是否重复。</span>
    {parentPath && <div className="analysis-line">
      <span className="analysis-path">{parentPath}</span>
      {parent.isPending ? '正在定位…' : parent.error ? <>
        <span role="alert">{errorText(parent.error)}</span>
        <Button size="small" onClick={() => void parent.refetch()}>重试</Button>
      </> : located && located.path.toLowerCase() === parentPath.toLowerCase() ?
        <Button onClick={() => directory(located.id)}>在目录树定位</Button> : '快照中未找到精确匹配的父目录'}
      <Button onClick={() => setParentPath('')}>关闭</Button>
    </div>}
    {query.error ? <div className="notice" role="alert">{errorText(query.error)}</div> : active ? '任务结束后可查看文件。' :
      <Table className="file-list" tableLayout="fixed" size="small" loading={query.isFetching} rowKey="path" dataSource={rows} pagination={{pageSize: 15, showSizeChanger: false}}
        locale={{emptyText: '没有匹配文件，请检查筛选条件和 Everything 文件大小索引。'}}
        columns={[
          {title: '文件与所在目录', dataIndex: 'path', render: (path: string) => {
            const parent = path.slice(0, path.lastIndexOf('\\'));
            const content = <><strong>{path.slice(parent.length + 1)}</strong>
              <small className="secondary">{parent.length === 2 ? parent + '\\' : parent}</small></>;
            return parent.length > 2 && !parent.includes('�') ?
              <button className="analysis-path file-path-link" title={path} onClick={() => setParentPath(parent)}>{content}</button> :
              <span className="analysis-path" title={path}>{content}</span>;
          }},
          {title: '类型', width: 138, render: (_, row) => (
            <div className="large-file-kind">
              <span>{row.kind}</span>
              {row.badges.map((b) => <span key={b.label} className="pill" data-tone={b.tone} title={b.title}>{b.label}</span>)}
            </div>
          )},
          {title: '逻辑大小', width: 108, render: (_, row) => formatBytes(row.bytes, unit)},
          {title: '修改日期', width: 100, render: (_, row) => (
            <span className="numbers" title={row.modified !== null ? date(row.modified) : undefined}>
              {shortDate(row.modified)}
            </span>
          )},
          {title: '同大小', width: 78, render: (_, row) => counts.get(row.bytes)},
        ]} />}
  </>;
}

function SoftwareAnalysis({snapshot, snapshots, software, unit, active, refresh, residue}: Props & {residue: boolean}) {
  const [baseline, setBaseline] = useState<number>();
  const options = snapshots.filter(s => s.volumeId && s.volumeId === snapshot.volumeId &&
    s.source === snapshot.source && s.state === 'complete' && s.id <= snapshot.id);
  const previous = options.find(s => s.id === baseline) ?? options.find(s => s.id < snapshot.id) ?? snapshot;
  const current = useQuery({queryKey: ['software-summary', snapshot.id, snapshot.revision],
    queryFn: () => api.summary(snapshot.id, true)});
  const prior = useQuery({queryKey: ['software-summary', previous.id, previous.revision],
    queryFn: () => api.summary(previous.id, true), enabled: residue && snapshot.current});
  const hints = useQuery({
    queryKey: ['residue-hints', snapshot.id, snapshot.revision, current.dataUpdatedAt, previous.id],
    queryFn: () => api.checkResidue(snapshot.id), enabled: false, gcTime: 0,
  });
  const data = current.data;
  if (current.error) return <p role="alert">{errorText(current.error)} <Button onClick={() => void current.refetch()}>重试</Button></p>;
  if (!data) return <p>正在汇总软件占用…</p>;
  if (!residue) {
    const items = data.groupBytes.filter(row => Number(row[3]) > 0).slice(0, 100)
      .map(([id, name, , bytes], i) => ({id, name, size: Number(bytes),
        label: formatBytes(bytes, unit), color: 150 + i * 47 % 105}));
    return items.length ? <>
      <span className="secondary">按软件归属展示前 100 个有已知占用的软件。点击区块查看所属目录。</span>
      <AreaMap items={items} select={software} />
    </> : <p>暂无已知占用的软件分组。</p>;
  }
  if (!snapshot.current || !snapshot.volumeId) return <p>请切换至当前完整快照，再选择历史登记依据。</p>;
  const registered = new Set(prior.data?.snapshotRegistered);
  const candidates = data.groupBytes.filter(([id]) => registered.has(id) && !Object.hasOwn(data.registered, id));
  return <>
    <div className="analysis-line">
      <span>登记依据</span>
      <Select aria-label="登记依据" value={previous.id} onChange={setBaseline}
        options={options.map(s => ({value: s.id, label: date(s.finished ?? s.started) + (s.current ? ' · 当前' : '')}))} />
      <Button disabled={active || hints.isFetching} onClick={refresh}>刷新软件登记</Button>
      <Button disabled={active || data.catalogIncomplete || !candidates.length || current.isFetching}
        loading={hints.isFetching} onClick={() => void hints.refetch()}>核对进程和服务</Button>
    </div>
    <span className="secondary">所选快照曾匹配安装登记，当前清单未匹配，且当前快照仍有关联目录。改名、迁移、共享组件也会造成这种情况，请核实后再维护。</span>
    {hints.error ? <span role="alert">{errorText(hints.error)}</span> : hints.data &&
      <span className="secondary">{date(hints.dataUpdatedAt)} · 按名称核对进程和服务登记。
        {hints.data.incomplete && '部分信息不可读。'}同名仅供参考，未匹配也不能证明软件已卸载。</span>}
    {data.catalogIncomplete ? '本机清单不完整，已暂停残留判断。' : prior.error ? errorText(prior.error) :
      <Table size="small" rowKey={row => row[0]} loading={prior.isFetching || current.isFetching || active}
        dataSource={candidates} locale={{emptyText: '没有满足上述条件的软件'}} columns={[
          {title: '软件', render: (_, [id, name]) => <Button type="link" onClick={() => software(id)}>{name}</Button>},
          {title: '关联目录', render: (_, row) => row[2]},
          {title: '逻辑大小', render: (_, row) => formatBytes(row[3], unit)},
          {title: '核对提示', render: (_, [id]) => {
            const evidence = [
              hints.data?.processes.includes(id) && '同名进程',
              hints.data?.services.includes(id) && '同名服务或驱动登记',
            ].filter(Boolean);
            if (evidence.length) return '可能仍在使用 · ' + evidence.join('、');
            return data.pathOnly.includes(id) ? '仅路径推测，需核对归属' : '疑似残留，点击软件查看目录';
          }},
        ]} />}
  </>;
}

function StorageInsightsView({snapshot, unit, active, directory}: Props) {
  const [selectedTier, setSelectedTier] = useState<string>('tier1_offline_rebuildable');
  const [copyState, setCopyState] = useState<{cmd: string; ok: boolean} | null>(null);
  const copyTimer = useRef<number | null>(null);
  useEffect(() => () => {
    if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
  }, []);
  const query = useQuery({
    queryKey: ['storage-insights', snapshot.id, snapshot.revision],
    enabled: !active,
    queryFn: () => api.storageInsights(snapshot.id),
  });
  const copyCommand = async (cmd: string) => {
    if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
    try {
      await navigator.clipboard.writeText(cmd);
      setCopyState({cmd, ok: true});
    } catch {
      setCopyState({cmd, ok: false});
    }
    copyTimer.current = window.setTimeout(() => {
      setCopyState((prev) => prev?.cmd === cmd ? null : prev);
      copyTimer.current = null;
    }, 1800);
  };
  if (active) return <p>任务结束后可生成空间洞察。</p>;
  if (query.error) return <p role="alert">{errorText(query.error)} <Button onClick={() => void query.refetch()}>重试</Button></p>;
  if (query.isPending || !query.data) return <p>正在生成清理优先级与空间洞察…</p>;
  const data = query.data;
  const installers = data.oldInstallers;
  const downloads = data.oldDownloads;
  const installersChecked = installers.status === 'complete' || installers.status === 'partial';
  const downloadsChecked = downloads.status === 'complete' || downloads.status === 'partial';
  const uncheckedTier = (rank: number) => rank === 3 && !installersChecked && !downloadsChecked;
  const partialTier = (rank: number) => rank === 3 &&
    (installers.status !== 'complete' || downloads.status !== 'complete');
  const activeTier = data.regretTiers.find((t) => t.id === selectedTier) ?? data.regretTiers[0];

  return <div className="insights-view">
    <div className="analysis-line">
      <span className="secondary">
        以下均为索引逻辑大小，实际可释放空间可能更小。请先核对风险和维护条件，应用不会自动执行命令。
      </span>
      <Button loading={query.isFetching} onClick={() => void query.refetch()}>刷新洞察</Button>
    </div>
    {data.warnings.length > 0 && (
      <div className="notice" role="status">
        {data.warnings.map((w) => <p key={w}>{w}</p>)}
      </div>
    )}
    <section className="insights-section" aria-label="按后悔成本分级">
      <h3>清理优先级分层（按后悔成本）</h3>
      <div className="regret-tiers">
        {data.regretTiers.map((tier) => (
          <button
            type="button"
            key={tier.id}
            className="regret-tier-card"
            aria-pressed={activeTier?.id === tier.id}
            onClick={() => setSelectedTier(tier.id)}
          >
            <div className="regret-tier-head">
              <span className="pill" data-tone={`tier-${tier.rank}`}>第 {tier.rank} 级</span>
              <strong className="numbers">
                {tier.knownBytes !== null && (partialTier(tier.rank) || tier.missingSizeCount > 0) && '≥ '}
                {tier.knownBytes !== null ? formatBytes(tier.knownBytes, unit) : '--'}
              </strong>
            </div>
            <div className="regret-tier-title">{tier.title.replace(/^第 \d 级 · /, '')}</div>
            <small className="secondary">{uncheckedTier(tier.rank) ? '暂无检查结果' :
              (partialTier(tier.rank) ? '部分结果 · ' : '') + tier.itemCount + ' 项'}{tier.missingSizeCount > 0 ? `（${tier.missingSizeCount} 项大小未知）` : ''}</small>
          </button>
        ))}
      </div>
      {activeTier && (
        <div className="tier-detail-panel">
          <div className="tier-detail-head">
            <div>
              <strong>{activeTier.title}</strong>
              <p className="secondary">{activeTier.description}</p>
            </div>
            <span className="numbers">{uncheckedTier(activeTier.rank) ? '未完成' : activeTier.itemCount + ' 项'}</span>
          </div>
          {activeTier.items.length === 0 ? (
            <p className="secondary">{partialTier(activeTier.rank) ? '下载检查未完成，详情见下方。' :
              '当前层级在本次快照中没有命中的项目。'}</p>
          ) : (
            <div className="insight-entry-list">
              {activeTier.items.map((item) => {
                const badges = decodeAttributeFlags(item.attributes.raw).badges;
                return (
                  <div className="insight-entry-row" key={`${item.path}:${item.nodeId ?? 'file'}`}>
                    <div className="insight-entry-main">
                      <div className="insight-entry-title">
                        <strong>{item.name}</strong>
                        <span className="pill" data-tone={item.deletability}>{zh.deletability[item.deletability]}</span>
                        <span className="secondary">风险{zh.riskLevel[item.riskLevel]}</span>
                        {badges.map((b) => <span key={b.label} className="pill" data-tone={b.tone} title={b.title}>{b.label}</span>)}
                      </div>
                      <code className="path">{item.path}</code>
                      <small className="secondary">{item.reason}</small>
                      {item.precondition && <small>{item.precondition}</small>}
                      {item.commands.length > 0 && (
                        <div className="insight-commands">
                          {item.commands.slice(0, 2).map((cmd) => (
                            <div key={cmd.command}>
                              <small>{cmd.note}</small>
                              <Button size="small" onClick={() => void copyCommand(cmd.command)}>
                              {copyState?.cmd === cmd.command
                                ? (copyState.ok ? `已复制 ${cmd.command}` : '复制失败')
                                : `复制: ${cmd.command}`}
                              </Button>
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                    <div className="insight-entry-side">
                      <strong className="numbers">{item.sizeState === 'partial' && '≥ '}{item.bytes !== null ? formatBytes(item.bytes, unit) : '--'}</strong>
                      {item.nodeId !== null && (
                        <Button size="small" onClick={() => directory(item.nodeId!)}>定位到目录树</Button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}
    </section>

    <section className="insights-section" aria-label="静默吃盘热点">
      <h3>静默吃盘热点</h3>
      {data.hotspots.length === 0 ? (
        <p className="secondary">当前驱动器快照中未检测到常见热点目录。</p>
      ) : (
        <div className="hotspot-cards">
          {data.hotspots.map((card) => {
            const badges = decodeAttributeFlags(card.attributes.raw).badges;
            return (
              <article className="hotspot-card" key={card.id}>
                <div className="hotspot-head">
                  <span className="pill" data-tone="system_component">{card.category}</span>
                  <strong className="numbers">{card.sizeState === 'partial' && '≥ '}{card.bytes !== null ? formatBytes(card.bytes, unit) : '--'}</strong>
                </div>
                <h4>{card.title}</h4>
                <code className="path">{card.path}</code>
                <p className="secondary">{card.note}</p>
                <div className="hotspot-actions">
                  {badges.map((b) => <span key={b.label} className="pill" data-tone={b.tone} title={b.title}>{b.label}</span>)}
                  {card.commands[0] && (
                    <div>
                    <small>{card.commands[0].note}</small>
                    <Button size="small" onClick={() => void copyCommand(card.commands[0].command)}>
                      {copyState?.cmd === card.commands[0].command
                        ? (copyState.ok ? '已复制命令' : '复制失败')
                        : `复制 ${card.commands[0].command}`}
                    </Button>
                    </div>
                  )}
                  {card.nodeId !== null && (
                    <Button size="small" onClick={() => directory(card.nodeId!)}>在目录树定位</Button>
                  )}
                </div>
              </article>
            );
          })}
        </div>
      )}
    </section>

    <section className="insights-section" aria-label="老旧安装包与历史下载体检">
      <div className="insights-split">
        <div className="insights-panel">
          <div className="tier-detail-head">
            <h3>.msi 候选（≥ {installers.minAgeDays} 天未修改）</h3>
            <strong className="numbers">{installersChecked ?
              (installers.status === 'partial' ? '≥ ' : '') + formatBytes(installers.totalBytes, unit) : '--'}</strong>
          </div>
          <p className="secondary">仅按 Everything 索引匹配，未读取文件头。{installers.excludedExeNote}</p>
          {installers.status === 'partial' && <p role="status">{installers.truncated ?
            '已达到查询或候选上限，仅显示部分结果。' : '索引字段不完整，仅显示已知项。'}</p>}
          {!installersChecked ? <p role="status">{installers.status === 'failed' ? '检查失败，请刷新洞察重试。' : '本次未检查安装包。'}</p> :
            installers.items.length === 0 ? (
            <p className="secondary">{installers.status === 'complete' ? '未检测到符合条件的 .msi 文件。' : '已知范围内暂无候选。'}</p>
          ) : (
            <Table
              size="small"
              rowKey="path"
              pagination={{pageSize: 8, showSizeChanger: false}}
              dataSource={data.oldInstallers.items}
              columns={[
                {title: '安装包', dataIndex: 'name', render: (name: string, row) => (
                  <div className="growth-name">
                    <strong>{name}</strong>
                    <small className="secondary">{row.msiVerified ? '已核验 OLE 安装包头' : '扩展名匹配'}</small>
                  </div>
                )},
                {title: '未改天数', width: 88, render: (_, row) => <span className="numbers">{row.ageDays} 天</span>},
                {title: '逻辑大小', width: 102, render: (_, row) => <span className="numbers">{formatBytes(row.bytes, unit)}</span>},
              ]}
            />
          )}
        </div>
        <div className="insights-panel">
          <div className="tier-detail-head">
            <h3>90 天以上历史下载</h3>
            <strong className="numbers">{downloadsChecked ?
              (downloads.status === 'partial' ? '≥ ' : '') + formatBytes(downloads.knownBytes, unit) : '--'}</strong>
          </div>
          {downloadsChecked && <p className="secondary">
            {downloads.fileCount} 项，按逻辑大小汇总，已排除 .exe。本地估算 {formatBytes(downloads.localBytes, unit)}。
            {downloads.cloudPlaceholderCount > 0 ? '含 ' + downloads.cloudPlaceholderCount + ' 项云占位。' : ''}
            {downloads.truncated ? '已达到索引查询上限 4,096 项。' : downloads.status === 'partial' ? '仅包含字段完整的条目。' : ''}
          </p>}
          {!downloadsChecked ? <p role="status">{downloads.status === 'failed' ? '检查失败，请刷新洞察重试。' : '本次未检查历史下载。'}</p> :
            downloads.items.length === 0 ? (
            <p className="secondary">{downloads.status === 'complete' ? '未检测到 90 天以上未修改的下载项。' : '已知范围内暂无候选。'}</p>
          ) : (
            <Table
              size="small"
              rowKey="path"
              pagination={{pageSize: 8, showSizeChanger: false}}
              dataSource={data.oldDownloads.items}
              columns={[
                {title: '文件', dataIndex: 'name', render: (name: string, row) => {
                  const badges = decodeAttributeFlags(row.attributes.raw).badges;
                  return <div className="growth-name">
                    <strong>{name}</strong>
                    {badges.length > 0 && <div className="large-file-kind">
                      {badges.map((b) => <span key={b.label} className="pill" data-tone={b.tone}>{b.label}</span>)}
                    </div>}
                  </div>;
                }},
                {title: '未改天数', width: 88, render: (_, row) => <span className="numbers">{row.ageDays} 天</span>},
                {title: '大小', width: 102, render: (_, row) => <span className="numbers">{formatBytes(row.bytes, unit)}</span>},
              ]}
            />
          )}
        </div>
      </div>
    </section>
  </div>;
}

export function Explore(props: Props) {
  const [mode, setMode] = useState('目录分布');
  return <main className="maintenance growth-view">
    <Segmented aria-label="分析视图" value={mode} onChange={setMode} options={['目录分布', '空间洞察', '软件分布', '疑似残留', '大文件']} />
    {mode === '目录分布' ? <DirectoryMap {...props} /> :
      mode === '空间洞察' ? <StorageInsightsView {...props} /> :
      mode === '大文件' ? <LargeFiles {...props} /> :
      <SoftwareAnalysis {...props} residue={mode === '疑似残留'} />}
  </main>;
}

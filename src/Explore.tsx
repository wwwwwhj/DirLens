import {useEffect, useRef, useState} from 'react';
import {Button, Checkbox, Input, Segmented, Select, Table} from 'antd';
import {useQuery} from '@tanstack/react-query';
import {api, branchView, type Directory, type Snapshot, type Unit} from './ipc';
import {date, errorText, formatBytes, shortDate, zh} from './zh';

type Props = {
  snapshot: Snapshot; snapshots: Snapshot[]; unit: Unit; active: boolean;
  directory: (id: number) => void; software: (id: string) => void; refresh: () => void;
};

type Tile = {id: string; name: string; size: number; label: string; color: number};

// 沿长边按接近一半的权重切分，保持面积与大小成比例。
function partition(items: Tile[], x = 0, y = 0, w = 100, h = 100): (Tile & {
  x: number; y: number; w: number; h: number;
})[] {
  if (!items.length) return [];
  if (items.length === 1) return [{...items[0], x, y, w, h}];
  const total = items.reduce((sum, item) => sum + item.size, 0);
  let split = 1, sum = items[0].size;
  while (split < items.length - 1 && sum + items[split].size / 2 < total / 2) {
    sum += items[split++].size;
  }
  const fraction = sum / total;
  const left = items.slice(0, split), right = items.slice(split);
  if (w * 2 > h) {
    const cut = w * fraction;
    return [...partition(left, x, y, cut, h), ...partition(right, x + cut, y, w - cut, h)];
  }
  const cut = h * fraction;
  return [...partition(left, x, y, w, cut), ...partition(right, x, y + cut, w, h - cut)];
}

export function AreaMap({items, select, selected}: {items: Tile[]; select: (id: string) => void; selected?: string}) {
  const list = useRef<HTMLDivElement>(null);
  const sum = items.reduce((total, item) => total + item.size, 0);
  const share = (size: number) => size / sum < 0.001 ? '<0.1%' : (size / sum * 100).toFixed(1) + '%';
  useEffect(() => {
    const row = list.current?.querySelector<HTMLElement>('[aria-pressed=true]');
    if (row && list.current) {
      const box = list.current.getBoundingClientRect();
      const bounds = row.getBoundingClientRect();
      if (bounds.top < box.top || bounds.bottom > box.bottom) list.current.scrollTop += bounds.top - box.top;
    }
  }, [selected]);
  return <div className="area-layout">
    <div className="area-map">{partition(items).map(item =>
      <button key={item.id} title={item.name + ' · ' + item.label} aria-label={item.name + ' · ' + item.label}
        aria-pressed={selected === undefined ? undefined : selected === item.id}
        onClick={() => select(item.id)} style={{left: item.x + '%', top: item.y + '%', width: item.w + '%',
          height: item.h + '%', background: 'hsl(' + item.color + ' 46% 34%)'}}>
        <strong>{item.name}</strong><span>{item.label} · {share(item.size)}</span>
      </button>)}</div>
    <div className="area-ranking">
      <div className="area-caption"><strong>图中占比</strong><span>{items.length} 项</span></div>
      <div className="area-rows" ref={list}>{items.map(item =>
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
        <Select aria-label="选中目录" showSearch optionFilterProp="label" value={focus.id} onChange={choose}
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
  const [selected, select] = useState<string[]>([]);
  const [progress, setProgress] = useState<number>();
  const [result, setResult] = useState('');
  const running = useRef(false);
  useEffect(() => () => {
    if (running.current) void api.cancelCompare().catch(() => {});
  }, []);
  const [groupBytes, pickGroup] = useState<string>();
  const [same, toggle] = useState(false);
  const live = snapshot.current && !!snapshot.volumeId;
  const query = useQuery({queryKey: ['large-files', snapshot.id, snapshot.revision],
    enabled: live && !active, queryFn: () => api.largeFiles(snapshot.id)});
  if (!live) return <p>文件来自实时索引，请切换到当前完整快照。</p>;
  const counts = new Map<string, number>();
  const files = (query.data ?? []).map(([path, bytes, modified]) => {
    counts.set(bytes, (counts.get(bytes) ?? 0) + 1);
    const ext = path.split('.').pop()?.toLowerCase() ?? '';
    const kind = types.find(([, list]) => list.split(' ').includes(ext))?.[0] ?? '其他';
    return {path, bytes, modified, kind};
  });
  const groups = [...counts].filter(([, count]) => count > 1);
  const rows = files.filter(file => (!same || !groupBytes || file.bytes === groupBytes) && (type === '全部类型' || file.kind === type) &&
    (!same || counts.get(file.bytes)! > 1) && file.path.toLowerCase().includes(term.trim().toLowerCase()));
  const size = files.find(file => file.path === selected[0])?.bytes;
  const checking = progress !== undefined;
  const changeSelection = (paths: string[]) => {
    setResult('');
    select(paths);
  };
  const verify = async () => {
    if (running.current || !size || selected.length !== 2) return;
    running.current = true;
    setResult('');
    setProgress(0);
    try {
      const verdict = await api.compareFiles(snapshot.id, selected, size, percent => {
        if (running.current) setProgress(percent);
      });
      setResult({
        identical: '内容相同 · 两个独立文件，SHA-256 一致',
        different: '文件大小相同，内容不同',
        hard_link: '同一文件的硬链接，不计为重复副本',
      }[verdict]);
    } catch (error) {
      setResult(errorText(error));
    } finally {
      running.current = false;
      setProgress(undefined);
    }
  };
  return <>
    <div className="analysis-line">
      <Input aria-label="搜索文件路径" allowClear placeholder="搜索文件路径" value={term} onChange={e => search(e.target.value)} />
      <Select aria-label="文件类型" value={type} onChange={filter} options={['全部类型', ...types.map(t => t[0]), '其他'].map(value => ({value}))} />
      <Checkbox aria-label="仅看同大小候选" checked={same} onChange={e => {toggle(e.target.checked); pickGroup(undefined);}}>仅看同大小候选</Checkbox>
      {same && <Select aria-label="同大小候选分组" value={groupBytes} disabled={checking} allowClear
        placeholder={`全部候选 · ${groups.length} 组`} onChange={value => {pickGroup(value); changeSelection([]);}}
        options={groups.map(([bytes, total]) => ({value: bytes, label: `${formatBytes(bytes, 'B')} · ${total} 项`}))} />}
      <Button disabled={active || checking} loading={query.isFetching} onClick={() => {
        changeSelection([]); pickGroup(undefined); setParentPath(''); void query.refetch();
      }}>刷新索引结果</Button>
    </div>
    <span className="secondary">当前索引返回 {files.length} 项（最多 1,000 项），匹配 {rows.length} 项。仅展示已知正值。同大小按筛选前的列表统计。勾选两个同大小文件可校验。</span>
    {selected.length > 0 && <section className="compare-files">
      {selected.map(path => <div className="analysis-path" key={path}>{path}</div>)}
      <div className="analysis-line">
        {checking ? <Button onClick={() => void api.cancelCompare().catch(error => setResult(errorText(error)))}>
          停止校验 · {progress}%
        </Button> : <>
          <Button type="primary" disabled={active || selected.length !== 2 || !size || snapshot.volumeId === 'fixture'}
            onClick={verify}>校验文件内容</Button>
          <Button onClick={() => changeSelection([])}>清空选择</Button>
        </>}
        <strong role="status">{result}</strong>
      </div>
      <span className="secondary">仅支持真实本地卷。校验会先排除硬链接，最多读取两个文件的全部内容，期间可能阻止写入或替换。离开页面将停止校验。</span>
    </section>}
    {parentPath && <div className="analysis-line">
      <span className="analysis-path">{parentPath}</span>
      {parent.isPending ? '正在定位…' : located && located.path === parentPath ?
        <Button onClick={() => directory(located.id)}>在目录树定位</Button> : '快照中未找到精确匹配的父目录'}
      <Button onClick={() => setParentPath('')}>关闭</Button>
    </div>}
    {query.error ? errorText(query.error) : active ? '任务结束后可查看文件。' :
      <Table className="file-list" tableLayout="fixed" size="small" loading={query.isFetching} rowKey="path" dataSource={rows} pagination={{pageSize: 15, showSizeChanger: false}}
        rowSelection={{selectedRowKeys: selected, preserveSelectedRowKeys: true, hideSelectAll: true,
          onChange: keys => changeSelection(keys.map(String)),
          getCheckboxProps: row => ({'aria-label': '选择文件 ' + row.path, disabled: checking || active || counts.get(row.bytes) === 1 ||
            (!selected.includes(row.path) && (selected.length === 2 || (!!size && size !== row.bytes)))})}}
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
          {title: '类型', dataIndex: 'kind', width: 105},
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
              data.localPrograms[id]?.length && '本机程序',
              hints.data?.processes.includes(id) && '同名进程',
              hints.data?.services.includes(id) && '同名服务或驱动登记',
            ].filter(Boolean);
            if (evidence.length) return '可能仍在使用 · ' + evidence.join('、');
            return data.pathOnly.includes(id) ? '仅路径推测，需核对归属' : '疑似残留，点击软件查看目录';
          }},
        ]} />}
  </>;
}

export function Explore(props: Props) {
  const [mode, setMode] = useState('目录分布');
  return <main className="maintenance growth-view">
    <Segmented value={mode} onChange={setMode} options={['目录分布', '软件分布', '疑似残留', '大文件']} />
    {mode === '目录分布' ? <DirectoryMap {...props} /> : mode === '大文件' ? <LargeFiles {...props} /> :
      <SoftwareAnalysis {...props} residue={mode === '疑似残留'} />}
  </main>;
}

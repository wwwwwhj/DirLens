import {useState} from 'react';
import {AreaMap} from './Explore';
import {Button, Input, Segmented, Select, Skeleton, Table} from 'antd';
import {useQuery} from '@tanstack/react-query';
import {api, type Snapshot, type SnapshotChange} from './ipc';
import {Icon, Pill} from './Inventory';
import {count, date, errorText, formatBytes, percentWidth, zh, type Unit} from './zh';

type Group = 'directory' | 'software';
type Direction = 'growth' | 'decline' | 'visibility';
const PAGE_SIZE = 12;

function deltaTone(value: string | null) {
  const delta = BigInt(value ?? 0);
  return delta > 0n ? 'growth' : delta < 0n ? 'decline' : 'neutral';
}

function signedBytes(value: string | null, unit: Unit) {
  if (value === null) return formatBytes(null, unit);
  const bytes = BigInt(value);
  return `${bytes < 0n ? '−' : bytes > 0n ? '+' : ''}${formatBytes(String(bytes < 0n ? -bytes : bytes), unit)}`;
}

export function GrowthView({snapshots, unit, busy, pending, issue, refresh, openDirectory, openSoftware}: {
  snapshots: Snapshot[]; unit: Unit; busy: boolean; pending: boolean; issue?: string; refresh: () => void;
  openDirectory?: (snapshotId: number, nodeId: number) => void;
  openSoftware?: (snapshotId: number, softwareId: string) => void;
}) {
  const [beforeId, setBeforeId] = useState<number>();
  const [afterId, setAfterId] = useState<number>();
  const [group, setGroup] = useState<Group>('directory');
  const [direction, setDirection] = useState<Direction>('growth');
  const [search, setSearch] = useState('');
  const [term, setTerm] = useState('');
  const [map, setMap] = useState(false);
  const complete = snapshots.filter((entry) => entry.state === 'complete' && entry.volumeId !== '');
  const comparableAfter = complete.filter(entry => complete.some(older =>
    older.id < entry.id && older.volumeId === entry.volumeId && older.source === entry.source));
  const after = comparableAfter.find(entry => entry.id === afterId) ?? comparableAfter[0] ?? complete[0];
  const beforeOptions = complete.filter((entry) => entry.id < after?.id && entry.volumeId === after.volumeId && entry.source === after.source);
  const before = beforeOptions.find((entry) => entry.id === beforeId) ?? beforeOptions[0];
  const query = useQuery({
    queryKey: ['snapshot-growth', before?.id, before?.revision, after?.id, after?.revision, term],
    queryFn: () => api.compareSnapshots(before!, after!, term),
    enabled: Boolean(before && after) && !busy,
  });
  const compare = query.data;
  const visibility = direction === 'visibility';
  const increases = group === 'software' ? compare?.softwareGrowth : compare?.directoryGrowth;
  const decreases = group === 'software' ? compare?.softwareDecline : compare?.directoryDecline;
  const rows = visibility ? compare?.visibleOnce : direction === 'decline' ? decreases : increases;
  const matches = rows ?? [];
  const history = complete.filter(s => s.volumeId === after?.volumeId && s.source === after.source && s.id <= after.id).reverse();
  // 目录增长、减少两个榜单可能同时出现父子路径，净值由后端在截取榜单之前去重。
  const comparable = [...(increases ?? []), ...(decreases ?? [])];
  const netDelta = group === 'directory' ? compare?.directoryNetBytes ?? null :
    !compare || before?.sizeSource !== after?.sizeSource ? null :
      String(comparable.reduce((sum, row) => sum + BigInt(row.deltaBytes ?? 0), 0n));
  const snapshotLabel = (entry: Snapshot) => `${date(entry.finished ?? entry.started)}${entry.current ? ' · 当前' : ''}`;
  const options = (entries: Snapshot[]) => entries.map((entry) => ({value: entry.id, label: snapshotLabel(entry)}));
  const volumeDelta = before?.volumeUsedBytes != null && after?.volumeUsedBytes != null ?
    String(BigInt(after.volumeUsedBytes) - BigInt(before.volumeUsedBytes)) : null;
  const coverage = compare?.coverage;
  const coverageLines: [number, string][] = coverage ? [
    [coverage.onlyAfter, '仅后次可见'], [coverage.onlyBefore, '仅前次可见'],
    [coverage.missingSize, '大小缺失'], [coverage.differentSizeBasis, '大小口径不同'],
    [coverage.ownerChanged, '归属不一致'], [coverage.ambiguousPath, '路径不唯一'],
  ] : [];
  const refreshComparison = () => {
    if (query.error && typeof query.error === 'object' && 'code' in query.error &&
      (query.error.code === 'snapshot_stale' || query.error.code === 'snapshot_missing')) refresh();
    else void query.refetch();
  };

  return <main className="maintenance growth-view" aria-label="快照增长对比">
    <div className="growth-controls" role="group" aria-label="快照对比设置">
      <div className="growth-pickers">
        <div className="growth-picker">
          <label htmlFor="growth-before">基准快照</label>
          <Select id="growth-before" aria-label="基准快照" placeholder="选择较早的完整快照"
            value={before?.id} options={options(beforeOptions)} onChange={setBeforeId} disabled={!beforeOptions.length} />
          {before && <small className="secondary">{zh.sizeSource[before.sizeSource]}</small>}
        </div>
        <span className="growth-arrow"><Icon name="back" /></span>
        <div className="growth-picker">
          <label htmlFor="growth-after">对比快照</label>
          <Select id="growth-after" aria-label="对比快照" placeholder="选择较晚的完整快照"
            value={after?.id} options={options(comparableAfter)}
            onChange={setAfterId} disabled={comparableAfter.length < 2} />
          {after && <small className="secondary">{zh.sizeSource[after.sizeSource]}</small>}
        </div>
      </div>
      {before && after && <div className="growth-dimensions">
        <Segmented<Group> aria-label="比较对象" value={group}
          onChange={(next) => {setGroup(next); if (next === 'software' && visibility) setDirection('growth');}}
          options={[{label: '按目录', value: 'directory'}, {label: '按软件', value: 'software'}]} />
        <Segmented<Direction> aria-label="变化方向" value={direction} onChange={setDirection}
          options={[{label: '增长', value: 'growth'}, {label: '减少', value: 'decline'},
            ...(group === 'directory' ? [{label: '仅单次可见', value: 'visibility' as const}] : [])]} />
      </div>}
    </div>
    {issue ? <div className="notice" role="alert">{issue} <Button size="small" onClick={refresh}>重试读取</Button></div> :
      pending ? <Skeleton active title={false} paragraph={{rows: 3}} /> :
      !before || !after ? <div className="growth-empty" role="status">
        <span className="item-symbol"><Icon name="growth" /></span>
        <strong>需要同一盘的两份完整快照</strong>
        <p className="secondary">{snapshots.some((entry) => entry.volumeId === '') && '旧版记录缺少卷身份，无法参与对比。'}
            请在当前卷上采集两份完整快照。</p>
      </div> : <div className="growth-results">
        <details>
          <summary>卷已用空间趋势 · {history.length} 份快照</summary>
          <p className="secondary">按采集顺序排列，横条表示占卷容量的比例。点击较早的记录设为基准。</p>
          <div className="volume-history">{history.map(s =>
            <button key={s.id} disabled={s.id === after.id} aria-pressed={s.id === before.id} onClick={() => setBeforeId(s.id)}>
              <span>{snapshotLabel(s)}</span>
              <strong>{formatBytes(s.volumeUsedBytes, unit)}</strong>
              <i style={{width: percentWidth(s.volumeUsedBytes, s.volumeTotalBytes) + '%'}} />
            </button>)}</div>
        </details>
        <form className="analysis-line" onSubmit={event => {event.preventDefault(); setTerm(search.trim());}}>
          <Input aria-label="搜索全部快照变化" value={search} maxLength={256} allowClear placeholder="搜索目录路径或软件名"
            onChange={event => {setSearch(event.target.value); if (!event.target.value) setTerm('');}} />
          <Button htmlType="submit" loading={query.isFetching} disabled={busy}>搜索</Button>
          {term && <Button onClick={() => {setTerm(''); setSearch('');}}>清除「{term.slice(0, 20)}」</Button>}
          {!visibility && <Segmented aria-label="榜单视图" options={['排行', '矩形图']} value={map ? '矩形图' : '排行'}
            onChange={value => setMap(value === '矩形图')} />}
        </form>
        <span className="secondary">从全部变化中筛选后，每榜保留前 50 项。卷已用变化、可比目录净变化和覆盖统计不受搜索影响。</span>
        <dl className="growth-summary">
          <div className="growth-volume"><dt>卷已用变化</dt>
            <dd className="numbers" data-delta={deltaTone(volumeDelta)} title={signedBytes(volumeDelta, 'B')}>
              {signedBytes(volumeDelta, unit)}
            </dd>
          </div>
          {coverage && <>
            <div><dt>榜单可比项</dt><dd className="numbers">{count(comparable.length)} 项</dd></div>
            <div><dt>{group === 'directory' ? '可比目录净变化' : '软件榜单净变化'}</dt><dd className="numbers" data-delta={deltaTone(netDelta)}
              title={signedBytes(netDelta, 'B')}>{signedBytes(netDelta, unit)}</dd></div>
            <div><dt>仅单次可见</dt><dd className="numbers">{count(coverage.onlyAfter + coverage.onlyBefore)} 项</dd></div>
          </>}
        </dl>
        {query.error ? <div className="notice" role="alert">{errorText(query.error)}{' '}
          <Button size="small" onClick={refreshComparison}>重试对比</Button></div> :
          !compare ? (busy ? <p className="secondary" role="status">当前任务完成后开始对比。</p> :
            <Skeleton active title={false} paragraph={{rows: 5}} />) : <>
            {map && !visibility && matches.some((row) => Math.abs(Number(row.deltaBytes)) > 0) ?
              <AreaMap key={`${before.id}:${after.id}:${group}:${direction}:${term}`}
                items={matches.filter((row) => Math.abs(Number(row.deltaBytes)) > 0)
                  .map((row, i) => ({id: row.key, name: row.name,
                    size: Math.abs(Number(row.deltaBytes)), label: signedBytes(row.deltaBytes, unit),
                    color: (direction === 'growth' ? 345 : 150) + i * 11 % 35}))}
                select={id => group === 'directory' ? openDirectory?.(after.id, Number(id)) : openSoftware?.(after.id, id)} /> :
            <GrowthRankings key={`${before.id}:${after.id}:${group}:${direction}:${term}`} rows={matches} group={group} direction={direction} unit={unit}
              beforeId={before.id} afterId={after.id} openDirectory={openDirectory} openSoftware={openSoftware}
              empty={term ? '当前方向没有匹配的变化' : before.sizeSource !== after.sizeSource && !visibility ?
                '快照的大小口径不同，请选择同口径的快照' :
                visibility ? '没有仅在一次快照中可见的目录' : `没有可比较的${direction === 'decline' ? '减少' : '增长'}项`} />}
            <div className="growth-notes secondary">
              <p>{visibility ? '仅一次可见可能来自目录变化或索引覆盖变化，按已知占用排序。' :
                group === 'directory' ? '各榜单保留变化较大的路径。净变化按全部可比目录计算，已计入父级的子目录不重复累计。' :
                  '按归属一致的可比目录计算净变化，独立归属的子目录从父级扣除。'}</p>
              {coverageLines.some(([n]) => n > 0) && <p>{coverageLines.filter(([n]) => n > 0)
                .map(([n, label]) => `${label} ${count(n)} 项`).join(' · ')}</p>}
            </div>
          </>}
      </div>}
  </main>;
}

function GrowthRankings({rows, group, direction, unit, empty, beforeId, afterId, openDirectory, openSoftware}: {
  rows: SnapshotChange[]; group: Group; direction: Direction; unit: Unit; empty: string;
  beforeId: number; afterId: number;
  openDirectory?: (snapshotId: number, nodeId: number) => void;
  openSoftware?: (snapshotId: number, softwareId: string) => void;
}) {
  const visibility = direction === 'visibility';
  const magnitude = (row: SnapshotChange) => row.deltaBytes?.replace(/^-/, '') ?? '0';
  const leader = rows.length ? magnitude(rows[0]) : '0';
  const ranks = new Map(rows.map(({key}, index) => [key, index + 1]));
  return <Table<SnapshotChange> rowKey="key" size="small" tableLayout="fixed" className="growth-table"
    dataSource={rows} pagination={{pageSize: PAGE_SIZE, showSizeChanger: false, hideOnSinglePage: true}}
    locale={{emptyText: empty}}
    columns={[
      {title: '排名', key: 'rank', width: 54,
        render: (_, row) => <span className="growth-rank numbers">{count(ranks.get(row.key)!)}</span>},
      {title: group === 'directory' ? '目录' : '软件', key: 'name', render: (_, row) => {
        const title = group === 'directory' ? row.name.split(/[/\\]+/).filter(Boolean).at(-1) ?? row.name : row.name;
        const nodeId = group === 'directory' ? Number(row.key) : NaN;
        const targetSnapshot = row.state === 'only_before' ? beforeId : afterId;
        const content = <>
          <strong>{title}</strong>
          {group === 'directory' && <span className="rule-path secondary" title={row.name}>{row.name}</span>}
        </>;
        if (group === 'directory' && openDirectory && Number.isInteger(nodeId) && nodeId > 0) {
          return <button type="button" className="growth-name growth-link"
            title={`在目录树中定位 · ${row.name}`} onClick={() => openDirectory(targetSnapshot, nodeId)}>{content}</button>;
        }
        if (group === 'software' && openSoftware) {
          return <button type="button" className="growth-name growth-link"
            title={`查看 ${row.name} 的目录与用途`} onClick={() => openSoftware(afterId, row.key)}>{content}</button>;
        }
        return <div className="growth-name">{content}</div>;
      }},
      {title: visibility ? '索引可见性' : '逻辑占用变化', key: 'change', width: '45%', render: (_, row) => {
        const width = percentWidth(magnitude(row), leader);
        return <div className="growth-change">
          <div className="growth-change-reading">
            {visibility ? <Pill value={row.state === 'only_after' ? 'system_component' : 'fixture'}>
              {row.state === 'only_after' ? '仅后次可见' : '仅前次可见'}
            </Pill> : <strong className="numbers" data-delta={deltaTone(row.deltaBytes)} title={signedBytes(row.deltaBytes, 'B')}>
              {signedBytes(row.deltaBytes, unit)}
            </strong>}
            <span className="growth-comparison numbers secondary" title="基准占用 → 对比占用">
              {formatBytes(row.beforeBytes, unit)} <span aria-hidden="true">→</span> {formatBytes(row.afterBytes, unit)}
            </span>
          </div>
          {!visibility && <span className="meter usage-meter growth-meter" data-delta={deltaTone(row.deltaBytes)}
            role="img" aria-label={`占榜首变化量的 ${width}%`}><span style={{width: `${width}%`}} /></span>}
        </div>;
      }},
    ]} />;
}

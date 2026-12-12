import {useState} from 'react';
import {Button, Segmented, Select, Skeleton, Table} from 'antd';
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

export function GrowthView({snapshots, unit, busy, pending, issue, refresh}: {
  snapshots: Snapshot[]; unit: Unit; busy: boolean; pending: boolean; issue?: string; refresh: () => void;
}) {
  const [beforeId, setBeforeId] = useState<number>();
  const [afterId, setAfterId] = useState<number>();
  const [group, setGroup] = useState<Group>('directory');
  const [direction, setDirection] = useState<Direction>('growth');
  const complete = snapshots.filter((entry) => entry.state === 'complete' && entry.volumeId !== '');
  const after = complete.find((entry, index) => entry.id === afterId && index < complete.length - 1) ?? complete[0];
  const beforeOptions = complete.filter((entry) => entry.id < after?.id);
  const before = beforeOptions.find((entry) => entry.id === beforeId) ?? beforeOptions[0];
  const query = useQuery({
    queryKey: ['snapshot-growth', before?.id, before?.revision, after?.id, after?.revision],
    queryFn: () => api.compareSnapshots(before!, after!),
    enabled: Boolean(before && after) && !busy,
  });
  const compare = query.data;
  const visibility = direction === 'visibility';
  const increases = group === 'software' ? compare?.softwareGrowth : compare?.directoryGrowth;
  const decreases = group === 'software' ? compare?.softwareDecline : compare?.directoryDecline;
  const rows = visibility ? compare?.visibleOnce : direction === 'decline' ? decreases : increases;
  // The backend returns ranked subsets after deduplicating overlapping directories.
  const comparable = [...(increases ?? []), ...(decreases ?? [])];
  const rankedDelta = String(comparable.reduce((sum, row) => sum + BigInt(row.deltaBytes ?? 0), 0n));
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
            value={after?.id} options={options(complete.slice(0, -1))}
            onChange={setAfterId} disabled={complete.length < 2} />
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
      </div> : <div className="growth-results" key={`${before.id}:${after.id}:${group}:${direction}`}>
        <dl className="growth-summary">
          <div className="growth-volume"><dt>卷已用变化</dt>
            <dd className="numbers" data-delta={deltaTone(volumeDelta)} title={signedBytes(volumeDelta, 'B')}>
              {signedBytes(volumeDelta, unit)}
            </dd>
          </div>
          {coverage && <>
            <div><dt>榜单可比项</dt><dd className="numbers">{count(comparable.length)} 项</dd></div>
            <div><dt>榜单逻辑净变化</dt><dd className="numbers" data-delta={deltaTone(rankedDelta)}
              title={signedBytes(rankedDelta, 'B')}>{signedBytes(rankedDelta, unit)}</dd></div>
            <div><dt>仅单次可见</dt><dd className="numbers">{count(coverage.onlyAfter + coverage.onlyBefore)} 项</dd></div>
          </>}
        </dl>
        {query.error ? <div className="notice" role="alert">{errorText(query.error)}{' '}
          <Button size="small" onClick={refreshComparison}>重试对比</Button></div> :
          !compare ? (busy ? <p className="secondary" role="status">当前任务完成后开始对比。</p> :
            <Skeleton active title={false} paragraph={{rows: 5}} />) : <>
            <GrowthRankings rows={rows ?? []} group={group} direction={direction} unit={unit}
              empty={before.sizeSource !== after.sizeSource && !visibility ?
                '快照的大小口径不同，请选择同口径的快照' :
                visibility ? '没有仅在一次快照中可见的目录' : `没有可比较的${direction === 'decline' ? '减少' : '增长'}项`} />
            <div className="growth-notes secondary">
              <p>{visibility ? '仅一次可见可能来自目录变化或索引覆盖变化，按已知占用排序。' :
                group === 'directory' ? '按逻辑占用变化排序，重叠的父子路径保留变化较大的一项。' :
                  '按归属一致的可比目录计算净变化，独立归属的子目录从父级扣除。'}</p>
              {coverageLines.some(([n]) => n > 0) && <p>{coverageLines.filter(([n]) => n > 0)
                .map(([n, label]) => `${label} ${count(n)} 项`).join(' · ')}</p>}
            </div>
          </>}
      </div>}
  </main>;
}

function GrowthRankings({rows, group, direction, unit, empty}: {
  rows: SnapshotChange[]; group: Group; direction: Direction; unit: Unit; empty: string;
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
      {title: group === 'directory' ? '目录' : '软件', key: 'name', render: (_, row) => <div className="growth-name">
        <strong>{group === 'directory' ? row.name.split(/[/\\]+/).filter(Boolean).at(-1) ?? row.name : row.name}</strong>
        {group === 'directory' && <span className="rule-path secondary" title={row.name}>{row.name}</span>}
      </div>},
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

import {useRef, type ReactNode} from 'react';
import {useVirtualizer} from '@tanstack/react-virtual';
import {useQueries} from '@tanstack/react-query';
import {api, branchView, type Directory, type Snapshot} from './ipc';
import {bytes, label, zh} from './zh';

export function Virtual<T>({items, row, height = 41, className = ''}: {items: T[]; row: (item: T) => ReactNode; height?: number; className?: string}) {
  const scroll = useRef<HTMLDivElement>(null);
  const virtual = useVirtualizer({count: items.length, getScrollElement: () => scroll.current, estimateSize: () => height, overscan: 6});
  return <div className={`virtual ${className}`} ref={scroll}>
    <div style={{height: virtual.getTotalSize(), position: 'relative'}}>
      {virtual.getVirtualItems().map(({index, start, size}) => <div className="virtual-item" data-virtual-row key={index} style={{height: size, transform: `translateY(${start}px)`}}>{row(items[index])}</div>)}
    </div>
  </div>;
}

type TreeLine = {entry: Directory; depth: number; parent: number | null};
export function Tree({snapshot, current, expanded, toggle, select}: {snapshot?: Snapshot; current: number | null; expanded: number[]; toggle: (id: number) => void; select: (entry: Directory | null) => void}) {
  const parents = [null, ...expanded];
  const data = useQueries({queries: parents.map((parent) => ({
    queryKey: ['tree', snapshot?.scope, snapshot?.id, snapshot?.revision, parent],
    queryFn: () => api.page(snapshot!, branchView(parent), null, 40), enabled: Boolean(snapshot),
  }))});
  const lines: TreeLine[] = [];
  const add = (parent: number | null, depth: number) => {
    const page = data[parents.indexOf(parent)]?.data;
    for (const entry of page?.rows ?? []) {
      lines.push({entry, depth, parent});
      if (expanded.includes(entry.id)) add(entry.id, depth + 1);
    }
  };
  add(null, 0);
  return <section className="tree-area" aria-label="目录树">
    <div className="tree-title">目录树</div>
    <button className={`tree-root ${current === null ? 'active' : ''}`} onClick={() => select(null)}><span className="folder-icon" />{snapshot?.scope ?? '驱动器根目录'}</button>
    {data[0]?.data?.next && <p className="compact-hint">每个分支预览 40 条，完整列表可分页。</p>}
    {data[0]?.isFetching && lines.length === 0 && <p className="compact-hint">正在读取分支…</p>}
    <Virtual items={lines} height={34} row={({entry, depth}) => <div className={`tree-line ${current === entry.id ? 'active' : ''}`} style={{paddingInlineStart: 5 + Math.min(depth, 9) * 13}}>
      <button className="disclosure" disabled={!entry.hasChildren} aria-expanded={entry.hasChildren ? expanded.includes(entry.id) : undefined} aria-label={`${expanded.includes(entry.id) ? '收起' : '展开'} ${entry.name}`} onClick={() => toggle(entry.id)}><span /></button>
      <button className="tree-name" onClick={() => select(entry)} title={entry.path}><span className="folder-icon" />{entry.name}</button>
    </div>} />
  </section>;
}
export function Rows({rows, selected, select}: {rows: Directory[]; selected: number | null; select: (row: Directory) => void}) {
  return <div className="directory-table" role="table" aria-label="目录结果">
    <div className="table-heading columns" role="row"><span role="columnheader">目录与位置</span><span role="columnheader">可能归属</span><span role="columnheader">用途</span><span role="columnheader">索引大小</span></div>
    <Virtual items={rows} height={56} row={(row) => <div role="row" className={`columns dir-line ${row.id === selected ? 'selected' : ''}`} aria-selected={row.id === selected}>
      <span role="cell" className="name-cell"><button onClick={() => select(row)} className="row-name" title={row.path}><span className="folder-icon"/><span><strong>{row.name}</strong><small>{row.path}</small></span></button></span>
      <span role="cell" title={row.attribution.candidates.map((candidate) => candidate.name).join('、')}><span className="truncate">{row.attribution.candidates[0]?.name ?? '未知'}</span><small>{label(zh.level, row.attribution.ownerLevel)}</small></span>
      <span role="cell">{zh.purpose[row.attribution.purpose]}<small>{zh.level[row.attribution.purposeLevel]}</small></span>
      <span role="cell" title={row.bytes ?? label(zh.size, row.sizeState)} className="numbers">{row.bytes === null ? '未知' : bytes(row.bytes)}{row.bytes === null && <small>{label(zh.size, row.sizeState)}</small>}</span>
    </div>} />
  </div>;
}

import {useMemo, useRef, useState, type KeyboardEvent, type ReactNode} from 'react';
import {useQueries} from '@tanstack/react-query';
import {useVirtualizer} from '@tanstack/react-virtual';
import {api, type Cursor, type Directory, type FileEntry, type Snapshot, type View} from './ipc';
import {
  count, errorText, formatBytes, formatPercent, percentWidth, zh, type PercentBasis, type Unit,
} from './zh';

const paths = {
  folder: 'M3 7h6l2 2h10v10H3z',
  file: 'M6 3h8l4 4v14H6z M14 3v5h4',
  chevron: 'm9 6 6 6-6 6',
  drive: 'M4 15l2-8h12l2 8v4H4z M4 15h16 m-4 2h1',
  tree: 'M5 5v14h12 M5 12h12 M16 3h4v4h-4z M16 10h4v4h-4z M16 17h4v4h-4z',
  layers: 'm12 4 8 4-8 4-8-4z M4 12l8 4 8-4 M4 16l8 4 8-4',
  apps: 'M4 4h6v6H4z M14 4h6v6h-6z M4 14h6v6H4z M14 14h6v6h-6z',
  info: 'M12 7v1m0 3v6 M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0',
  search: 'M17 17l4 4 M19 11a8 8 0 1 1-16 0 8 8 0 0 1 16 0',
  panel: 'M3 5h18v14H3z M15 5v14',
  collapse: 'M4 7h16 M7 11h10 M10 15h4 M12 18v2',
  moon: 'M20 15a9 9 0 0 1-11-11 9 9 0 1 0 11 11z',
  sun: 'M12 2v2m0 16v2M2 12h2m16 0h2M5 5l2 2m10 10 2 2M5 19l2-2M17 7l2-2' +
    'm-3 5a4 4 0 1 1-8 0 4 4 0 0 1 8 0',
  export: 'M12 3v12m-4-8 4-4 4 4 M5 13v7h14v-7',
  close: 'm6 6 12 12M18 6 6 18',
};
export function Icon({name}: {name: keyof typeof paths}) {
  return <svg className="icon" width="16" height="16" viewBox="0 0 24 24" fill="none"
    stroke="currentColor" strokeWidth="1.65" strokeLinecap="round" strokeLinejoin="round"
    aria-hidden="true"><path d={paths[name]} /></svg>;
}

export function Pill({value, children}: {value: string; children: ReactNode}) {
  return <span className="pill" data-tone={value}>{children}</span>;
}

export type GridItem =
  | {key: string; kind: 'directory'; entry: Directory}
  | {
    key: string; kind: 'file'; entry: FileEntry;
    parentId: number | null; parentBytes: string | null;
  };
export type Expansion = Map<number, Directory>;
type Line = {key: string; parentKey?: string; depth: number; expanded?: boolean} & (
  | {item: GridItem}
  | {label: string; action?: () => void}
);
type Request = {parent: number | null} & (
  | {kind: 'directory'; cursor: Cursor | null}
  | {kind: 'file'; offset: number}
);
const LIMIT = 100;
export const directoryKey = (id: number) => `directory-${id}`;
export function parentSize(item: GridItem, scope: string, used: string | null) {
  if (item.kind === 'file') return item.parentBytes;
  const path = item.entry.path.slice(scope.length).replace(/\\$/, '');
  return path.includes('\\') ? item.entry.parentBytes : used;
}

export function TreeGrid({snapshot, view, hierarchical, showFiles, canFetchFiles, expanded, toggle,
  selected, select, unit, basis, used, empty, focus, scope}: {
  snapshot?: Snapshot; view: View; hierarchical: boolean; showFiles: boolean;
  canFetchFiles: boolean; expanded: Expansion; toggle: (directory: Directory) => void;
  selected?: string; select: (item: GridItem) => void; unit: Unit; basis: PercentBasis;
  used: string | null; empty: string; focus?: Directory; scope: string;
}) {
  const root = view.parent;
  const generation = JSON.stringify([snapshot?.id, snapshot?.revision, view]);
  const [paging, setPaging] = useState<{generation: string; requests: Request[]}>();
  const extras = paging?.generation === generation ? paging.requests : [];
  const load = (request: Request) => setPaging((current) => ({
    generation,
    requests: [...(current?.generation === generation ? current.requests : []), request],
  }));
  const parents = [root, ...(hierarchical ? expanded.keys() : [])];
  const requests: Request[] = parents.flatMap((parent) => {
    const branch: Request[] = [];
    if (parent === root || (parent !== null && expanded.get(parent)?.hasChildren)) {
      branch.push({parent, kind: 'directory', cursor: null});
    }
    if (hierarchical && showFiles) branch.push({parent, kind: 'file', offset: 0});
    branch.push(...extras.filter((req) => req.parent === parent &&
      (req.kind === 'directory' || (hierarchical && showFiles))));
    return branch;
  });
  const fileSort = view.sort === 'largest' ? 'SIZE_DESC' : 'NAME_ASC';
  const results = useQueries({queries: requests.map((req) => ({
    queryKey: req.kind === 'directory' ?
      ['grid', snapshot?.id, snapshot?.revision, {...view, parent: req.parent},
        req.cursor?.offset] :
      ['grid-files', snapshot?.id, req.parent, view.sort, req.offset],
    enabled: Boolean(snapshot) && (req.kind === 'directory' || canFetchFiles),
    queryFn: async () => req.kind === 'directory' ?
      {kind: 'directory' as const, page: await api.page(
        snapshot!, {...view, parent: req.parent}, req.cursor, LIMIT,
      )} : {kind: 'file' as const, page: await api.files(
        snapshot!.id, req.parent, fileSort, req.offset, LIMIT,
      )},
    retry: (n: number, error: unknown) => n < 2 && typeof error === 'object' && error !== null &&
      'code' in error && (error.code === 'provider_busy' || error.code === 'database_busy'),
    retryDelay: (attempt: number) => (attempt + 1) * 250,
  }))});
  const pages = new Map<number | null, number[]>();
  requests.forEach(({parent}, index) => {
    const indices = pages.get(parent) ?? [];
    indices.push(index);
    pages.set(parent, indices);
  });
  const lines: Line[] = [];
  const append = (parent: number | null, depth: number, parentKey?: string, parentBytes = used) => {
    const indices = pages.get(parent) ?? [];
    const first = lines.length;
    for (const kind of ['directory', 'file'] as const) {
      const group = indices.filter((index) => requests[index].kind === kind);
      let loaded = 0;
      for (const [pageIndex, index] of group.entries()) {
        const result = results[index];
        const data = result.data;
        const key = `${parent}-${kind}-${pageIndex}`;
        if (!data) {
          if (result.isError) lines.push({
            key, depth, parentKey, label: `重试 · ${errorText(result.error)}`,
            action: () => void result.refetch(),
          });
          else if (result.isFetching) lines.push({
            key, depth, parentKey, label: kind === 'file' ? '正在读取文件…' : '正在读取目录…',
          });
          else if (kind === 'file' && snapshot) lines.push({
            key, depth, parentKey, label: 'Everything 就绪后可读取文件',
          });
          break;
        }
        if (data.kind === 'directory') {
          for (const entry of data.page.rows) {
            const id = directoryKey(entry.id);
            const open = hierarchical && expanded.has(entry.id);
            const canExpand = hierarchical && (entry.hasChildren || showFiles);
            lines.push({key: id, depth, parentKey, item: {key: id, kind: 'directory', entry},
              expanded: canExpand ? open : undefined});
            if (open && canExpand) append(entry.id, depth + 1, id, entry.bytes);
          }
          const cursor = data.page.next;
          if (pageIndex === group.length - 1 && cursor) lines.push({
            key, depth, parentKey,
            label: parent === null || !hierarchical ? '加载更多目录…' : '加载更多子目录…',
            action: () => load({parent, kind: 'directory', cursor}),
          });
        } else {
          data.page.rows.forEach((entry, position) => {
            const fileKey = `${key}-${position}-${entry.path}`;
            lines.push({key: fileKey, depth, parentKey,
              item: {key: fileKey, kind: 'file', entry, parentId: parent, parentBytes}});
          });
          loaded += data.page.rows.length;
          const offset = data.page.nextOffset;
          if (pageIndex === group.length - 1 && offset !== null) lines.push({
            key, depth, parentKey,
            label: `加载更多文件（已载 ${count(loaded)} / 共 ${count(data.page.totalCount)}）…`,
            action: () => load({parent, kind: 'file', offset}),
          });
        }
      }
    }
    if (depth > 0 && lines.length === first) {
      lines.push({key: `empty-${parent}`, depth, parentKey, label: '此目录没有可显示的子项'});
    }
  };
  append(root, 0, undefined, focus ? focus.bytes : used);
  return <VirtualGrid key={JSON.stringify([snapshot?.id, view, hierarchical])} lines={lines}
    hierarchical={hierarchical} selected={selected} select={select} toggle={toggle} unit={unit}
    basis={basis} used={used} scope={scope} empty={empty} />;
}

function VirtualGrid({lines, hierarchical, selected, select, toggle, unit, basis, used, scope,
  empty}: {
  lines: Line[]; hierarchical: boolean; selected?: string; select: (item: GridItem) => void;
  toggle: (directory: Directory) => void; unit: Unit; basis: PercentBasis; used: string | null;
  scope: string; empty: string;
}) {
  const scroll = useRef<HTMLDivElement>(null);
  const [focused, setFocused] = useState<string>();
  const indices = useMemo(() => new Map(lines.map((line, index) => [line.key, index])), [lines]);
  const virtual = useVirtualizer({
    count: lines.length, getScrollElement: () => scroll.current,
    estimateSize: () => 44, overscan: 5,
  });
  const visible = virtual.getVirtualItems();
  const active = indices.get(focused ?? '') ?? indices.get(selected ?? '') ?? 0;
  const activeInView = visible.some(({index}) => index === active);
  const focus = (index: number) => {
    if (!lines[index]) return;
    setFocused(lines[index].key);
    virtual.scrollToIndex(index, {align: 'auto'});
  };
  const keydown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.altKey || event.ctrlKey || event.metaKey || !lines.length) return;
    const line = lines[active];
    const expandable = 'item' in line && line.item.kind === 'directory' ? line.item.entry : null;
    switch (event.key) {
      case 'ArrowDown': focus(Math.min(active + 1, lines.length - 1)); break;
      case 'ArrowUp': focus(Math.max(active - 1, 0)); break;
      case 'Home': focus(0); break;
      case 'End': focus(lines.length - 1); break;
      case 'ArrowRight':
        if (line.expanded === false && expandable) toggle(expandable);
        else if (line.expanded && lines[active + 1]?.parentKey === line.key) focus(active + 1);
        break;
      case 'ArrowLeft': {
        const parent = indices.get(line.parentKey ?? '');
        if (line.expanded && expandable) toggle(expandable);
        else if (parent !== undefined) focus(parent);
        else if (!hierarchical) return;
        break;
      }
      case 'Enter': case ' ':
        if ('item' in line) select(line.item);
        else line.action?.();
        break;
      default: return;
    }
    event.preventDefault();
  };
  return <div className="treegrid" role={hierarchical ? 'treegrid' : 'grid'}
    aria-label={hierarchical ? '目录与文件树' : '目录结果'} aria-rowcount={lines.length + 1}
    aria-colcount={4} aria-activedescendant={activeInView ? `grid-line-${active}` : undefined}
    tabIndex={0} onKeyDown={keydown}>
    <div role="row" aria-rowindex={1} className="grid-head grid-columns">
      <span role="columnheader">名称</span><span role="columnheader">占用与占比</span>
      <span role="columnheader">所属软件 / 作用</span><span role="columnheader">可删除性</span>
    </div>
    <div ref={scroll} className="grid-scroll" role="rowgroup">
      {lines.length ? <div className="virtual-space" role="presentation"
        style={{height: virtual.getTotalSize()}}>
        {visible.map(({index, start, size}) => {
          const line = lines[index];
          const activate = (fn: () => void) => {
            setFocused(line.key);
            scroll.current?.parentElement?.focus({preventScroll: true});
            fn();
          };
          return <div key={line.key} id={`grid-line-${index}`} role="row" aria-rowindex={index + 2}
            aria-level={hierarchical ? line.depth + 1 : undefined} aria-expanded={line.expanded}
            aria-selected={'item' in line ? selected === line.key : undefined}
            data-active={active === index} data-virtual-row
            data-kind={'item' in line ? line.item.kind : 'status'} data-depth={line.depth}
            className="grid-line grid-columns"
            style={{height: size, transform: `translateY(${start}px)`}}>
            {'item' in line ? <GridCells line={line} hierarchical={hierarchical} unit={unit}
              basis={basis} used={used} scope={scope}
              select={() => activate(() => select(line.item))}
              toggle={() => activate(() => {
                if (line.item.kind === 'directory') toggle(line.item.entry);
              })} /> : <div role="gridcell" aria-colspan={4} className="grid-marker">
              <Guides depth={line.depth} />{line.action ?
                <button tabIndex={-1} onClick={() => activate(line.action!)}>{line.label}</button> :
                <span role="status">{line.label}</span>}
            </div>}
          </div>;
        })}
      </div> : <div className="grid-empty" role="status"><Icon name="folder" />
        <span>{empty}</span></div>}
    </div>
  </div>;
}

function Guides({depth}: {depth: number}) {
  const width = Math.min(depth, 16) * 16;
  return width > 0 ? <span className="indent-guides" style={{width}} aria-hidden="true" /> : null;
}

function GridCells({line, hierarchical, unit, basis, used, scope, select, toggle}: {
  line: Line & {item: GridItem}; hierarchical: boolean; unit: Unit; basis: PercentBasis;
  used: string | null; scope: string; select: () => void; toggle: () => void;
}) {
  const {item} = line;
  const {entry} = item;
  const attribution = entry.attribution;
  const total = basis === 'parent' ? parentSize(item, scope, used) : used;
  const percentage = formatPercent(entry.bytes, total);
  const system = attribution.systemScope === 'system_core' ||
    attribution.systemScope === 'system_component';
  const highlight = ['junk', 'suspected_junk', 'rebuildable_cache', 'log_temp']
    .includes(attribution.junkClass);
  const hasContext = attribution.purpose !== 'unknown' || attribution.systemScope !== 'unknown' ||
    attribution.candidates.length > 0;
  const exact = entry.bytes === null ? zh.size[entry.sizeState] :
    `${formatBytes(entry.bytes, 'B')} · ${zh.size[entry.sizeState]}`;
  return <>
    <div role="gridcell" className="grid-name" onClick={select}>
      <Guides depth={line.depth} />
      {hierarchical && (line.expanded !== undefined ? <button className="disclosure" tabIndex={-1}
        aria-label={`${line.expanded ? '收起' : '展开'} ${entry.name}`} aria-expanded={line.expanded}
        onClick={(event) => {event.stopPropagation(); toggle();}}><Icon name="chevron" /></button> :
        <span className="disclosure-gap" />)}
      <Icon name={item.kind === 'directory' ? 'folder' : 'file'} />
      <button className="row-name" tabIndex={-1} title={entry.path}>
        <strong>{entry.name}</strong>
        {!hierarchical && <small>{entry.path.slice(scope.length)}</small>}
      </button>
      {system ? <Pill value={attribution.systemScope}>系统</Pill> :
        highlight && <Pill value={attribution.junkClass}>
          {zh.junkClass[attribution.junkClass]}</Pill>}
    </div>
    <div role="gridcell" className="grid-size" title={exact} onClick={select}>
      <div><strong>{formatBytes(entry.bytes, unit)}</strong><span>{percentage}</span></div>
      {percentage !== '--' && <span className="meter" aria-hidden="true">
        <span style={{width: `${percentWidth(entry.bytes, total)}%`}} />
      </span>}
    </div>
    <div role="gridcell" className="grid-owner" onClick={select}>
      <strong title={attribution.candidates.map(({name}) => name).join('、')}>
        {attribution.candidates[0]?.name ?? zh.purpose[attribution.purpose]}
      </strong>{hasContext && <small title={attribution.summary}>{attribution.summary}</small>}
    </div>
    <div role="gridcell" className="grid-advice" onClick={select}>
      <Pill value={attribution.deletability}>{zh.deletability[attribution.deletability]}</Pill>
    </div>
  </>;
}

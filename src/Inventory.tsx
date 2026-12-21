import {useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode} from 'react';
import {useQueries, useQueryClient} from '@tanstack/react-query';
import {useVirtualizer} from '@tanstack/react-virtual';
import {Dropdown, type MenuProps} from 'antd';
import {api, type Cursor, type Directory, type FileEntry, type FileSort, type Snapshot, type Sort, type View} from './ipc';
import {
  count, date, decodeAttributeFlags, errorText, formatBytes, formatPercent, ownerLevel, percentHint, percentWidth, shortDate, zh,
  type PercentBasis, type Unit,
} from './zh';

const paths = {
  folder: 'M3.5 6.5h6l2 2h9v10h-17z M3.5 10.5h17',
  folderOpen: 'M3.5 18.5v-12h6l2 2h7v3 M3.5 18.5l3-7h15l-3 7z',
  file: 'M6 3.5h7.5l4.5 4.5v12.5H6z M13.5 3.5V8H18 M9 12h6m-6 4h4',
  chevron: 'm9 6 6 6-6 6',
  drive: 'M4 14l2-7.5h12L20 14v4.5H4z M4 14h16m-4 2.25h1.5',
  tree: 'M5 5v14h12 M5 12h12 M16 3h4v4h-4z M16 10h4v4h-4z M16 17h4v4h-4z',
  layers: 'm12 4 8 4-8 4-8-4z M4 12l8 4 8-4 M4 16l8 4 8-4',
  growth: 'M4.5 5v14.5H20 M8 15l3.5-4 3 2L20 7m-4.5 0H20v4.5',
  apps: 'M4 4h6v6H4z M14 4h6v6h-6z M4 14h6v6H4z M14 14h6v6h-6z',
  info: 'M12 7v1m0 3v6 M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0',
  search: 'M17 17l4 4 M19 11a8 8 0 1 1-16 0 8 8 0 0 1 16 0',
  panel: 'M3.5 5.5h17v13h-17z M14.5 5.5v13M17 9h1m-1 3h1',
  collapse: 'M4 7h16 M7 11h10 M10 15h4 M12 18v2',
  moon: 'M20 15a9 9 0 0 1-11-11 9 9 0 1 0 11 11z',
  sun: 'M12 2v2m0 16v2M2 12h2m16 0h2M5 5l2 2m10 10 2 2M5 19l2-2M17 7l2-2' +
    'm-3 5a4 4 0 1 1-8 0 4 4 0 0 1 8 0',
  export: 'M12 3v12m-4-8 4-4 4 4 M5 13v7h14v-7',
  close: 'm6 6 12 12M18 6 6 18',
  enter: 'M4 12h15m-5-5 5 5-5 5',
  back: 'M20 12H5m5-5-5 5 5 5',
  rules: 'M5.5 4h13v16h-13z M9 8h6m-6 4h6m-6 4h4',
  sort: 'M6 8h12l-6 8z',
  settings: 'M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z',
};
export function Icon({name}: {name: keyof typeof paths}) {
  return <svg className="icon" width="16" height="16" viewBox="0 0 24 24" fill="none"
    stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round"
    aria-hidden="true"><path d={paths[name]} /></svg>;
}

export function Pill({value, children}: {value: string; children: ReactNode}) {
  return <span className="pill" data-tone={value}>{children}</span>;
}

export function UsageMeter({part, total, label}: {part: string | null; total: string | null; label: string}) {
  const hint = percentHint(part, total, label);
  if (hint) return <span className="meter usage-meter" title={hint} aria-hidden="true" />;
  const value = percentWidth(part, total);
  return <span className="meter usage-meter" role="progressbar" aria-label={label}
    aria-valuemin={0} aria-valuemax={100} aria-valuenow={value}
    aria-valuetext={formatPercent(part, total)}
    data-band={value >= 70 ? 'high' : value >= 35 ? 'mid' : 'low'}>
    <span style={{width: `${value}%`, minWidth: part !== null && BigInt(part) > 0n ? 3 : 0}} />
  </span>;
}

export type GridItem =
  | {key: string; kind: 'directory'; entry: Directory}
  | {
    key: string; kind: 'file'; entry: FileEntry;
    parentId: number | null; parentBytes: string | null; sort: FileSort; offset: number;
  };
export type Expansion = Map<number, Directory>;
type Line = {key: string; parentKey?: string; depth: number; expanded?: boolean} & (
  | {item: GridItem}
  | {label: string; action?: () => void}
);
type TreePosition = {root: number | null; key: string; inset: number};
type Request = {parent: number | null} & (
  | {kind: 'directory'; cursor: Cursor | null}
  | {kind: 'file'; offset: number}
);
const LIMIT = 100;
export function WidthHandle({panel = false}: {panel?: boolean}) {
  const ref = useRef<HTMLSpanElement>(null);
  const drag = useRef<number | null>(null);
  const variable = panel ? '--panel-choice' : '--name-choice';
  const label = panel ? '详情面板宽度' : '名称列宽度';
  const host = () => ref.current?.closest<HTMLElement>(panel ? '.workspace' : '.treegrid');
  const width = () => ref.current?.parentElement?.getBoundingClientRect().width ?? 0;
  const direction = panel ? -1 : 1;
  const resize = (value?: number) => {
    const el = host();
    if (!el) return;
    const limit = panel ? Math.min(520, el.clientWidth - 340) : el.clientWidth - 480;
    const size = Math.round(Math.max(panel ? 268 : 164, Math.min(value ?? 0, limit)));
    if (value === undefined) el.style.removeProperty(variable);
    else el.style.setProperty(variable, size + 'px');
  };
  const save = () => {
    const value = host()?.style.getPropertyValue(variable);
    try {
      if (value) localStorage.setItem(variable, value);
      else localStorage.removeItem(variable);
    } catch {
      // 忽略受限或满额的本地存储错误。
    }
  };
  useLayoutEffect(() => {
    let value: string | null = null;
    try {value = localStorage.getItem(variable);} catch {value = null;}
    if (value && /^\d+px$/.test(value)) host()?.style.setProperty(variable, value);
    const handle = ref.current;
    const container = host();
    if (!handle?.parentElement || !container) return;
    const observer = new ResizeObserver(() => {
      const min = panel ? 268 : 164;
      const max = panel ? Math.min(520, container.clientWidth - 340) : container.clientWidth - 480;
      handle.setAttribute('aria-valuemin', String(min));
      handle.setAttribute('aria-valuemax', String(Math.max(min, max)));
      handle.setAttribute('aria-valuenow', String(Math.max(min, Math.min(max, Math.round(width())))));
    });
    observer.observe(handle.parentElement);
    observer.observe(container);
    return () => observer.disconnect();
  }, [variable, panel]);
  return <span ref={ref} role="separator" aria-orientation="vertical" tabIndex={0}
    className="width-handle" aria-label={label} title={label + ' · 拖动调整，双击恢复默认'}
    onPointerDown={(event) => {
      if (event.button !== 0) return;
      drag.current = width() - direction * event.clientX;
      event.currentTarget.setPointerCapture(event.pointerId);
    }}
    onPointerMove={(event) => {
      if (drag.current !== null) resize(drag.current + direction * event.clientX);
    }}
    onLostPointerCapture={() => {drag.current = null; save();}}
    onDoubleClick={() => {resize(); save();}}
    onKeyDown={(event) => {
      if (event.key === 'Home') resize();
      else if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
        resize(width() + (event.key === 'ArrowRight' ? 12 : -12) * direction);
      } else return;
      event.preventDefault();
      save();
    }} />;
}
export const directoryKey = (id: number) => `directory-${id}`;
export function parentSize(item: GridItem, scope: string, used: string | null) {
  if (item.kind === 'file') return item.parentBytes;
  const path = item.entry.path.slice(scope.length).replace(/\\$/, '');
  return item.entry.parentBytes ?? (path.includes('\\') ? null : used);
}

const fileSorts: Record<Sort, FileSort> = {
  largest: 'SIZE_DESC', smallest: 'SIZE_ASC', name: 'NAME_ASC', name_desc: 'NAME_DESC', deletability: 'SIZE_DESC',
  newest: 'DATE_MODIFIED_DESC', oldest: 'DATE_MODIFIED_ASC',
};

type Navigation = {
  menuFor: (item: GridItem) => MenuProps['items'];
  reveal?: Directory;
  finishReveal: () => void;
};

export function TreeGrid({menuFor, reveal, finishReveal, snapshot, rowHeight, view, hierarchical, showFiles, canFetchFiles, expanded, toggle,
  selected, select, clearSelection, unit, basis, used, empty, focus, scope, sortBy, enter, back}: Navigation & {
  snapshot?: Snapshot; rowHeight: number; view: View; hierarchical: boolean; showFiles: boolean;
  canFetchFiles: boolean; expanded: Expansion; toggle: (directory: Directory) => void;
  selected?: GridItem; select: (item: GridItem) => void; clearSelection: () => void; unit: Unit; basis: PercentBasis;
  used: string | null; empty: string; focus?: Directory; scope: string;
  sortBy: (sort: Sort) => void; enter: (entry: Directory) => void; back?: () => void;
}) {
  const root = view.parent;
  const height = hierarchical ? rowHeight : 48;
  const position = useRef<TreePosition | null>(null);
  const generation = JSON.stringify([snapshot?.id, view]);
  // 搜索结果的分页不能覆盖目录树已加载的页，否则清空搜索后无法回到原行。
  type Paging = {generation: string; requests: Request[]};
  const [treePages, setTreePages] = useState<Paging>();
  const [resultPages, setResultPages] = useState<Paging>();
  const paging = hierarchical ? treePages : resultPages;
  const setPaging = hierarchical ? setTreePages : setResultPages;
  const extras = paging?.generation === generation ? paging.requests : [];
  // 目录页还有字节上限。刷新时只保留翻页次数，逐页使用新版返回的游标。
  const stalePage = (req: Request) => req.kind === 'directory' && req.cursor?.revision !== snapshot?.revision;
  const staleParents = new Map<number | null, Request>();
  for (const req of extras) {
    if (stalePage(req) && !staleParents.has(req.parent)) staleParents.set(req.parent, req);
  }
  const pageOffset = (req: Request) => req.kind === 'file' ? req.offset : req.cursor?.offset;
  const load = useCallback((request: Request) => setPaging((current) => {
    const pages = current?.generation === generation ? current.requests : [];
    if (pages.some((page) => page.parent === request.parent && page.kind === request.kind &&
      pageOffset(page) === pageOffset(request))) return current;
    return {generation, requests: [...pages, request]};
  }), [generation, setPaging]);
  const parents = [root, ...(hierarchical ? [...expanded.values()].filter((entry) => entry.hasChildren || showFiles).map((entry) => entry.id) : [])];
  const requests: Request[] = parents.flatMap((parent) => {
    const branch: Request[] = [];
    if (parent === root || (parent !== null && expanded.get(parent)?.hasChildren)) {
      branch.push({parent, kind: 'directory', cursor: null});
    }
    if (hierarchical && showFiles) branch.push({parent, kind: 'file', offset: 0});
    branch.push(...extras.filter((req) => req.parent === parent && !stalePage(req) &&
      (req.kind === 'directory' || (hierarchical && showFiles))));
    return branch;
  });
  const fileSort = fileSorts[view.sort];
  const results = useQueries({queries: requests.map((req) => ({
    queryKey: req.kind === 'directory' ?
      ['grid', snapshot?.id, snapshot?.revision, {...view, parent: req.parent},
        req.cursor?.offset] :
      ['grid-files', snapshot?.id, snapshot?.revision, req.parent, fileSort, req.offset],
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
  const client = useQueryClient();
  const expired = results.some((r) => r.error && 'code' in r.error && r.error.code === 'snapshot_stale');
  useEffect(() => {
    // 采集批次会改变游标版本，只有实际撞上过期页时才请求最新快照，避免按批重载树。
    if (expired) void client.invalidateQueries({queryKey: ['snapshots', scope]});
  }, [client, expired, scope, snapshot?.revision]);
  const pages = new Map<number | null, number[]>();
  requests.forEach(({parent}, index) => {
    const indices = pages.get(parent) ?? [];
    indices.push(index);
    pages.set(parent, indices);
  });
  // 一个分支出错时，其他分支仍可依次恢复。
  let replay: Request | undefined;
  let nextCursor: Cursor | null = null;
  for (const [parent, request] of staleParents) {
    const index = pages.get(parent)?.filter((i) => requests[i].kind === 'directory').at(-1);
    const data = index === undefined ? undefined : results[index].data;
    if (data?.kind === 'directory') {
      replay = request;
      nextCursor = data.page.next;
      break;
    }
  }
  useEffect(() => {
    if (!replay) return;
    const cursor = nextCursor;
    setPaging((current) => {
      if (!current || current.generation !== generation || !current.requests.includes(replay)) return current;
      const requests = cursor ?
        current.requests.map((req) => req === replay ? {...req, kind: 'directory' as const, cursor} : req) :
        current.requests.filter((req) => req.parent !== replay.parent || !stalePage(req));
      return {generation, requests};
    });
  }, [replay, nextCursor, generation, setPaging]);
  const resultsRef = useRef(results);
  resultsRef.current = results;
  const requestsRef = useRef(requests);
  requestsRef.current = requests;
  const pagesRef = useRef(pages);
  pagesRef.current = pages;
  const staleParentsRef = useRef(staleParents);
  staleParentsRef.current = staleParents;
  const resultsKey = results.map((r) => `${r.status}:${r.fetchStatus}:${r.dataUpdatedAt}`).join('|');
  const requestsKey = requests.map((r) => `${r.parent}:${r.kind}:${pageOffset(r) ?? 'null'}`).join('|');
  const {lines, nextTargetPage} = useMemo(() => {
    const currentResults = resultsRef.current;
    const currentRequests = requestsRef.current;
    const currentPages = pagesRef.current;
    const currentStaleParents = staleParentsRef.current;
    const lines: Line[] = [];
    const filesSeen = new Set<string>();
    let nextTargetPage: Request | undefined;
    const append = (parent: number | null, depth: number, parentKey?: string, parentBytes = used) => {
      const indices = currentPages.get(parent) ?? [];
      const first = lines.length;
      for (const kind of ['directory', 'file'] as const) {
        const group = indices.filter((index) => currentRequests[index].kind === kind);
        let loaded = 0;
        for (const [pageIndex, index] of group.entries()) {
          const result = currentResults[index];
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
              if (open && canExpand) append(entry.id, depth + 1, id, entry.sizeState === 'partial' ? null : entry.bytes);
            }
            const cursor = data.page.next;
            if (currentStaleParents.has(parent)) continue;
            if (pageIndex === group.length - 1 && cursor && reveal &&
              (!hierarchical || reveal.parentId === parent)) {
              nextTargetPage = {parent, kind: 'directory', cursor};
            }
            if (pageIndex === group.length - 1 && cursor) lines.push({
              key, depth, parentKey,
              label: parent === null || !hierarchical ? '加载更多目录…' : '加载更多子目录…',
              action: () => load({parent, kind: 'directory', cursor}),
            });
          } else {
            data.page.rows.forEach((entry, rowIndex) => {
              const fileKey = `file-${parent}-${entry.path}`;
              if (filesSeen.has(fileKey)) return;
              filesSeen.add(fileKey);
              lines.push({key: fileKey, depth, parentKey,
                item: {key: fileKey, kind: 'file', entry, parentId: parent, parentBytes,
                  sort: fileSort, offset: loaded + rowIndex}});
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
    append(root, 0, undefined, focus?.sizeState === 'partial' ? null : focus ? focus.bytes : used);
    return {lines, nextTargetPage};
  }, [root, hierarchical, expanded, showFiles, snapshot, fileSort, used, focus, reveal, load, resultsKey, requestsKey]);
  const loading = Boolean(snapshot && results[0]?.isPending && results[0].isFetching &&
    !lines.some((line) => 'item' in line) && !results.some((result) => result.isError));
  // 焦点目录的子项才在表内。等新页返回后再判定，避免刷新时误清空正在看的详情。
  const selectedRoot = hierarchical && selected?.kind === 'directory' && selected.entry.id === root;
  const settled = Boolean(snapshot) && !replay && !results.some((result) => result.isFetching || result.isError) &&
    (selected?.kind !== 'file' || canFetchFiles);
  const selectedLine = selected && lines.find((line) => line.key === selected.key);
  const refreshed = selectedLine && 'item' in selectedLine ? selectedLine.item : undefined;
  useEffect(() => {
    // 定位目标可能在后续分页中，不能在第一页返回时清除选择。
    if (reveal && selected?.key !== directoryKey(reveal.id)) {
      finishReveal();
      return;
    }
    if (selected && !selectedRoot && settled && !refreshed) {
      if (reveal && nextTargetPage) {
        load(nextTargetPage);
        return;
      }
      clearSelection();
      return;
    }
    if (refreshed && (refreshed.entry !== selected?.entry ||
      (refreshed.kind === 'file' && selected.kind === 'file' && (refreshed.parentBytes !== selected.parentBytes ||
        refreshed.offset !== selected.offset || refreshed.sort !== selected.sort)))) {
      select(refreshed);
    }
  }, [refreshed, selected, select, selectedRoot, settled, clearSelection, reveal, nextTargetPage, finishReveal, load]);
  return <VirtualGrid menuFor={menuFor} reveal={reveal} finishReveal={finishReveal} key={JSON.stringify([snapshot?.id, snapshot?.revision, view, hierarchical, height])} rowHeight={height} lines={lines}
    position={hierarchical ? position : undefined} root={root} pending={Boolean(replay) || results.some((result) => result.isFetching)}
    hierarchical={hierarchical} selected={selected?.key} select={select} toggle={toggle} unit={unit}
    basis={basis} used={used} scope={scope} empty={empty} loading={loading} sort={view.sort}
    sortBy={sortBy} enter={enter} back={back} />;
}

function VirtualGrid({menuFor, reveal: target, finishReveal, lines, rowHeight, position, root, pending, hierarchical, selected, select, toggle, unit, basis, used, scope,
  empty, loading, sort, sortBy, enter, back}: Navigation & {
  rowHeight: number; position?: {current: TreePosition | null}; root: number | null; pending: boolean;
  lines: Line[]; hierarchical: boolean; selected?: string; select: (item: GridItem) => void;
  toggle: (directory: Directory) => void; unit: Unit; basis: PercentBasis; used: string | null;
  scope: string; empty: string; loading: boolean; sort: Sort; sortBy: (sort: Sort) => void;
  enter: (entry: Directory) => void; back?: () => void;
}) {
  const scroll = useRef<HTMLDivElement>(null);
  const grid = useRef<HTMLDivElement>(null);
  const [focused, setFocused] = useState<string>();
  const indices = useMemo(() => new Map(lines.map((line, index) => [line.key, index])), [lines]);
  const virtual = useVirtualizer({
    count: loading ? 0 : lines.length, getScrollElement: () => scroll.current,
    estimateSize: () => rowHeight, overscan: 5, getItemKey: (index) => lines[index].key,
  });
  const visible = virtual.getVirtualItems();
  const restore = useRef(true);
  // 标注保存会重放分页，等到原选中行重新进入行集后再恢复一次。
  const restoreSelection = useRef(selected);
  const reveal = useRef<string | null>(null);
  useLayoutEffect(() => {
    const container = scroll.current;
    if (!container || loading) return;
    // 按行标识恢复位置，排序后原来的像素偏移可能已经指向另一个目录。
    if (restore.current) {
      const selectedIndex = restoreSelection.current ? indices.get(restoreSelection.current) : undefined;
      if (restoreSelection.current && selectedIndex === undefined && pending) return;
      const saved = position?.current;
      if (saved && saved.root === root) {
        const index = indices.get(saved.key);
        if (index === undefined && pending) return;
        if (index !== undefined) container.scrollTop = index * rowHeight + Math.min(saved.inset, rowHeight - 1);
      }
      if (selectedIndex !== undefined) {
        const top = selectedIndex * rowHeight;
        if (top < container.scrollTop || top + rowHeight > container.scrollTop + container.clientHeight) {
          container.scrollTop = Math.max(0, top - (container.clientHeight - rowHeight) / 2);
        }
      }
      restore.current = false;
    }
    if (reveal.current) {
      const index = indices.get(reveal.current);
      reveal.current = null;
      if (index !== undefined && lines[index + 1]?.parentKey === lines[index].key) {
        // 只在底部被截断时滚动，保留父目录和第一个子项。
        const bottom = (index + 2) * rowHeight;
        if (bottom > container.scrollTop + container.clientHeight) {
          container.scrollTop = Math.min(index * rowHeight, bottom - container.clientHeight);
        }
      }
    }
    return () => {
      const top = container.scrollTop;
      const first = lines[Math.floor(top / rowHeight)];
      if (position && first && 'item' in first) position.current = {root, key: first.key, inset: top % rowHeight};
    };
  }, [position, root, loading, pending, indices, lines, rowHeight]);
  useLayoutEffect(() => {
    if (!target || loading) return;
    const key = directoryKey(target.id);
    const index = indices.get(key);
    if (index === undefined) return;
    restore.current = false;
    setFocused(key);
    virtual.scrollToIndex(index, {align: 'center'});
    finishReveal();
  }, [target, indices, loading, virtual, finishReveal]);
  const expandOrClose = (line: Line, directory: Directory) => {
    if (!line.expanded) reveal.current = line.key;
    toggle(directory);
  };
  const active = indices.get(focused ?? '') ?? indices.get(selected ?? '') ?? 0;
  const activeInView = visible.some(({index}) => index === active);
  const focus = (index: number) => {
    const line = lines[index];
    if (!line) return;
    setFocused(line.key);
    if ('item' in line) select(line.item);
    virtual.scrollToIndex(index, {align: 'auto'});
  };
  function ancestors(line?: Line) {
    const chain: {key: string; entry: Directory}[] = [];
    while (line?.parentKey) {
      line = lines[indices.get(line.parentKey) ?? -1];
      if (line && 'item' in line && line.item.kind === 'directory' && line.expanded) {
        chain.push({key: line.key, entry: line.item.entry});
      }
    }
    return chain.reverse();
  }
  // The virtualizer also renders rows above the viewport for overscan.
  const first = visible.find(({end}) => end > (virtual.scrollOffset ?? 0));
  const sticky = first ? ancestors(lines[first.index]) : [];
  const selectedIndex = indices.get(selected ?? '') ?? active;
  const selectedAncestors = new Set(ancestors(lines[selectedIndex]).map((line) => line.key));
  if (lines[selectedIndex]?.expanded) selectedAncestors.add(lines[selectedIndex].key);
  const locate = (entry: Directory, collapse = false) => {
    const key = directoryKey(entry.id);
    const index = indices.get(key);
    if (index === undefined) return;
    restore.current = false;
    setFocused(key);
    grid.current?.focus({preventScroll: true});
    virtual.scrollToIndex(index, {align: 'start'});
    select({key, kind: 'directory', entry});
    if (collapse) toggle(entry);
  };
  const keydown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.altKey || event.ctrlKey || event.metaKey || event.target !== grid.current) return;
    const line = loading ? undefined : lines[active];
    if (!line) {
      if (event.key === 'Backspace' && back) {event.preventDefault(); back();}
      return;
    }
    const directory = 'item' in line && line.item.kind === 'directory' ? line.item.entry : null;
    const parent = indices.get(line.parentKey ?? '');
    switch (event.key) {
      case 'ArrowDown': focus(Math.min(active + 1, lines.length - 1)); break;
      case 'ArrowUp': focus(Math.max(active - 1, 0)); break;
      case 'PageDown': case 'PageUp': {
        const page = Math.max(1, Math.floor((scroll.current?.clientHeight ?? 0) / rowHeight) - 1);
        focus(event.key === 'PageDown' ? Math.min(active + page, lines.length - 1) : Math.max(active - page, 0));
        break;
      }
      case 'Home': focus(0); break;
      case 'End': focus(lines.length - 1); break;
      case 'ArrowRight':
        if (line.expanded === false && directory) expandOrClose(line, directory);
        else if (line.expanded && lines[active + 1]?.parentKey === line.key) focus(active + 1);
        break;
      case 'ArrowLeft':
        if (line.expanded && directory) toggle(directory);
        else if (parent !== undefined) focus(parent);
        else if (back) back();
        else if (!hierarchical) return;
        break;
      case 'Backspace': {
        const ancestor = ancestors(line).at(-1);
        if (ancestor) locate(ancestor.entry, true);
        else if (back) back();
        else if (line.expanded && directory) toggle(directory);
        else return;
        break;
      }
      case 'Enter': case ' ':
        if (directory && (event.shiftKey || (hierarchical && event.key === 'Enter'))) enter(directory);
        else if ('item' in line) select(line.item);
        else line.action?.();
        break;
      default: return;
    }
    event.preventDefault();
  };
  return <div ref={grid} className="treegrid" data-height={rowHeight} role={hierarchical ? 'treegrid' : 'grid'}
    aria-label={hierarchical ? '目录与文件树' : '目录结果'} aria-rowcount={loading ? 1 : lines.length + 1}
    aria-colcount={5} aria-activedescendant={!loading && activeInView ? `grid-line-${active}` : undefined}
    tabIndex={0} onKeyDown={keydown}>
    <div role="row" aria-rowindex={1} className="grid-head grid-columns">
      <SortHeader resizable title="名称" direction={sort === 'name' ? 'ascending' : sort === 'name_desc' ? 'descending' : undefined}
        action={() => sortBy(sort === 'name' ? 'name_desc' : 'name')} />
      <SortHeader title="占用与占比" direction={sort === 'smallest' ? 'ascending' : sort === 'largest' ? 'descending' : undefined}
        action={() => sortBy(sort === 'largest' ? 'smallest' : 'largest')} />
      <span role="columnheader">所属软件 / 作用</span>
      <SortHeader title="修改日期" direction={sort === 'oldest' ? 'ascending' : sort === 'newest' ? 'descending' : undefined}
        action={() => sortBy(sort === 'newest' ? 'oldest' : 'newest')} />
      <SortHeader title="可删除性" direction={sort === 'deletability' ? 'other' : undefined}
        action={() => sortBy('deletability')} />
    </div>
    {sticky.length > 0 && <div className="sticky-ancestors" role="group" aria-label="吸顶祖先目录">
      {sticky.slice(-3).map(({key, entry}, index) => <div key={key} className="sticky-directory"
        style={{paddingInlineStart: `calc(var(--grid-padding) + ${index * 13}px)`}}>
        {index === 0 && sticky.length > 3 &&
          <span className="sticky-overflow" title={`还有 ${sticky.length - 3} 层上级目录`}>…</span>}
        <Icon name="folderOpen" />
        <button className="sticky-name" title={entry.path} onClick={() => locate(entry)}>{entry.name}</button>
        <span className="numbers">{formatBytes(entry.bytes, unit)}</span>
        <button className="sticky-close" aria-label={`收起 ${entry.name}`}
          onClick={() => locate(entry, true)}>收起</button>
      </div>)}
    </div>}
    <div ref={scroll} className="grid-scroll" role="rowgroup" aria-busy={loading}>
      {loading ? <GridLoading /> : lines.length ?
        <div className="virtual-space" role="presentation" style={{height: virtual.getTotalSize()}}>
          {visible.map(({index, start, size}) => {
            const line = lines[index];
            const item = 'item' in line ? line.item : undefined;
            const activate = (fn: () => void) => {
              setFocused(line.key);
              grid.current?.focus({preventScroll: true});
              fn();
            };
            const guides = <Guides chain={ancestors(line)} highlighted={selectedAncestors} />;
            const row = <div key={line.key} id={`grid-line-${index}`} role="row" aria-rowindex={index + 2}
              aria-level={hierarchical ? line.depth + 1 : undefined} aria-expanded={line.expanded}
              aria-selected={item ? selected === line.key : undefined} data-active={active === index}
              data-virtual-row data-kind={item?.kind ?? 'status'} data-depth={line.depth}
              className="grid-line grid-columns" style={{height: size, transform: `translateY(${start}px)`}}
              onDoubleClick={(event) => {
                if (hierarchical && item?.kind === 'directory' &&
                  !(event.target instanceof Element && event.target.closest('[data-tree-action]'))) {
                  activate(() => enter(item.entry));
                }
              }}>
              {item ? <GridCells line={{...line, item}} hierarchical={hierarchical} unit={unit}
                basis={basis} used={used} scope={scope} guides={guides}
                select={() => activate(() => select(item))}
                enter={() => {if (item.kind === 'directory') enter(item.entry);}}
                toggle={() => activate(() => {if (item.kind === 'directory') {select(item); expandOrClose(line, item.entry);}})} /> :
                !('item' in line) && <div role="gridcell" aria-colspan={5} className="grid-marker">
                  {guides}{line.action ?
                    <button tabIndex={-1} onClick={() => activate(line.action!)}>{line.label}</button> :
                    <span role="status">{line.label}</span>}
                </div>}
            </div>;
            return item ? <Dropdown key={line.key} trigger={['contextMenu']}
              menu={{items: menuFor(item)}}>{row}</Dropdown> : row;
          })}
        </div> : <div className="grid-empty" role="status">
          <div className="grid-empty-card">
            <span className="item-symbol"><Icon name="folder" /></span>
            <strong>没有可显示的项目</strong><p>{empty}</p>
          </div>
        </div>}
    </div>
  </div>;
}

function GridLoading() {
  return <div className="grid-loading">
    <p role="status">正在读取目录…</p>
    <div className="grid-skeleton" aria-hidden="true">
      {[0, 1, 2, 3].map((row) => <div className="grid-skeleton-row grid-columns" key={row}>
        <span /><span /><span /><span /><span />
      </div>)}
    </div>
  </div>;
}

function SortHeader({title, direction, action, resizable}: {
  resizable?: boolean;
  title: string; direction?: 'ascending' | 'descending' | 'other'; action: () => void;
}) {
  return <span role="columnheader" aria-sort={direction}>
    <button className="sort-heading" type="button" onClick={action}>
      {title}{direction && <Icon name={direction === 'other' ? 'sort' : 'chevron'} />}
    </button>
    {resizable && <WidthHandle />}
  </span>;
}

function Guides({chain, highlighted}: {chain: {key: string}[]; highlighted: Set<string>}) {
  return chain.length ? <span className="indent-guides" aria-hidden="true">
    {chain.map(({key}) => <span key={key} className="indent-slot" data-highlight={highlighted.has(key)} />)}
  </span> : null;
}

function GridCells({line, hierarchical, unit, basis, used, scope, select, toggle, guides, enter}: {
  line: Line & {item: GridItem}; hierarchical: boolean; unit: Unit; basis: PercentBasis;
  used: string | null; scope: string; select: () => void; toggle: () => void;
  guides: ReactNode; enter: () => void;
}) {
  const {item} = line;
  const {entry} = item;
  const attribution = entry.attribution;
  const partial = entry.sizeState === 'partial';
  const total = partial ? null : basis === 'parent' ? parentSize(item, scope, used) : used;
  const percentage = formatPercent(entry.bytes, total);
  const basisLabel = basis === 'parent' ? '父目录' : '磁盘已用';
  const owner = attribution.candidates[0];
  const ownerNames = attribution.candidates.map(({name}) => name).join('、');
  const system = attribution.systemScope === 'system_core' || attribution.systemScope === 'system_component';
  const highlight = ['junk', 'suspected_junk', 'rebuildable_cache', 'log_temp'].includes(attribution.junkClass);
  const hasContext = attribution.purpose !== 'unknown' || attribution.systemScope !== 'unknown' || Boolean(owner);
  const missingParent = item.kind === 'directory' && item.entry.parentId === null &&
    entry.path.slice(scope.length).includes('\\');
  const subtitle = !hierarchical ? entry.path.slice(scope.length) :
    owner && attribution.purpose !== 'unknown' ? zh.purpose[attribution.purpose] : undefined;
  const exact = entry.bytes === null ? zh.size[entry.sizeState] :
    `${formatBytes(entry.bytes, 'B')} · ${zh.size[entry.sizeState]}`;
  const attrBadges = decodeAttributeFlags(entry.attributes).badges;
  return <>
    <div role="gridcell" className="grid-name" onClick={select}>
      {guides}
      {hierarchical && line.expanded !== undefined ? <button type="button" className="disclosure" tabIndex={-1}
        data-tree-action aria-label={`${line.expanded ? '收起' : '展开'} ${entry.name}`} aria-expanded={line.expanded}
        onClick={(event) => {event.stopPropagation(); toggle();}}>
        <span className="disclosure-chevron" title={line.expanded ? '收起' : '展开'}><Icon name="chevron" /></span>
        <Icon name={line.expanded ? 'folderOpen' : 'folder'} />
        <span className="row-name" title={entry.path}>
          <strong>{entry.name}</strong>
          {subtitle && <small>{subtitle}</small>}
        </span>
      </button> : <>
        {hierarchical && <span className="disclosure-gap" />}
        <Icon name={item.kind === 'directory' ? 'folder' : 'file'} />
        <button type="button" className="row-name" tabIndex={-1} title={entry.path}>
          <strong>{entry.name}</strong>
          {subtitle && <small>{subtitle}</small>}
        </button>
      </>}
      {hierarchical && missingParent && <Pill value="unknown">父目录未收录</Pill>}
      {attrBadges.slice(0, 2).map((badge) => (
        <span key={badge.label} className="pill" data-tone={badge.tone} title={badge.title}>{badge.label}</span>
      ))}
      {system ? <Pill value={attribution.systemScope}>系统</Pill> :
        highlight && <Pill value={attribution.junkClass}>{zh.junkClass[attribution.junkClass]}</Pill>}
      {item.kind === 'directory' && <span className="row-actions">
        {line.expanded && <button className="icon-button" tabIndex={-1} type="button" data-tree-action
          title={`收起 ${entry.name}`} aria-label={`收起 ${entry.name}`}
          onClick={(event) => {event.stopPropagation(); toggle();}}><Icon name="collapse" /></button>}
        <button className="icon-button" tabIndex={-1} type="button" data-tree-action
          title={`进入目录 ${entry.name}`} aria-label={`进入目录 ${entry.name}`}
          onClick={(event) => {event.stopPropagation(); enter();}}><Icon name="enter" /></button>
      </span>}
    </div>
    <div role="gridcell" className="grid-size" title={partial ? exact : percentHint(entry.bytes, total, basisLabel) ?? exact} onClick={select}>
      <div><strong>{partial && '≥ '}{formatBytes(entry.bytes, unit)}</strong><span>{partial ? '估算' : percentage}</span></div>
      <UsageMeter part={entry.bytes} total={total} label={basisLabel} />
    </div>
    <div role="gridcell" className="grid-owner" title={attribution.summary} onClick={select}>
      <div className="owner-name" data-unknown={!owner && attribution.purpose === 'unknown'}>
        <strong title={ownerNames}>{owner?.name ?? (attribution.purpose === 'unknown' ? '未识别' : zh.purpose[attribution.purpose])}</strong>
        {owner && <span className="owner-level">{ownerLevel(attribution.ownerLevel, owner.id, item.kind === 'directory' ? item.entry.pathEvidence : attribution.evidence.some(({kind}) => kind === 'path_software'))}</span>}
      </div>
      {hasContext && <small title={attribution.summary}>{attribution.summary}</small>}
    </div>
    <div role="gridcell" className="grid-date numbers"
      title={entry.modified !== null ? date(entry.modified) : '修改日期未索引'} onClick={select}>
      {shortDate(entry.modified)}
    </div>
    <div role="gridcell" className="grid-advice" onClick={select}>
      <Pill value={attribution.deletability}>{zh.deletability[attribution.deletability]}</Pill>
    </div>
  </>;
}

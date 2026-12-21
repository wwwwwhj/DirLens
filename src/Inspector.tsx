import {Button, Input, Select} from 'antd';
import {useQuery} from '@tanstack/react-query';
import {useEffect, useRef, useState} from 'react';
import {api, type Annotation, type Detail, type Purpose, type Snapshot} from './ipc';
import {
  count, date, decodeAttributeFlags, formatBytes, formatPercent, label, ownerLevel, percentHint, zh,
  type PercentBasis, type Unit,
} from './zh';
import {Icon, Pill, UsageMeter, parentSize, type GridItem} from './Inventory';

// 目录 ID 在同一个本地数据库中自增，草稿可跨筛选和驱动器切换，退出时不落盘。
export type AnnotationDrafts = Map<number, {snapshotId: number; volumeId: string; scope: string; path: string; revision: number; annotation: Annotation}>;
const blank: Annotation = {note: '', owner: '', purpose: null, ignored: false};

export function Inspector({locked, drafts, onDraftChange, item, detail, snapshot, pending, issue, unit, basis, used, scope, close, save,
  focus, openDirectory, maintain}: {
  locked: boolean; drafts: AnnotationDrafts; onDraftChange: () => void; item?: GridItem; detail?: Detail; snapshot?: Snapshot; pending: boolean; issue?: string;
  unit: Unit; basis: PercentBasis; used: string | null; scope: string; close: () => void; focus: () => void;
  save: (revision: number, annotation: Annotation) => Promise<void>;
  openDirectory?: (item: GridItem) => void; maintain?: (item: GridItem) => void;
}) {
  const dirEntry = detail?.directory ?? (item?.kind === 'directory' ? item.entry : undefined);
  const entry = dirEntry ?? item?.entry;
  const attribution = entry?.attribution;
  const directory = item?.kind === 'directory';
  const current = snapshot?.current && snapshot.state === 'complete' && Boolean(snapshot.volumeId);
  const parent = detail && item?.kind === 'directory' ? {...item, entry: detail.directory} : item;
  const [copyState, setCopyState] = useState<{cmd: string; ok: boolean} | null>(null);
  const copyTimer = useRef<number | null>(null);
  useEffect(() => () => {
    if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
  }, []);
  const runtimeQuery = useQuery({
    queryKey: [
      'entry-runtime',
      snapshot?.id,
      snapshot?.revision,
      dirEntry ? dirEntry.id : entry?.path,
      entry?.bytes,
      entry?.attributes,
    ],
    enabled: Boolean(current && snapshot && entry),
    queryFn: () => api.inspectEntryRuntime(
      dirEntry ?
        {snapshotId: snapshot!.id, nodeId: dirEntry.id} :
        {
          snapshotId: snapshot!.id,
          filePath: entry!.path,
          fileBytes: entry!.bytes,
          fileAttrs: entry!.attributes,
        },
    ),
  });
  const runtime = runtimeQuery.isError ? undefined : runtimeQuery.data;
  const effectiveAttrs = runtime?.attributes.raw ?? entry?.attributes ?? null;
  const attrDecoded = decodeAttributeFlags(effectiveAttrs);
  const showPhysicalSize = Boolean(
    runtime?.allocatedBytes !== null &&
    runtime?.allocatedBytes !== undefined &&
    (runtime.allocatedBytes !== entry?.bytes || attrDecoded.cloudPlaceholder || attrDecoded.sparse || attrDecoded.compressed),
  );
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
  return <aside className="inspector" id="details" aria-label="知识详情">
    <header className="inspector-head"><h2>知识详情</h2>
      <button type="button" className="icon-button" aria-label="关闭详情面板" title="关闭详情面板" onClick={close}>
        <Icon name="close" />
      </button>
    </header>
    {!entry || !attribution ? <div className="inspector-empty">
      <span className="item-symbol"><Icon name="info" /></span>
      <p>选择目录或文件查看用途、风险与维护建议</p>
    </div> : <div className="inspector-scroll" key={item?.key}>
      <div className="selected-heading">
        <div className="item-symbol"><Icon name={directory ? 'folder' : 'file'} /></div>
        <div><h3>{entry.name}</h3><p className="path" title={entry.path}>{entry.path}</p></div>
      </div>
      <div className="detail-tags" aria-label="分类与风险">
        {attribution.systemScope !== 'unknown' &&
          <Pill value={attribution.systemScope}>{zh.systemScope[attribution.systemScope]}</Pill>}
        {attribution.junkClass !== 'unknown' &&
          <Pill value={attribution.junkClass}>{zh.junkClass[attribution.junkClass]}</Pill>}
        <Pill value={attribution.deletability}>{zh.deletability[attribution.deletability]}</Pill>
        <Pill value={`risk-${attribution.riskLevel}`}>
          风险 {zh.riskLevel[attribution.riskLevel]}</Pill>
        {attrDecoded.badges.map((badge) => (
          <span key={badge.label} className="pill" data-tone={badge.tone} title={badge.title}>{badge.label}</span>
        ))}
        {runtime?.cacheDirTag?.valid && (
          <span className="pill" data-tone="attr-cachedir" title="目录下包含标准 CACHEDIR.TAG 规范标记，通常为可安全重建缓存。">
            CACHEDIR.TAG{runtime.cacheDirTag.creator ? ` · ${runtime.cacheDirTag.creator}` : ''}
          </span>
        )}
      </div>
      <section className="size-card" aria-label="占用统计">
        <div className="size-lead"><span>{entry.sizeState === 'partial' ? '已知占用下限' : '逻辑占用'}</span>
          <strong className="numbers" title={formatBytes(entry.bytes, 'B')}>
            {entry.sizeState === 'partial' && '≥ '}{formatBytes(entry.bytes, unit)}
          </strong>
        </div>
        <dl>
          <dt>{entry.sizeState === 'partial' ? '已计入字节' : '精确字节'}</dt><dd className="numbers">{formatBytes(entry.bytes, 'B')}</dd>
          {!showPhysicalSize && !directory && current &&
            (attrDecoded.compressed || attrDecoded.sparse || attrDecoded.cloudPartial || attrDecoded.cloudPlaceholder) &&
            <><dt>本地物理占用</dt><dd>未核实</dd></>}
          {showPhysicalSize && <>
            <dt>本地物理占用</dt>
            <dd className="numbers" title="当前所选压缩或稀疏文件的本机分配量">
              {formatBytes(runtime!.allocatedBytes, unit)}
            </dd>
          </>}
          <SizeShare caption="占父目录" bytes={entry.sizeState === 'partial' ? null : entry.bytes} total={parent ? parentSize(parent, scope, used) : null}
            selected={basis === 'parent'} />
          <SizeShare caption="占磁盘已用" bytes={entry.sizeState === 'partial' ? null : entry.bytes} total={used} selected={basis === 'volume'} />
          <dt>大小来源</dt><dd>{zh.size[entry.sizeState]}</dd>
          <dt>修改日期</dt><dd className="numbers">{entry.modified !== null ? date(entry.modified) : '--'}</dd>
        </dl>
      </section>
      <div className="inspector-actions">
        {item && openDirectory && <Button size="small" icon={<Icon name="folderOpen" />}
          title="在 Windows 文件资源管理器中打开" onClick={() => openDirectory(item)}>
          {directory ? '打开目录' : '打开所在目录'}
        </Button>}
        {item?.kind === 'directory' &&
          <Button size="small" onClick={focus} icon={<Icon name="enter" />}>聚焦此目录</Button>}
        {parent && maintain && <Button size="small" onClick={() => maintain(parent)}
          icon={<Icon name="rules" />}>维护软件解释</Button>}
      </div>
      <section className="detail-section explanations" aria-label="用途与删除影响">
        <h4>作用说明</h4><p>{attribution.summary}</p>
        <h4>删除影响与重建成本</h4><p>{attribution.impact}</p>
        <div className="notice maintenance-advice">
          <h4>维护建议</h4>
          {attribution.deletability === 'do_not_delete' ? <p>请保留此项，避免手动删除或移动。</p> :
            attribution.deletability === 'official_tool_only' ? <p>请通过所属软件或系统提供的工具维护。</p> :
            !attribution.precondition && <p>请先核对用途和备份情况。无法确认时建议保留。</p>}
          {attribution.precondition && <p>{attribution.precondition}</p>}
          {attrDecoded.cloudPlaceholder && (
            <p>检测到云端占位属性，索引大小不能用来推断本地可释放空间。</p>
          )}
          {attrDecoded.reparsePoint && (
            <p>检测到此路径包含重解析点（符号链接或 Junction），请勿在未确认真实目标前直接删除。</p>
          )}
        </div>
        {runtime?.msiVerified != null && <p>{runtime.msiVerified ?
          '已核验 Windows Installer 数据库文件头。' : '未能核验 Windows Installer 文件头，请人工确认。'}</p>}
        {current && (runtimeQuery.isError || runtime?.processCheckIncomplete) &&
          <div className="notice" role="status">
            <span>{runtimeQuery.isError ? '实时检查未完成，文件属性和进程状态待核实。' :
              '进程检查不完整，无法确认关联程序是否已退出。'}</span>
            <Button size="small" loading={runtimeQuery.isFetching} onClick={() => void runtimeQuery.refetch()}>重试检查</Button>
          </div>}
        {runtime && runtime.activeProcesses.length > 0 && (
          <div className="notice process-warning" role="status">
            <div className="process-warning-head">
              <strong>检测到宿主进程正在运行</strong>
              <Button size="small" loading={runtimeQuery.isFetching} onClick={() => void runtimeQuery.refetch()}>
                重新检测
              </Button>
            </div>
            <p>活动进程：{runtime.activeProcesses.join('、')}。清理或维护相关缓存前请先完全退出上述程序。</p>
          </div>
        )}
        {runtime && runtime.commands.length > 0 && (
          <div className="command-list" aria-label="官方维护命令">
            <h4>推荐官方维护命令（仅复制，不自动执行）</h4>
            {runtime.commands.map((cmd) => (
              <div className="command-card" key={cmd.command}>
                <div className="command-head">
                  <strong>{cmd.label}</strong>
                  <div className="command-badges">
                    {cmd.readonly ? <span className="pill" data-tone="attr-cachedir">只读检查</span> :
                      <span className="pill" data-tone="conditional_delete">影响工具当前配置，可能超出此目录</span>}
                    {cmd.needsAdmin && <span className="pill" data-tone="conditional_delete">需管理员</span>}
                  </div>
                </div>
                <div className="command-line">
                  <code className="command-code">{cmd.command}</code>
                  <Button size="small" onClick={() => void copyCommand(cmd.command)}>
                    {copyState?.cmd === cmd.command ? (copyState.ok ? '已复制' : '复制失败') : '复制'}
                  </Button>
                </div>
                <small className="secondary">{cmd.note}</small>
              </div>
            ))}
          </div>
        )}
      </section>
      <section className="detail-section">
        <h4>关联软件与分类</h4>
        <p className="secondary">{[
          attribution.softwareCategory !== 'unknown' && zh.softwareCategory[attribution.softwareCategory],
          attribution.purpose !== 'unknown' && zh.purpose[attribution.purpose],
          attribution.purposeLevel !== 'unknown' && zh.level[attribution.purposeLevel],
        ].filter(Boolean).join(' · ') || '尚未识别软件类别和用途'}</p>
        {attribution.candidates.length > 0 && <ul className="candidate-list">
          {attribution.candidates.map((candidate) => <li key={candidate.id}>
            <strong>{candidate.name}</strong><span className="owner-level">
              {ownerLevel(candidate.level, candidate.id, attribution.evidence.some(({kind}) => kind === 'path_software'))}
            </span>
          </li>)}
        </ul>}
        {attribution.conflicts.length > 0 && <ul className="notice conflict-list">
          {attribution.conflicts.map((conflict) => <li key={conflict}>{conflict}</li>)}
        </ul>}
      </section>
      <details className="detail-section evidence">
        <summary className="disclosure-summary"><Icon name="chevron" />证据与观察
          <span className="disclosure-count numbers">{count(attribution.evidence.length)} 项</span>
        </summary>
        <div className="evidence-content">
          {directory && pending && !detail ? <p role="status">正在读取证据…</p> :
            !attribution.evidence.length && <p>当前没有可核对的证据。</p>}
          {issue && <p role="alert" className="notice">{issue}</p>}
          {attribution.evidence.map((e, index) => <article key={`${e.source}:${index}`}>
            <strong>{label(zh.evidence, e.kind)}</strong><p>{e.explanation}</p>
            <dl>
              <dt>来源</dt><dd className="path">{e.source}</dd>
              <dt>{e.kind === 'exe_product' || e.kind === 'software' ? '软件版本' : '规则版本'}</dt><dd>{e.version ?? '--'}</dd>
              <dt>观察时间</dt><dd>{e.observed ? date(e.observed) : '未记录'}</dd>
              <dt>作用范围</dt><dd className="path">{e.scope || '--'}</dd>
            </dl>
          </article>)}
        </div>
      </details>
      {detail && !current && <section className="detail-section">
        <h4>{snapshot?.volumeId === '' ? '旧版快照 · 卷未核验' : '只读快照'}</h4>
        <p className="secondary">请切换到当前完整快照后再修改标注或打开目录。</p>
        {detail.annotation && <p className="path">{detail.annotation.annotation.owner} {detail.annotation.annotation.note}</p>}
      </section>}
      {detail && current && locked && <p className="secondary">任务完成后可编辑标注。</p>}
      {detail && current && !locked && <AnnotationForm snapshotId={snapshot.id} volumeId={snapshot.volumeId} scope={scope} key={`${detail.directory.id}:${detail.annotation?.revision ?? 0}`}
        drafts={drafts} onDraftChange={onDraftChange} detail={detail} save={save} />}
    </div>}
  </aside>;
}

function SizeShare({caption, bytes, total, selected}: {
  caption: string; bytes: string | null; total: string | null; selected: boolean;
}) {
  const basis = caption.slice(1);
  return <>
    <dt className="share-label" data-basis={selected}>{caption}</dt>
    <dd className="numbers share-value" data-basis={selected} title={percentHint(bytes, total, basis)}>
      {formatPercent(bytes, total)}
    </dd>
    <dd className="share-meter" data-basis={selected}><UsageMeter part={bytes} total={total} label={caption} /></dd>
  </>;
}

function AnnotationForm({snapshotId, volumeId, scope, drafts, onDraftChange, detail, save}: {
  snapshotId: number; volumeId: string; scope: string;
  drafts: AnnotationDrafts; onDraftChange: () => void; detail: Detail; save: (revision: number, annotation: Annotation) => Promise<void>;
}) {
  const id = detail.directory.id;
  const original = detail.annotation?.annotation ?? blank;
  const saved = detail.annotation?.needsConfirmation ? {...original, ignored: false} : original;
  const revision = detail.annotation?.revision ?? 0;
  const [draft, setDraft] = useState(() => drafts.get(id));
  const [saving, setSaving] = useState(false);
  const annotation = draft?.annotation ?? saved;
  const conflict = draft && draft.revision !== revision;
  const change = (patch: Partial<Annotation>) => {
    const next = {...annotation, ...patch};
    const unchanged = next.owner === saved.owner && next.note === saved.note &&
      next.purpose === saved.purpose && next.ignored === saved.ignored;
    const value = unchanged ? undefined : {snapshotId, volumeId, scope, path: detail.directory.path, revision, annotation: next};
    if (value) drafts.set(id, value);
    else drafts.delete(id);
    onDraftChange();
    setDraft(value);
  };
  return <form className="detail-section annotation" onSubmit={async (event) => {
    event.preventDefault();
    if (saving || conflict) return;
    setSaving(true);
    try {await save(revision, annotation);} finally {setSaving(false);}
  }}>
    <h4>我的本地标注</h4>
    {draft && <div className="draft-info" role="status">
      <span>{conflict ? '已保存的标注有更新，请先复制草稿，再恢复已保存的版本。' : '草稿仅保留到本次退出，尚未保存。'}</span>
      <Button size="small" disabled={saving} onClick={() => change(saved)}>放弃草稿</Button>
    </div>}
    {detail.annotation?.needsConfirmation && <p className="notice">这是其他快照中同一路径的标注。请核对后重新保存。</p>}
    <label htmlFor="note-owner">我确认的归属</label>
    <Input id="note-owner" disabled={saving || conflict} value={annotation.owner} maxLength={120}
      onChange={(event) => change({owner: event.target.value})} />
    <label htmlFor="note-purpose">我确认的用途</label>
    <Select<Purpose> id="note-purpose" disabled={saving || conflict} allowClear value={annotation.purpose ?? undefined}
      onChange={(purpose) => change({purpose: purpose ?? null})}
      options={Object.entries(zh.purpose)
        .map(([value, label]) => ({value: value as Purpose, label}))} />
    <label htmlFor="note-text">备注</label>
    <Input.TextArea id="note-text" readOnly={saving || conflict} value={annotation.note} rows={3} maxLength={1000}
      onChange={(event) => change({note: event.target.value})} />
    <Button htmlType="submit" disabled={conflict} loading={saving} type="primary">保存标注</Button>
  </form>;
}

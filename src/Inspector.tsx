import {Button, Checkbox, Input, Select} from 'antd';
import {useState} from 'react';
import type {Annotation, Detail, Purpose, Snapshot} from './ipc';
import {count, date, formatBytes, formatPercent, label, ownerLevel, percentHint, zh, type PercentBasis, type Unit} from './zh';
import {Icon, Pill, UsageMeter, parentSize, type GridItem} from './Inventory';

// 目录 ID 在同一个本地数据库中自增，草稿可跨筛选和驱动器切换，退出时不落盘。
export type AnnotationDrafts = Map<number, {snapshotId: number; path: string; revision: number; annotation: Annotation}>;
const blank: Annotation = {note: '', owner: '', purpose: null, ignored: false};

export function Inspector({locked, drafts, item, detail, snapshot, pending, issue, unit, basis, used, scope, close, save,
  focus, openDirectory, maintain}: {
  locked: boolean; drafts: AnnotationDrafts; item?: GridItem; detail?: Detail; snapshot?: Snapshot; pending: boolean; issue?: string;
  unit: Unit; basis: PercentBasis; used: string | null; scope: string; close: () => void; focus: () => void;
  save: (revision: number, annotation: Annotation) => Promise<void>;
  openDirectory?: (item: GridItem) => void; maintain?: (item: GridItem) => void;
}) {
  const entry = detail?.directory ?? item?.entry;
  const attribution = entry?.attribution;
  const directory = item?.kind === 'directory';
  const current = snapshot?.current && snapshot.state === 'complete' && Boolean(snapshot.volumeId);
  const parent = detail && item?.kind === 'directory' ? {...item, entry: detail.directory} : item;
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
      </div>
      <section className="size-card" aria-label="占用统计">
        <div className="size-lead"><span>{entry.sizeState === 'partial' ? '已知占用下限' : '逻辑占用'}</span>
          <strong className="numbers" title={formatBytes(entry.bytes, 'B')}>
            {entry.sizeState === 'partial' && '≥ '}{formatBytes(entry.bytes, unit)}
          </strong>
        </div>
        <dl>
          <dt>{entry.sizeState === 'partial' ? '已计入字节' : '精确字节'}</dt><dd className="numbers">{formatBytes(entry.bytes, 'B')}</dd>
          <SizeShare caption="占父目录" bytes={entry.sizeState === 'partial' ? null : entry.bytes} total={parent ? parentSize(parent, scope, used) : null}
            selected={basis === 'parent'} />
          <SizeShare caption="占磁盘已用" bytes={entry.sizeState === 'partial' ? null : entry.bytes} total={used} selected={basis === 'volume'} />
          <dt>大小来源</dt><dd>{zh.size[entry.sizeState]}</dd>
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
        </div>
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
          {detail && <p className="secondary">本机状态 · {label(zh.access, detail.access)}</p>}
        </div>
      </details>
      {detail && !current && <section className="detail-section">
        <h4>{snapshot?.volumeId === '' ? '旧版快照 · 卷未核验' : '只读快照'}</h4>
        <p className="secondary">请切换到当前完整快照后再修改标注或打开目录。</p>
        {detail.annotation && <p className="path">{detail.annotation.annotation.owner} {detail.annotation.annotation.note}</p>}
      </section>}
      {detail && current && locked && <p className="secondary">任务完成后可编辑标注。</p>}
      {detail && current && !locked && <AnnotationForm snapshotId={snapshot.id} key={`${detail.directory.id}:${detail.annotation?.revision ?? 0}`}
        drafts={drafts} detail={detail} save={save} />}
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

function AnnotationForm({snapshotId, drafts, detail, save}: {
  snapshotId: number;
  drafts: AnnotationDrafts; detail: Detail; save: (revision: number, annotation: Annotation) => Promise<void>;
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
    const value = unchanged ? undefined : {snapshotId, path: detail.directory.path, revision, annotation: next};
    if (value) drafts.set(id, value);
    else drafts.delete(id);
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
    {detail.annotation?.needsConfirmation && <p className="notice">目录身份尚未确认，历史备注仅供参考。请核对后重新保存。</p>}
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
    <Checkbox disabled={saving || conflict} checked={annotation.ignored}
      onChange={(event) => change({ignored: event.target.checked})}>
      在待解释列表中忽略此目录
    </Checkbox>
    <Button htmlType="submit" disabled={conflict} loading={saving} type="primary">保存标注</Button>
  </form>;
}

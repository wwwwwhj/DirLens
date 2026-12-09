import {Button, Checkbox, Input, Select} from 'antd';
import {useState} from 'react';
import type {Annotation, Detail, Purpose, Snapshot} from './ipc';
import {date, formatBytes, formatPercent, label, zh, type Unit} from './zh';
import {Icon, Pill, parentSize, type GridItem} from './Inventory';
import {CleanupPreview} from './CleanupPreview';

const blank: Annotation = {note: '', owner: '', purpose: null, ignored: false};

export function Inspector({item, detail, snapshot, pending, issue, unit, used, scope, close, save,
  focus, trackJob}: {
  item?: GridItem; detail?: Detail; snapshot?: Snapshot; pending: boolean; issue?: string;
  unit: Unit; used: string | null; scope: string; close: () => void; focus: () => void;
  save: (revision: number, annotation: Annotation) => Promise<void>;
  trackJob: (jobId: number) => void;
}) {
  const entry = detail?.directory ?? item?.entry;
  const attribution = entry?.attribution;
  const directory = item?.kind === 'directory';
  const parent = detail && item?.kind === 'directory' ? {...item, entry: detail.directory} : item;
  return <aside className="inspector" id="details" aria-label="知识详情">
    <header className="inspector-head"><h2>知识详情</h2>
      <button className="icon-button" aria-label="关闭详情面板" title="关闭详情面板" onClick={close}>
        <Icon name="close" />
      </button>
    </header>
    {!entry || !attribution ? <div className="inspector-empty">
      <Icon name="info" /><p>选择目录或文件查看详情</p>
    </div> : <div className="inspector-scroll" key={item?.key}>
      <div className="selected-heading">
        <div className="item-symbol"><Icon name={directory ? 'folder' : 'file'} /></div>
        <div><h3>{entry.name}</h3><p className="path" title={entry.path}>{entry.path}</p></div>
      </div>
      <div className="detail-tags" aria-label="分类与风险">
        <Pill value={attribution.systemScope}>{zh.systemScope[attribution.systemScope]}</Pill>
        <Pill value={attribution.junkClass}>{zh.junkClass[attribution.junkClass]}</Pill>
        <Pill value={attribution.deletability}>{zh.deletability[attribution.deletability]}</Pill>
        <Pill value={`risk-${attribution.riskLevel}`}>
          风险 {zh.riskLevel[attribution.riskLevel]}</Pill>
      </div>
      <section className="size-card" aria-label="占用统计">
        <div className="size-lead"><span>逻辑占用</span>
          <strong className="numbers" title={formatBytes(entry.bytes, 'B')}>
            {formatBytes(entry.bytes, unit)}
          </strong>
        </div>
        <dl>
          <dt>精确字节</dt><dd className="numbers">{formatBytes(entry.bytes, 'B')}</dd>
          <dt>占父目录</dt><dd className="numbers">{formatPercent(
            entry.bytes, parent ? parentSize(parent, scope, used) : null,
          )}</dd>
          <dt>占磁盘已用</dt><dd className="numbers">{formatPercent(entry.bytes, used)}</dd>
          <dt>大小来源</dt><dd>{zh.size[entry.sizeState]}</dd>
        </dl>
      </section>
      {item?.kind === 'directory' && (detail?.directory ?? item.entry).hasChildren &&
        <button className="text-button" onClick={focus}>聚焦此目录 <Icon name="chevron" /></button>}
      <section className="detail-section explanations" aria-label="用途与删除影响">
        <h4>作用说明</h4><p>{attribution.summary}</p>
        <h4>删除影响与重建成本</h4><p>{attribution.impact}</p>
        {attribution.precondition && <div className="notice">
          <h4>清理前提</h4><p>{attribution.precondition}</p>
        </div>}
      </section>
      <section className="detail-section">
        <h4>关联软件与分类</h4>
        <p className="secondary">{zh.softwareCategory[attribution.softwareCategory]} · {
          zh.purpose[attribution.purpose]} · {zh.level[attribution.purposeLevel]}</p>
        {attribution.candidates.length > 0 && <ul className="candidate-list">
          {attribution.candidates.map((candidate) => <li key={candidate.id}>
            <strong>{candidate.name}</strong><span>{zh.level[candidate.level]}</span>
          </li>)}
        </ul>}
        {attribution.conflicts.length > 0 && <ul className="notice conflict-list">
          {attribution.conflicts.map((conflict) => <li key={conflict}>{conflict}</li>)}
        </ul>}
      </section>
      <details className="detail-section evidence">
        <summary>证据与观察 <span className="numbers">{attribution.evidence.length} 项</span></summary>
        {directory && pending && !detail ? <p role="status">正在读取证据…</p> :
          !attribution.evidence.length && <p>当前没有可核对的证据。</p>}
        {issue && <p role="alert" className="notice">{issue}</p>}
        {attribution.evidence.map((e, index) => <article key={`${e.source}:${index}`}>
          <strong>{label(zh.evidence, e.kind)}</strong><p>{e.explanation}</p>
          <dl>
            <dt>来源</dt><dd className="path">{e.source}</dd>
            <dt>规则版本</dt><dd>{e.version ?? '--'}</dd>
            <dt>观察时间</dt><dd>{e.observed ? date(e.observed) : '未记录'}</dd>
            <dt>作用范围</dt><dd className="path">{e.scope || '--'}</dd>
          </dl>
        </article>)}
        {detail && <p className="secondary">本机状态 · {label(zh.access, detail.access)}</p>}
      </details>
      {detail?.cleanupPolicy && snapshot?.current && snapshot.state === 'complete' &&
        <section className="detail-section cleanup-preview">
          <h4>清理计划预览</h4>
          <CleanupPreview snapshotId={snapshot.id} nodeId={detail.directory.id}
            revision={snapshot.revision} unit={unit} trackJob={trackJob} />
        </section>}
      {detail && <AnnotationForm key={`${detail.directory.id}:${detail.annotation?.revision ?? 0}`}
        detail={detail} save={save} />}
    </div>}
  </aside>;
}

function AnnotationForm({detail, save}: {
  detail: Detail; save: (revision: number, annotation: Annotation) => Promise<void>;
}) {
  const [annotation, setAnnotation] = useState(detail.annotation?.annotation ?? blank);
  const [saving, setSaving] = useState(false);
  return <form className="detail-section annotation" onSubmit={async (event) => {
    event.preventDefault();
    setSaving(true);
    try {await save(detail.annotation?.revision ?? 0, annotation);} finally {setSaving(false);}
  }}>
    <h4>我的本地标注</h4>
    {detail.annotation?.needsConfirmation && <p className="notice">请重新确认历史备注的目录身份。</p>}
    <label htmlFor="note-owner">我确认的归属</label>
    <Input id="note-owner" value={annotation.owner} maxLength={120}
      onChange={(event) => setAnnotation({...annotation, owner: event.target.value})} />
    <label htmlFor="note-purpose">我确认的用途</label>
    <Select<Purpose> id="note-purpose" allowClear value={annotation.purpose ?? undefined}
      onChange={(purpose) => setAnnotation({...annotation, purpose: purpose ?? null})}
      options={Object.entries(zh.purpose)
        .map(([value, label]) => ({value: value as Purpose, label}))} />
    <label htmlFor="note-text">备注</label>
    <Input.TextArea id="note-text" value={annotation.note} rows={3} maxLength={1000}
      onChange={(event) => setAnnotation({...annotation, note: event.target.value})} />
    <Checkbox checked={annotation.ignored}
      onChange={(event) => setAnnotation({...annotation, ignored: event.target.checked})}>
      在待解释列表中忽略此目录
    </Checkbox>
    <Button htmlType="submit" loading={saving} type="primary">保存标注</Button>
  </form>;
}

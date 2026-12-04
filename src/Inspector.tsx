import {Button, Checkbox, Input, Select} from 'antd';
import {useState} from 'react';
import type {Annotation, Detail, Purpose} from './ipc';
import {bytes, date, label, zh} from './zh';

const blank: Annotation = {note: '', owner: '', purpose: null, ignored: false};
export function Inspector({detail, pending, save, openBranch}: {detail?: Detail; pending: boolean; save: (revision: number, annotation: Annotation) => Promise<void>; openBranch: () => void}) {
  return <aside className="inspector" aria-label="目录说明">
    <div className="panel-heading"><h2>目录说明</h2></div>
    {!detail ? <div className="inspector-empty"><span className="file-icon"/><h3>{pending ? '正在读取证据' : '选择一个目录'}</h3><p>这里会显示可能关联的软件、用途依据和你的本地标注。</p></div> :
      <InspectorBody key={`${detail.directory.id}:${detail.annotation?.revision ?? 0}`} detail={detail} save={save} openBranch={openBranch} />}
  </aside>;
}
function InspectorBody({detail, save, openBranch}: {detail: Detail; save: (revision: number, annotation: Annotation) => Promise<void>; openBranch: () => void}) {
  const [annotation, setAnnotation] = useState(detail.annotation?.annotation ?? blank);
  const [saving, setSaving] = useState(false);
  const {directory: row} = detail;
  const {attribution: a} = row;
  return <div className="inspector-scroll">
    <div className="selected-heading"><div className="folder-medallion"><span className="folder-icon"/></div><div><h3>{row.name}</h3><p className="path" title={row.path}>{row.path}</p></div></div>
    {row.hasChildren && <Button size="small" onClick={openBranch}>查看子目录</Button>}
    <dl className="detail-grid">
      <dt>用途</dt><dd>{zh.purpose[a.purpose]} · {zh.level[a.purposeLevel]}</dd>
      <dt>归属</dt><dd>{zh.level[a.ownerLevel]}</dd>
      <dt>索引大小</dt><dd title={row.bytes ?? undefined}>{row.bytes === null ? label(zh.size, row.sizeState) : `${bytes(row.bytes)} · 递归逻辑大小`}</dd>
      <dt>属性</dt><dd>{row.attributes === null ? '属性未返回' : `0x${row.attributes.toString(16)}${row.attributes & 1024 ? ' · 重解析点' : ''}`}</dd>
      <dt>读取状态</dt><dd>{label(zh.access, detail.access)}</dd>
      <dt>观察时间</dt><dd>{date(detail.observed)}</dd>
    </dl>
    <div className="advice">{zh.strategy[a.strategy]}</div>
    {a.conflicts.length > 0 && <ul className="conflicts">{a.conflicts.map((conflict) => <li key={conflict}>{conflict}</li>)}</ul>}
    <section className="detail-section">
      <h4>关联软件与证据</h4>
      {a.candidates.length > 0 && <ul className="candidates">{a.candidates.map((c) => <li key={c.id}><strong>{c.name}</strong><span>{zh.level[c.level]}</span></li>)}</ul>}
      {a.evidence.length === 0 && <p className="muted">当前目录没有可核对的归属或用途证据。</p>}
      {a.evidence.map((e, index) => <details key={`${e.source}:${index}`}><summary>{label(zh.evidence, e.kind)} · {e.explanation || '用户手动记录'}</summary><div className="evidence-source"><div>{e.source}</div><div>{e.version && `版本 ${e.version} · `}{date(e.observed)}</div><div>{e.scope}</div></div></details>)}
    </section>
    <form className="detail-section annotation" onSubmit={async (event) => {
      event.preventDefault(); setSaving(true);
      try { await save(detail.annotation?.revision ?? 0, annotation); } finally { setSaving(false); }
    }}>
      <h4>我的标注</h4>
      {detail.annotation?.needsConfirmation && <p className="conflicts">历史备注，当前目录身份待重新确认。</p>}
      <label htmlFor="note-owner">我确认的归属</label><Input id="note-owner" value={annotation.owner} maxLength={120} onChange={(e) => setAnnotation({...annotation, owner: e.target.value})}/>
      <label htmlFor="note-purpose">我确认的用途</label><Select<Purpose> id="note-purpose" allowClear value={annotation.purpose ?? undefined} onChange={(purpose) => setAnnotation({...annotation, purpose: purpose ?? null})} options={Object.entries(zh.purpose).map(([value, label]) => ({value: value as Purpose, label}))} />
      <label htmlFor="note-text">备注</label><Input.TextArea id="note-text" value={annotation.note} rows={3} maxLength={1000} onChange={(e) => setAnnotation({...annotation, note: e.target.value})}/>
      <Checkbox checked={annotation.ignored} onChange={(e) => setAnnotation({...annotation, ignored: e.target.checked})}>在待解释列表中忽略此目录</Checkbox>
      <Button htmlType="submit" loading={saving} type="primary">保存标注</Button>
    </form>
  </div>;
}

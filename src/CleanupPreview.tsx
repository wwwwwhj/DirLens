import {useQuery} from '@tanstack/react-query';
import {Button, Modal} from 'antd';
import {useCallback, useEffect, useRef, useState} from 'react';
import {api, type CleanupPlan} from './ipc';
import {Icon, Pill} from './Inventory';
import {count, date, errorText, formatBytes, label, zh, type Unit} from './zh';

const day = 24 * 60 * 60 * 1000;

export function CleanupPreview({snapshotFinished, snapshotId, nodeId, revision, unit, trackJob, active}: {
  active: boolean;
  snapshotFinished: number | null; snapshotId: number; nodeId: number; revision: number; unit: Unit;
  trackJob: (jobId: number) => void;
}) {
  const [open, setOpen] = useState(false);
  const validUntil = (snapshotFinished ?? 0) + day;
  const [clock, setClock] = useState(Date.now);
  const outdated = snapshotFinished === null || clock < snapshotFinished || clock > validUntil;
  useEffect(() => {
    const sync = () => setClock(Date.now());
    sync();
    const timer = window.setTimeout(sync, Math.max(0, validUntil - Date.now() + 1));
    window.addEventListener('focus', sync);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener('focus', sync);
    };
  }, [validUntil]);
  const [plan, setPlan] = useState<CleanupPlan>();
  const [issue, setIssue] = useState<string>();
  const pending = useRef(false);
  const [busy, setBusy] = useState(false);
  const [expired, setExpired] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [jobId, setJobId] = useState<number>();
  const job = useQuery({
    queryKey: ['job', jobId], queryFn: () => api.job(jobId!), enabled: jobId !== undefined,
    refetchInterval: ({state}) => state.status === 'error' || state.data?.finished ? false : 300,
  });
  const result = useQuery({
    queryKey: ['cleanup-result', jobId], queryFn: () => api.cleanupResult(jobId!),
    enabled: Boolean(job.data?.finished),
  });
  const running = jobId !== undefined && !job.data?.finished && !job.isError;
  const focusBack = useCallback((button: HTMLElement | null) => {
    button?.focus({preventScroll: true});
  }, []);

  useEffect(() => {
    if (!plan) return;
    const timer = setTimeout(() => setExpired(true), Math.max(0, plan.expiresAt - Date.now()));
    const check = () => {if (Date.now() >= plan.expiresAt) setExpired(true);};
    window.addEventListener('focus', check);
    return () => {clearTimeout(timer); window.removeEventListener('focus', check);};
  }, [plan]);

  async function generate() {
    if (pending.current || active || running) return;
    if (outdated || Date.now() > validUntil) {setClock(Date.now()); return;}
    setOpen(true);
    setPlan(undefined);
    setIssue(undefined);
    setExpired(false);
    setConfirming(false);
    setJobId(undefined);
    pending.current = true;
    setBusy(true);
    try {
      setPlan(await api.cleanupPreview(snapshotId, nodeId));
    } catch (error) {
      setIssue(errorText(error));
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }
  async function execute() {
    if (!plan || stale || pending.current || active) return;
    if (Date.now() > validUntil) {setClock(Date.now()); return;}
    if (Date.now() >= plan.expiresAt) {
      setExpired(true);
      return;
    }
    pending.current = true;
    setBusy(true);
    setIssue(undefined);
    try {
      const receipt = await api.confirmCleanup(plan.id, plan.snapshotRevision);
      const id = await api.executeCleanup(receipt);
      setJobId(id);
      trackJob(id);
    } catch (error) {
      // 执行失败时收据可能已被消费，必须重新预览。
      setExpired(true);
      setConfirming(false);
      setIssue(errorText(error));
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }
  async function cancel() {
    if (jobId === undefined) return;
    try {
      await api.cancel(jobId);
      await job.refetch();
    } catch (error) {
      setIssue(errorText(error));
    }
  }
  const revisionChanged = plan !== undefined && plan.snapshotRevision !== revision;
  const stale = expired || revisionChanged || outdated;
  const reviewing = plan && jobId === undefined;
  const confirmable = reviewing && !active && !stale && plan.items.length > 0;
  const skips = Object.entries(plan?.skips ?? {});
  const skipped = skips.reduce((sum, [, amount]) => sum + amount, 0);
  return <>
    {outdated ? <p className="notice" role="status">清理预览需要 24 小时内的快照，请重新采集目录。</p> :
      <Button size="small" disabled={busy || active || running} icon={<Icon name="recycle" />} onClick={() => void generate()}>预览可清理文件清单</Button>}
    <Modal title="清理计划预览" className="cleanup-modal" width={640} open={open}
      closable={!busy && !running} keyboard={!busy && !running} mask={{closable: !busy && !running}}
      onCancel={() => {if (!busy && !running) setOpen(false);}}
      footer={running ? <Button disabled={job.data?.state === 'cancelling'} loading={job.data?.state === 'cancelling'}
        onClick={() => void cancel()}>取消剩余操作</Button> : <>
        {confirmable && confirming ? <>
          <p className="notice cleanup-confirm" role="status">
            请核对本次要回收的 {count(plan.items.length)} 个文件。开始后，可取消尚未处理的项目。
          </p>
          <Button ref={focusBack} disabled={busy} onClick={() => setConfirming(false)}>返回预览</Button>
          <Button type="primary" loading={busy} onClick={() => void execute()}>确认移入 Windows 回收站</Button>
        </> : <>
          <Button disabled={busy} onClick={() => setOpen(false)}>关闭</Button>
          {confirmable && <Button type="primary" disabled={busy} onClick={() => setConfirming(true)}>继续确认</Button>}
          {!outdated && ((reviewing && stale) || (!plan && issue)) &&
            <Button type="primary" disabled={busy || active} onClick={() => void generate()}>重新生成预览</Button>}
        </>}
      </>}>
      <div className="cleanup-safety">
        <span className="item-symbol"><Icon name="recycle" /></span>
        <div>
          <strong>仅移入 Windows 回收站</strong>
          <p className="secondary">只处理预览中列出的文件。</p>
        </div>
        {jobId === undefined && <Pill value={stale ? 'do_not_delete' : 'fixture'}>
          {outdated ? '快照已过期' : expired ? '计划已过期' : revisionChanged ? '快照已更新' : '有效期 5 分钟'}
        </Pill>}
      </div>
      {busy && <p className="cleanup-status" role="status">{plan ? '正在核验确认收据…' : '正在核对文件元数据…'}</p>}
      {issue && <p role="alert" className="notice">{issue}</p>}
      {job.error && <p role="alert" className="notice">{errorText(job.error)}</p>}
      {result.error && <p role="alert" className="notice">{errorText(result.error)}</p>}
      {running && <p className="cleanup-status" role="status">
        {job.data?.state === 'cancelling' ? '正在取消' : '正在核验并回收'}
        {' · '}<span className="numbers">{count(job.data?.downloaded ?? 0)} / {count(plan?.items.length ?? 0)}</span>
      </p>}
      {job.data?.finished && !result.data && result.isPending && <p role="status">正在读取核验结果…</p>}
      {result.data && <>
        <h4>回收核验结果</h4>
        <p className="numbers">已核实 {count(result.data.items.filter((item) => item.state === 'recycled_verified').length)} 项
          {' · '}{formatBytes(result.data.recycledBytes, unit)}</p>
        {result.data.anyAborted && <p className="notice">有操作中止，请核对逐项状态。</p>}
        <ul className="cleanup-items" aria-label="逐项回收结果" tabIndex={0}>{result.data.items.map((item) => <li key={item.path}>
          <div>
            <div className="path">{item.path}</div>
            <small>{zh.cleanupState[item.state]}{item.state !== 'recycled_verified' && item.state !== item.reason &&
              ` · ${label(zh.cleanupReason, item.reason)}`}</small>
            {item.recycleItem && <div className="path secondary">{item.recycleItem}</div>}
          </div>
          {item.state === 'recycled_verified' && <strong className="numbers">{formatBytes(item.recycledBytes, unit)}</strong>}
        </li>)}</ul>
        <p className="secondary">{result.data.recovery}</p>
      </>}
      {reviewing && <>
        {stale ? <p role="status" className="notice" data-state="expired">
          {outdated ? '请重新采集目录，再生成清理预览。' :
            (expired ? '清理计划已过期。' : '快照已变化。') + '请重新生成预览并核对文件。'}
        </p> : <>
          <dl className="cleanup-metrics">
            <div><dt>候选文件</dt><dd className="numbers">{count(plan.items.length)}</dd></div>
            <div><dt>预计回收（逻辑大小）</dt>
              <dd className="numbers" title={formatBytes(plan.logicalBytes, 'B')}>{formatBytes(plan.logicalBytes, unit)}</dd>
            </div>
            <div><dt>跳过项目</dt><dd className="numbers">{count(skipped)}</dd></div>
          </dl>
          <p className="cleanup-expiration secondary">计划于 <time dateTime={new Date(plan.expiresAt).toISOString()}
            className="numbers">{date(plan.expiresAt)}</time> 到期</p>
          {plan.conditions.length > 0 && <ul className="cleanup-conditions">
            {plan.conditions.map((condition) => <li key={condition}>{condition}</li>)}
          </ul>}
          {plan.items.length === 0 ? <p className="cleanup-status">当前目录没有符合规则的候选文件。</p> :
            <ul className="cleanup-items" aria-label="候选文件" tabIndex={0}>{plan.items.map((item) => <li key={item.identity.fileId}>
              <div><div className="path">{item.path}</div>
                <small className="numbers">{date(item.modifiedAt)}</small>
              </div>
              <strong className="numbers" title={formatBytes(item.logicalBytes, 'B')}>{formatBytes(item.logicalBytes, unit)}</strong>
            </li>)}</ul>}
        </>}
        {skips.length > 0 && <details className="cleanup-skips">
          <summary className="disclosure-summary"><Icon name="chevron" />跳过原因
            <span className="disclosure-count numbers">{count(skipped)} 项</span>
          </summary>
          <dl>{skips.map(([reason, amount]) => <div key={reason}>
            <dt>{label(zh.cleanupReason, reason)}</dt><dd className="numbers">{count(amount)}</dd>
          </div>)}</dl>
        </details>}
        <div className="cleanup-source secondary">
          <p>规则 <span className="numbers">{plan.policyVersion}</span></p>
          {plan.sources.map((source) => <p key={source} className="path">{source}</p>)}
        </div>
      </>}
    </Modal>
  </>;
}

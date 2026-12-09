import {useQuery} from '@tanstack/react-query';
import {Button, Modal} from 'antd';
import {useEffect, useState} from 'react';
import {api, type CleanupPlan} from './ipc';
import {date, errorText, formatBytes, label, zh, type Unit} from './zh';

export function CleanupPreview({snapshotId, nodeId, revision, unit, trackJob}: {
  snapshotId: number; nodeId: number; revision: number; unit: Unit;
  trackJob: (jobId: number) => void;
}) {
  const [open, setOpen] = useState(false);
  const [plan, setPlan] = useState<CleanupPlan>();
  const [issue, setIssue] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [expired, setExpired] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [jobId, setJobId] = useState<number>();
  const job = useQuery({
    queryKey: ['job', jobId], queryFn: () => api.job(jobId!), enabled: jobId !== undefined,
    refetchInterval: ({state}) => state.data?.finished ? false : 300,
  });
  const result = useQuery({
    queryKey: ['cleanup-result', jobId], queryFn: () => api.cleanupResult(jobId!),
    enabled: Boolean(job.data?.finished),
  });
  const running = jobId !== undefined && !job.data?.finished && !job.isError;

  useEffect(() => {
    if (!plan) return;
    const timer = setTimeout(() => setExpired(true), Math.max(0, plan.expiresAt - Date.now()));
    return () => clearTimeout(timer);
  }, [plan]);

  async function generate() {
    setOpen(true);
    setPlan(undefined);
    setIssue(undefined);
    setExpired(false);
    setConfirming(false);
    setJobId(undefined);
    setBusy(true);
    try {
      setPlan(await api.cleanupPreview(snapshotId, nodeId));
    } catch (error) {
      setIssue(errorText(error));
    } finally {
      setBusy(false);
    }
  }
  async function execute() {
    if (!plan || stale || busy) return;
    setBusy(true);
    setIssue(undefined);
    try {
      const receipt = await api.confirmCleanup(plan.id, plan.snapshotRevision);
      const id = await api.executeCleanup(receipt);
      setJobId(id);
      trackJob(id);
    } catch (error) {
      setIssue(errorText(error));
    } finally {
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
  const stale = expired || (plan && plan.snapshotRevision !== revision);
  return <>
    <Button size="small" onClick={() => void generate()}>预览可清理文件清单</Button>
    <Modal title="清理计划预览" className="cleanup-modal" width={640} open={open}
      closable={!busy && !running} keyboard={!busy && !running} mask={{closable: !busy && !running}}
      onCancel={() => {if (!busy && !running) setOpen(false);}}
      footer={running ? <Button disabled={job.data?.state === 'cancelling'}
        onClick={() => void cancel()}>取消剩余操作</Button> :
        <Button disabled={busy} onClick={() => setOpen(false)}>关闭</Button>}>
      {busy && <p role="status">{plan ? '正在核验确认收据…' : '正在核对文件元数据…'}</p>}
      {issue && <p role="alert" className="notice">{issue}</p>}
      {job.error && <p role="alert" className="notice">{errorText(job.error)}</p>}
      {result.error && <p role="alert" className="notice">{errorText(result.error)}</p>}
      {running && <p role="status">
        {job.data?.state === 'cancelling' ? '正在取消' : '正在核验并回收'}
        {' · '}{job.data?.downloaded ?? 0} / {plan?.items.length}
      </p>}
      {job.data?.finished && !result.data && result.isPending && <p>正在读取核验结果…</p>}
      {result.data && <>
        <h4>回收核验结果</h4>
        <p>已核实 {result.data.items.filter((item) => item.state === 'recycled_verified').length} 项
          {' · '}{formatBytes(result.data.recycledBytes, unit)}</p>
        {result.data.anyAborted && <p className="notice">有操作中止，请核对逐项状态。</p>}
        <ul className="cleanup-items">{result.data.items.map((item) => <li key={item.path}>
          <div className="path">{item.path}</div>
          <small>{zh.cleanupState[item.state]}{item.state === 'recycled_verified' ?
            ` · ${formatBytes(item.recycledBytes, unit)}` :
            ` · ${label(zh.cleanupReason, item.reason)}`}</small>
          {item.recycleItem && <div className="path secondary">{item.recycleItem}</div>}
        </li>)}</ul>
        <p>{result.data.recovery}</p>
      </>}
      {plan && jobId === undefined && <>
        {stale ? <p role="status" className="notice">请关闭后重新生成清理计划。</p> : <>
          <p className="numbers" title={formatBytes(plan.logicalBytes, 'B')}>
            {plan.items.length} 个候选文件 · {formatBytes(plan.logicalBytes, unit)}
            {' · '}{date(plan.expiresAt)} 过期
          </p>
          <ul>{plan.conditions.map((condition) => <li key={condition}>{condition}</li>)}</ul>
          {plan.items.length === 0 ? <p>当前目录没有符合规则的候选文件。</p> :
            <ul className="cleanup-items">{plan.items.map((item) => <li key={item.identity.fileId}>
              <div className="path">{item.path}</div>
              <small title={formatBytes(item.logicalBytes, 'B')}>
                {date(item.modifiedAt)} · {formatBytes(item.logicalBytes, unit)}
              </small>
            </li>)}</ul>}
          {plan.items.length > 0 && (confirming ?
            <div className="notice">
              <p>只处理以上固定文件。文件将移入 Windows 回收站，可取消尚未开始的项目。</p>
              <div className="modal-actions">
                <Button disabled={busy} onClick={() => setConfirming(false)}>返回预览</Button>
                <Button type="primary" loading={busy} onClick={() => void execute()}>
                  确认移入 Windows 回收站
                </Button>
              </div>
            </div> :
            <Button disabled={busy} onClick={() => setConfirming(true)}>继续确认</Button>)}
        </>}
        {Object.keys(plan.skips).length > 0 && <p className="secondary">
          跳过 {Object.entries(plan.skips).map(([reason, n]) =>
            `${label(zh.cleanupReason, reason)} ${n} 项`).join('、')}
        </p>}
        <p>规则 {plan.policyVersion}</p>
        {plan.sources.map((source) => <p key={source} className="path">{source}</p>)}
      </>}
    </Modal>
  </>;
}

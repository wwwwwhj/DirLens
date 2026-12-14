import {Button, Modal, Segmented, Select, Switch} from 'antd';
import {useEffect, useRef, useState, type ReactNode} from 'react';
import {useQuery, useQueryClient} from '@tanstack/react-query';
import {api, type AppSettings, type CustomRule, type DataDirProposal, type DriveInfo, type Provider, type Snapshot} from './ipc';
import {Icon} from './Inventory';
import {RulesManager} from './RulesManager';
import {count, date, errorText, formatBytes, label, options, zh} from './zh';

export const defaultSettings: AppSettings = {
  schedule: null, theme: 'system', unit: 'auto', percentBasis: 'parent', defaultSort: 'largest',
  showFiles: true, inspectorOpen: true, snapshotsPerDrive: 3, autoRollupSizes: true, pathSoftwareInference: true,
};

export function SettingsPage({section, onSectionChange, ruleDraft, ruleDraftSeq, run, success,
  drive, latest, attempt, paused, draftCount, review, settings, change, loaded, saving, issue, retry, provider, providerIssue, diagnosing,
  diagnose, connectionRequest, active, fixture, canReclassify, refreshSoftware, reclassify, history, remove, clear}: {
  section: 'general' | 'rules'; onSectionChange: (section: 'general' | 'rules') => void;
  ruleDraft?: CustomRule; ruleDraftSeq: number;
  run: (work: () => Promise<unknown>) => Promise<void>; success: (text: string) => void;
  attempt?: {enabledAt: number; time: number}; paused?: string; draftCount: number; review: () => void;
  drive?: DriveInfo; latest?: Snapshot; settings: AppSettings; change: (patch: Partial<AppSettings>) => void; loaded: boolean;
  saving: boolean; issue?: string; retry: () => void; provider?: Provider; providerIssue?: string; diagnosing: boolean;
  diagnose: () => void; connectionRequest: number; active: boolean; fixture?: boolean; canReclassify: boolean;
  history: Snapshot[]; remove: (entry: Snapshot) => Promise<void>;
  refreshSoftware: () => void; reclassify: () => void; clear: () => Promise<void>;
}) {
  const client = useQueryClient();
  const plan = settings.schedule;
  const target = drive?.driveType === 'fixed' && drive.volumeId ? drive : undefined;
  const matches = plan && plan.volumeId === target?.volumeId && plan.scope === target.scope;
  const attempted = plan && plan.enabledAt === attempt?.enabledAt ? attempt.time : 0;
  const due = matches ? Math.max(plan.enabledAt, latest?.finished ?? 0, attempted) + plan.hours * 3600000 : null;
  const reason = !matches ? '请选中绑定的固定卷' : draftCount ? '标注草稿尚未处理' : paused;
  const data = useQuery({queryKey: ['app-data'], queryFn: api.data});
  const rules = useQuery({queryKey: ['explanation-rules'], queryFn: api.explanationRules});
  const connection = useRef<HTMLElement>(null);
  const [historyId, setHistoryId] = useState<number>();
  const selected = history.find((entry) => entry.id === historyId);
  const [confirm, setConfirm] = useState<'all' | Snapshot>();
  const snapshotLabel = (entry: Snapshot) =>
    [entry.scope, date(entry.finished ?? entry.started), count(entry.count) + ' 个目录',
      entry.volumeId ? label(zh.state, entry.state) : '旧版'].join(' · ');
  const [clearing, setClearing] = useState(false);
  const [clearIssue, setClearIssue] = useState('');
  const [proposal, setProposal] = useState<DataDirProposal>();
  const [pickingDir, setPickingDir] = useState(false);
  const [migrating, setMigrating] = useState(false);
  const [dirIssue, setDirIssue] = useState('');
  const pickDataDir = async () => {
    if (draftCount > 0) {review(); return;}
    setDirIssue('');
    setPickingDir(true);
    try {
      const picked = await api.pickDataDirectory();
      if (picked) setProposal(picked);
    } catch (error) {setDirIssue(errorText(error));}
    finally {setPickingDir(false);}
  };
  const restoreDefaultDir = () => {
    if (draftCount > 0) {review(); return;}
    if (!data.data) return;
    setDirIssue('');
    setProposal({
      targetPath: data.data.configPath,
      currentPath: data.data.path,
      requiredBytes: String(BigInt(data.data.cacheBytes) + BigInt(data.data.logBytes)),
      freeBytes: '',
      isDefault: true,
    });
  };
  const commitMigration = async (restartNow: boolean) => {
    if (!proposal) return;
    setMigrating(true);
    setDirIssue('');
    try {
      const updated = await api.scheduleDataDirMigration(proposal.isDefault ? null : proposal.targetPath, true);
      client.setQueryData(['app-data'], updated);
      setProposal(undefined);
      if (restartNow) await api.restartApp();
    } catch (error) {setDirIssue(errorText(error));}
    finally {setMigrating(false);}
  };
  useEffect(() => {
    if (section === 'general' && connectionRequest) connection.current?.scrollIntoView({block: 'start'});
  }, [section, connectionRequest]);
  const indexed = (value?: boolean | null) => value == null ? '未知' : value ? '已索引' : '未索引';
  const connectionTone = providerIssue ? 'error' : !provider || ['loading', 'busy'].includes(provider.state) ? 'pending' :
    ['ready', 'fixture'].includes(provider.state) ? 'ready' : 'error';
  return <main className="maintenance settings-page settings-view" data-section={section} aria-label="应用设置">
    <div className="maintenance-content">
      <div className="settings-tabs">
        <Segmented<'general' | 'rules'> aria-label="设置分区" value={section} onChange={onSectionChange}
          options={[{label: '常规设置', value: 'general'}, {label: '软件解释', value: 'rules'}]} />
      </div>
      {section === 'rules' ? <RulesManager key={ruleDraftSeq} embedded initial={ruleDraft} active={active}
        canReclassify={canReclassify} reclassify={reclassify} run={run} success={success} /> : <>
      {data.data?.settingsBackup && <p role="status" className="notice path">
        原设置无法读取，已恢复默认设置。备份保存在 {data.data.settingsBackup}
      </p>}
      {(issue || !loaded || saving) && <div className="settings-status" role="status">
        {issue ?? (saving ? '正在保存设置…' : '正在读取设置…')}
        {issue && <Button size="small" onClick={retry}>重试读取</Button>}
      </div>}
      <section className="settings-section" aria-labelledby="display-settings">
        <h2 id="display-settings">外观与显示</h2>
        <div className="settings-group">
          <SettingRow label="主题模式"><Select<AppSettings['theme']> aria-label="主题模式" disabled={!loaded}
            value={settings.theme} onChange={(theme) => change({theme})}
            options={options({light: '浅色', dark: '深色', system: '跟随系统'})} /></SettingRow>
          <SettingRow label="默认容量单位"><Select<AppSettings['unit']> aria-label="默认容量单位" disabled={!loaded}
            value={settings.unit} onChange={(unit) => change({unit})} options={options(zh.unit)} /></SettingRow>
          <SettingRow label="默认百分比口径"><Select<AppSettings['percentBasis']> aria-label="默认百分比口径" disabled={!loaded}
            value={settings.percentBasis} onChange={(percentBasis) => change({percentBasis})}
            options={options(zh.percentBasis)} /></SettingRow>
          <SettingRow label="默认排序方式"><Select<AppSettings['defaultSort']> aria-label="默认排序方式" disabled={!loaded}
            value={settings.defaultSort} onChange={(defaultSort) => change({defaultSort})}
            options={options(zh.sort)} /></SettingRow>
          <SettingRow label="默认显示文件"><Switch aria-label="默认显示文件" disabled={!loaded}
            checked={settings.showFiles} onChange={(showFiles) => change({showFiles})} /></SettingRow>
          <SettingRow label="默认展开详情面板"><Switch aria-label="默认展开详情面板" disabled={!loaded}
            checked={settings.inspectorOpen} onChange={(inspectorOpen) => change({inspectorOpen})} /></SettingRow>
        </div>
      </section>
      <section className="settings-section" aria-labelledby="scan-settings">
        <h2 id="scan-settings">扫描与分析行为</h2>
        <div className="settings-group">
          <SettingRow label="每个驱动器保留的完整快照" description="下次成功采集该盘后，自动移除超过上限的旧快照。">
            <Select<number> aria-label="每个驱动器保留的完整快照" disabled={!loaded || active}
              value={settings.snapshotsPerDrive} onChange={(snapshotsPerDrive) => change({snapshotsPerDrive})}
              options={[2, 3, 4, 5, 6, 7, 8].map((value) => ({value, label: value + ' 份'}))} />
          </SettingRow>
          <SettingRow label="定期快照" description={
            (plan ? `已绑定 ${plan.scope}，间隔 ${plan.hours} 小时。` : '默认关闭。') +
            (plan && reason ? `已暂停，${reason}。` : due ? `预计 ${date(due)} 后采集。` : '') +
            '仅在应用内选中绑定的固定卷时执行。查看历史、空间分析、快照对比、任务进行中或有标注草稿时暂停。沿用上方保留上限。'}>
            <Select<number> aria-label="定期快照" disabled={!loaded || active || saving}
              value={matches ? plan.hours : plan ? -1 : 0}
              onChange={hours => change({schedule: hours && target ?
                {scope: target.scope, volumeId: target.volumeId, hours, enabledAt: Date.now()} : null})}
              options={[{value: 0, label: '关闭'},
                ...(!matches && plan ? [{value: -1, label: plan.scope + ' 已启用', disabled: true}] : []),
                ...(target ? [6, 12, 24, 168].map(value => ({value,
                  label: target.scope + (value === 168 ? ' 每周' : ' 每 ' + value + ' 小时')})) : [])]} />
          </SettingRow>
          {draftCount > 0 && <SettingRow label="未保存的标注" description="请先保存或放弃当前卷的草稿，再采集新的快照。">
            <Button onClick={review}>查看 {draftCount} 条草稿</Button>
          </SettingRow>}
          <SettingRow label="采集完成后自动补算缺失目录大小" description="需要 Everything 文件大小索引。">
            <Switch aria-label="采集完成后自动补算缺失目录大小" disabled={!loaded} checked={settings.autoRollupSizes}
              onChange={(autoRollupSizes) => change({autoRollupSizes})} /></SettingRow>
          <SettingRow label="启用基于路径的软件名称推断" description="结合目录、桌面和开始菜单快捷方式、EXE 版本及本机签名推断归属。更改后可重新识别当前快照。">
            <Switch aria-label="启用基于路径的软件名称推断" disabled={!loaded} checked={settings.pathSoftwareInference}
              onChange={(pathSoftwareInference) => change({pathSoftwareInference})} /></SettingRow>
        </div>
      </section>
      <section className="settings-section" ref={connection} aria-labelledby="connection-settings">
        <div className="panel-heading"><h2 id="connection-settings">Everything 连接与诊断</h2>
          <Button type="primary" icon={<Icon name="search" />} loading={diagnosing} onClick={diagnose}>重新诊断</Button>
        </div>
        <dl className="settings-group capability-matrix" aria-busy={diagnosing}>
          <div><dt>连接状态</dt><dd className="capability-state" data-tone={connectionTone}>
            <span className="status-dot" aria-hidden="true" />
            {providerIssue ? '检测失败' : provider ? label(zh.provider, provider.state) : '检测中'}
          </dd></div>
          <div><dt>IPC 请求</dt><dd>{providerIssue ? '请求失败' : provider ? '响应正常' : '等待响应'}</dd></div>
          <div><dt>Everything 版本</dt><dd className="numbers">{provider?.version ?? '--'}</dd></div>
          <div><dt>实例</dt><dd className="numbers">{provider?.instance ?? '--'}</dd></div>
          <div><dt>目录大小索引</dt><dd>{indexed(provider?.folderSize)}</dd></div>
          <div><dt>文件大小索引</dt><dd>{indexed(provider?.fileSize)}</dd></div>
          <div><dt>目录属性索引</dt><dd>{indexed(provider?.attributes)}</dd></div>
          <div><dt>修改日期索引</dt><dd>{indexed(provider?.dateModified)}</dd></div>
          <div><dt>SDK</dt><dd>{!provider ? '--' : provider.sdkLoaded ? '已加载' : '未加载'}</dd></div>
          <div><dt>索引数据库</dt><dd>{provider?.dbLoaded == null ? '未知' : provider.dbLoaded ? '已加载' : '未加载'}</dd></div>
        </dl>
        {(providerIssue || provider?.error) && <p className="notice" role="status">{providerIssue ?? provider?.error?.detail}</p>}
      </section>
      <section className="settings-section" aria-labelledby="local-settings">
        <h2 id="local-settings">维护与本机数据</h2>
        {data.data?.migrationNotice && <p role="status" className="notice">{data.data.migrationNotice}</p>}
        {data.data?.migrationError && <p role="alert" className="notice">{data.data.migrationError}</p>}
        <dl className="settings-group capability-matrix local-data">
          <div><dt>分析缓存</dt><dd className="numbers">{formatBytes(data.data?.cacheBytes ?? null, settings.unit)}</dd></div>
          <div><dt>WebView 缓存</dt><dd className="numbers">{formatBytes(data.data?.webviewBytes ?? null, settings.unit)}</dd></div>
          <div><dt>应用日志</dt><dd className="numbers">{formatBytes(data.data?.logBytes ?? null, settings.unit)}</dd></div>
          <div><dt>数据目录占用</dt><dd className="numbers">{formatBytes(data.data?.managedBytes ?? null, settings.unit)}</dd></div>
          <div className="local-data-path"><dt>数据目录（{data.data?.isDefaultDataDir === false ? '自定义' : '默认'}）</dt>
            <dd className="path">{data.data?.path ?? '--'}</dd></div>
          <div className="local-data-path"><dt>配置目录（用户目录 .dir-lens）</dt>
            <dd className="path">{data.data?.configPath ?? '--'}</dd></div>
          <div className="local-data-path"><dt>自定义规则</dt><dd className="path">{rules.data?.userRulesPath ??
            (data.data ? `${data.data.configPath}\\user-rules.json` : '--')}</dd></div>
        </dl>
        {data.data?.pendingDataDir && <div className="notice" role="status">
          <p>已计划在下次启动时将数据目录迁移至 <span className="path">{data.data.pendingDataDir}</span></p>
          <div className="panel-actions settings-maintenance">
            <Button type="primary" disabled={active || migrating} onClick={() => void api.restartApp()}>立即重启并迁移</Button>
            <Button disabled={active || migrating} onClick={async () => {
              setDirIssue('');
              try {
                const updated = await api.cancelDataDirMigration();
                client.setQueryData(['app-data'], updated);
              } catch (error) {setDirIssue(errorText(error));}
            }}>取消待迁移</Button>
          </div>
        </div>}
        {dirIssue && !proposal && <p className="notice" role="alert">{dirIssue}</p>}
        {data.data?.complete === false && <p className="notice" role="status">部分本机数据无法统计。</p>}
        {data.error && <p className="notice" role="alert">{errorText(data.error)}</p>}
        <div className="panel-actions settings-maintenance">
          <Button icon={<Icon name="folderOpen" />} disabled={active || saving || fixture || pickingDir || !data.data}
            loading={pickingDir} onClick={() => void pickDataDir()}>更改数据目录…</Button>
          {data.data?.isDefaultDataDir === false && <Button disabled={active || saving || fixture || migrating}
            onClick={restoreDefaultDir}>恢复默认目录</Button>}
          <Button icon={<Icon name="apps" />} disabled={active} onClick={refreshSoftware}>刷新本机软件清单</Button>
          <Button icon={<Icon name="rules" />} disabled={!canReclassify || active} onClick={reclassify}>重新识别当前快照</Button>
        </div>
        {history.length > 0 && <div className="settings-danger">
          <Select<number> aria-label="历史快照" placeholder="选择当前驱动器的历史快照"
            disabled={active || clearing} value={selected?.id} onChange={setHistoryId} popupMatchSelectWidth={false}
            options={history.map((entry) => ({value: entry.id, label: snapshotLabel(entry)}))} />
          <Button disabled={active || !selected} onClick={() => {setClearIssue(''); setConfirm(selected);}}>移除所选快照</Button>
        </div>}
        <div className="settings-danger"><Button className="clear-cache" danger disabled={active}
          onClick={() => {setClearIssue(''); setConfirm('all');}}>清除分析缓存</Button>
          <span className="secondary">保留本地标注、应用设置与自定义软件规则。</span>
        </div>
      </section>
      </>}
    </div>
    <Modal title={confirm === 'all' ? '清除分析缓存？' : '移除历史快照？'} open={Boolean(confirm)}
      okText={confirm === 'all' ? '清除缓存' : '移除快照'} cancelText="返回"
      okButtonProps={{danger: true, disabled: active}} confirmLoading={clearing}
      onCancel={() => {if (!clearing) setConfirm(undefined);}} onOk={async () => {
        setClearing(true);
        setClearIssue('');
        try {
          if (confirm === 'all') await clear();
          else if (confirm) await remove(confirm);
          setConfirm(undefined);
        } catch (error) {setClearIssue(errorText(error));}
        finally {setClearing(false);}
      }}>
      {confirm === 'all' ? <p>所有驱动器的目录快照和未保存的草稿将被清除。已保存的标注、应用设置与自定义软件规则会保留。</p> :
        confirm && <><p>{snapshotLabel(confirm)}</p>
          <p>移除后将无法再查阅或对比这份快照。磁盘上的目录、文件和已保存的标注均会保留。</p></>}
      {clearIssue && <p className="notice" role="alert">{clearIssue}</p>}
    </Modal>
    <Modal title={proposal?.isDefault ? '恢复默认数据目录？' : '迁移数据目录？'} open={Boolean(proposal)}
      onCancel={() => {if (!migrating) setProposal(undefined);}}
      footer={[
        <Button key="cancel" disabled={migrating} onClick={() => setProposal(undefined)}>取消</Button>,
        <Button key="later" disabled={migrating || active} loading={migrating}
          onClick={() => void commitMigration(false)}>仅保存，稍后手动重启</Button>,
        <Button key="restart" type="primary" disabled={migrating || active} loading={migrating}
          onClick={() => void commitMigration(true)}>立即重启并迁移</Button>,
      ]}>
      {proposal && <>
        <p><strong>当前目录：</strong><span className="path">{proposal.currentPath}</span></p>
        <p><strong>目标目录：</strong><span className="path">{proposal.targetPath}</span></p>
        <p>预计需要迁移 {formatBytes(proposal.requiredBytes, settings.unit)}
          {proposal.freeBytes && `，目标驱动器可用 ${formatBytes(proposal.freeBytes, settings.unit)}`}。</p>
        <p>重启应用时将自动迁移快照与标注数据库，并重建 WebView 缓存至新目录，随后释放原目录占用；配置文件与自定义规则保留在配置目录。</p>
      </>}
      {dirIssue && <p className="notice" role="alert">{dirIssue}</p>}
    </Modal>
  </main>;
}

function SettingRow({label, description, children}: {label: string; description?: string; children: ReactNode}) {
  return <div className="setting-row"><div><strong>{label}</strong>
    {description && <p className="secondary">{description}</p>}</div><div className="setting-control">{children}</div></div>;
}

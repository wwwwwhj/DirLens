import {Button, Modal, Segmented, Select, Switch} from 'antd';
import {useEffect, useMemo, useRef, useState, type ReactNode} from 'react';
import {useQuery, useQueryClient} from '@tanstack/react-query';
import {api, type AppSettings, type DataDirProposal, type Provider, type Snapshot} from './ipc';
import {Icon, type GridItem} from './Inventory';
import {RulesManager, ruleDraft} from './RulesManager';
import {count, date, errorText, formatBytes, label, options, zh} from './zh';

export function SettingsPage({section, onSectionChange, draftItem, ruleDraftSeq, run, success,
  totalDraftCount, reviewAll, settings, change, loaded, saving, issue, retry, provider, providerIssue, diagnosing,
  diagnose, connectionRequest, active, fixture, canReclassify, refreshSoftware, reclassify, history, remove, clear}: {
  section: 'general' | 'rules'; onSectionChange: (section: 'general' | 'rules') => void;
  draftItem?: GridItem; ruleDraftSeq: number;
  run: (work: () => Promise<unknown>) => Promise<void>; success: (text: string) => void;
  totalDraftCount: number; reviewAll: () => void;
  settings: AppSettings; change: (patch: Partial<AppSettings>) => void; loaded: boolean;
  saving: boolean; issue?: string; retry: () => void; provider?: Provider; providerIssue?: string; diagnosing: boolean;
  diagnose: () => void; connectionRequest: number; active: boolean; fixture?: boolean; canReclassify: boolean;
  history: Snapshot[]; remove: (entry: Snapshot) => Promise<void>;
  refreshSoftware: () => void; reclassify: () => void; clear: () => Promise<void>;
}) {
  const client = useQueryClient();
  const data = useQuery({queryKey: ['app-data'], queryFn: api.data});
  const rules = useQuery({queryKey: ['explanation-rules'], queryFn: api.explanationRules});
  const connection = useRef<HTMLElement>(null);
  const [historyId, setHistoryId] = useState<number>();
  const selected = history.find((entry) => entry.id === historyId);
  const [confirm, setConfirm] = useState<'all' | Snapshot>();
  const snapshotLabel = (entry: Snapshot) =>
    [entry.scope, date(entry.finished ?? entry.started), count(entry.count) + ' 个目录',
      entry.volumeId ? label(zh.state, entry.state) : '旧版'].join(' · ');
  // 编辑器按 initial 的引用识别新草稿，设置页重绘不能覆盖正在编辑的内容。
  const initialRule = useMemo(() => draftItem && ruleDraft(draftItem), [draftItem]);
  const [clearing, setClearing] = useState(false);
  const [clearIssue, setClearIssue] = useState('');
  const [proposal, setProposal] = useState<DataDirProposal>();
  const [pickingDir, setPickingDir] = useState(false);
  const [migrating, setMigrating] = useState(false);
  const [dirIssue, setDirIssue] = useState('');
  const pickDataDir = async () => {
    if (totalDraftCount > 0) {reviewAll(); return;}
    setDirIssue('');
    setPickingDir(true);
    try {
      const picked = await api.pickDataDirectory();
      if (picked) setProposal(picked);
    } catch (error) {setDirIssue(errorText(error));}
    finally {setPickingDir(false);}
  };
  const restoreDefaultDir = () => {
    if (totalDraftCount > 0) {reviewAll(); return;}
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
    if (restartNow && totalDraftCount > 0) {setProposal(undefined); reviewAll(); return;}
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
      {section === 'rules' ? <RulesManager key={ruleDraftSeq} embedded initial={initialRule} active={active}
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
        <h2 id="scan-settings">采集与分析行为</h2>
        <div className="settings-group">
          <SettingRow label="每个驱动器保留的完整快照" description="下次成功采集该盘后，自动移除超过上限的旧快照。">
            <Select<number> aria-label="每个驱动器保留的完整快照" disabled={!loaded || active}
              value={settings.snapshotsPerDrive} onChange={(snapshotsPerDrive) => change({snapshotsPerDrive})}
              options={[2, 3, 4, 5, 6, 7, 8].map((value) => ({value, label: value + ' 份'}))} />
          </SettingRow>
          {totalDraftCount > 0 && <SettingRow label="未保存的标注" description="查看所有驱动器的草稿。原卷未连接时可以单独放弃草稿。">
            <Button onClick={reviewAll}>查看 {totalDraftCount} 条草稿</Button>
          </SettingRow>}
          <SettingRow label="启用基于路径的软件名称推断" description="根据索引中的路径推断软件归属，不读取快捷方式或程序文件。更改后可重新识别当前快照。">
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
          <div><dt>快照数据库及缓存</dt><dd className="numbers">{formatBytes(data.data?.cacheBytes ?? null, settings.unit)}</dd></div>
          <div><dt>应用日志</dt><dd className="numbers">{formatBytes(data.data?.logBytes ?? null, settings.unit)}</dd></div>
          <div className="local-data-path"><dt>数据与配置目录（{data.data?.isFallback ? '临时' : data.data?.isDefaultDataDir === false ? '自定义' : '默认'}）</dt>
            <dd className="path">{data.data?.path ?? '--'}</dd></div>
          <div className="local-data-path"><dt>启动指引目录（用户目录 .dir-lens）</dt>
            <dd className="path">{data.data?.configPath ?? '--'}</dd></div>
          <div className="local-data-path"><dt>自定义规则</dt><dd className="path">{rules.data?.userRulesPath ??
            (data.data ? `${data.data.path}\\user-rules.json` : '--')}</dd></div>
        </dl>
        {data.data?.pendingDataDir && <div className="notice" role="status">
          <p>下次启动时将尝试把原数据迁移至 <span className="path">{data.data.pendingDataDir}</span></p>
          <div className="panel-actions settings-maintenance">
            <Button type="primary" disabled={active || migrating || saving} onClick={() => {
              if (totalDraftCount > 0) {reviewAll(); return;}
              void run(() => api.restartApp());
            }}>{data.data.migrationError ? '重启并重试迁移' : '立即重启并迁移'}</Button>
            <Button disabled={active || migrating || saving} onClick={async () => {
              setMigrating(true);
              setDirIssue('');
              try {
                const updated = await api.cancelDataDirMigration();
                client.setQueryData(['app-data'], updated);
              } catch (error) {setDirIssue(errorText(error));}
              finally {setMigrating(false);}
            }}>取消待迁移</Button>
          </div>
        </div>}
        {dirIssue && !proposal && <p className="notice" role="alert">{dirIssue}</p>}
        {data.error && <p className="notice" role="alert">{errorText(data.error)}</p>}
        <div className="panel-actions settings-maintenance">
          <Button icon={<Icon name="folderOpen" />} disabled={active || saving || fixture || pickingDir || !data.data || data.data.isFallback}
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
        <Button key="later" disabled={migrating || active || saving} loading={migrating}
          onClick={() => void commitMigration(false)}>仅保存，稍后手动重启</Button>,
        <Button key="restart" type="primary" disabled={migrating || active || saving} loading={migrating}
          onClick={() => void commitMigration(true)}>立即重启并迁移</Button>,
      ]}>
      {proposal && <>
        <p><strong>当前目录：</strong><span className="path">{proposal.currentPath}</span></p>
        <p><strong>目标目录：</strong><span className="path">{proposal.targetPath}</span></p>
        <p>预计需要迁移 {formatBytes(proposal.requiredBytes, settings.unit)}
          {proposal.freeBytes && `，目标驱动器可用 ${formatBytes(proposal.freeBytes, settings.unit)}`}。</p>
        <p>重启后将迁移数据库、应用设置、自定义规则和日志，并在新位置重建 WebView 缓存。迁移成功且核实原目录身份后，应用才会清理旧数据。</p>
      </>}
      {dirIssue && <p className="notice" role="alert">{dirIssue}</p>}
    </Modal>
  </main>;
}

function SettingRow({label, description, children}: {label: string; description?: string; children: ReactNode}) {
  return <div className="setting-row"><div><strong>{label}</strong>
    {description && <p className="secondary">{description}</p>}</div><div className="setting-control">{children}</div></div>;
}

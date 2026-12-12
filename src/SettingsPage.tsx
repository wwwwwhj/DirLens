import {Button, Modal, Select, Switch} from 'antd';
import {useEffect, useRef, useState, type ReactNode} from 'react';
import {useQuery} from '@tanstack/react-query';
import {api, type AppSettings, type Provider} from './ipc';
import {Icon} from './Inventory';
import {errorText, formatBytes, label, options, zh} from './zh';

export const defaultSettings: AppSettings = {
  theme: 'system', unit: 'auto', percentBasis: 'parent', defaultSort: 'largest',
  showFiles: true, inspectorOpen: true, snapshotsPerDrive: 3, autoRollupSizes: true, pathSoftwareInference: true,
};

export function SettingsPage({settings, change, loaded, saving, issue, retry, provider, providerIssue, diagnosing,
  diagnose, connectionRequest, active, canReclassify, refreshSoftware, reclassify, clear}: {
  settings: AppSettings; change: (patch: Partial<AppSettings>) => void; loaded: boolean;
  saving: boolean; issue?: string; retry: () => void; provider?: Provider; providerIssue?: string; diagnosing: boolean;
  diagnose: () => void; connectionRequest: number; active: boolean; canReclassify: boolean;
  refreshSoftware: () => void; reclassify: () => void; clear: () => Promise<void>;
}) {
  const data = useQuery({queryKey: ['app-data'], queryFn: api.data});
  const rules = useQuery({queryKey: ['explanation-rules'], queryFn: api.explanationRules});
  const connection = useRef<HTMLElement>(null);
  const [confirm, setConfirm] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [clearIssue, setClearIssue] = useState('');
  useEffect(() => {
    if (connectionRequest) connection.current?.scrollIntoView({block: 'start'});
  }, [connectionRequest]);
  const indexed = (value?: boolean | null) => value == null ? '未知' : value ? '已索引' : '未索引';
  const connectionTone = providerIssue ? 'error' : !provider || ['loading', 'busy'].includes(provider.state) ? 'pending' :
    ['ready', 'fixture'].includes(provider.state) ? 'ready' : 'error';
  return <main className="maintenance settings-page settings-view" aria-label="应用设置">
    <div className="maintenance-content">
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
          <div><dt>SDK</dt><dd>{!provider ? '--' : provider.sdkLoaded ? '已加载' : '未加载'}</dd></div>
          <div><dt>索引数据库</dt><dd>{provider?.dbLoaded == null ? '未知' : provider.dbLoaded ? '已加载' : '未加载'}</dd></div>
        </dl>
        {(providerIssue || provider?.error) && <p className="notice" role="status">{providerIssue ?? provider?.error?.detail}</p>}
      </section>
      <section className="settings-section" aria-labelledby="local-settings">
        <h2 id="local-settings">维护与本机数据</h2>
        <dl className="settings-group capability-matrix local-data">
          <div><dt>分析缓存</dt><dd className="numbers">{formatBytes(data.data?.cacheBytes ?? null, settings.unit)}</dd></div>
          <div><dt>应用日志</dt><dd className="numbers">{formatBytes(data.data?.logBytes ?? null, settings.unit)}</dd></div>
          <div><dt>本机数据占用</dt><dd className="numbers">{formatBytes(data.data?.managedBytes ?? null, settings.unit)}</dd></div>
          <div className="local-data-path"><dt>数据目录</dt><dd className="path">{data.data?.path ?? '--'}</dd></div>
          <div className="local-data-path"><dt>自定义规则</dt><dd className="path">{rules.data?.userRulesPath ??
            (data.data ? `${data.data.path}\\user-rules.json` : '--')}</dd></div>
        </dl>
        {data.data?.complete === false && <p className="notice" role="status">部分本机数据无法统计。</p>}
        {data.error && <p className="notice" role="alert">{errorText(data.error)}</p>}
        <div className="panel-actions settings-maintenance">
          <Button icon={<Icon name="apps" />} disabled={active} onClick={refreshSoftware}>刷新本机软件清单</Button>
          <Button icon={<Icon name="rules" />} disabled={!canReclassify || active} onClick={reclassify}>重新识别当前快照</Button>
        </div>
        <div className="settings-danger"><Button className="clear-cache" danger disabled={active}
          onClick={() => {setClearIssue(''); setConfirm(true);}}>清除分析缓存</Button>
          <span className="secondary">保留本地标注、应用设置与自定义软件规则。</span>
        </div>
      </section>
    </div>
    <Modal title="清除分析缓存？" open={confirm} okText="清除缓存" cancelText="返回"
      okButtonProps={{danger: true, disabled: active}} confirmLoading={clearing}
      onCancel={() => {if (!clearing) setConfirm(false);}} onOk={async () => {
        setClearing(true);
        setClearIssue('');
        try {await clear(); setConfirm(false);} catch (error) {setClearIssue(errorText(error));}
        finally {setClearing(false);}
      }}>
      <p>所有驱动器的目录快照和未保存的草稿将被清除。已保存的标注、应用设置与自定义软件规则会保留。</p>
      {clearIssue && <p className="notice" role="alert">{clearIssue}</p>}
    </Modal>
  </main>;
}

function SettingRow({label, description, children}: {label: string; description?: string; children: ReactNode}) {
  return <div className="setting-row"><div><strong>{label}</strong>
    {description && <p className="secondary">{description}</p>}</div><div className="setting-control">{children}</div></div>;
}

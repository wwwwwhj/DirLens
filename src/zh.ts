import type {Level, Purpose, Strategy} from './ipc';

export const zh = {
  purpose: {program: '程序', configuration: '配置', user_data: '用户数据', dependency_store: '依赖存储', build_output: '构建产物', cache: '缓存', log: '日志', temporary: '临时数据', installer_recovery: '安装恢复', mixed: '混合用途', unknown: '未知'} satisfies Record<Purpose, string>,
  level: {strong_evidence: '强证据', supported: '有据支持', heuristic: '弱线索', conflicting: '存在冲突', unknown: '未知'} satisfies Record<Level, string>,
  strategy: {protected: '保护范围', official_tool_only: '如需维护，请使用官方工具', manual_review: '建议人工核对', explain_only: '只读说明'} satisfies Record<Strategy, string>,
  state: {complete: '采集完成', collecting: '采集中 · 数据仍在增加', cancelled: '已取消 · 部分数据', partial: '部分数据', failed: '失败 · 部分数据', interrupted: '已中断 · 部分数据'},
  provider: {ready: '已连接', fixture: '开发模式 · 合成数据', loading: '索引加载中', disconnected: '默认实例未连接', sdk_missing: 'SDK 资源缺失', sdk_load: 'SDK 加载失败', faulted: 'SDK 已隔离', unsupported: '客户端版本过低', busy: 'SDK 任务进行中', unavailable: 'IPC 不可用'},
  access: {accessible: '允许读取目录身份', denied: '访问受限', not_found: '当前磁盘上未找到', unavailable: '当前访问状态未知', identity_unknown: '目录身份未知'},
  coverage: '覆盖当前 Everything 索引可见范围。排除项、未索引卷和采集期间的变化可能造成缺项。',
  size: {indexed: '索引逻辑大小', not_indexed: '大小未索引', unavailable: '结果未返回大小'},
  evidence: {known_folder: '系统已知目录', rule: '用途规则', software: '软件登记', name_hint: '名称线索', user: '用户标注'},
};
export const label = (dict: Record<string, string>, value: string) => dict[value] ?? value;
export const date = (value: number) => new Intl.DateTimeFormat('zh-CN', {dateStyle: 'short', timeStyle: 'medium'}).format(value);
export const count = (value: number) => new Intl.NumberFormat('zh-CN').format(value);
export function bytes(value: string) {
  const n = BigInt(value);
  for (const [threshold, unit] of [[1073741824n, 'GiB'], [1048576n, 'MiB'], [1024n, 'KiB']] as const) {
    if (n >= threshold) return `${(Number(n * 10n / threshold) / 10).toLocaleString('zh-CN')} ${unit}`;
  }
  return `${n} B`;
}
export function errorText(issue: unknown) {
  if (issue && typeof issue === 'object' && 'detail' in issue && typeof issue.detail === 'string') return issue.detail;
  return String(issue);
}

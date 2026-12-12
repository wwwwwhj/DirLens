import type {
  CleanupItemState, Deletability, JunkClass, Level, Purpose, RiskLevel, SoftwareCategory, Strategy,
  MatchType, PercentBasis, Sort, SystemScope, Unit,
} from './ipc';
export type {PercentBasis, Unit} from './ipc';

export const zh = {
  purpose: {
    program: '程序',
    configuration: '配置',
    user_data: '用户数据',
    dependency_store: '依赖存储',
    build_output: '构建产物',
    cache: '缓存',
    log: '日志',
    temporary: '临时数据',
    installer_recovery: '安装恢复',
    mixed: '混合用途',
    unknown: '未知',
  } satisfies Record<Purpose, string>,
  level: {
    strong_evidence: '强证据',
    supported: '有据支持',
    heuristic: '弱线索',
    conflicting: '存在冲突',
    unknown: '未知',
  } satisfies Record<Level, string>,
  sort: {
    largest: '占用从大到小', smallest: '占用从小到大',
    name: '名称 A→Z', name_desc: '名称 Z→A', deletability: '可清理优先',
  } satisfies Record<Sort, string>,
  unit: {auto: '自动', GB: 'GB', MB: 'MB', KB: 'KB', B: 'B'} satisfies Record<Unit, string>,
  percentBasis: {parent: '占父目录', volume: '占磁盘已用'} satisfies Record<PercentBasis, string>,
  matchType: {
    root_path: '已知根目录 + 路径', path_segment: '连续路径段', path_prefix: '绝对路径前缀',
  } satisfies Record<MatchType, string>,
  strategy: {
    protected: '保护范围',
    official_tool_only: '如需维护，请使用官方工具',
    manual_review: '建议人工核对',
    explain_only: '只读说明',
  } satisfies Record<Strategy, string>,
  systemScope: {
    system_core: '系统核心',
    system_component: '系统组件',
    third_party: '第三方软件',
    user_content: '用户内容',
    unknown: '未知',
  } satisfies Record<SystemScope, string>,
  junkClass: {
    core_data: '核心数据',
    program_files: '程序本体',
    user_content: '用户内容',
    junk: '垃圾',
    suspected_junk: '疑似垃圾',
    rebuildable_cache: '可重建缓存',
    log_temp: '日志或临时文件',
    unknown: '未知',
  } satisfies Record<JunkClass, string>,
  deletability: {
    do_not_delete: '不可删除',
    deletable: '可清理',
    conditional_delete: '条件可删',
    official_tool_only: '仅限官方工具',
    unknown: '待评估',
  } satisfies Record<Deletability, string>,
  riskLevel: {
    none: '无',
    low: '低',
    medium: '中',
    high: '高',
    critical: '严重',
  } satisfies Record<RiskLevel, string>,
  softwareCategory: {
    system: '系统',
    browser: '浏览器',
    communication: '通讯',
    office: '办公',
    development: '开发',
    media: '影音创意',
    game: '游戏',
    driver: '驱动',
    security: '安全',
    cloud_drive: '网盘',
    utility: '工具',
    other: '其他',
    unknown: '未知',
  } satisfies Record<SoftwareCategory, string>,
  state: {
    complete: '采集完成',
    collecting: '采集中 · 数据仍在增加',
    cancelled: '已取消 · 部分数据',
    partial: '部分数据',
    failed: '失败 · 部分数据',
    interrupted: '已中断 · 部分数据',
  },
  cleanupState: {
    recycled_verified: '已核实移入回收站',
    skipped: '已跳过',
    failed: '失败',
    cancelled: '已取消',
    unknown: '未能核实',
  } satisfies Record<CleanupItemState, string>,
  cleanupReason: {
    cancelled: '已取消', volume_changed: '磁盘已变化', database_busy: '缓存正忙', database: '缓存读取失败',
    protected: '保护目录', conflict: '归因冲突', annotation: '用户标注排除',
    outside_rule: '路径不在规则范围', unknown: '用途未知', locked_or_unreadable: '占用或无法访问',
    special_file: '特殊文件或链接', unreadable: '元数据不可用', not_owner: '当前用户不是所有者',
    retained: '达到保留条件', duplicate: '重复文件', other_file: '其他文件',
    scan_limit: '目录超出检查上限', file_limit: '超出单份计划上限',
    unsupported_volume: '卷类型未支持', case_sensitive: '目录区分大小写',
    in_use: '文件正在使用', missing: '文件已不存在', identity_changed: '文件身份或元数据已变化',
    recycle_unavailable: 'Windows 未授权回收此项', recycle_evidence_missing: '缺少回收站项证据',
    recycle_capacity_unknown: '无法确认回收站配额，请在回收站属性中为该卷设置自定义大小后重试',
    recycle_capacity: '回收站剩余配额不足', recycle_settings: '无法核对回收站设置',
    plan_expired: '计划已过期', plan_snapshot_stale: '快照已变化', cleanup_init: '无法初始化回收任务',
  },
  provider: {
    reply_window: '无法创建索引回复窗口',
    ready: '已连接',
    fixture: '开发模式 · 合成数据',
    loading: '索引加载中',
    disconnected: '默认实例未连接',
    sdk_missing: 'SDK 资源缺失',
    sdk_load: 'SDK 加载失败',
    faulted: 'SDK 已隔离',
    unsupported: '客户端版本过低',
    busy: 'SDK 任务进行中',
    unavailable: 'IPC 不可用',
  },
  access: {
    accessible: '允许读取目录身份',
    denied: '访问受限',
    not_found: '当前磁盘上未找到',
    unavailable: '当前访问状态未知',
    identity_unknown: '目录身份未知',
  },
  coverage: '覆盖当前 Everything 索引可见范围。排除项、未索引卷和采集期间的变化可能造成缺项。',
  size: {indexed: '索引逻辑大小', rolled_up: '从文件索引汇总', partial: '部分估算，可能未计入全部文件', not_indexed: '大小未索引'},
  sizeSource: {
    everything_folder_index: 'Everything 目录索引',
    everything_file_rollup: 'Everything 文件汇总',
    none: '目录大小未知',
  },
  evidence: {
    known_folder: '系统已知目录',
    custom_rule: '自定义规则',
    path_software: '路径识别',
    rule: '用途规则',
    software: '软件登记',
    exe_product: '程序版本信息',
    shortcut: '快捷方式目标',
    code_signer: '签名发布者',
    name_hint: '名称线索',
    heuristic: '路径启发式',
    user: '用户标注',
  },
};
export const label = (dict: Record<string, string>, value: string) => dict[value] ?? value;
const dateTime = new Intl.DateTimeFormat('zh-CN', {dateStyle: 'short', timeStyle: 'medium'});
export const date = (value: number) => dateTime.format(value);
const integer = new Intl.NumberFormat('zh-CN');
export const count = (value: number | bigint) => integer.format(value);
const divisors = {GB: 1024n ** 3n, MB: 1024n ** 2n, KB: 1024n, B: 1n};
export function options<T extends string>(dict: Record<T, string>) {
  return (Object.keys(dict) as T[]).map((value) => ({value, label: dict[value]}));
}

export function ownerLevel(level: Level, candidateId?: string, pathEvidence = false) {
  return level === 'heuristic' && (candidateId?.startsWith('path:') || pathEvidence) ?
    zh.evidence.path_software : zh.level[level];
}

function decimal(numerator: bigint, denominator: bigint) {
  const rounded = (numerator * 100n + denominator / 2n) / denominator;
  if (rounded === 0n && numerator > 0n) return '<0.01';
  return `${count(rounded / 100n)}.${String(rounded % 100n).padStart(2, '0')}`;
}

export function formatBytes(value: string | null, unit: Unit = 'auto') {
  if (value === null) return '--';
  const raw = BigInt(value);
  const n = raw < 0n ? -raw : raw;
  const target = unit === 'auto' ?
    (Object.keys(divisors) as (keyof typeof divisors)[]).find((key) => n >= divisors[key]) ?? 'B' :
    unit;
  return `${raw < 0n ? '-' : ''}${target === 'B' ? count(n) : decimal(n, divisors[target])} ${target}`;
}

export function formatPercent(part: string | null, total: string | null) {
  if (part === null || total === null || BigInt(total) === 0n) return '--';
  return `${decimal(BigInt(part) * 100n, BigInt(total))}%`;
}

export function percentWidth(part: string | null, total: string | null) {
  if (part === null || total === null || BigInt(total) <= 0n || BigInt(part) <= 0n) return 0;
  const ratio = BigInt(part) * 10_000n / BigInt(total);
  return Number(ratio > 10_000n ? 10_000n : ratio) / 100;
}

export function percentHint(part: string | null, total: string | null, basis: string) {
  if (part === null) return '此项大小未索引';
  if (total === null) return `${basis}大小未知，无法计算占比`;
  if (BigInt(total) === 0n) return `${basis}大小为 0，无法计算占比`;
  return undefined;
}
export function errorText(issue: unknown) {
  if (issue && typeof issue === 'object' && 'detail' in issue && typeof issue.detail === 'string') {
    return issue.detail;
  }
  return issue instanceof Error ? issue.message : String(issue);
}

import type {
  Deletability, JunkClass, Level, Purpose, RiskLevel, SoftwareCategory, Strategy,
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
    newest: '修改日期从新到旧', oldest: '修改日期从旧到新',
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
    conditional_delete: '需核对条件',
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
    // 旧快照保留采集时的证据，阅读时不再访问对应文件。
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
export function shortDate(value: number | null) {
  if (value === null) return '--';
  const d = new Date(value);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}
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

export type AttributeBadge = {tone: string; label: string; title: string};

export function decodeAttributeFlags(attrs: number | null) {
  if (attrs === null) {
    return {
      cloudPlaceholder: false, cloudPartial: false, sparse: false, compressed: false,
      reparsePoint: false, offline: false, hidden: false, system: false, readonly: false,
      badges: [] as AttributeBadge[],
    };
  }
  const recallOnOpen = (attrs & 0x40000) !== 0;
  const recallOnData = (attrs & 0x400000) !== 0;
  const offline = (attrs & 0x1000) !== 0;
  const cloudPlaceholder = recallOnOpen || (recallOnData && offline);
  const cloudPartial = !cloudPlaceholder && recallOnData;
  const sparse = (attrs & 0x200) !== 0;
  const compressed = (attrs & 0x800) !== 0;
  const reparsePoint = (attrs & 0x400) !== 0;
  const hidden = (attrs & 0x2) !== 0;
  const system = (attrs & 0x4) !== 0;
  const readonly = (attrs & 0x1) !== 0;
  const badges: AttributeBadge[] = [];
  if (cloudPlaceholder) {
    badges.push({
      tone: 'attr-cloud', label: '云占位',
      title: '云端占位符（如 OneDrive 按需文件），无法从索引大小判断本地占用或可释放空间。',
    });
  } else if (cloudPartial) {
    badges.push({
      tone: 'attr-cloud', label: '按需缓存',
      title: '部分本地化的云盘文件：实际本地分配可能小于逻辑大小。',
    });
  }
  if (reparsePoint) {
    badges.push({
      tone: 'attr-reparse', label: '重解析点',
      title: '包含符号链接或目录联接（Junction），删除或操作可能影响真实目标路径。',
    });
  }
  if (sparse) {
    badges.push({
      tone: 'attr-sparse', label: '稀疏',
      title: 'NTFS 稀疏文件（常见于 WSL/虚拟机磁盘），实际物理占用可能远小于逻辑大小。',
    });
  }
  if (compressed) {
    badges.push({
      tone: 'attr-sparse', label: '压缩',
      title: 'NTFS 透明压缩文件，实际物理占用通常小于逻辑大小。',
    });
  }
  return {cloudPlaceholder, cloudPartial, sparse, compressed, reparsePoint, offline, hidden, system, readonly, badges};
}

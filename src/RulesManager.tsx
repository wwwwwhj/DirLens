import {Button, Checkbox, Input, Modal, Select, Segmented, Switch, Table} from 'antd';
import {useEffect, useMemo, useRef, useState, type ReactNode} from 'react';
import {useQuery, useQueryClient} from '@tanstack/react-query';
import {api, type Attribution, type BuiltinRuleView, type CustomRule, type SoftwareCategory} from './ipc';
import {Icon, Pill, type GridItem} from './Inventory';
import {count, errorText, label, options, ownerLevel, zh} from './zh';

const roots = [
  'DriveRoot', 'Windows', 'System', 'ProgramFiles', 'ProgramFilesX86', 'ProgramData',
  'LocalAppData', 'LocalLowAppData', 'RoamingAppData', 'UserProfile', 'Public',
  'Documents', 'Downloads', 'Desktop', 'Pictures', 'Videos', 'Music', 'Temp',
];
const emptyRule: CustomRule = {
  id: '', updatedAt: 0, enabled: true, softwareName: '', softwareCategory: 'unknown',
  matchType: 'root_path', root: 'LocalAppData', pattern: '', applyToChildren: true,
  purpose: 'unknown', systemScope: 'third_party', junkClass: 'unknown', deletability: 'unknown',
  riskLevel: 'medium', summary: '', impact: '', precondition: null,
};
const ruleFields = ({softwareCategory, purpose, systemScope, junkClass, deletability, riskLevel,
  summary, impact, precondition}: Attribution | BuiltinRuleView) =>
  ({softwareCategory, purpose, systemScope, junkClass, deletability, riskLevel, summary, impact, precondition});

export function ruleDraft(item: GridItem): CustomRule {
  const attribution = item.entry.attribution;
  return {
    ...emptyRule, ...ruleFields(attribution),
    softwareName: attribution.candidates[0]?.name ?? '',
    matchType: 'path_prefix', root: null, pattern: item.entry.path,
    applyToChildren: item.kind === 'directory',
  };
}

type RuleRow = {
  key: string; name: string; match: string; kind: string; rule: BuiltinRuleView | CustomRule;
};
const custom = (rule: RuleRow['rule']): rule is CustomRule => 'matchType' in rule;

export function RulesManager({embedded, initial, active, canReclassify, reclassify, run, success}: {
  embedded?: boolean; initial?: CustomRule; active: boolean; canReclassify: boolean; reclassify: () => void;
  run: (work: () => Promise<unknown>) => Promise<void>; success: (text: string) => void;
}) {
  const client = useQueryClient();
  const [preview, setPreview] = useState<RuleRow>();
  const list = useQuery({queryKey: ['explanation-rules'], queryFn: api.explanationRules});
  const reload = () => client.invalidateQueries({queryKey: ['explanation-rules']});
  const [search, setSearch] = useState('');
  const [source, setSource] = useState<'all' | 'custom' | 'builtin'>('all');
  const [category, setCategory] = useState<SoftwareCategory>();
  const editorSeq = useRef(0);
  const [editor, setEditor] = useState<{key: number; rule: CustomRule; hint?: string} | undefined>(
    initial ? {key: ++editorSeq.current, rule: initial} : undefined,
  );
  useEffect(() => {
    if (initial) setEditor({key: ++editorSeq.current, rule: initial});
  }, [initial]);
  const downloadUrl = useRef<string | null>(null);
  useEffect(() => () => {
    if (downloadUrl.current) URL.revokeObjectURL(downloadUrl.current);
  }, []);
  const [deleting, setDeleting] = useState<CustomRule>();
  const [working, setWorking] = useState(false);
  const [transfer, setTransfer] = useState<'import' | 'export'>();
  const [json, setJson] = useState('');
  const [replace, setReplace] = useState(false);
  const [problem, setProblem] = useState('');
  const [exporting, setExporting] = useState(false);
  const [readingFile, setReadingFile] = useState(false);
  const query = search.trim().toLowerCase();
  const rows = useMemo<RuleRow[]>(() => [
    ...(source === 'builtin' ? [] : (list.data?.custom ?? []).map((rule) => ({
      key: `custom:${rule.id}`, name: rule.softwareName,
      match: rule.root ? `${rule.root}/${rule.pattern}` : rule.pattern,
      kind: zh.matchType[rule.matchType], rule,
    }))),
    ...(source === 'custom' ? [] : (list.data?.builtin ?? []).map((rule) => ({
      key: `builtin:${rule.id}`, name: rule.owner ?? '未指定软件',
      match: [rule.root, ...rule.parts].join('/'),
      kind: `${{exact: '精确', wildcard: '通配路径', prefix: '前缀', explain_subtree: '说明子树'}[rule.mode]}${rule.file ? ' · 文件' : ''}`, rule,
    }))),
  ].filter(({rule, name, match}) => (!category || rule.softwareCategory === category) &&
    (!query || [name, match, rule.id, rule.summary].some((value) => value.toLowerCase().includes(query)))), [source, list.data, category, query]);
  function copy(rule: BuiltinRuleView) {
    const wildcard = rule.parts.includes('*');
    setEditor({
      key: ++editorSeq.current,
      rule: {...emptyRule, ...ruleFields(rule), softwareName: rule.owner ?? '', root: rule.root,
        pattern: wildcard ? '' : rule.parts.join('/'),
        applyToChildren: rule.mode === 'prefix' || rule.mode === 'explain_subtree'},
      hint: wildcard ? `原规则 ${rule.parts.join('/')} 含通配符。请填写一条具体路径。` :
        !rule.parts.length ? '请选择该根目录下的一条具体路径。' : undefined,
    });
  }
  const updateEnabled = (rule: CustomRule, enabled: boolean) => void run(async () => {
    setWorking(true);
    try {
      await api.saveCustomRule({...rule, enabled});
      await reload();
      success(enabled ? '规则已启用' : '规则已停用');
    } finally {setWorking(false);}
  });
  const openImport = () => {setJson(''); setReplace(false); setProblem(''); setTransfer('import');};
  const openExport = () => void run(async () => {
    setExporting(true);
    try {setJson(await api.exportCustomRules()); setProblem(''); setTransfer('export');}
    finally {setExporting(false);}
  });
  const download = () => {
    if (downloadUrl.current) URL.revokeObjectURL(downloadUrl.current);
    const url = URL.createObjectURL(new Blob([json], {type: 'application/json;charset=utf-8'}));
    downloadUrl.current = url;
    const link = document.createElement('a');
    link.href = url;
    link.download = 'user-rules.json';
    document.body.appendChild(link);
    link.click();
    link.remove();
  };
  const content = <>
    <div className="rules-toolbar">
      <div className="rules-tools">
        <Input className="search rules-search" prefix={<Icon name="search" />} allowClear
          aria-label="搜索规则" placeholder="搜索软件名、规则或路径" value={search}
          onChange={(event) => setSearch(event.target.value)} />
        <Segmented<'all' | 'custom' | 'builtin'> aria-label="规则来源" value={source} onChange={setSource}
          options={options({all: '全部', custom: '自定义规则', builtin: '内置规则'})} />
        <Select<SoftwareCategory> aria-label="软件分类" allowClear placeholder="全部软件分类"
          value={category} onChange={setCategory} options={options(zh.softwareCategory)} />
      </div>
      <div className="panel-actions rules-operations">
        <Button type="primary" icon={<Icon name="rules" />} onClick={() => setEditor({key: ++editorSeq.current, rule: {...emptyRule}})}>新增规则</Button>
        <Button onClick={openImport}>导入 JSON</Button>
        <Button icon={<Icon name="export" />} loading={exporting} onClick={openExport}>导出 JSON</Button>
        <Button className="reclassify-button" disabled={active || !canReclassify}
          title={canReclassify ? undefined : '选择一个完整快照后可重新识别'}
          onClick={reclassify}>重新识别当前快照</Button>
      </div>
    </div>
    <PathTester />
    <div className="rules-caption">
      <span>{count(rows.length)} 条规则</span>
      {list.data && <span title={list.data.userRulesPath}>内置规则版本 {list.data.ruleVersion}</span>}
    </div>
    {list.error && <div className="panel-actions notice" role="alert">
      {errorText(list.error)} <Button size="small" onClick={() => void list.refetch()}>重试读取</Button>
    </div>}
    <Table<RuleRow> rowKey="key" size="small" tableLayout="fixed" className="rules-table" loading={list.isPending}
      dataSource={rows} pagination={{pageSize: 15, showSizeChanger: false}}
      locale={{emptyText: '没有符合筛选条件的规则'}}
      columns={[
        {title: '软件与匹配规则', key: 'match', width: '36%', render: (_, row) => <>
          <div className="rule-identity"><strong className="rule-name">{row.name}</strong>
            <Pill value={custom(row.rule) ? 'deletable' : 'system_component'}>
              {custom(row.rule) ? '自定义' : '内置'}
            </Pill>
          </div>
          <span className="rule-path" title={row.match}>{row.match}</span>
          <small className="secondary">{row.kind}</small>
        </>},
        {title: '分类与建议', key: 'category', width: 112, render: (_, {rule}) => <>
          <div>{zh.softwareCategory[rule.softwareCategory]}<small className="secondary">{zh.purpose[rule.purpose]}</small></div>
          <Pill value={rule.deletability}>{zh.deletability[rule.deletability]}</Pill>
        </>},
        {title: '说明', key: 'summary', render: (_, row) =>
          <button className="rule-preview" aria-label={'查看完整说明 · ' + row.name} onClick={() => setPreview(row)}>
            <span className="rule-summary">{row.rule.summary || '查看详情'}</span>
          </button>},
        {title: '操作', key: 'actions', width: 164, render: (_, {rule}) => <div className="rule-actions">
          {custom(rule) ? <>
            <Switch size="small" aria-label={`启用 ${rule.softwareName}`} checked={rule.enabled}
              disabled={working} onChange={(enabled) => updateEnabled(rule, enabled)} />
            <Button size="small" type="text" onClick={() => setEditor({key: ++editorSeq.current, rule})}>编辑</Button>
            <Button size="small" type="text" aria-label={`复制 ${rule.softwareName}`} onClick={() => setEditor({
              key: ++editorSeq.current,
              rule: {...rule, id: '', updatedAt: 0},
            })}>复制</Button>
            <Button size="small" type="text" danger onClick={() => {setProblem(''); setDeleting(rule);}}>删除</Button>
          </> : <Button size="small" onClick={() => copy(rule)}>复制为自定义</Button>}
        </div>},
      ]} />
    {editor && <RuleEditor key={editor.key} draft={editor.rule} hint={editor.hint} close={() => setEditor(undefined)}
      saved={() => {setEditor(undefined); void reload(); success('软件解释已保存');}} />}
    {preview && <Modal title={preview.name} open onCancel={() => setPreview(undefined)} footer={null}>
      <dl className="rule-detail">
        <dt>{preview.kind}</dt><dd className="rule-path">{preview.match}</dd>
        <dt>目录说明</dt><dd>{preview.rule.summary}</dd>
        <dt>删除影响</dt><dd>{preview.rule.impact}</dd>
        <dt>维护前提</dt><dd>{preview.rule.precondition || '没有额外维护说明'}</dd>
      </dl>
    </Modal>}
    {deleting && <Modal className="rule-modal" title="删除自定义规则？" open okText="删除规则" cancelText="返回"
      okButtonProps={{danger: true}} confirmLoading={working}
      onCancel={() => {if (!working) setDeleting(undefined);}} onOk={async () => {
        setWorking(true);
        setProblem('');
        try {await api.deleteCustomRule(deleting.id); setDeleting(undefined); await reload(); success('规则已删除');}
        catch (error) {setProblem(errorText(error));} finally {setWorking(false);}
      }}>
      <p>删除「{deleting.softwareName}」的规则后，新识别结果将使用其余匹配规则。</p>
      {problem && <p role="alert" className="notice rule-issue">{problem}</p>}
    </Modal>}
    {transfer && <Modal className="rule-modal rule-transfer" title={transfer === 'import' ? '导入自定义规则' : '导出自定义规则'}
      open width={670} confirmLoading={working} onCancel={() => {if (!working && !readingFile) setTransfer(undefined);}}
      okText="导入规则" cancelText="返回" okButtonProps={{danger: replace, disabled: readingFile || !json.trim()}}
      footer={transfer === 'export' ? <div className="panel-actions transfer-actions">
        <Button onClick={() => void run(async () => {await navigator.clipboard.writeText(json); success('已复制规则 JSON');})}>
          复制 JSON</Button><Button type="primary" onClick={download}>下载 user-rules.json</Button>
      </div> : undefined}
      onOk={async () => {
        setWorking(true);
        setProblem('');
        try {
          const result = await api.importCustomRules(json, replace);
          setTransfer(undefined);
          await reload();
          success(`已导入 ${count(result.imported)} 条，自定义规则共 ${count(result.total)} 条`);
        } catch (error) {setProblem(errorText(error));} finally {setWorking(false);}
      }}>
      {transfer === 'import' && <div className="transfer-tools">
        <label className="transfer-file">选择本地 JSON 文件 <input type="file" accept=".json,application/json" disabled={working || readingFile}
          onChange={async (event) => {
            const file = event.target.files?.[0];
            event.target.value = '';
            if (!file) return;
            setProblem('');
            setJson('');
            setReadingFile(true);
            try {
              if (file.size > 32 * 1024 * 1024) throw new Error('JSON 文件不能超过 32 MiB');
              setJson(await file.text());
            } catch (error) {setProblem(errorText(error));} finally {setReadingFile(false);}
          }} /></label>
        <Segmented aria-label="导入方式" disabled={working} value={replace ? 'replace' : 'merge'}
          options={[{label: '合并导入', value: 'merge'}, {label: '覆盖导入', value: 'replace'}]}
          onChange={(value) => setReplace(value === 'replace')} />
        {replace && <p className="notice">覆盖导入会用这份 JSON 替换全部自定义规则。</p>}
      </div>}
      <Input.TextArea className="json-editor" aria-label="规则 JSON" rows={12} value={json}
        placeholder="粘贴 JSON 数组或包含 rules 的对象" disabled={working || readingFile} readOnly={transfer === 'export'}
        onChange={(event) => setJson(event.target.value)} />
      {problem && <p role="alert" className="notice rule-issue">{problem}</p>}
    </Modal>}
  </>;
  return embedded ? <div className="rules-view rules-embedded" role="region" aria-label="软件解释维护">{content}</div> :
    <main className="maintenance rules-page rules-view" aria-label="软件解释维护">{content}</main>;
}

function PathTester() {
  const [path, setPath] = useState('');
  const [isFile, setIsFile] = useState(false);
  const [result, setResult] = useState<{path: string; attribution: Attribution}>();
  const [testing, setTesting] = useState(false);
  const [issue, setIssue] = useState('');
  const attribution = result?.attribution;
  const matchedRule = attribution?.evidence.find(({kind}) => kind === 'rule' || kind === 'custom_rule');
  return <section className="path-tester" aria-label="实时路径识别">
    <h2>实时路径识别</h2>
    <form className="tester-controls" onSubmit={async (event) => {
      event.preventDefault();
      const value = path.trim();
      if (!value || testing) return;
      setTesting(true);
      setResult(undefined);
      setIssue('');
      try {setResult({path: value, attribution: await api.testPathExplanation(value, isFile)});}
      catch (error) {setIssue(errorText(error));} finally {setTesting(false);}
    }}>
      <Input aria-label="待识别 Windows 路径" value={path} disabled={testing} maxLength={32767}
        placeholder="例如 C:\Users\用户名\AppData\Local\Google\Chrome" onChange={(event) => setPath(event.target.value)} />
      <Segmented aria-label="识别路径类型" disabled={testing} value={isFile ? 'file' : 'directory'}
        options={[{label: '目录', value: 'directory'}, {label: '文件', value: 'file'}]}
        onChange={(value) => setIsFile(value === 'file')} />
      <Button htmlType="submit" icon={<Icon name="search" />} disabled={!path.trim()} loading={testing}>测试识别</Button>
    </form>
    {issue && <p role="alert" className="notice">{issue}</p>}
    {attribution && <div className="test-result" role="status">
      <div className="test-result-heading">
        <strong>{attribution.candidates.map(({name}) => name).join('、') || '未识别所属软件'}</strong>
        <span className="owner-level">{ownerLevel(attribution.ownerLevel, attribution.candidates[0]?.id, attribution.evidence.some(({kind}) => kind === 'path_software'))}</span>
        <span className="path" title={result.path}>{result.path}</span>
      </div>
      <div className="detail-tags">
        <Pill value={attribution.systemScope}>系统范围 · {zh.systemScope[attribution.systemScope]}</Pill>
        <Pill value={attribution.junkClass}>垃圾分类 · {zh.junkClass[attribution.junkClass]}</Pill>
        <Pill value={attribution.softwareCategory}>软件分类 · {zh.softwareCategory[attribution.softwareCategory]}</Pill>
        <Pill value={attribution.deletability}>可删除性 · {zh.deletability[attribution.deletability]}</Pill>
        <Pill value={`risk-${attribution.riskLevel}`}>风险 {zh.riskLevel[attribution.riskLevel]}</Pill>
      </div>
      <p>{attribution.summary}</p>
      {matchedRule && <p className="test-match">
        {label(zh.evidence, matchedRule.kind)} <span className="rule-path">{matchedRule.source}</span>
      </p>}
      {attribution.evidence.length > 0 && <details className="test-trace">
        <summary className="disclosure-summary"><Icon name="chevron" />匹配依据
          <span className="disclosure-count numbers">{count(attribution.evidence.length)} 项</span>
        </summary>
        <ul>{attribution.evidence.map((evidence, index) => <li key={`${evidence.source}:${index}`}>
          <strong>{label(zh.evidence, evidence.kind)}</strong><span className="rule-path secondary">{evidence.source}</span>
          <p>{evidence.explanation}</p>
          {evidence.scope && <span className="rule-path secondary">{evidence.scope}</span>}
        </li>)}</ul>
      </details>}
    </div>}
  </section>;
}

function validSegment(segment: string) {
  return Boolean(segment) && !/[. ]$|[\\/:*?"<>|\p{Cc}]/u.test(segment);
}

function validPattern(pattern: string, type: CustomRule['matchType']) {
  if (type !== 'path_prefix') return pattern.split('/').every(validSegment);
  const normalized = pattern.replace(/\/+$/, '');
  if (/^[a-z]:\//i.test(pattern)) return normalized.length === 2 || normalized.slice(3).split('/').every(validSegment);
  if (!normalized.startsWith('//')) return false;
  const segments = normalized.slice(2).split('/');
  return segments.length >= 2 && segments.every(validSegment);
}

function RuleEditor({draft, hint, close, saved}: {draft: CustomRule; hint?: string; close: () => void; saved: () => void}) {
  const [rule, setRule] = useState(draft);
  const [issue, setIssue] = useState('');
  const [saving, setSaving] = useState(false);
  const [invalidField, setInvalidField] = useState('');
  const change = (patch: Partial<CustomRule>) => {
    setRule((prior) => ({...prior, ...patch}));
    if (issue) {setIssue(''); setInvalidField('');}
  };
  const invalidControl = (field: string) => invalidField === field ?
    {status: 'error' as const, 'aria-invalid': true, 'aria-describedby': 'rule-editor-issue'} : {};
  const reportField = (field: string, message: string) => {setIssue(message); setInvalidField(field);};
  const submit = async () => {
    const clean = {
      ...rule, softwareName: rule.softwareName.trim(), summary: rule.summary.trim(), impact: rule.impact.trim(),
      pattern: rule.pattern.trim().replaceAll('\\', '/'), precondition: rule.precondition?.trim() || null,
    };
    const invalidText = (text: string, limit: number, multiline = false) =>
      !text || [...text].length > limit || /\p{Cc}/u.test(multiline ? text.replace(/[\r\n\t]/g, '') : text);
    const badField = [
      [clean.softwareName, 120, '软件名称'], [clean.pattern, 1024, '匹配模式'],
      [clean.summary, 1000, '作用说明'], [clean.impact, 1000, '删除影响'],
      ...(clean.precondition ? [[clean.precondition, 1000, '清理前提'] as const] : []),
    ] as const;
    const invalid = badField.find(([text, limit, name]) =>
      invalidText(text, limit, !['软件名称', '匹配模式'].includes(name)));
    if (invalid) {reportField(invalid[2], `${invalid[2]}需填写有效文本，最多 ${invalid[1]} 字。`); return;}
    if (clean.matchType === 'root_path' && !roots.includes(clean.root ?? '')) {
      reportField('根目录', '请选择一个合法根目录。'); return;
    }
    if (!validPattern(clean.pattern, clean.matchType)) {
      reportField('匹配模式', clean.matchType === 'path_prefix' ? '请填写合法的 Windows 绝对路径。' :
        '请填写完整路径段，使用 / 或 \\ 分隔。路径段不能包含通配符或 .、..。');
      return;
    }
    if (clean.systemScope === 'system_core' && clean.deletability !== 'do_not_delete') {
      reportField('可删除性', '系统核心规则必须标记为不可删除。'); return;
    }
    setSaving(true);
    setIssue('');
    setInvalidField('');
    try {await api.saveCustomRule(clean); saved();}
    catch (error) {setIssue(errorText(error));} finally {setSaving(false);}
  };
  return <Modal className="rule-modal rule-editor" open title={draft.id ? '编辑软件解释' : '新增软件解释'} width={700}
    onCancel={() => {if (!saving) close();}} okText="保存规则" cancelText="返回"
    confirmLoading={saving} onOk={submit}>
    {hint && <p className="notice">{hint}</p>}
    {issue && <p id="rule-editor-issue" role="alert" className="notice rule-issue">{issue}</p>}
    <div className="rule-form">
      <Field title="软件名称"><Input aria-label="软件名称" {...invalidControl('软件名称')} value={rule.softwareName} maxLength={240}
        onChange={(event) => change({softwareName: event.target.value})} /></Field>
      <Field title="软件分类"><Select aria-label="软件分类" value={rule.softwareCategory}
        options={options(zh.softwareCategory)} onChange={(softwareCategory) => change({softwareCategory})} /></Field>
      <Field title="匹配方式"><Select aria-label="匹配方式" value={rule.matchType}
        options={options(zh.matchType)} onChange={(matchType) =>
          change({matchType, root: matchType === 'root_path' ? rule.root ?? 'LocalAppData' : null})} /></Field>
      {rule.matchType === 'root_path' && <Field title="根目录"><Select aria-label="根目录" {...invalidControl('根目录')} value={rule.root ?? undefined}
        options={roots.map((value) => ({value, label: value}))} onChange={(root) => change({root})} /></Field>}
      <Field title="匹配模式" wide><Input aria-label="匹配模式" {...invalidControl('匹配模式')} value={rule.pattern}
        placeholder={rule.matchType === 'path_prefix' ? 'D:\\Apps\\MyTool' : 'Tencent/WeChat'}
        onChange={(event) => change({pattern: event.target.value})} /></Field>
      <div className="rule-form-flags">
        <Checkbox checked={rule.applyToChildren} onChange={(event) => change({applyToChildren: event.target.checked})}>
          应用到子目录和文件</Checkbox>
        <Checkbox checked={rule.enabled} onChange={(event) => change({enabled: event.target.checked})}>启用规则</Checkbox>
      </div>
      <Field title="用途"><Select aria-label="用途" value={rule.purpose} options={options(zh.purpose)}
        onChange={(purpose) => change({purpose})} /></Field>
      <Field title="系统归属"><Select aria-label="系统归属" value={rule.systemScope} options={options(zh.systemScope)}
        onChange={(systemScope) => change({systemScope, deletability: systemScope === 'system_core' ?
          'do_not_delete' : rule.deletability})} /></Field>
      <Field title="垃圾分类"><Select aria-label="垃圾分类" value={rule.junkClass} options={options(zh.junkClass)}
        onChange={(junkClass) => change({junkClass})} /></Field>
      <Field title="可删除性"><Select aria-label="可删除性" {...invalidControl('可删除性')} value={rule.deletability} options={options(zh.deletability)}
        disabled={rule.systemScope === 'system_core'} onChange={(deletability) => change({deletability})} /></Field>
      <Field title="风险等级"><Select aria-label="风险等级" value={rule.riskLevel} options={options(zh.riskLevel)}
        onChange={(riskLevel) => change({riskLevel})} /></Field>
      <Field title="作用说明" wide><Input.TextArea aria-label="作用说明" {...invalidControl('作用说明')} rows={2} value={rule.summary}
        onChange={(event) => change({summary: event.target.value})} /></Field>
      <Field title="删除影响" wide><Input.TextArea aria-label="删除影响" {...invalidControl('删除影响')} rows={2} value={rule.impact}
        onChange={(event) => change({impact: event.target.value})} /></Field>
      <Field title="清理前提（选填）" wide><Input.TextArea aria-label="清理前提" {...invalidControl('清理前提')} rows={2} value={rule.precondition ?? ''}
        onChange={(event) => change({precondition: event.target.value})} /></Field>
    </div>
  </Modal>;
}

function Field({title, wide, children}: {title: string; wide?: boolean; children: ReactNode}) {
  return <div className="rule-field" data-wide={wide}><span>{title}</span>{children}</div>;
}

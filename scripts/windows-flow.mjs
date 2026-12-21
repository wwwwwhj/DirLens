import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {mkdirSync, writeFileSync} from 'node:fs';
import {createServer} from 'node:net';
import {resolve, dirname, join} from 'node:path';
import {once} from 'node:events';
import {setTimeout as wait} from 'node:timers/promises';

const [, , executable, outputDirectory, mode] = process.argv;
if (!executable || !outputDirectory || !['real', 'fixture'].includes(mode)) {
  throw Error('用法: node scripts/windows-flow.mjs <EXE> <新的输出目录> <real|fixture>');
}
const output = resolve(outputDirectory);
if (!output.toLowerCase().startsWith(resolve('.work').toLowerCase() + '\\')) {
  throw Error('验收输出必须在 .work 下');
}
mkdirSync(output);
const home = join(output, 'app-data');
mkdirSync(home);
// 用旧版开启的计划验证升级后仍只响应手动操作。
const settingsHome = mode === 'fixture' ? join(home, 'fixture-only') : home;
if (settingsHome !== home) mkdirSync(settingsHome);
writeFileSync(join(settingsHome, 'settings.json'), JSON.stringify({
  theme: 'light', autoRollupSizes: true, showFiles: true, inspectorOpen: true,
  schedule: mode === 'fixture' ? {scope: 'C:\\', volumeId: 'fixture', enabledAt: Date.now() - 86400000, hours: 6} : null,
}));
const RESULT = join(output, 'flow.json');
const test = {mode, fixtures: mode === 'fixture', results: {}, host: {node: process.version, platform: process.platform, arch: process.arch}};
let child, socket, sampler;
const errors = [];
const operations = new Map();
let request = 0;

function heldPort() {
  const server = createServer();
  return new Promise((res, rej) => server.on('error', rej).listen(0, '127.0.0.1', () => {
    const port = server.address().port;
    server.close(() => res(port));
  }));
}
async function until(fn, title, bound = 35_000) {
  const stop = Date.now() + bound;
  let last;
  while (Date.now() < stop) {
    try {const value = await fn(); if (value) return value;} catch (error) {last = error;}
    await wait(130);
  }
  throw Error(`${title}${last ? ` (${last.message})` : ''}`);
}
function send(method, params = {}) {
  return new Promise((res, rej) => {
    const id = ++request;
    const timer = setTimeout(() => {operations.delete(id); rej(Error(`CDP timeout ${method}`));}, 15_000);
    operations.set(id, (reply) => {
      clearTimeout(timer);
      if (reply.error) rej(Error(reply.error.message)); else res(reply.result);
    });
    socket.send(JSON.stringify({id, method, params}));
  });
}
async function js(fn, ...args) {
  const result = await send('Runtime.evaluate', {expression: `(${fn.toString()})(...${JSON.stringify(args)})`, returnByValue: true, awaitPromise: true});
  if (result.exceptionDetails) throw Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
  return result.result.value;
}
async function invoke(command, args = {}) {
  const reply = await js(async (command, args) => {
    try {return {value: await window.__TAURI_INTERNALS__.invoke(command, args)};}
    catch (error) {return {error};}
  }, command, args);
  if ('error' in reply) throw Error(JSON.stringify(reply.error));
  return reply.value;
}
const click = (selector, text = '') => js((selector, text) => {
  const target = [...document.querySelectorAll(selector)].find((e) => e.textContent.trim().includes(text) && !e.disabled);
  if (!target) return false;
  target.click();
  return true;
}, selector, text);
const fill = (selector, text) => js((selector, text) => {
  const input = document.querySelector(selector);
  if (!input) return false;
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), 'value').set.call(input, text);
  input.dispatchEvent(new Event('input', {bubbles: true}));
  return true;
}, selector, text);
const text = (selector) => js((selector) => document.querySelector(selector)?.textContent ?? '', selector);
const page = (snap, view, cursor = null) => invoke('query_directories', {snapshotId: snap.id, revision: snap.revision, view, cursor, limit: 200});
const status = (jobId) => invoke('get_job_status', {jobId});
const view = {parent: null, search: '', sort: 'name', mode: 'branch', purpose: null, software: null, missingSize: false};
const scope = 'C:\\';
async function start() {
  const port = await heldPort();
  const start = performance.now();
  const launched = Date.now();
  child = spawn(resolve(executable), mode === 'fixture' ? ['--fixture'] : [], {
    cwd: dirname(resolve(executable)), stdio: 'ignore', env: {...process.env, DIR_LENS_ACCEPTANCE_DIR: home,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-address=127.0.0.1 --remote-debugging-port=${port}`},
  });
  const tab = await until(async () => {
    if (child.exitCode !== null) throw Error(`EXE 已退出，exit=${child.exitCode}`);
    const response = await fetch(`http://127.0.0.1:${port}/json/list`);
    return (await response.json()).find((e) => e.type === 'page' && e.webSocketDebuggerUrl);
  }, 'WebView2 未出现', 22_000);
  const targetMs = Math.round(performance.now() - start);
  socket = new WebSocket(tab.webSocketDebuggerUrl);
  await once(socket, 'open');
  socket.addEventListener('message', (e) => {
    const data = JSON.parse(e.data);
    if (data.id) {operations.get(data.id)?.(data); operations.delete(data.id);}
    if (data.method === 'Runtime.exceptionThrown') errors.push(data.params.exceptionDetails.text);
  });
  await send('Runtime.enable');
  await until(() => js(() => Boolean(document.querySelector('.work-header [data-action=inventory]'))), '应用 UI 未出现');
  const buttonMs = Math.round(performance.now() - start);
  const timing = await js(() => ({
    timeOrigin: Math.round(performance.timeOrigin),
    domMs: Math.round(performance.getEntriesByType('navigation')[0]?.domContentLoadedEventEnd ?? 0),
  }));
  (test.results.launches ??= []).push({
    targetMs, navigationMs: timing.timeOrigin - launched, domMs: timing.domMs, buttonMs,
  });
  return buttonMs;
}
async function stop() {
  try {
    if (child && child.exitCode === null && !child.signalCode) {
      const done = once(child, 'exit');
      try {await send('Browser.close');} catch {}
      await Promise.race([done, wait(1500)]);
      if (child.exitCode === null && !child.signalCode) child.kill();
      await done;
    }
  } finally {
    socket?.close();
  }
}
async function screenshot(name) {
  await wait(220);
  const result = await send('Page.captureScreenshot', {format: 'png'});
  writeFileSync(join(output, name), Buffer.from(result.data, 'base64'));
}

async function resetScroll() {
  await js(() => {const grid = document.querySelector('.grid-scroll'); if (grid) grid.scrollTop = 0;});
}
async function seek(selector, value, attribute = '') {
  await resetScroll();
  return until(() => js((selector, value, attribute) => {
    const elements = [...document.querySelectorAll(selector)];
    const target = elements.find((el) => attribute ?
      el.getAttribute(attribute)?.toLowerCase() === value : el.textContent.trim().includes(value));
    if (target) {target.scrollIntoView({block: 'nearest'}); return true;}
    const grid = document.querySelector('.grid-scroll');
    if (grid) grid.scrollTop = grid.scrollTop >= grid.scrollHeight - grid.clientHeight - 1 ?
      0 : grid.scrollTop + Math.round(grid.clientHeight * .65);
    return false;
  }, selector, attribute ? value.toLowerCase() : value, attribute), `虚拟表中找不到 ${value}`, 20_000);
}
const nameSelector = '.grid-line .row-name';
async function interactPath(path, expand = false, selectOnly = false) {
  await seek(nameSelector, path, 'title');
  assert(await js((path, expand, selectOnly) => {
    const name = [...document.querySelectorAll('.row-name')].find((el) => el.title === path);
    const row = name?.closest('.grid-line');
    const target = selectOnly ? row?.querySelector('.grid-size') :
      expand ? row?.querySelector('.disclosure') : name;
    if (!target) return false;
    target.click();
    return true;
  }, path, expand, selectOnly));
}
const waitJob = (id, maximum = 110_000) => until(async () => {
  const job = await status(id);
  return job.finished && job;
}, '等待任务结束', maximum);
const latest = () => invoke('list_snapshots', {scope}).then((items) => items.find((item) => item.current));
const waitTree = () => until(() => js(() => Boolean(document.querySelector('[role="treegrid"] .row-name'))),
  '目录树未进入界面');
const chooseUnit = (unit) => js((unit) => {
  const label = [...document.querySelectorAll('[aria-label="占用单位"] .ant-segmented-item-label')]
    .find((item) => item.textContent.trim() === unit);
  label?.click();
  return Boolean(label);
}, unit);
const setTheme = () => click('[aria-label="切换深色模式"]');
const theme = () => js(() => document.documentElement.dataset.theme);

try {
  test.results.firstInteractiveMs = await start();
  if (mode === 'real') sampler = spawn('pwsh', ['-NoProfile', '-File',
    resolve('scripts/windows-performance.ps1'), '-AppId', String(child.pid),
    '-OutputFile', join(output, 'samples.jsonl')], {stdio: 'ignore', windowsHide: true});
  const provider = await invoke('get_provider_status');
  test.results.provider = provider;
  if (mode === 'real' && ['disconnected', 'loading', 'unavailable'].includes(provider.state)) {
    throw Object.assign(Error(`真实 Everything 默认实例未就绪：${provider.state}`),
      {code: 'BLOCKED_ENV'});
  }
  assert.equal(provider.state, mode === 'real' ? 'ready' : 'fixture');
  const drives = await invoke('list_drives');
  assert(drives.some((drive) => drive.scope === scope && drive.totalBytes));
  await until(() => text('[data-drive="C"]'), '驱动器卡片未显示');
  assert.equal(await js(() => document.querySelectorAll('.drive-card').length), drives.length);
  if (drives.length > 1) {
    const other = drives.find((drive) => drive.scope !== scope);
    assert(await click(`[data-drive="${other.letter}"]`));
    await until(async () => (await text('.workspace-caption')).includes(other.scope), '切换驱动器失败');
    assert(await click('[data-drive="C"]'));
  }
  test.results.drives = drives.length;
  assert.equal(await theme(), 'light');
  if (mode === 'fixture') {
    // 旧版会在启动 5 秒后检查过期计划，等到这个时间点之后再确认没有采集。
    await wait(6000);
    assert.deepEqual(await invoke('list_snapshots', {scope}), []);
  }
  assert(await until(() => click('[data-action="inventory"]'), '采集按钮未启用'));
  const first = performance.now();
  await waitTree();
  test.results.firstDirectoryInUiMs = Math.round(performance.now() - first);
  let number = 1;
  // 真实索引规模随机器变化，单独给全量采集留出时间，取消和交互仍使用原时限。
  const job = await waitJob(number, mode === 'real' ? 600_000 : undefined);
  assert.equal(job.state, 'complete', JSON.stringify(job));
  let snap = await latest();
  assert(snap.count > 0);
  if (mode === 'fixture') assert.equal(snap.count, 100_000);
  test.results.snapshot = {count: snap.count, elapsedMs: snap.finished - snap.started};
  test.results.firstBatchMs = job.firstBatchMs;
  test.results.jobMs = job.finished - job.started;
  test.results.providerTotal = job.listedTotal;
  if (mode === 'real') {
    const usage = await invoke('get_app_data_status');
    const purposes = await invoke('get_summary', {snapshotId: snap.id, software: false});
    test.results.snapshot.cacheBytes = usage.cacheBytes;
    test.results.purpose = Object.fromEntries(purposes.groups.map(([key, , count]) => [key, count]));
  }
  const firstPage = await page(snap, view);
  const branchPath = `${scope}${mode === 'real' ? 'Windows' : '合成测试目录 000000'}`;
  const branch = firstPage.rows.find((row) => row.path === branchPath);
  assert(branch, '测试分支不在首批根目录');
  const childDirs = await page(snap, {...view, parent: branch.id});
  assert(childDirs.rows.length > 0 && childDirs.rows.every((row) => row.parentId === branch.id));
  if (firstPage.next) {
    const second = await page(snap, view, firstPage.next);
    assert(second.rows.every((row) => firstPage.rows.every((first) => first.id !== row.id)));
    await assert.rejects(page(snap, {...view, sort: 'largest'}, firstPage.next), /snapshot_stale/);
  }

  const rootFiles = await invoke('query_directory_files', {snapshotId: snap.id, nodeId: null,
    sort: 'NAME_ASC', offset: 0, limit: 100});
  const direct = await invoke('query_directory_files', {snapshotId: snap.id, nodeId: branch.id,
    sort: 'NAME_ASC', offset: 0, limit: 100});
  assert(rootFiles.totalCount > 0 && direct.totalCount > 0);
  const branchFile = mode === 'fixture' ? direct.rows.find((file) => file.name === 'b.bin') :
    direct.rows.reduce((largest, file) => BigInt(file.bytes ?? 0) > BigInt(largest.bytes ?? 0) ?
      file : largest);
  assert(branchFile);
  test.results.rootFiles = rootFiles.totalCount;
  test.results.branchFiles = direct.totalCount;
  const rootEntry = mode === 'real' ? rootFiles.rows.find((file) => file.name === 'hiberfil.sys') ??
    rootFiles.rows.find((file) => file.attribution.systemScope === 'system_core') ?? rootFiles.rows[0] :
    rootFiles.rows.find((file) => file.name === 'b.bin');
  assert(rootEntry);
  await interactPath(rootEntry.path);
  await until(async () => (await text('.selected-heading h3')) === rootEntry.name, '根目录文件详情未显示');
  assert.equal(await js(() => document.querySelector('[data-kind=file][aria-selected=true]')?.dataset.depth), '0');
  assert(await text('.detail-tags'));
  assert((await text('.explanations')).includes('删除影响与重建成本'));
  assert.equal(await js(() => Boolean(document.querySelector('.annotation'))), false);
  if (mode === 'real') {
    assert((await text('.inspector-actions')).includes('打开所在目录'));
    await screenshot('real-file-detail.png');
  }

  for (const unit of ['GB', 'MB', 'KB', 'B', '自动']) {
    assert(await chooseUnit(unit));
    if (unit !== '自动') await until(async () => (await text('[data-drive=C] .drive-usage')).includes(` ${unit}`), '卷容量单位未同步');
    if (mode === 'fixture') {
      const expected = {GB: '<0.01 GB', MB: '<0.01 MB', KB: '4.00 KB', B: '4,096 B', 自动: '4.00 KB'};
      await until(async () => (await text('.size-lead strong')) === expected[unit], '文件详情单位未切换');
    }
  }
  await interactPath(branch.path, false, true);
  await until(async () => (await text('.selected-heading h3')) === branch.name, '目录详情未显示');
  await send('Input.dispatchKeyEvent', {type: 'keyDown', key: 'ArrowRight', code: 'ArrowRight', windowsVirtualKeyCode: 39});
  await until(() => js(() => Boolean(document.querySelector('[data-kind=directory][aria-expanded=true]'))), '键盘未展开分支');
  const childPath = childDirs.rows[0].path;
  await seek(nameSelector, childPath, 'title');
  assert.equal(await js((path) => [...document.querySelectorAll('.row-name')]
    .find((el) => el.title === path)?.closest('.grid-line').dataset.depth, childPath), '1');
  if (mode === 'fixture') {
    await seek('.grid-marker button', '加载更多子目录');
    assert(await click('.grid-marker button', '加载更多子目录'));
    const secondPagePath = branch.path + '\\子目录 128';
    await interactPath(secondPagePath);
    await until(() => js((path) => document.querySelector('.selected-heading .path')?.title === path &&
      Boolean(document.querySelector('#note-text')), secondPagePath), '第二页目录详情未显示');
    assert(await fill('#note-text', '第二页标注'));
    assert(await click('.annotation button[type=submit]'));
    await until(async () => (await latest()).revision > snap.revision, '第二页标注未保存');
    snap = await latest();
    await until(() => js((path) => document.querySelector('[aria-selected=true] .row-name')?.title === path &&
      document.querySelector('#note-text')?.value === '第二页标注' && !document.querySelector('.draft-info'),
      secondPagePath), '保存后未恢复第二页选中行和标注');
    test.results.secondPageSelection = true;
  }
  await interactPath(branchFile.path);
  assert.equal(await js(() => document.querySelector('[data-kind=file][aria-selected=true]')?.dataset.depth), '1');
  assert(await click('[aria-label="显示文件"]'));
  await until(() => js(() => !document.querySelector('[data-kind=file]')), '关闭文件后仍有文件行');
  assert(await click('[aria-label="显示文件"]'));
  await seek(nameSelector, branchFile.path, 'title');
  if (snapshotSupportsRollup(snap, provider)) {
    assert(await click('button.rollup'));
    await until(async () => (await text('.job-strip')).includes('补算') ||
      (await latest()).sizeSource === 'everything_file_rollup', '补算进度未显示');
    let rollup = await waitJob(++number);
    if (mode === 'real' && rollup.error?.code === 'collection_changed') {
      assert(await until(() => click('button.rollup'), '补算重试按钮不可用'));
      rollup = await waitJob(++number);
    }
    assert.equal(rollup.state, 'complete', JSON.stringify(rollup));
    snap = await latest();
    assert.equal(snap.sizeSource, 'everything_file_rollup');
    await until(async () => (await text('footer')).includes('Everything 文件汇总'), '大小来源未刷新');
    test.results.rollup = {ms: rollup.finished - rollup.started, files: rollup.downloaded};
  }
  await interactPath(branchFile.path);
  const inParent = await text('[aria-selected=true] .grid-size span');
  assert(await click('[aria-label="百分比口径"] .ant-segmented-item-label', '占磁盘已用 %'));
  await until(async () => {
    const value = await text('[aria-selected=true] .grid-size span');
    return value.endsWith('%') && (mode === 'real' || value !== inParent);
  }, '百分比口径未更新');
  assert(await click('[aria-label="百分比口径"] .ant-segmented-item-label', '占父目录 %'));
  if (mode === 'real') await screenshot('real-expanded-tree.png');
  if (mode === 'fixture') {
    const rendered = await js(() => document.querySelectorAll('[data-virtual-row]').length);
    assert(rendered > 0 && rendered < 40);
    test.results.virtualized = {snapshotDirectories: snap.count, mountedRows: rendered};
    assert(await click('.collapse-all'));
    await interactPath(`${scope}合成测试目录 000002`, true);
    await seek('.grid-marker button', '加载更多文件（已载 100 / 共 105）');
    assert(await click('.grid-marker button', '加载更多文件'));
    await seek(nameSelector, '历史记录 104.log');
    assert(await click('.collapse-all'));
    await interactPath(branch.path, true);
    await screenshot('fixture-tree-light.png');
  }
  assert(await click('.panel-toggle'));
  await until(() => js(() => !document.querySelector('#details:not([hidden])') &&
    document.querySelector('.inspector-shell')?.inert && document.querySelector('.panel-toggle')?.getAttribute('aria-pressed') === 'false'), '详情面板未关闭');
  assert(await click('.panel-toggle'));
  assert(await setTheme());
  await until(async () => await theme() === 'dark', '深色模式未启用');
  if (mode === 'fixture') await screenshot('fixture-tree-dark.png');
  if (mode === 'real') {
    assert(await click('[aria-label="视图"] button', '垃圾与缓存'));
    await until(async () => (await text('.classification-size')).includes('待核对目录占用'), '分类汇总未显示');
    const junk = await page(snap, {...view, mode: 'junk', sort: 'largest'});
    assert(snap.sizeIndexed && junk.rows.length > 0 && junk.rows[0].bytes !== null);
    await until(() => js((path) => document.querySelector('[role="grid"] .row-name')?.title === path,
      junk.rows[0].path), '垃圾视图默认排序未将最大目录放在首位');
    test.results.junkDefaultSort = 'largest';
    const classes = await invoke('get_classification_summary', {snapshotId: snap.id});
    assert(classes.topCandidateCount > 0);
    test.results.reviewCandidates = {bytes: classes.topCandidateBytes, candidates: classes.topCandidateCount};
    test.results.classification = {
      systemScope: Object.fromEntries(classes.systemScope),
      junkClass: Object.fromEntries(classes.junkClass),
      deletability: Object.fromEntries(classes.deletability),
    };
    await screenshot('real-junk-dark.png');
    assert(await click('[aria-label="视图"] button', '按软件'));
    assert(await click('.catalog-registration summary'));
    await until(() => js(() => Boolean(document.querySelector('.catalog-list button:enabled'))), '软件清单未显示');
    assert(await click('.catalog-list button:enabled'));
    await until(() => text('[role="grid"]'), '关联软件结果未显示');
    assert(await click('[aria-label="视图"] button', '目录树'));
    assert(await click('[data-filter=system]'));
    await until(() => js(() => document.querySelectorAll('[role="grid"] .row-name').length > 0), '系统筛选无结果');
    const system = await page(snap, {...view, mode: 'all', systemOnly: true});
    assert(system.rows.every((row) => ['system_core', 'system_component'].includes(row.attribution.systemScope)));
    assert(await click('.clear-filter'));
    await waitTree();
    const usersPath = `${scope}Users`;
    await interactPath(usersPath);
    await until(async () => {
      const tags = await text('.detail-tags');
      return (await text('.selected-heading h3')) === 'Users' &&
        ['系统组件', '用户内容', '不可删除'].every((tag) => tags.includes(tag));
    }, 'Users 详情分类未更新');
    test.results.users = 'system_component/user_content/do_not_delete';
  }

  const find = mode === 'fixture' ? '合成测试目录 099999' : 'Windows';
  // 在页面内另记输入到结果的时间，保留原来的轮询断言和端到端计时，便于对照旧记录。
  await js((term) => {
    document.querySelector('input[aria-label="搜索目录"]').addEventListener('input', () => {
      performance.mark('search-input');
      const watch = new MutationObserver(() => {
        const names = [...document.querySelectorAll('[role="grid"] .row-name')];
        if (names.length && names.every((el) => el.title.toLowerCase().includes(term.toLowerCase()))) {
          performance.mark('search-results');
          watch.disconnect();
        }
      });
      watch.observe(document.body, {subtree: true, childList: true, attributes: true, attributeFilter: ['role', 'title']});
    }, {once: true});
  }, find);
  const filterAt = performance.now();
  assert(await fill('input[aria-label="搜索目录"]', find));
  await until(() => js((term) => {
    const names = [...document.querySelectorAll('[role="grid"] .row-name')];
    // 快照保存小写搜索键，界面标题保留原始路径大小写。
    return names.length > 0 && names.every((el) => el.title.toLowerCase().includes(term.toLowerCase()));
  }, find), '搜索未切换到扁平结果');
  test.results.filterUiMs = Math.round(performance.now() - filterAt);
  test.results.search = await js(() => {
    const start = performance.getEntriesByName('search-input')[0].startTime;
    const end = performance.getEntriesByName('search-results')[0].startTime;
    const request = performance.getEntriesByType('resource').find((r) =>
      r.startTime >= start && r.startTime <= end && r.name.includes('query_directories'));
    return {domMs: Math.round(end - start), requestStartMs: request ? Math.round(request.startTime - start) : null,
      requestMs: request ? Math.round(request.duration) : null};
  });
  assert(await click('.clear-filter'));
  await waitTree();
  // 输入法组词期间保留目录树。上屏后才执行搜索，清空时还原树和原来的展开状态。
  const compose = (type) => js((type) => {
    document.querySelector('input[aria-label="搜索目录"]').dispatchEvent(new CompositionEvent(type, {bubbles: true}));
  }, type);
  await compose('compositionstart');
  assert(await fill('input[aria-label="搜索目录"]', find));
  await wait(220);
  assert(await js(() => Boolean(document.querySelector('[role="treegrid"] .row-name'))), '组词时提前搜索');
  await compose('compositionend');
  await until(() => js((term) => [...document.querySelectorAll('[role="grid"] .row-name')]
    .some((el) => el.title.toLowerCase().includes(term.toLowerCase())), find), '组词上屏后未搜索');
  assert(await fill('input[aria-label="搜索目录"]', ''));
  await waitTree();
  test.results.compositionSearch = true;
  assert(await click('.collapse-all') || await waitTree());
  await interactPath(branch.path);
  await until(() => js(() => Boolean(document.querySelector('#note-text'))), '目录标注未显示');
  assert((await text('.explanations')).includes('维护建议'));
  for (const command of ['build_cleanup_plan', 'confirm_cleanup_plan', 'execute_cleanup_plan',
    'get_cleanup_result', 'delete', 'delete_path', 'run_shell', 'export_report', 'list_unexplained_software_groups']) {
    await assert.rejects(invoke(command), /not found|not allowed|denied|unknown/i);
  }
  await assert.rejects(invoke('remove_snapshot', {snapshotId: snap.id, revision: snap.revision}), /snapshot_stale/);
  if (mode === 'fixture') {
    await assert.rejects(invoke('open_directory', {snapshotId: snap.id, nodeId: branch.id}), /合成数据/);
  }
  test.results.adviceOnly = true;
  if (mode === 'real') {
    assert((await text('.detail-tags')).includes('系统核心'));
    assert(await click('.evidence summary'));
    assert((await text('.evidence')).includes('规则版本'));
    assert(await setTheme());
    await until(async () => await theme() === 'light', '浅色模式未恢复');
    await screenshot('real-directory-detail.png');
    assert((await text('.inspector-actions')).includes('打开目录'));
    await assert.rejects(invoke('open_directory', {snapshotId: snap.id, nodeId: -1}), /node_missing/);
  }
  if (mode === 'fixture') {
    assert(await fill('#note-text', '合成未保存草稿'));
    await until(() => text('.draft-info'), '未显示标注草稿');
    assert(await click('[data-action="inventory"]'));
    await until(() => click('.draft-path', branch.path), '复采未拦截或未找到草稿');
    await until(() => js(() => document.querySelector('#note-text')?.value === '合成未保存草稿'),
      '草稿定位后内容丢失');
    assert.equal((await latest()).id, snap.id);
    test.results.draftProtection = true;
  }
  assert(await fill('#note-text', 'Windows 验收备注'));
  assert(await click('.annotation button[type=submit]'));
  await until(async () => (await text('body')).includes('已保存本机标注'), '标注未保存');
  const fresh = await latest();
  assert(fresh.revision > snap.revision);
  await assert.rejects(page(snap, view), /snapshot_stale/);
  if (mode === 'real') {
    assert(await setTheme());
  }

  assert(await until(() => click('[data-action="inventory"]'), '复采按钮未就绪'));
  assert(await until(() => click('.job-strip button', '取消任务'), '取消按钮未就绪'));
  const stopped = await waitJob(++number);
  assert.equal(stopped.state, 'cancelled', JSON.stringify(stopped));
  test.results.cancel = stopped.error?.code;
  assert.equal((await latest()).id, fresh.id);
  await stop();
  test.results.restartInteractiveMs = await start();
  await until(async () => await theme() === 'dark', '重启后深色偏好未保留');
  assert.equal((await latest()).id, fresh.id);
  const reopened = await invoke('get_directory_detail', {snapshotId: fresh.id, nodeId: branch.id});
  assert.equal(reopened.annotation.annotation.note, 'Windows 验收备注');
  if (mode === 'fixture') {
    await waitTree();
    assert(await click('.rail-toggle'));
    await until(() => js(() => document.querySelector('#sidebar').inert), '侧栏未收起');
    assert(await click('.work-header .rail-toggle'));
    await until(() => js(() => !document.querySelector('#sidebar').inert), '侧栏未展开');
    const maximized = await invoke('plugin:window|is_maximized');
    assert(await click('.window-max'));
    await until(async () => await invoke('plugin:window|is_maximized') !== maximized, '窗口未切换大小', 5000);
    assert(await click('.window-max'));
    await until(async () => await invoke('plugin:window|is_maximized') === maximized, '窗口未还原', 5000);
    test.results.customTitleBar = true;
    await send('Emulation.setDeviceMetricsOverride', {width: 1280, height: 800, deviceScaleFactor: 1, mobile: false});
    await screenshot('fixture-shell-dark.png');
    assert(await setTheme());
    await until(async () => await theme() === 'light', '浅色外观未切换');
    await screenshot('fixture-shell-light.png');
    assert(await click('[aria-label="视图"] button', '空间分析'));
    await until(() => text('.area-map button'), '未绘制补算后的目录分布');
    await until(() => click('.area-rows button', '合成测试目录 000000'), '小区块无法通过排行选中');
    await until(() => js(() => document.querySelector('.area-map button[aria-pressed=true]')?.title.includes('000000')),
      '排行和矩形图选中状态不一致');
    await screenshot('fixture-map.png');
    assert(await click('main .ant-segmented-item-label', '大文件'));
    await until(async () => (await text('main .ant-table-tbody')).includes('历史记录 104.log'), '大文件排行未显示');
    assert(await click('main .ant-checkbox-wrapper', '仅看同大小候选'));
    await until(async () => (await text('main .ant-table-tbody')).includes('b.bin'), '同大小候选缺失');
    await screenshot('fixture-files.png');
    assert(await click('main .ant-segmented-item-label', '空间洞察'));
    await until(() => js(() => document.querySelectorAll('.regret-tier-card').length === 4 &&
      document.querySelector('.insights-view')?.textContent.includes('example-sdk-setup.msi')), '未展示四级洞察和安装包候选');
    const insights = await text('.insights-view');
    assert(insights.includes('扩展名匹配') && !insights.includes('零后悔'));
    test.results.explore = true;
    await send('Emulation.setDeviceMetricsOverride', {width: 760, height: 580, deviceScaleFactor: 1, mobile: false});
    assert(await click('.settings-trigger'));
    await until(() => click('[aria-label="设置分区"] .ant-segmented-item-label', '软件解释'), '软件解释分区未显示');
    await until(() => click('.rule-preview'), '无法展开完整规则说明');
    await until(() => text('.rule-detail'), '规则详情未展示');
    await screenshot('fixture-rule-detail.png');
    assert(await click('.ant-modal-close'));
    await until(() => js(() => !document.querySelector('.rule-detail')), '未关闭说明');
    assert(await click('[aria-label="视图"] button', '空间分析'));
    await until(() => text('.area-rows button'), '未展示小窗口排行');
    await screenshot('fixture-map-small.png');
    assert(await click('main button', '在目录树定位'));
    await until(() => js(() => document.querySelector('.workspace[data-inspector=true] .inspector-shell') &&
      getComputedStyle(document.querySelector('.inspector-shell')).position === 'absolute'), '详情未切换为抽屉');
    await screenshot('fixture-drawer.png');
    assert(await click('[aria-label="关闭详情面板"]'));
    await until(() => js(() => document.querySelector('.workspace[data-inspector=false]') !== null), '抽屉未收起');
    await screenshot('fixture-tree-small.png');
    assert(await click('[aria-label="视图"] button', '开发环境'));
    await until(async () => (await text('.classification-status')).includes('依赖仓库'), '开发目录视图未显示');
    assert(await click('main button, .control-deck button', '项目占用排行'));
    await until(async () => (await text('.ant-modal-body')).includes('快照中没有识别到'), '未展示项目汇总');
    assert(await click('.ant-modal-close'));
    assert(await click('.settings-trigger'));
    await until(() => js(() => Boolean(document.querySelector('#scan-settings'))), '采集设置未显示');
    const settings = await invoke('get_settings');
    assert.equal('schedule' in settings || 'autoRollupSizes' in settings, false);
  }
  assert.deepEqual(errors, []);
  test.results.restart = {theme: 'dark', annotationPreserved: true};
  test.status = mode === 'real' ? 'PASS_WINDOWS' : 'PASS_LOGIC_ONLY';
} catch (error) {
  test.status = error.code === 'BLOCKED_ENV' ? 'BLOCKED_ENV' : 'FAIL';
  test.error = error.stack;
  process.exitCode = 1;
  if (socket?.readyState === WebSocket.OPEN) await screenshot('failure.png').catch(() => {});
} finally {
  await stop();
  sampler?.kill();
  writeFileSync(RESULT, JSON.stringify(test, null, 2) + '\n');
  console.log(JSON.stringify(test));
}

function snapshotSupportsRollup(snapshot, provider) {
  return snapshot.sizeSource === 'none' && provider.fileSize === true;
}

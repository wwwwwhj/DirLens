import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {mkdirSync, readFileSync, writeFileSync} from 'node:fs';
import {createServer} from 'node:net';
import {resolve, dirname, join} from 'node:path';
import {once} from 'node:events';
import {setTimeout as wait} from 'node:timers/promises';

const [, , executable, outputDirectory, mode] = process.argv;
if (!executable || !outputDirectory || !['real', 'fixture'].includes(mode)) {
  throw Error('用法: node scripts/windows-flow.mjs <EXE> <新的输出目录> <real|fixture>');
}
const output = resolve(outputDirectory);
mkdirSync(output);
const home = join(output, 'app-data');
mkdirSync(home);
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
  child = spawn(resolve(executable), mode === 'fixture' ? ['--fixture'] : [], {
    cwd: dirname(resolve(executable)), stdio: 'ignore', env: {...process.env, FOLDER_INSPECTOR_ACCEPTANCE_DIR: home,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-address=127.0.0.1 --remote-debugging-port=${port}`},
  });
  const tab = await until(async () => {
    if (child.exitCode !== null) throw Error(`EXE 已退出，exit=${child.exitCode}`);
    const response = await fetch(`http://127.0.0.1:${port}/json/list`);
    return (await response.json()).find((e) => e.type === 'page' && e.webSocketDebuggerUrl);
  }, 'WebView2 未出现', 22_000);
  socket = new WebSocket(tab.webSocketDebuggerUrl);
  await once(socket, 'open');
  socket.addEventListener('message', (e) => {
    const data = JSON.parse(e.data);
    if (data.id) {operations.get(data.id)?.(data); operations.delete(data.id);}
    if (data.method === 'Runtime.exceptionThrown') errors.push(data.params.exceptionDetails.text);
  });
  await send('Runtime.enable');
  await until(() => js(() => Boolean(document.querySelector('.scope-strip button'))), '应用 UI 未出现');
  return Math.round(performance.now() - start);
}
async function stop() {
  if (!child || child.exitCode !== null || child.signalCode) return;
  const done = once(child, 'exit');
  try {await send('Browser.close');} catch {}
  await Promise.race([done, wait(1500)]);
  if (child.exitCode === null && !child.signalCode) child.kill();
  await done;
  socket?.close();
}
async function screenshot(name) {
  const result = await send('Page.captureScreenshot', {format: 'png'});
  writeFileSync(join(output, name), Buffer.from(result.data, 'base64'));
}
async function report(snapshotId, revision, nodeId, format) {
  const target = join(output, `验收报告.${format}`);
  const powershell = spawn('pwsh', ['-NoProfile', '-File', resolve('scripts/windows-save-dialog.ps1'), '-AppId', String(child.pid), '-Target', target], {stdio: 'inherit'});
  const finished = once(powershell, 'exit');
  const saved = await invoke('export_report', {snapshotId, revision, selection: [nodeId], format});
  assert.deepEqual(await finished, [0, null]);
  assert.equal(saved.count, 1);
  const contents = readFileSync(target, 'utf8');
  if (format === 'json') {
    const json = JSON.parse(contents);
    assert.equal(json.metadata.snapshot.id, snapshotId);
    assert.equal(json.directories[0].annotation.annotation.note, 'Windows 验收备注');
  } else {
    assert(contents.includes('报告元数据 JSON'));
    assert(contents.includes('Windows 验收备注'));
  }
}

try {
  test.results.firstInteractiveMs = await start();
  const sample = () => spawn('pwsh', ['-NoProfile','-File',resolve('scripts/windows-performance.ps1'),'-AppId',String(child.pid),'-OutputFile',join(output,'samples.jsonl')], {stdio: 'ignore'});
  if (mode === 'real') sampler = sample();
  const provider = await invoke('get_provider_status');
  test.results.provider = provider;
  assert.equal(provider.state, mode === 'real' ? 'ready' : 'fixture');
  assert(await until(() => click('.scope-strip button', '采集目录'), '采集按钮未启用'));
  const first = performance.now();
  await until(() => js(() => document.querySelectorAll('.dir-line').length > 0), '首批目录未进入 UI', 90_000);
  test.results.firstDirectoryInUiMs = Math.round(performance.now() - first);
  const job = await until(async () => {const item = await status(1); return item.finished && item;}, '采集未完成', 240_000);
  test.results.inventory = job;
  assert.equal(job.state, 'complete', JSON.stringify(job));
  const snap = (await invoke('list_snapshots', {scope})).find((item) => item.current);
  assert(snap.count > 0);
  if (mode === 'fixture') assert.equal(snap.count, 100_000);
  test.results.snapshot = {id: snap.id, count: snap.count, elapsedMs: snap.finished - snap.started, source: snap.source};
  const firstPage = await page(snap, view);
  assert(firstPage.rows.length <= 200);
  assert(firstPage.rows.every((r) => r.path.startsWith(scope)));
  if (firstPage.next) {
    const next = await page(snap, view, firstPage.next);
    assert(next.rows.every((row) => firstPage.rows.every((first) => first.id !== row.id)));
    await assert.rejects(page(snap, {...view, sort: 'largest'}, firstPage.next), /snapshot_stale/);
  }
  if (mode === 'real') {
    const windows = (await page(snap, {...view, search: 'Windows'})).rows.find((row) => row.path.toLowerCase() === 'c:\\windows');
    assert(windows);
    const detail = await invoke('get_directory_detail', {snapshotId: snap.id, nodeId: windows.id});
    assert(detail.directory.attribution.evidence.some((e) => e.kind === 'known_folder' && e.source === 'FOLDERID_Windows'));
    assert.equal(detail.directory.attribution.strategy, 'protected');
    const appList = await invoke('list_software', {offset: 0, search: ''});
    assert(appList.total > 0);
    test.results.softwareCount = appList.total;
    test.results.softwareLimitations = appList.limitations;
    const children = await page(snap, {...view, parent: windows.id});
    assert(children.rows.length > 0 && children.rows.every((row) => row.path.toLowerCase().startsWith('c:\\windows\\')));
    test.results.windowsChildrenOnFirstPage = children.rows.length;
  }
  const find = mode === 'fixture' ? '合成测试目录 099999' : firstPage.rows[0].name;
  const filter = performance.now();
  assert(await fill('input[aria-label="搜索目录"]', find));
  await until(() => js((find) => {const rows = [...document.querySelectorAll('.row-name')]; return document.querySelector('.results-heading p')?.textContent.includes('已索引目录') && rows.length && rows.every((row) => row.title.includes(find));}, find), '搜索目录未显示');
  test.results.filterUiMs = Math.round(performance.now() - filter);
  test.results.renderedRowCount = await js(() => document.querySelectorAll('.directory-table [data-virtual-row]').length);
  if (mode === 'fixture') {
    await fill('input[aria-label="搜索目录"]', '');
    await until(() => js(() => document.querySelectorAll('.directory-table [data-virtual-row]').length > 2), '虚拟列表未恢复');
    const render = await js(() => ({rendered: document.querySelectorAll('.directory-table [data-virtual-row]').length, footer: document.querySelector('.pagination').textContent}));
    assert(render.rendered < 80 && render.footer.includes('200'));
    test.results.virtualized = render;
    await screenshot('fixture.png');
  }
  assert(await click('.row-name'));
  await until(() => text('.selected-heading h3'), '目录说明未显示');
  const selectedPath = await js(() => document.querySelector('.selected-heading .path').title);
  assert(await fill('#note-text', 'Windows 验收备注'));
  assert(await click('.annotation button', '保存标注'));
  await until(async () => (await text('body')).includes('已保存本机标注'), '标注未保存');
  const fresh = (await invoke('list_snapshots', {scope})).find((item) => item.current);
  assert(fresh.revision > snap.revision);
  await assert.rejects(page(snap, view), /snapshot_stale/);
  const target = (await page(fresh, {...view, mode: 'all', search: selectedPath})).rows.find((r) => r.path === selectedPath);
  assert(target, '找不到已标注目录');
  if (mode === 'real') {
    await screenshot('directory.png');
    await report(fresh.id, fresh.revision, target.id, 'json');
    await report(fresh.id, fresh.revision, target.id, 'csv');
  }
  const nextJob = await invoke('start_inventory', {scope});
  const cancel = performance.now();
  await invoke('cancel_job', {jobId: nextJob});
  const stopped = await until(async () => {const item = await status(nextJob); return item.finished && item;}, '取消未完成');
  assert.equal(stopped.state, 'cancelled', JSON.stringify(stopped));
  test.results.cancel = {ms: Math.round(performance.now() - cancel), code: stopped.error?.code};
  assert.equal((await invoke('list_snapshots', {scope})).find((item) => item.current).id, fresh.id);
  test.results.appData = await invoke('get_app_data_status');
  let restartId = fresh.id;
  let restartNode = target.id;
  if (mode === 'real') {
    const refreshId = await invoke('start_inventory', {scope});
    const refresh = await until(async () => {
      const item = await status(refreshId);
      return item.finished && item;
    }, '第二次完整采集未结束', 240_000);
    assert.equal(refresh.state, 'complete', JSON.stringify(refresh));
    const generations = await invoke('list_snapshots', {scope});
    const latest = generations.find((item) => item.current);
    assert.notEqual(latest.id, fresh.id);
    assert(generations.some((item) => item.id === fresh.id && item.state === 'complete'));
    const refreshed = (await page(latest, {...view, mode: 'all', search: selectedPath})).rows.find((row) => row.path === selectedPath);
    assert(refreshed);
    restartId = latest.id;
    restartNode = refreshed.id;
    test.results.refresh = {count: latest.count, elapsedMs: latest.finished - latest.started, bytes: (await invoke('get_app_data_status')).cacheBytes};
  }
  await stop();
  test.results.restartInteractiveMs = await start();
  const restarted = (await invoke('list_snapshots', {scope})).find((item) => item.current);
  assert.equal(restarted.id, restartId);
  const reopened = await invoke('get_directory_detail', {snapshotId: restartId, nodeId: restartNode});
  assert.equal(reopened.annotation.annotation.note, 'Windows 验收备注');
  assert.deepEqual(errors, []);
  test.status = mode === 'real' ? 'PASS_WINDOWS' : 'PASS_LOGIC_ONLY';
} catch (error) {
  test.status = 'FAIL';
  test.error = error.stack;
  process.exitCode = 1;
  if (socket?.readyState === WebSocket.OPEN) await screenshot('failure.png').catch(() => {});
} finally {
  writeFileSync(RESULT, JSON.stringify(test, null, 2) + '\n');
  console.log(JSON.stringify(test));
  await stop();
  sampler?.kill();
}

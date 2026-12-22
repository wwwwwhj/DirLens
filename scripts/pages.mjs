// 只控制测试进程的本机 WebView2。返回是否已出现数据区域，不读取目录文本。
import {once} from 'node:events';
import {setTimeout as pause} from 'node:timers/promises';

const port = Number(process.argv[2]);
const page = process.argv[3];
const target = {
  software: ['按软件', '[aria-label="软件占用"]'],
  junk: ['垃圾与缓存', '.classification-ribbon'],
  dev: ['开发环境', '[aria-label="开发目录用途"]'],
  residue: ['疑似残留', '[aria-label="登记依据"]'],
  space: ['空间分析', '.area-crumbs'],
  history: ['快照对比', '.growth-summary > div:nth-child(4)'],
  settings: ['设置', '#scan-settings'],
}[page];
if (!target) throw Error('不支持的测试页');
const limit = setTimeout(() => process.exit(2), 30000);
const tabs = await (await fetch('http://127.0.0.1:' + port + '/json/list')).json();
const tab = tabs.find(t => t.type === 'page' && new URL(t.url).hostname === 'tauri.localhost');
if (!tab) throw Error('未找到原版验收窗口');
const ws = new WebSocket(tab.webSocketDebuggerUrl);
await once(ws, 'open');

let id = 0;
async function evaluate(expression) {
  const response = once(ws, 'message');
  ws.send(JSON.stringify({id: ++id, method: 'Runtime.evaluate', params: {expression}}));
  const [event] = await response;
  return JSON.parse(event.data).result?.result?.value;
}
const controls = page === 'residue' ? '[aria-label="分析视图"] .ant-segmented-item-label' : '[aria-label="视图"] button';
const button = page === 'settings' ? 'document.querySelector(".settings-trigger")' :
  `Array.from(document.querySelectorAll('${controls}')).find(b=>b.textContent.includes('${target[0]}'))`;
if (!await evaluate(`(() => {const b=${button}; if (!b || b.disabled) return false; b.click(); return true;})()`)) {
  throw Error('原版导航未就绪');
}
while (!await evaluate(`!!document.querySelector('${target[1]}')`)) await pause(100);
ws.close();
clearTimeout(limit);

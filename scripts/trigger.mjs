// 与 scripts/windows-flow.mjs 一样，只在隔离启动的原版 WebView2 内点采集按钮。
import {once} from 'node:events';
import {setTimeout as wait} from 'node:timers/promises';
const port = Number(process.argv[2]);
const timeout = setTimeout(() => process.exit(2), 15000);
const tabs = await (await fetch('http://127.0.0.1:' + port + '/json/list')).json();
const page = tabs.find(t => t.type === 'page' && new URL(t.url).hostname === 'tauri.localhost');
if (!page) throw Error('未找到测试窗口');
const ws = new WebSocket(page.webSocketDebuggerUrl);
await once(ws, 'open');
for (let id=1; id<=100; id++) {
  const response = once(ws, 'message');
  ws.send(JSON.stringify({id,method:'Runtime.evaluate',params:{
    expression: '(() => {const b=document.querySelector("[data-action=inventory]:enabled"); if (!b) return false; b.click(); return true})()'
  }}));
  const [event] = await response;
  if (JSON.parse(event.data).result?.result?.value) {
    clearTimeout(timeout);
    ws.close();
    break;
  }
  await wait(100);
}
if (ws.readyState === WebSocket.OPEN) throw Error('原版采集按钮未就绪');

import {useEffect, useState} from 'react';
import {getCurrentWindow} from '@tauri-apps/api/window';
import {isTauri} from '@tauri-apps/api/core';

export function SidebarToggle({collapsed, toggle}: {collapsed: boolean; toggle: () => void}) {
  const label = collapsed ? '展开侧栏' : '收起侧栏';
  return <button className="icon-button rail-toggle" title={label} aria-label={label}
    aria-expanded={!collapsed} aria-controls="sidebar" onClick={toggle}>
    <svg viewBox="0 0 24 24" className="icon" aria-hidden="true">
      <rect x="2.5" y="4" width="19" height="16" rx="3.5" /><path d="M9 4v16M5.5 8h.5m-.5 3h.5" />
    </svg>
  </button>;
}

export function WindowControls({close, run}: {
  close: () => void;
  run: (work: () => Promise<unknown>) => Promise<void>;
}) {
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    if (!isTauri()) return;
    const update = () => void run(async () => setMaximized(await getCurrentWindow().isMaximized()));
    update();
    window.addEventListener('resize', update);
    return () => window.removeEventListener('resize', update);
  }, [run]);

  if (!isTauri()) return null;
  const sizeLabel = maximized ? '还原窗口' : '最大化窗口';
  return <div className="window-controls" data-tauri-drag-region="false" role="group" aria-label="窗口控制">
    <button title="最小化窗口" aria-label="最小化窗口" onClick={() => void run(() => getCurrentWindow().minimize())}>
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M2.5 8h11" /></svg>
    </button>
    <button className="window-max" title={sizeLabel} aria-label={sizeLabel}
      onClick={() => void run(() => getCurrentWindow().toggleMaximize())}>
      <svg viewBox="0 0 16 16" aria-hidden="true">
        {maximized ? <><path d="M5 4V2.5h8.5V11H12" /><rect x="2.5" y="5.5" width="8" height="8" rx="1.2" /></> :
          <rect x="3" y="3" width="10" height="10" rx="1.6" />}
      </svg>
    </button>
    <button className="window-close" title="关闭窗口" aria-label="关闭窗口" onClick={close}>
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m3.5 3.5 9 9m0-9-9 9" /></svg>
    </button>
  </div>;
}

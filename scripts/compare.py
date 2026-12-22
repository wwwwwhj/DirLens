"""从仓库根目录运行。使用正在运行的 Everything 与独立临时数据库。"""
import ctypes
import os
from pathlib import Path
import re
import socket
import sqlite3
import subprocess
import time

import psutil
import win32gui as gui
import win32process
import win32ui
from PIL import Image

user = ctypes.windll.user32
user.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))

out = Path(".work/verification").resolve()
out.mkdir(parents=True, exist_ok=True)
programs = {
    "cpui": Path("target/release/dir-lens.exe").resolve(),
}


def require_baseline():
    path = os.environ.get("DIR_LENS_BASELINE")
    if not path or not Path(path).is_file():
        raise SystemExit("对比或升级验收需要用 DIR_LENS_BASELINE 指定旧版 Tauri 可执行文件。")
    programs["tauri"] = Path(path).resolve()


def window(pid):
    handles = []

    def check(h, _):
        if gui.IsWindowVisible(h) and win32process.GetWindowThreadProcessId(h)[1] == pid:
            if gui.GetClientRect(h)[2] > 550:
                handles.append(h)

    gui.EnumWindows(check, None)
    return handles[0] if handles else None


def grab(h, region=None):
    _, _, w, height = gui.GetClientRect(h)
    if region:
        w, height = region[2:]
    handle = gui.GetDC(h)
    dc = win32ui.CreateDCFromHandle(handle)
    mem = dc.CreateCompatibleDC()
    bmp = win32ui.CreateBitmap()
    bmp.CreateCompatibleBitmap(dc, w, height)
    old = mem.SelectObject(bmp)
    try:
        if not user.PrintWindow(h, mem.GetSafeHdc(), 3):
            raise RuntimeError("窗口抓取失败")
        return Image.frombytes("RGB", (w, height), bmp.GetBitmapBits(True), "raw", "BGRX")
    finally:
        mem.SelectObject(old)
        gui.DeleteObject(bmp.GetHandle())
        mem.DeleteDC()
        gui.ReleaseDC(h, handle)


def memory(p):
    proc = psutil.Process(p.pid)
    group = [proc] + proc.children(recursive=True)
    samples = []
    for child in group:
        try:
            samples.append(child.memory_info())
        except psutil.NoSuchProcess:
            continue
    return dict(main=round(samples[0].rss / 2**20, 2),
                total=round(sum(s.rss for s in samples) / 2**20, 2),
                private=round(sum(s.private for s in samples) / 2**20, 2),
                children=len(samples)-1)



def start(name, home, capture=False):
    env = dict(os.environ, DIR_LENS_ACCEPTANCE_DIR=str(home))
    port = None
    if name == "tauri" and capture:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = (
            f"--remote-debugging-address=127.0.0.1 --remote-debugging-port={port}")
    exe = programs[name]
    before = time.perf_counter()
    p = subprocess.Popen([exe], env=env, cwd=exe.parent, creationflags=subprocess.CREATE_NO_WINDOW)
    while time.perf_counter() - before < 12:
        if p.poll() is not None:
            raise RuntimeError(p.returncode)
        h = window(p.pid)
        if h:
            return p, h, before, port
        time.sleep(.01)
    p.terminate()
    raise TimeoutError("无测试窗口")


def stop(p, h):
    if p.poll() is None:
        gui.PostMessage(h, 16, 0, 0)
        try:
            p.wait(3)
        except subprocess.TimeoutExpired:
            p.terminate()
            p.wait()
    # WebView2 退出后需要短暂时间释放缓存文件。
    time.sleep(.6)


def key(h, v):
    flags = 1 | (user.MapVirtualKeyW(v, 0) << 16)
    if 33 <= v <= 40:
        flags |= 1 << 24
    user.PostMessageW(h, 256, v, flags)
    user.PostMessageW(h, 257, v, flags | 0xc0000000)
    time.sleep(.05)


def rows_visible(image, name, scale):
    # 检测前三行名称区域的笔画，排除白屏、纯色背景、工具栏和加载占位符。
    x, y = (65, 165) if name == "cpui" else (296, 237)
    for i in range(3):
        top = y + 36 * i
        area = tuple(round(v * scale) for v in (x, top-9, x+120, top+9))
        histogram = image.crop(area).convert("L").histogram()
        if min(sum(histogram[:140]), sum(histogram[180:])) < 38 * scale**2:
            return False
    return True



def check_db(home):
    db = home/"analysis"/"inventory.sqlite3"
    with sqlite3.connect(db.as_uri()+"?mode=ro", uri=True) as conn:
        rec = conn.execute("SELECT count,state FROM snapshot WHERE current=1").fetchone()
        assert rec and rec[0] > 0 and rec[1] == "complete", rec
    conn.close()
    return rec[0]


def capture(name, home):
    p, h, _, port = start(name, home, True)
    try:
        time.sleep(3)
        log = home / "activity.log"
        baseline = memory(p)
        if name == "cpui":
            key(h, 116)
        else:
            subprocess.run(["node", "scripts/trigger.mjs", str(port)], check=True, timeout=22)
        deadline = time.monotonic()+120
        samples = []
        while time.monotonic() < deadline:
            samples.append(memory(p))
            if log.exists():
                match = re.search(r"job=inventory state=(\w+) elapsed_ms=(\d+) processed=(\d+) code=(\S+)",
                                  log.read_text(encoding="utf-8-sig"))
                if match:
                    assert match[1] == "complete", match.groups()
                    break
            time.sleep(.09)
        else:
            raise TimeoutError("采集未完成")
        time.sleep(3)
        count = check_db(home)
        assert count == int(match[3])
        return dict(app=name, count=count, job_ms=int(match[2]), before=baseline,
                    peak_mib=max(m["total"] for m in samples), after=memory(p))
    finally:
        stop(p, h)


def launch(name, home):
    p, h, t, _ = start(name, home)
    try:
        scale = user.GetDpiForWindow(h)/96
        while True:
            frame = grab(h, (0, 0, round(440*scale), round(330*scale)))
            elapsed = round((time.perf_counter()-t)*1000, 1)
            if rows_visible(frame, name, scale):
                break
            if elapsed > 12000:
                raise TimeoutError("无法识别目录前三行")
            time.sleep(.015)
        time.sleep(3)
        assert rows_visible(grab(h), name, scale)
        return dict(app=name, rows_ms=elapsed, idle=memory(p))
    finally:
        stop(p, h)

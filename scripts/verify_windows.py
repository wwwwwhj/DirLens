"""仅用临时用户目录验证发布程序。原版写入独立验收库，不打开用户的真实数据库。"""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

import win32api
import win32con
from PIL import ImageChops

from benchmark import win, out, prepare


def fingerprints(root):
    paths = [root/"settings.json", root/"user-rules.json"]
    paths.extend((root/"analysis").glob("*.sqlite3"))
    values = {}
    for path in paths:
        if path.is_file():
            with path.open("rb") as handle:
                values[path.name] = hashlib.file_digest(handle, "sha256").hexdigest()
    return values


def displays(h):
    user = win.user
    user.GetWindowDpiAwarenessContext.restype = ctypes.c_void_p
    user.AreDpiAwarenessContextsEqual.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
    ctx = user.GetWindowDpiAwarenessContext(h)
    assert user.AreDpiAwarenessContextsEqual(ctx, ctypes.c_void_p(-4)), "未启用 PerMonitorV2"
    for size in (win32con.ICON_SMALL, win32con.ICON_BIG):
        assert win.gui.SendMessage(h, win32con.WM_GETICON, size, 0), f"窗口图标缺失 {size=}"
    monitors = win32api.EnumDisplayMonitors()
    # 仅移动当前验收进程的窗口，不修改系统缩放和屏幕排列。
    trace = []
    for monitor, _, _ in monitors + monitors[:1]:
        x, y, right, bottom = win32api.GetMonitorInfo(monitor)["Work"]
        for ratio in (0.78, 0.96):
            win.gui.SetWindowPos(h, 0, x+8, y+8, int((right-x)*ratio),
                                 int((bottom-y)*ratio), 0x0014)
            time.sleep(.7)
            dpi = user.GetDpiForWindow(h)
            frame = win.grab(h)
            assert win.rows_visible(frame, "cpui", dpi/96)
            assert user.SendMessageTimeoutW(h, 0, 0, 0, 2, 1500, None)
            trace.append(dict(dpi=dpi, width=frame.width, height=frame.height))
    return dict(per_monitor_v2=True, count=len(monitors), sizes=trace,
                mixed_dpi=len({row["dpi"] for row in trace}) > 1)


def check_views(h):
    scale = win.user.GetDpiForWindow(h)/96
    def signature():
        frame = win.grab(h)
        region = tuple(round(n*scale) for n in (0,65,665,156))
        return frame.crop(region).convert("L")
    pages = []
    for key, pause in [(118,2),(119,2),(121,5),(113,2),(120,6),(114,6),(115,2),(112,2)]:
        win.key(h,key)
        time.sleep(pause)
        pages.append(signature())
    assert win.rows_visible(win.grab(h),"cpui",scale)
    distinct = all(ImageChops.difference(a,b).getbbox()
                   for i,a in enumerate(pages) for b in pages[:i])
    assert distinct, "有页面没有切换"
    return len(pages)


def check(exe,upgrade):
    if upgrade:
        win.require_baseline()
    win.programs["cpui"]=exe
    meta = dict(sha256={"cpui":hashlib.sha256(exe.read_bytes()).hexdigest()},upgrade=upgrade)
    with tempfile.TemporaryDirectory(dir=out, prefix="transfer-") as tmp:
        profile = Path(tmp)
        # 默认库随程序移动，必须连同两个 exe 和 SDK 一起隔离。
        portable = profile/"portable"
        portable.mkdir()
        shutil.copy2(exe, portable)
        shutil.copy2(exe.with_name("dir-lens-cli.exe"), portable)
        shutil.copytree(exe.parent/"vendor"/"everything", portable/"vendor"/"everything")
        exe = portable/exe.name
        new = portable/"data"
        old = prepare(new if upgrade else profile/"source")
        if upgrade:
            meta["sha256"]["tauri"]=hashlib.sha256(win.programs["tauri"].read_bytes()).hexdigest()
        source = win.capture("tauri" if upgrade else "cpui",old)
        before = fingerprints(old)
        assert "inventory.sqlite3" in before
        env = dict(os.environ, USERPROFILE=tmp, LOCALAPPDATA=tmp)
        for k in ("DIR_LENS_ACCEPTANCE_DIR","DIR_LENS_DATA_DIR"):
            env.pop(k,None)
        args = [exe] if upgrade else [exe,"--import-from",old]
        p = subprocess.Popen(args,env=env,cwd=profile)
        h = None
        try:
            deadline = time.monotonic()+90
            while p.poll() is None and time.monotonic()<deadline:
                h = win.window(p.pid)
                if h and (new/"analysis"/"inventory.sqlite3").exists():
                    break
                time.sleep(.2)
            assert h and win.gui.GetWindowText(h)=="DirLens 目录镜", "未找到正式窗口"
            time.sleep(3)
            assert win.check_db(new)==source["count"]
            assert upgrade or before==fingerprints(old), "导入改变了原版持久文件"
            meta.update(count=source["count"],displays=displays(h))
            print(meta["displays"],flush=True)
            win.key(h,116)
            time.sleep(10)
            assert win.check_db(new)>0 and (upgrade or before==fingerprints(old))
            meta["views"] = check_views(h)
        finally:
            if h:
                win.stop(p,h)
            elif p.poll() is None:
                p.terminate()
                p.wait()
        assert p.returncode==0
        cli = exe.with_name("dir-lens-cli.exe")
        meta["sha256"]["cli"] = hashlib.sha256(cli.read_bytes()).hexdigest()
        def run(*args):
            response = subprocess.run([cli,*args,"--json"],env=env,cwd=exe.parent,
                                      check=True,stdout=subprocess.PIPE,timeout=60)
            return json.loads(response.stdout)
        status = run("status")
        assert status["readonly"] and Path(status["dataDir"])==new
        assert any(len(d["snapshots"])==2 for d in status["drives"])
        commands = ("analyze","dev-projects","residue","insights","growth")
        for command in commands:
            assert run(command,"--drive","C:\\") is not None
        assert run("rules") and run("explain","C:\\Windows")
        assert upgrade or before==fingerprints(old)
        if not upgrade:
            meta["source_unchanged"]=True
        meta.update(cli_checked=True,cli_commands=["status",*commands,"rules","explain"],
                    exit_code=p.returncode)
    (out/("upgrade.json" if upgrade else "windows.json")).write_text(json.dumps(meta,indent=2),encoding="utf-8")
    print("Windows 验收通过",meta["count"],meta["views"])


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--exe",type=Path,default=win.programs["cpui"])
    parser.add_argument("--upgrade",action="store_true",help="在原版写入的临时库上验证原位升级")
    args=parser.parse_args()
    check(args.exe.resolve(),args.upgrade)

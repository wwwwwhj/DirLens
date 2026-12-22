"""从仓库根目录运行，使用 Win32 窗口检测与采样。"""
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time

import psutil
from PIL import ImageChops

sys.dont_write_bytecode = True
import compare as win

out = win.out


def digest():
    return {k: hashlib.sha256(v.read_bytes()).hexdigest() for k,v in win.programs.items()}


def prepare(home):
    home.mkdir()
    (home/"settings.json").write_text(json.dumps(dict(theme="light",showFiles=True,
        inspectorOpen=True,defaultSort="largest",snapshotsPerDrive=3)),encoding="utf-8")
    return home


def page_signature(h):
    # 仅在内存中核对标题和工具栏，不保存包含路径的画面。
    scale=win.user.GetDpiForWindow(h)/96
    w,top,bottom=[round(v*scale) for v in (650,65,149)]
    return win.grab(h,(0,0,w,bottom)).crop((0,top,w,bottom)).convert("L")


def pages(name, home):
    # 两版分别复用各自的库。第二次采集后才有同卷可比的完整快照。
    old,_=snapshot(home)
    p,h,_,port=win.start(name,home,True)
    try:
        time.sleep(3)
        if name=="cpui":
            win.key(h,116)
        else:
            subprocess.run(["node","scripts/trigger.mjs",str(port)],check=True,timeout=22)
        until=time.monotonic()+90
        while time.monotonic()<until:
            current,n=snapshot(home)
            if current>old and n>0:
                break
            time.sleep(.25)
        else:
            raise TimeoutError("第二份快照未完成")
        time.sleep(3)
        rec=dict(app=name,count=win.check_db(home))
        scale=win.user.GetDpiForWindow(h)/96
        seen=[]
        for tab,code in [("junk",118),("dev",119),("software",121),("space",113),
                         ("residue",120),("history",114),("settings",115)]:
            if name=="tauri":
                subprocess.run(["node","scripts/pages.mjs",str(port),tab],check=True,timeout=35)
            else:
                win.key(h,code)
                time.sleep(.5)
                # 检查列表、分析内容或设置表单的笔画。
                deadline=time.monotonic()+30
                while True:
                    frame=win.grab(h)
                    width=frame.width/scale
                    x=max(24,(width-1000)/2)
                    region={"junk":(55,155,410,255),"dev":(55,155,410,255),
                            "software":(22,177,600,305),
                            "residue":(22,204,450,292),
                            "space":(width-320,263,width-30,400),
                            "history":(22,273,580,299),
                            "settings":(x+12,230,x+186,393)}[tab]
                    counts=frame.crop(tuple(round(v*scale) for v in region)).convert("L").histogram()
                    if sum(counts[:155])>90*scale**2:
                        break
                    if time.monotonic()>deadline:
                        raise TimeoutError(tab+" 数据区域未就绪")
                    time.sleep(.12)
            time.sleep(3)
            rec[tab]=win.memory(p)
            if name=="cpui":
                # 忙碌时导航键可能被拒绝，不能把上一页的内存算给本页。
                title=page_signature(h)
                assert all(ImageChops.difference(title,v).getbbox() for v in seen), tab
                seen.append(title)
        return rec
    finally:
        win.stop(p,h)


def measure():
    win.require_baseline()
    results = dict(sha256=digest(), captures=[], launches=[], pages=[])
    for i in range(3):
        with tempfile.TemporaryDirectory(dir=out, prefix="ab-") as tmp:
            order = ["tauri","cpui"] if i%2==0 else ["cpui","tauri"]
            for name in order:
                rec=win.capture(name,prepare(Path(tmp)/name))
                results["captures"].append(rec)
                print(i,name,rec["job_ms"],rec["count"],flush=True)
            for name in order:
                win.launch(name,Path(tmp)/name)
            for name in reversed(order):
                rec=win.launch(name,Path(tmp)/name)
                results["launches"].append(rec)
                print(i,name,rec["rows_ms"],rec["idle"]["total"],flush=True)
            for name in order:
                rec=pages(name,Path(tmp)/name)
                results["pages"].append(rec)
                print(i,name,[rec[k]["total"] for k in ("junk","dev","software","space","residue","history","settings")],flush=True)
        (out/"results.json").write_text(json.dumps(results,indent=2),encoding="utf-8")
    assert digest()==results["sha256"]


def snapshot(home):
    db=home/"analysis/inventory.sqlite3"
    if not db.is_file():
        return 0,0
    con=sqlite3.connect(db.as_uri()+"?mode=ro",uri=True,timeout=2)
    try:
        return con.execute("SELECT id,count FROM snapshot WHERE current=1 AND state='complete'").fetchone() or (0,0)
    finally:
        con.close()


def soak():
    results=dict(views_per_cycle=8,sha256={"cpui":hashlib.sha256(win.programs["cpui"].read_bytes()).hexdigest()},samples=[],cycles=0,captures=[],timeouts=0,distinct_cycles=0)
    def checkpoint():
        (out/"endurance.json").write_text(json.dumps(results,indent=2),encoding="utf-8")

    with tempfile.TemporaryDirectory(dir=out,prefix="soak-") as tmp:
        home=prepare(Path(tmp)/"cpui")
        p,h,_,_=win.start("cpui",home)
        proc=psutil.Process(p.pid)
        try:
            time.sleep(3)
            begin=time.monotonic()
            latest=0
            def sample():
                assert p.poll() is None and win.gui.IsWindow(h), "目录镜窗口已退出"
                t=time.monotonic()
                ok=win.user.SendMessageTimeoutW(h,0,0,0,2,1500,None)
                delay=round((time.monotonic()-t)*1000,2)
                if not ok:
                    results["timeouts"]+=1
                results["samples"].append(dict(s=round(t-begin,1),rss=win.memory(p)["total"],
                    private=round(proc.memory_info().private/2**20,2),handles=proc.num_handles(),
                    threads=proc.num_threads(),response_ms=delay))
            def pause(seconds):
                until=time.monotonic()+seconds
                while time.monotonic()<until:
                    sample()
                    time.sleep(min(2,max(0,until-time.monotonic())))
            def collect():
                nonlocal latest
                win.key(h,116)
                deadline=time.monotonic()+90
                while time.monotonic()<deadline:
                    pause(1)
                    fresh,n=snapshot(home)
                    if fresh>latest and n>0:
                        latest=fresh
                        results["captures"].append(n)
                        pause(3)
                        return
                raise TimeoutError("未发布新的完整快照")
            collect()
            collect()
            while time.monotonic()-begin<900:
                frames=[]
                # 从页面标题和工具栏核对是否完成切换，不把画面写入文件。
                for key, seconds in [(118,2),(119,2),(121,4),(113,2),(120,6),
                                     (114,7),(115,2),(112,2)]:
                    win.key(h,key)
                    pause(seconds)
                    frames.append(page_signature(h))
                if all(ImageChops.difference(f,g).getbbox() for i,f in enumerate(frames) for g in frames[:i]):
                    results["distinct_cycles"]+=1
                for k in [36,39,40,34,33,36,37]:
                    win.key(h,k)
                pause(3)
                results["cycles"]+=1
                results.setdefault("idle",[]).append(results["samples"][-1])
                if results["cycles"]%4==0:
                    collect()
                checkpoint()
                if results["cycles"]%5==0:
                    print(results["cycles"],len(results["captures"]),results["samples"][-1],flush=True)
            win.key(h,112)
            pause(5)
            assert win.rows_visible(win.grab(h),"cpui",win.user.GetDpiForWindow(h)/96)
            assert win.check_db(home)==results["captures"][-1]
            results["elapsed_s"]=round(time.monotonic()-begin,1)
            with sqlite3.connect((home/"analysis"/"inventory.sqlite3").as_uri()+"?mode=ro",uri=True) as conn:
                results["quick_check"]=conn.execute("PRAGMA quick_check").fetchone()[0]
                assert results["quick_check"]=="ok"
            conn.close()
            results["completed"]=True
        finally:
            win.stop(p,h)
            results["exit_code"]=p.returncode
            checkpoint()
    assert p.returncode==0 and results["timeouts"]==0 and results["cycles"]>=10 and results["cycles"]==results["distinct_cycles"]
    print("completed",results["elapsed_s"],results["cycles"],len(results["samples"]))


if __name__=="__main__":
    if sys.argv[1:]==["soak"]:
        soak()
    elif sys.argv[1:]==["compare"]:
        measure()
    else:
        raise SystemExit("benchmark.py compare | soak")

"""把 DiskAcc 主清理、微信、QQ 和大文件中的文件条件编译成快照规则，不运行脚本。"""
import argparse
import hashlib
import json
import re
import xml.etree.ElementTree as ET
from collections import Counter
from pathlib import Path

ROOTS = {
    "%appdata%": "RoamingAppData", "%localappdata%": "LocalAppData",
    "%programdata%": "ProgramData", "%allusersprofile%": "ProgramData",
    "%userprofile%": "UserProfile", "%temp%": "Temp", "%public%": "Public",
    "%systemdrive%": "SystemDrive", "%alldisk%": "DriveRoot", "c:": "C:",
    "%windir%": "Windows", "%systemroot%": "Windows",
    "%programfiles(x86)%": "ProgramFilesX86", "%programfiles%": "ProgramFiles",
    # %download% 来自各应用自己的 mapping，不能替换为用户的下载目录。
    "%commonprogramfiles%": "Common",
}


def expression(value):
    # 目录前缀排除可以直接用匹配器的反向条件表示。
    negative = re.fullmatch(r"<\(\?!\(([A-Za-z ]+)\)\)\.\*>", value)
    if negative:
        return "!^" + negative[1]
    # Rust regex 不支持前后查找，不能丢掉断言后放宽条件。
    if not value.startswith("<") or not value.endswith(">") or "(?" in value:
        raise ValueError("特殊表达式")
    # 有些 GUID 模式将最外面的花括号写作普通字符。
    pattern = re.sub(r"(?<!\\)\{(?!\d+(?:,\d*)?\})", r"\\{", value[1:-1])
    re.compile(pattern)
    return "=" + pattern


def compile_dir(item, action, entry):
    path = entry.attrib["path"].strip("\\")
    base, _, rest = path.partition("\\")
    if base.lower() not in ROOTS:
        raise ValueError("动态位置")
    parts = []
    segments = re.findall(r"<[^>]+>|[^\\<>]+", rest)
    for part in segments:
        if part.lower() == "%enum%":
            parts.append("=.+")
        elif part.startswith("<"):
            parts.append(expression(part))
        elif "%" in part or part.startswith(("!", "=", "@")) or part in (".", ".."):
            raise ValueError("动态位置")
        else:
            parts.append(part.lower())
    if "\\".join(segments) != rest:
        raise ValueError("特殊表达式")
    mask = entry.get("wildcard", "").lower()
    if not mask or entry.get("accesspolicy") or entry.get("vwildcard"):
        raise ValueError("特殊操作")
    depth = int(entry.get("depth", 0)) if entry.get("recursion") == "1" else 0
    rule = dict(base=ROOTS[base.lower()], parts=parts, mask=mask, depth=depth)
    if entry.get("filtration"):
        rule["exclude"] = entry.get("filtration").lower()
    if entry.get("nameRegular"):
        rule["regular"] = expression(entry.get("nameRegular"))
    age = entry.get("filetimelimit2") or entry.get("filetimelimit") or action.get("filetimelimit")
    if age:
        rule["within" if age.startswith("0;") else "minutes"] = int(age.removeprefix("0;"))
    if entry.get("checksoft") == "1":
        rule["check"] = item.get("name")
    if entry.get("checkSysUpdate") == "1":
        rule["check"] = "windowsUpdate"
    if action.get("svcname"):
        rule["check"] = action.get("svcname")
    return rule


def compile_script(export, entry):
    uuid = entry.get("uuid")
    if entry.get("scfiletimelimit") != "0":
        return None
    # 仅转译已核对的 Scan.lua，源脚本变化时不能继续使用旧条件。
    if uuid == "8ACDEDD7-D2EC-48D3-A4BB-39B1365C956E":
        digest = "9d6366993fb4289351d0c4dc28d1acaf37c9b35986dffdd19d22ce5ef84963eb"
        rule = dict(base="@edgeCore", parts=[r"=[1-9][0-9]*(\.[0-9]+){3}"],
                    mask="*.*", depth=10, older={"current": "@edgeVersion"})
    elif uuid == "620ED066-B216-97C1-0C29-2E7ACCF21636":
        digest = "32d0d4ef74dea16c9a78d00c4f28066f7f526beae4be2c5f3a63db8f421181f2"
        rule = dict(base="ProgramData", parts=["microsoft", "windows defender", "platform",
                                              r"=([0-9]+\.){3}[0-9]+(-0)?"],
                    mask="*.*", depth=10, platform_versions=True)
    else:
        return None
    source = export / "scripts" / "refs" / uuid / "Scan.lua"
    if not source.is_file() or hashlib.sha256(source.read_text("utf-8-sig").encode()).hexdigest() != digest:
        return None
    return rule


# 原始脚本由宿主执行。这里只接受核对过的版本，按清单顺序连同编号校验。
LITE_DIGESTS = {
    "klitesearch": "cb1f16eea1af677dd14cdb87e333058bdf3c1c3c1e2aba8ea046c356c253a46d",
    "kwclitesearch": "16b0bfbf93cc14fcebf424d5b44058f1363ac10ea3e89e1d535c1da0175eef49",
    "kqqlitesearch": "fa8478d878a18a394a957faf5aa7ac74bb34cca45c4d66ab615e740f30b71e6c",
}


def check_scripts(export, lite, refs):
    digest = hashlib.sha256()
    for number, ref in refs.items():
        uuid = ref.attrib["uuid"].upper()
        if not re.fullmatch(r"[A-F0-9-]{36}", uuid) or ref.get("limit") != "0":
            raise ValueError(f"{lite} {number} 引用已变化")
        source = export / "scripts/all/refs" / uuid / "Scan.lua"
        digest.update(number.encode() + source.read_text("utf-8-sig").encode())
    if digest.hexdigest() != LITE_DIGESTS[lite]:
        raise ValueError(f"{lite} 脚本已变化，需重新核对")


WHITE = "*.msi;*.sys;*.ini;*.dll;*.bin;*.lnk"


def condition(base, path, depth=0, mask="*.*", exclude=""):
    rule = dict(base=base, parts=path.split("/"), mask=mask, depth=depth)
    if exclude:
        rule["exclude"] = exclude
    return rule


def received(number, qq):
    types = ["txt csv ppt doc xls docx xlsx pptx odf pdf wps wpt dot dotx docm dotm xlsm xltm xltx pot potx pat dwg dwt dwf rp xmind",
             "mp4 mov dv avi pgf qsv tqs mkv rmvb qlv tdl tdi tii tpt vob",
             "jpg png psd jpeg tiff swf svg bmp gif raw", "mp3 ape wav flac aac",
             "zip rar 7z fzip rar4 gz iso img"]
    ids = [2015, 2012, 2013, 2016, 2014] if qq else [1018, 1019, 1020, 1021, 1022]
    mask, exclude = "*.*", "" if qq else WHITE
    if number in ids:
        mask = ";".join("*." + ext for ext in types[ids.index(number)].split())
    else:
        exclude += ";" + ";".join("*." + ext for ext in " ".join(types).split())
    if qq:
        return [condition("@qq", "=[0-9]+/filerecv", 3, mask, exclude)]
    return [condition(base, path, 5, mask, exclude) for base, path in [
        ("@wx", "=.+/files"), ("@wx", "=.+/filestorage/file/=.*-.*"),
        ("@wx", "=.+/filestorage/msgattach/=.{32}/file/=.*-.*"), ("@store", "=.+/files"),
        ("@wx4", WX4 + "/msg/file/=.*-.*"), ("@wx4", WX4 + "/business/migrate/local")]]


WX4 = "!^(all_users|backup|wmpf)$"


def wechat_rules(n, standalone):
    def roaming(path, mask, depth):
        return condition("RoamingAppData", "tencent/" + path, depth, mask)

    def user(path, depth=0, mask="*.*", base="@wx"):
        prefix = WX4 if base == "@wx4" else "=.+"
        return condition(base, prefix + "/" + path, depth, mask, WHITE if mask == "*.*" else "")

    if n == 1001:
        logs = "*.log;*.xlog;*.err;*.dump;*.mmap3"
        rules = [roaming("wechat/log", logs, 0), roaming("wechatappstore/log", logs, 0),
                 roaming("xwechat/log", logs, 3)]
        if standalone:
            rules.append(condition("RoamingAppData", "tencent/wechat/qqbrowser plugin/log", exclude=WHITE))
        return rules
    if n == 1002:
        return [roaming("wechat/log/=wx.+", "?*.xlog", 0), user("applet/=wx.+/usr/miniprogramlog")]
    if n == 1003:
        return [condition("ProgramData", "tencent/wechat/patch"), roaming("wechat/patch", "*.*", 0),
                user("=resupdate.*")]
    if n == 1004:
        return [condition("@wx", "applet/=wx.+", 1, exclude=WHITE), user("applet/=wx.+/temp")]
    if n == 1005:
        return [user(path, 4, "*.jpg;*.gif;*.png", base)
                for base, paths in [("@wx", ["attachment", "image", "filestorage/cache/=.+"]),
                                    ("@store", ["attachment", "image"])] for path in paths]
    if n == 1006:
        return [condition("@wx", "all users", mask="?*.jpg")] + [
            user(path, 6, base=base) for base, paths in [
                ("@wx", ["hdheadimage", "data/favorite", "filestorage/general/hdheadimage",
                         "filestorage/fav/data", "filestorage/fav/thumb", "filestorage/fav/temp"]),
                ("@wx4", ["business/favorite", "business/xeditor/xeditorbackup", "cache", "temp"]),
                ("@store", ["hdheadimage", "data/favorite"])] for path in paths]
    if n == 1007:
        return [user(path, 2, "?*.jpg;?*.dat;?*.gif", base) for base, paths in [
            ("@wx", ["data", "filestorage/image/thumb", "filestorage/image/=.*-.*",
                     "filestorage/msgattach/=.{32}/image/=.*-.*", "filestorage/msgattach/=.{32}/thumb/=.*-.*"]),
            ("@store", ["data"]), ("@wx4", ["msg/attach/=.{32}/=.*-.*/img"])] for path in paths] + [
            user("msg/attach/=.{32}/=.*-.*/rec/=.+/img", 2, base="@wx4")]
    if n == 1008:
        return [user(path, 1, "?*.mp4", base) for base, paths in [
            ("@wx", ["video", "filestorage/video", "filestorage/msgattach/=.{32}/video"]),
            ("@store", ["video"]), ("@wx4", ["msg/video/=.*-.*", "msg/attach/=.{32}/=.*-.*/rec/=.+/v"])]
            for path in paths]
    if n == 1015:
        return [user("customemotions", 4), user("filestorage/customemotion", 4),
                user("customemov1", 4, base="@store"), user("business/emoticon", 4, base="@wx4")]
    if n == 1016:
        return [dict(user("filestorage/sns/cache/=.*-.*"), regular="=.{32}")]
    if n == 1017:
        paths = ["wechat/xweb", "wechat/wmpf", "wechat/wmpf_app"]
        for app in ("wechat", "xwechat"):
            paths.extend([app + "/radium/web/profiles", app + "/xplugin/plugins/xfilesofficereader"])
        # 原表达式 .+ 至少需要一个字符，不能把裸 data_ 或 f_ 也选中。
        return [roaming(path, "data_?*;f_?*", 5) for path in paths] + [
            roaming(app + "/radium/wmpfcache", "?*cachedata", 2)
            for app in (["xwechat"] if standalone else ["wechat", "xwechat"])]
    # 两套微信清单的 1018 含义不同。
    if n == 1018 and not standalone:
        return [condition("@wechatInstall", r"=\[[1-9][0-9]*(\.[0-9]+){3}\]_tmp", 10)]
    if standalone and n in (1009, 1018, 1019, 1020, 1021, 1022):
        return received(n, False)
    return []


def qq_rules(n):
    def user(path, depth, mask="*.*"):
        return condition("@qq", "=[0-9]+/" + path, depth, mask)

    images = "?*.jpg;?*.png;?*.gif"
    if n == 2001:
        return [user("video", 1, "?*.mp4"), user("nt_qq/nt_data/video/=[0-9]{4}-.+", 1)]
    if n == 2002:
        return [user(path, 2, images) for path in
                ["image/c2c", "image/c2c/=image[0-9]+", "nt_qq/nt_data/pic/=[0-9]{4}-.+"]]
    if n == 2003:
        return [user("image/=group[0-9]*", 5, images)]
    if n == 2004:
        rules = [user("appwebcache", 5), user("nt_qq/nt_data/log", 0)]
        for path, depth, mask in [
            ("autemp", 6, "*.*"), ("temp", 6, "*.*"), ("stemp", 2, "*.*"),
            ("stemp/backupdltmp/download", 3, "*.*"), ("commonf_inst", 0, "?*.exe"),
            ("webkit_cache", 3, "*.*"), ("misc/com.tencent.advertisement", 3, "*.*")]:
            rules.append(condition("RoamingAppData", "tencent/qq/" + path, depth, mask,
                                   "cookies;cookies-journal" if path == "webkit_cache" else ""))
        for path, mask in [("qq/wintemp", "*.*"), ("wintemp", "?*.tmp"), ("tm/wintemp", "*.*"),
                           ("wintemp/com.tencent.qzone", "*.*"), ("wintemp/contacthead", "?*.jpg"),
                           ("wintemp/richole", "?*.jpg"), ("snsface", "?*.png")]:
            rules.append(condition("RoamingAppData", "tencent/users/=[0-9]+/" + path, 3, mask))
        return rules
    if n == 2006:
        return [user("image/qzone", 0, images + ";?*.jpeg;?*.bmp;?*-?*-?*-?*-?*")]
    if n == 2008:
        return [condition("RoamingAppData", "qq_guild/versions", 0, "?*.zip"),
                condition("RoamingAppData", "qq_guild/undefined/nt_data/emoji/emoji-resource", 2, "?*.zip"),
                condition("LocalAppData", "qq_guild-updater", 3, "?*.exe")]
    if n == 2009:
        return [condition("RoamingAppData", "tencent/qqtempsys"), user("image", 0, "?*.gif"),
                user("nt_qq/nt_data/emoji/emoji-recv/=[0-9]{4}-.+/ori", 0)]
    if n == 2011:
        return [user("audio", 3, "?*.amr;?*.autmp")]
    if n in (2010, 2012, 2013, 2014, 2015, 2016):
        return received(n, True)
    return []


def chat_groups(export, skipped):
    common = export / "scripts/wechat/common/common-library-tail.lua"
    if hashlib.sha256(common.read_text("utf-8-sig").encode()).hexdigest() != "d7d57c59967bc68a38ea9b8c83091ab0bd7cdab9eba1588a10d5b3316602e647":
        raise ValueError("专清公共函数已变化，需重新核对")
    for mode, deep, lite in [("system", "ksoftdeepclean", "klitesearch"),
                             ("wechat", "kwcdeepclean", "kwclitesearch"),
                             ("qq", "kqqdeepclean", "kqqlitesearch")]:
        app = ET.parse(export / f"decoded/{deep}_decoded.xml").find("./softlist/soft")
        index = ET.parse(export / f"decoded/{lite}_decoded.xml")
        refs = {r.get("id"): r for r in index.iter("rule") if r.get("typeid") == "1"}
        check_scripts(export, lite, refs)
        for sub in app.iter("subcategory"):
            if mode == "system" and sub.get("deletefolder") != "0":
                continue
            limit = sub.find("./sort/limit[@id='1']")
            for entry in sub.findall("rules/rule"):
                number = entry.attrib["id"]
                n = int(number)
                rules = qq_rules(n) if mode == "qq" else wechat_rules(n, mode == "wechat")
                if not rules:
                    skipped[f"{mode} 专清"] += 1
                    continue
                # 原 XML 要求 rule 和 sort 下的 limit 同时选中。个人资料额外保留确认。
                selected = entry.get("selected") == "1" and limit is not None and limit.get("selected") == "1"
                level = 2 if n in (1005, 1006, 1015, 2009) else 1
                label = refs[number].attrib["descript"]
                if n in (1009, 1018, 1019, 1020, 1021, 1022, 2010, 2012, 2013, 2014, 2015, 2016) and mode != "system":
                    label = "接收文件 · " + sub.attrib["name"]
                group = dict(id=f"{app.attrib['id']}/{n}", app=app.attrib["name"], label=label,
                             level=level, selected=selected, rules=rules)
                if mode != "system":
                    group.update(mode=mode, id=mode + "/" + group["id"])
                yield group


def size_rules(export, name):
    doc = ET.parse(export / f"decoded/{name}_decoded.xml")
    floor = int(doc.find("scansize").attrib["size"])
    labels = {key: item.attrib["name"] for item in doc.findall("category/info/item")
              if item.get("id") != "1" for key in item.attrib["ruleid"].split("|")}
    suffixes = []
    for rule in doc.findall("rule/suffix"):
        key = rule.attrib["id"]
        if key not in labels:
            continue
        assert rule.get("maxsize") == "-1"
        suffixes.append(dict(id=key, label=labels[key], drive=int(rule.get("sysdrive", 0)),
                             minimum=int(max(floor, float(rule.attrib["minisize"])) * 1048576),
                             include=rule.attrib["suffixlist"].lower().split("|"),
                             exclude=rule.get("filterlist", "").lower().split("|")))
    folders = []
    patterns = set()
    roots = {**ROOTS, "%homepath%": "UserProfile", "%programw6432%": "ProgramFiles"}
    for node in doc.findall("white/filepath/path"):
        path = node.attrib["path"].lower().replace("/", "\\")
        if node.get("isregular") == "1":
            patterns.add(path)
        else:
            base, _, rest = path.partition("\\")
            if base in roots:
                folders.append((roots[base], rest))
    return dict(suffixes=suffixes, folders=folders, patterns=";".join(sorted(patterns)),
                protected=doc.find("white/filesuffix").attrib["suffix"].lower().split("|"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("export", type=Path)
    args = parser.parse_args()
    root = ET.parse(args.export / "decoded/diskaccclear2_decoded.xml").getroot()
    for node in root.iter():
        node.tag = node.tag.split("}")[-1]
    apps = {}
    for app in root.iter("soft"):
        apps.setdefault(app.get("id"), app.get("name"))
    groups = []
    skipped = Counter()
    for item in root.find("softs"):
        soft = item.get("soft")
        for os in item.findall("os"):
            systems = os.get("name", "").split("|")
            if os.get("name") and not {"win10", "win11"}.intersection(systems):
                continue
            for action in os.findall("execute"):
                sub = action.get("subid", "")
                rules = []
                for entry in action.findall("dir"):
                    try:
                        rule = compile_dir(item, action, entry)
                    except ValueError as err:
                        skipped[str(err)] += 1
                        continue
                    if os.get("name") and not {"win10", "win11"}.issubset(systems):
                        rule["systems"] = os.get("name")
                    rules.append(rule)
                for entry in action.findall("script"):
                    rule = compile_script(args.export, entry)
                    if rule is None:
                        skipped["脚本"] += 1
                    else:
                        rules.append(rule)
                if rules:
                    groups.append(dict(id=f"{soft}/{sub}", app=apps.get(soft, item.get("name")),
                                       label=action.get("name"), level=int(action.get("level", "1")),
                                       selected=item.get("defsel") == "1",
                                       rules=rules))
    groups.extend(chat_groups(args.export, skipped))
    assert groups and any(g["id"] == "71000024/1" and g["selected"] for g in groups)
    assert any(g["id"] == "60048026/11" and g["selected"] and g["level"] == 1 for g in groups)
    dest = Path(__file__).resolve().parents[1] / "rules/cleanup/diskacc.json"
    sizes = [size_rules(args.export, table) for table in ("klargecleanup", "kdupcleanup")]
    dest.with_name("sizes.json").write_text(json.dumps(sizes, ensure_ascii=False, indent=2) + "\n",
                                           encoding="utf-8", newline="\n")
    lines = [json.dumps(g, ensure_ascii=False, separators=(",", ":")) for g in groups]
    dest.write_text("[\n" + ",\n".join(lines) + "\n]\n", encoding="utf-8", newline="\n")
    print(len(groups), "组", sum(len(g["rules"]) for g in groups), "条", skipped)


if __name__ == "__main__":
    main()

from pathlib import Path
import hashlib
import time
import re


def stage(private,project,seed,wide,count):
    zone=project/"scan";zone.mkdir()
    assert count in (1999,2000) and zone.resolve().parent==project.resolve() and zone.is_relative_to(private)
    for i in range(count):
        (zone/f"qa-{i:04d}.md").write_bytes(b"q\n")
    a=project/"QA94-active.md";a.write_bytes(b"# QA94 active\n")
    seed.update(folder=wide(zone),sidebar=False);seed["tabs"][0]["path"]=wide(a)
    return a,zone


def observe(rec,snap,invoke,visible,require,autoid,ad,check,root,private,app,wid,zone):
    phase=rec["case"];warning="警告：目录扫描已达上限";target="QA94-active.md";scope="搜索范围：文件"
    def simple(n):
        return {k:n.get(k) for k in ("role","name","description","states","bounds","available_actions","ref_id")}|{"id":autoid(n)}
    def photo(tag):
        check(); name=phase+"-"+tag+"-owned-window.png";dst=private/name
        require(not dst.exists(),"duplicate shot")
        info=ad("screenshot","--app",app.name,"--window-id",wid,str(dst));check();raw=dst.read_bytes()
        require(info.get("format")=="png" and raw.startswith(b"\x89PNG\r\n\x1a\n"),"unverified PNG")
        (root/"evidence"/name).write_bytes(raw)
        rec.setdefault("images",{})[tag]={"file":name,"sha256":hashlib.sha256(raw).hexdigest()}
    def read(tag):
        ns=snap(tag);info={"time":time.monotonic(),"cards":[],"resultCounts":[],"active":[],"numbered":[],"hints":[],"scope":[],"commandsScope":[],"limitFooter":[]}
        for n in ns:
            name=n.get("name") or "";role=n.get("role") or ""
            if name==warning or autoid(n)=="texzi.notifications.card":info["cards"].append(simple(n))
            if re.fullmatch(r"\d+ 项结果",name):info["resultCounts"].append(name)
            if re.search(r"上限|不全|截断|不完整|仅显示|未显示|未列出|扫描|正在搜索",name):info["hints"].append(simple(n))
            if not visible(n):continue
            if "部分结果未列出" in name:info["limitFooter"].append(simple(n))
            if name=="搜索范围：命令":info["commandsScope"].append(simple(n))
            if name==scope:info["scope"].append(simple(n))
            if target in name and role in ("listitem","option","button"):info["active"].append(simple(n))
            if re.search(r"qa-\d{4}\.md",name) and role in ("option","listitem","button"):
                if len(info["numbered"])<6:info["numbered"].append(simple(n))
        rec.setdefault("observations",{})[tag]=info
        return ns,info
    ns,b=read("workbench-initial")
    rec["stage"]="open-spotlight"
    invoke(ns,"命令面板（Spotlight）")
    ns,b=read("panel-open");photo("panel-open")
    # Refresh after capture; the original scope may have been remounted by the scanner.
    ns,b=read("before-files-scope")
    require(len(b["scope"])==1,"scope not bound")
    if "selected" not in (b["scope"][0]["states"] or []):invoke(ns,scope)
    rec["stage"]="observe-file-results"
    for i in range(9):
        ns,b=read(f"files-{i}")
        if len(b["scope"])==1 and "selected" in (b["scope"][0]["states"] or []) and (b["resultCounts"]==["2000 项结果"] or (i>=2 and b["numbered"])): break
        time.sleep(.3)
    photo("file-results")
    ns,b=read("before-commands")
    require(len(b["commandsScope"])==1 and b["resultCounts"]==["2000 项结果"],"settled file and command scope unavailable")
    invoke(ns,"搜索范围：命令")
    ns,b=read("command-results")
    require(len(b["commandsScope"])==1 and "selected" in (b["commandsScope"][0]["states"] or []),"command scope not selected")
    photo("command-results")
    ns,b=read("before-files-again")
    invoke(ns,scope)
    for i in range(6):
        ns,b=read("restored-files-"+str(i))
        if b["resultCounts"]==["2000 项结果"] and len(b["scope"])==1 and "selected" in (b["scope"][0]["states"] or []):break
        time.sleep(.25)
    ns,b=read("before-return")
    hits=[n for n in b["active"] if n["role"] in ("listitem","option") and (n["name"]==target or n["name"].startswith(target+" "))]
    rec["stage"]="unique-open-file-result"
    require(len(hits)==1 and "Click" in (hits[0]["available_actions"] or []) and re.fullmatch(r"@[^:]+:e\d+",hits[0]["ref_id"] or ""),"no unambiguous invokable open-file result")
    require(b["numbered"] or b["resultCounts"]==["2000 项结果"],"no completed or populated scan")
    rec["resultAction"]={"ref":hits[0]["ref_id"],"name":hits[0]["name"],"returned":False}
    check();event=ad("click",hits[0]["ref_id"]);check()
    rec["resultAction"].update(returned=True,disposition=event.get("disposition"))
    ns,b=read("return-first")
    require(not b["scope"],"panel remained open")
    photo("returned")
    ns,b=read("return-second")
    rec["stage"]="returned-after-own-file"

    if phase=="scan-2000" and len(b["cards"])==1 and b["cards"][0]["name"]==warning:
        first_seen=rec["observations"]["return-first"]["time"]
        time.sleep(max(0,first_seen+2.6-time.monotonic()))
        ns,b=read("before-repeat")
        if len(b["cards"])!=1:
            rec["repeatStop"]="first card no longer uniquely observable"
            return
        invoke(ns,"命令面板（Spotlight）")
        ns,b=read("second-panel")
        require(len(b["scope"])==1,"repeat scope unavailable")
        if "selected" not in (b["scope"][0]["states"] or []):invoke(ns,scope)
        ns,b=read("second-files")
        if b["resultCounts"]!=["2000 项结果"]:
            time.sleep(.35);ns,b=read("second-files-settled")
        require(b["resultCounts"]==["2000 项结果"],"second file count not available")
        hits=[n for n in b["active"] if n["role"] in ("option","listitem") and n["name"]==target and "Click" in (n["available_actions"] or [])]
        require(len(hits)==1 and re.fullmatch(r"@[^:]+:e\d+",hits[0]["ref_id"] or ""),"second result not addressable")
        check();rec["secondResultAction"]={"ref":hits[0]["ref_id"],"returned":False}
        ad("click",hits[0]["ref_id"]);check();rec["secondResultAction"]["returned"]=True
        ns,b=read("second-return");require(not b["scope"],"second panel remained open")
        photo("second-return")
        start=b["time"]
        for delay in (3,5.3,8):
            time.sleep(max(0,start+delay-time.monotonic()))
            ns,b=read("elapsed-"+str(delay))
        rec["stage"]="same-root-repeat-observed"

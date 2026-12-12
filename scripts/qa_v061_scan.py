from pathlib import Path
import json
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
    def freeze(ns,tag):
        (root/"evidence"/(tag+"-owned-tree.json")).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
    def single(ns,name,roles):
        require(not any(n.get("role") in ("dialog","alert") and visible(n) and autoid(n)!="texzi.notifications.card" for n in ns),"modal present")
        eligible=[n for n in ns if n.get("name")==name and n.get("role") in roles]
        require(len(eligible)==1,"nonunique exact control")
        n,=eligible
        require(visible(n) and "Click" in n.get("available_actions",[]) and not n.get("identity_unproven")
                and n.get("ref_id") and sum(q.get("ref_id")==n["ref_id"] for q in ns)==1
                and all(a["ref"]!=n["ref_id"] for a in rec.get("actions",[])),"unusable control")
        return n
    require(phase=="scan-2000" and rec["scanRootBefore"]["count"]==2000,"only one limit arm")
    rec["stage"]="workbench-initial"
    for i in range(6):
        ns,b=read("initial-"+str(i))
        if len([n for n in ns if n.get("role")=="textfield" and "focused" in n.get("states",[]) and visible(n)])==1 and any(autoid(n)=="rich-editor-document-scroll" and visible(n) for n in ns):break
        time.sleep(.18)
    freeze(ns,"initial")
    require(not b["cards"] and sum(n.get("name")==target+"（已保存）" and "selected" in n.get("states",[]) for n in ns)==1,"initial guard")
    rec["stage"]="open-spotlight"
    single(ns,"命令面板（Spotlight）",("button",))
    invoke(ns,"命令面板（Spotlight）")
    for i in range(5):
        ns,b=read("before-files-"+str(i))
        if len(b["scope"])==1:break
        time.sleep(.2)
    require(len(b["scope"])==1,"scope not bound")
    if "selected" not in (b["scope"][0]["states"] or []):
        single(ns,scope,("button",))
        invoke(ns,scope)
    rec["stage"]="observe-file-results"
    def settled(b):
        return (len(b["scope"])==1 and "selected" in (b["scope"][0]["states"] or []) and b["resultCounts"]==["2000 项结果"] and len(b["limitFooter"])==1 and not b["cards"])
    for i in range(10):
        ns,b=read("files-"+str(i))
        if settled(b):break
        time.sleep(.3)
    freeze(ns,"file-results");photo("file-results")
    require(settled(b),"settled file and warning footer unavailable")
    ns,b=read("before-return")
    freeze(ns,"target")
    require(settled(b),"result changed")
    hit=single(ns,target,("option","listitem"))
    rec["stage"]="unique-active-result"
    invoke(ns,target,(hit["role"],))
    rec["returnAt"]=time.monotonic()
    for i in range(8):
        ns,b=read("returned-"+str(i))
        if not b["scope"] and len(b["cards"])==1:break
        time.sleep(.15)
    if len(b["cards"])==1:
        time.sleep(.28)
        ns,b=read("card")
    freeze(ns,"card");photo("card")
    require(not b["scope"] and len(b["cards"])==1 and b["cards"][0]["name"]==warning,"unique visible warning not observed")
    rec["stage"]="expiry"
    for delay in (2.8,5.4,8.0):
        time.sleep(max(0,rec["returnAt"]+delay-time.monotonic()))
        ns,b=read("elapsed-"+str(delay))
        if not b["cards"]:
            time.sleep(.3)
            break
    ns,b=read("final")
    freeze(ns,"final");photo("final")
    require(not b["cards"] and not b["scope"],"expiry not confirmed")
    rec["stage"]="dark-limit-card-expired"

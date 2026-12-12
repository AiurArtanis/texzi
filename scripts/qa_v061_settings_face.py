import hashlib
import json
import time


def observe(rec, snap, invoke, visible, check, ad, app, wid, root, private, row, require):
    names = ("快捷键", "为闪写启用 Win+B 设置", "恢复之前的 Windows 设置", "按恢复记录还原 Windows 设置")
    evidence = root / "evidence"

    def capture(nodes, suffix):
        prefix = rec["case"] + suffix
        labels = {}
        for name in (*names, "搜索设置"):
            role = "textfield" if name == "搜索设置" else "button"
            hits = [n for n in nodes if n.get("role") == role and n.get("name") == name and visible(n)]
            labels[name] = [{k: n.get(k) for k in ("role", "name", "bounds", "ref_id", "states")} for n in hits]
        tree = prefix + "-owned-tree.json"
        (evidence / tree).write_text(json.dumps(nodes[0], ensure_ascii=False), "utf8")
        file = prefix + "-owned-window.png"
        dst = private / file
        require(not dst.exists(), "capture collision")
        check()
        binding = row()
        info = ad("screenshot", "--app", app.name, "--window-id", wid, str(dst))
        check()
        raw = dst.read_bytes()
        require(info.get("format") == "png" and raw.startswith(b"\x89PNG\r\n\x1a\n"), "invalid capture")
        (evidence / file).write_bytes(raw)
        return {"labels": labels, "tree": tree, "photo": {"file": file, "sha256": hashlib.sha256(raw).hexdigest(),
                "size": [info["width"], info["height"]], "windowBounds": binding["bounds"]}}

    def select(nodes,label):
        require(label in ("设置","快捷键"),"not a read-only navigation command")
        hits=[n for n in nodes if n.get("role")=="button" and n.get("name")==label]
        require(len(hits)==1 and visible(hits[0]) and "Click" in hits[0].get("available_actions",[]) and not hits[0].get("identity_unproven"),"ambiguous control")
        ref=hits[0].get("ref_id")
        require(ref and sum(n.get("ref_id")==ref for n in nodes)==1 and not any(a.get("ref","").split(":")[0]==ref.split(":")[0] for a in rec.get("actions",[])),"stale or duplicate reference")
        require(not any(visible(n) and n.get("role") in ("dialog","alert") for n in nodes),"unexpected modal")
        invoke(nodes,label)
    def selected(ns,label):
        return sum(n.get("role")=="button" and n.get("name")==label and visible(n) and "selected" in n.get("states",[]) for n in ns)==1
    rec["stage"]="settings"
    # Wait for a stable, fully restored document before opening settings.
    def restored(ns):
        return ns[0].get("name")=="QA120-outline.md — QA127 — texzi" and selected(ns,"QA120-outline.md（已保存）")
    for step in range(6):
        first=snap("initial-"+str(step))
        if restored(first):break
        time.sleep(.25)
    require(restored(first),"no loaded document")
    time.sleep(.6)
    current=snap("stable")
    require(restored(current),"changed active document")
    select(current,"设置")
    for i in range(5):
        ns=snap("tab-"+str(i))
        if selected(ns,"设置标签") and any(n.get("name")=="快捷键" and visible(n) for n in ns):break
        time.sleep(.2)
    require(selected(ns,"设置标签"),"settings not active")
    rec["stage"]="shortcuts"
    ns=snap("stable-settings")
    require(ns[0].get("name")=="设置 — QA127 — texzi" and selected(ns,"设置标签"),"unsettled settings")
    rec["stage"]="category"
    select(ns,"快捷键")
    rec["stage"]="read-only"
    for i in range(6):
        ns=snap("registration-"+str(i))
        if selected(ns,"快捷键") and any("注册当前快捷键" in (n.get("name") or "") and "等待" not in n.get("name","") and visible(n) for n in ns):break
        time.sleep(.28)
    rec.update(capture(ns,""))
    require(selected(ns,"快捷键") and selected(ns,"设置标签"),"shortcuts not selected")
    rec["stage"]="observed"

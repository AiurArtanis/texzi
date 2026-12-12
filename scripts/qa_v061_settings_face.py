import hashlib
import json
import time


def observe(rec, snap, invoke, visible, check, ad, app, wid, root, private, row, require):
    names = ("常用", "编辑器", "文件与恢复")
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

    invoke(snap("initial"), "设置")
    for i in range(4):
        nodes = snap("settings-" + str(i))
        selected = [n for n in nodes if n.get("name") == "设置标签" and n.get("role") == "button" and visible(n)
                    and "selected" in (n.get("states") or [])]
        if len(selected) == 1:
            break
        time.sleep(.2)
    require(len(selected) == 1, "settings not active")
    rec.update(capture(nodes, ""))
    rec["pages"] = {}
    for key, name in (("editor", "编辑器"), ("files", "文件与恢复")):
        nodes = snap("before-" + key)
        invoke(nodes, name)
        nodes = snap("after-" + key)
        page = capture(nodes, "-" + key)
        rec["pages"][key] = page
        hits = page["labels"][name]
        require(len(hits) == 1 and "selected" in (hits[0]["states"] or []), "category selection unavailable")
    rec["stage"] = "settings-category-surfaces-observed"

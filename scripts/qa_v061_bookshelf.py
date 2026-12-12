"""One semantic bookshelf creation on the disposable runner, with a native-owned picker."""
import re
import time
from pathlib import Path


def bookshelf(ad, snap, inventory, root_check, native_check, owner_of, proc, instance,
              wid, title, folder, guard, rec, walk, autoid, visible, require, file_id):
    dialog_title = "在书库目录中新建文件"
    plus_name = "在 QA71-folder 中新建文件"
    out = folder / "QA71-created.md"
    require(not out.exists() and set(folder.iterdir()) == {guard}, "synthetic output is not fresh")

    def capable(n, action):
        return any(isinstance(a, str) and a.casefold() == action.casefold()
                   for a in n.get("available_actions") or [])

    def bound_ref(node):
        ref = node.get("ref_id") or ""
        require(re.fullmatch(r"@[^:]+:e\d+", ref), "no snapshot-bound ref")
        return ref

    def record_action(name, command, node, *values):
        row = {"name": name, "command": command, "ref": bound_ref(node), "attempts": 1}
        rec.setdefault("actions", []).append(row)
        row["stage"] = rec["stage"]
        try:
            result = ad(command, row["ref"], *values)
        except Exception as exc:
            row["error"] = getattr(exc, "report", {"type":type(exc).__name__})
            raise
        row["returned"] = True
        if isinstance(result, dict):
            row["verified"] = result.get("verified") if isinstance(result.get("verified"), bool) else None

    rec["stage"] = "bookshelf-folder-button"
    for i in range(5):
        nodes = snap("bookshelf-" + str(i))
        plus = [n for n in nodes if n.get("role") == "button" and n.get("name") == plus_name]
        if plus: break
        time.sleep(.35)
    require(len(plus) == 1 and capable(plus[0], "Click") and
            "disabled" not in (plus[0].get("states") or []), "unique folder create control unavailable")
    row_name = "QA71-folder"
    def compact(n):
        return {k:n.get(k) for k in ("name","role","bounds","states","available_actions","ref_id")}
    def matches(nodes, name):
        return [n for n in nodes if n.get("role") == "button" and n.get("name") == name]
    rec["folderBefore"] = {"plus":compact(plus[0]),"neighbors":len(matches(nodes,"neighbor.md"))}
    rows = matches(nodes,row_name)
    if not (len(rows)==1 and visible(rows[0]) and capable(rows[0],"Click") and
            rec["folderBefore"]["neighbors"]==0):
        rec["folderStop"]="no unique collapsed visible disclosure"
        return title
    rec["stage"]="expand-synthetic-directory"
    root_check()
    record_action("expand-folder", "click", rows[0])
    for i in range(4):
        nodes=snap("expanded-folder-"+str(i))
        if len(matches(nodes,"neighbor.md"))==1: break
        time.sleep(.25)
    neighbors=matches(nodes,"neighbor.md")
    after=matches(nodes,plus_name)
    rec["folderAfter"]={"rows":len(matches(nodes,row_name)), "neighbors":[compact(n) for n in neighbors],
                        "plus":[compact(n) for n in after]}
    if not (len(neighbors)==1 and visible(neighbors[0]) and len(after)==1 and
            visible(after[0]) and capable(after[0],"Click")):
        rec["folderStop"]="expanded-state readback does not qualify visible folder plus"
        return title
    plus=after
    root_check()
    rec["stage"] = "folder-create-click"
    record_action("folder-plus", "click", plus[0])

    def listing():
        native_check(wid)
        rows = inventory()
        require(isinstance(rows, list) and all(r["pid"] == proc.pid and
                r["process_instance"] == instance for r in rows), "different window generation")
        return rows

    def find_modal():
        rows = listing()
        other = [r for r in rows if r["id"] != wid]
        if not other: return None
        require(len(other) == 1 and other[0]["title"] == dialog_title and
                other[0].get("visible") and re.fullmatch(r"w-\d+", other[0]["id"]),
                "unexpected owned window while binding modal")
        mid = other[0]["id"]
        native_check(mid)
        require(owner_of(int(mid[2:])) == int(wid[2:]), "picker is not owned by bound workbench")
        return mid

    rec["stage"] = "bind-save-dialog"
    mid = None
    for _ in range(6):
        mid = find_modal()
        if mid: break
        time.sleep(.25)
    require(mid, "distinct owned save dialog not observable")
    rec["modal"] = {"window":mid, "owner":wid, "sameGeneration":True}

    def modal_snap():
        require(find_modal() == mid, "picker changed before snapshot")
        data = ad("snapshot", "--window-id", mid, "--include-bounds", "--max-depth", "32")
        require(find_modal() == mid and data.get("complete") is True and
                data["window"]["id"] == mid and data["tree"]["name"] == dialog_title,
                "incomplete or stale picker snapshot")
        return list(walk(data["tree"]))

    def filename_field(nodes):
        fields = [n for n in nodes if n.get("role") in ("textfield", "textbox") and
                  capable(n, "SetValue") and visible(n) and
                  (autoid(n) == "1001" or n.get("name") in ("File name:", "File name", "文件名:", "文件名", "文件名(N):"))]
        require(len(fields) == 1, "file name edit is not uniquely addressable")
        return fields[0]

    try:
        rec["stage"] = "set-synthetic-destination"
        field = filename_field(modal_snap())
        require(find_modal() == mid, "picker changed before SetValue")
        record_action("file-name", "set-value", field, str(out))
        nodes = modal_snap()
        val = filename_field(nodes).get("value")
        if isinstance(val, dict): val = val.get("text") or val.get("value")
        require(isinstance(val, str) and Path(val) == out and not out.exists(), "destination not confirmed")
        rec["stage"] = "submit-create"
        buttons = [n for n in nodes if n.get("name") == "创建" and n.get("role") == "button"
                   and visible(n) and capable(n, "Click")]
        require(len(buttons) == 1 and find_modal() == mid, "create action unavailable")
        record_action("create", "click", buttons[0])
        for _ in range(12):
            rows = listing()
            if len(rows) == 1 and rows[0]["id"] == wid and out.name in rows[0]["title"] and out.is_file():
                require(set(folder.iterdir()) == {guard, out}, "unexpected folder result")
                rec["created"] = {"file":out.name, **file_id(out), "activeTitleConfirmed":True}
                rec["stage"] = "bookshelf-create-confirmed"
                return rows[0]["title"]
            time.sleep(.25)
        require(False, "file and active document not confirmed")
    finally:
        if find_modal() == mid:
            buttons = [n for n in modal_snap() if n.get("name") in ("Cancel", "取消") and
                       n.get("role") == "button" and visible(n) and capable(n, "Click")]
            if len(buttons) == 1 and find_modal() == mid:
                record_action("cancel-owned-picker", "click", buttons[0])

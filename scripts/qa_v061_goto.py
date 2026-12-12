"""Test the source-coordinate dialog using the current synthetic document only."""
import re
import time


def observe_goto(ad, check, snap, invoke, position, walk, visible, require, document, rec, capture):
    caption = "转到行与列"
    label = "目标行号或行:列"
    accept = "转到指定行列"
    warning = "行号超出文档"
    original = document.read_bytes()
    lines = original.splitlines(keepends=True)
    require(lines[4] == b"### QA120 Gamma\n" and lines[6] == b"QA body.\n", "synthetic anchors differ")
    rec["sourceByteOffsets"] = {
        "1:3": 2, "5:5": sum(map(len, lines[:4])) + 4, "7:2": sum(map(len, lines[:6])) + 1
    }
    require(original[rec["sourceByteOffsets"]["7:2"]:][:1] == b"A", "target byte not at Q|A")
    def dialogs(nodes):
        return [n for n in nodes if n.get("role") == "dialog" and n.get("name") == caption]
    def refresh(label, predicate):
        for i in range(5):
            nodes = snap(f"{label}-{i}")
            if predicate(nodes): return nodes
            time.sleep(.22)
        require(False, "expected state unavailable: "+label)
    def field_nodes(nodes):
        ds = dialogs(nodes)
        require(len(ds) == 1, "no unique owned source-coordinate dialog")
        return list(walk(ds[0]))
    def fields(subtree):
        return [n for n in subtree if n.get("role") in ("textfield","textbox") and n.get("name") == label
                and visible(n) and "SetValue" in (n.get("available_actions") or [])]
    def has_warning(nodes):
        return len(dialogs(nodes))==1 and any(n.get("name")==warning and visible(n) for n in field_nodes(nodes))
    def set_target(nodes, text):
        matches = fields(field_nodes(nodes))
        require(len(matches) == 1, "no unique semantic coordinate field")
        ref = matches[0].get("ref_id") or ""
        require(re.fullmatch(r"@[^:]+:e\d+", ref), "unbound coordinate field")
        row = {"name":label,"command":"SetValue","ref":ref,"value":text,"attempts":1,"returned":False,"stage":rec["stage"]}
        rec.setdefault("actions",[]).append(row)
        check()
        try:
            result = ad("set-value", ref, text)
        except Exception as exc:
            row["error"] = getattr(exc,"report",{"class":type(exc).__name__})
            raise
        check()
        row["returned"] = True
        row["delivery"] = (result.get("disposition") or {}).get("delivery")
        after = snap("value-"+text.replace(":","-"))
        options=fields(field_nodes(after))
        require(len(options)==1, "coordinate field lost")
        value = options[0].get("value")
        if isinstance(value,dict): value = value.get("text") or value.get("value")
        row["readback"] = value == text
        require(row["readback"] or (value is None and row["delivery"]=="delivered_verified"),
                "coordinate value not verified")
        return after

    rec["stage"]="goto-status-button"
    before=snap("initial")
    old=position(before)
    require(len(old)==1 and not dialogs(before) and old[0]=="转到行与列，当前第 1 行第 3 列，快捷键 Ctrl+G",
            "unexpected initial status")
    rec["initialCaret"]=old[0]
    invoke(before,old[0])
    rec["stage"]="goto-dialog"
    nodes=refresh("open",lambda ns: len(dialogs(ns))==1 and len(fields(field_nodes(ns)))==1)
    require(not has_warning(nodes),"unexpected initial warning")
    rec["stage"]="invalid-line-value"
    after=set_target(nodes,"9999:1")
    initial_bounds=dialogs(after)[0]["bounds"]
    rec["stage"]="invalid-line-confirm"
    invoke(field_nodes(after),accept)
    rec["stage"]="invalid-warning-readback"
    for i in range(5):
        after=snap("out-of-range-"+str(i))
        if len(dialogs(after))==1 and (has_warning(after) or dialogs(after)[0]["bounds"]["height"]>initial_bounds["height"]):
            break
        time.sleep(.22)
    require(len(dialogs(after))==1 and len(fields(field_nodes(after)))==1, "dialog no longer available")
    expanded_bounds=dialogs(after)[0]["bounds"]
    rec["outOfRange"]={"warningInTree":has_warning(after),"dialogCount":1,"before":initial_bounds,
                       "after":expanded_bounds,"status":position(after)}
    rec["capture"]=capture(expanded_bounds)
    after=snap("before-valid")

    rec["stage"]="valid-line-value"
    after=set_target(after,"7:2")
    rec["stage"]="valid-line-confirm"
    invoke(field_nodes(after),accept)
    rec["stage"]="valid-caret-readback"
    goal="转到行与列，当前第 7 行第 2 列，快捷键 Ctrl+G"
    final=refresh("final",lambda ns:not dialogs(ns) and position(ns)==[goal] and not fields(ns))
    rec["finalCaret"]=position(final)[0]
    rec["stage"]="goto-7-2-confirmed"

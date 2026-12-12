"""Bound R18 dialog and two-tab steady-state readback, without physical input."""
import re
import time

def run(ad, snap, check, invoke, position, walk, visible, require, capture, rec):
    dialog_name="转到行与列"
    input_name="目标行号或行:列"
    go="转到指定行列"
    warning="行号超出文档"
    titles={t:f"QA117-{t}.md（已保存）" for t in "AB"}
    def rows(nodes,name,role):
        return [n for n in nodes if n.get("name")==name and n.get("role")==role and visible(n)]
    def active(nodes,tag):
        ns=rows(nodes,titles[tag],"button")
        return len(ns)==1 and "selected" in (ns[0].get("states") or [])
    def status(line,col):
        return f"转到行与列，当前第 {line} 行第 {col} 列，快捷键 Ctrl+G"
    def poll(label,predicate):
        for i in range(7):
            nodes=snap(f"{label}-{i}")
            if predicate(nodes): return nodes
            time.sleep(.2)
        require(False,"state not confirmed: "+label)
    def subtree(nodes):
        dialogs=rows(nodes,dialog_name,"dialog")
        return list(walk(dialogs[0])) if len(dialogs)==1 else []
    def stable(tag,line,col,phase):
        ns=poll(phase,lambda tree:active(tree,tag) and position(tree)==[status(line,col)] and not subtree(tree))
        rec.setdefault("endpoints",{})[phase]={"document":titles[tag],"status":position(ns)[0]}
        rec.setdefault("frames",{})[phase]=capture(phase,None)
        ns=snap(phase+"-after-capture")
        require(active(ns,tag) and position(ns)==[status(line,col)],"endpoint changed during capture")
        return ns
    rec["stage"]="confirm-first-restored-view"
    ns=stable("A",61,2,"A-before")
    rec["stage"]="confirm-second-restored-view"
    invoke(ns,titles["B"]); ns=stable("B",37,5,"B-before")
    rec["stage"]="restore-by-tab-only"
    invoke(ns,titles["A"]); ns=stable("A",61,2,"A-after")
    invoke(ns,titles["B"]); stable("B",37,5,"B-after")
    rec["stage"]="source-tabs-confirmed"

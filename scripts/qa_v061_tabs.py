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
    def set_and_submit(nodes,text):
        fields=rows(subtree(nodes),input_name,"textfield")
        require(len(fields)==1 and "SetValue" in (fields[0].get("available_actions") or []),"no unique coordinate field")
        ref=fields[0].get("ref_id") or ""
        require(re.fullmatch(r"@[^:]+:e\d+",ref),"unbound field")
        action={"name":input_name,"command":"SetValue","ref":ref,"value":text,"attempts":1,"returned":False}
        rec.setdefault("actions",[]).append(action)
        check()
        try: result=ad("set-value",ref,text)
        except Exception as exc:
            action["error"]=getattr(exc,"report",{"type":type(exc).__name__})
            raise
        check()
        action["returned"]=True
        action["delivery"]=(result.get("disposition") or {}).get("delivery")
        ns=snap("value-"+text.replace(":","-"))
        after=rows(subtree(ns),input_name,"textfield")
        require(len(after)==1,"coordinate field changed")
        value=after[0].get("value")
        if isinstance(value,dict): value=value.get("text") or value.get("value")
        require(value==text,"coordinate not read back")
        action["readback"]=True
        invoke(subtree(ns),go)
    def goto(tag,line,col,invalid=False):
        nodes=poll("before-"+tag,lambda ns:active(ns,tag) and len(position(ns))==1 and not subtree(ns))
        if invalid:
            rec["initialSourcePosition"]=position(nodes)[0]
        invoke(nodes,position(nodes)[0])
        ns=poll("open-"+tag,lambda ns:len(rows(subtree(ns),input_name,"textfield"))==1)
        if invalid:
            set_and_submit(ns,"9999:1")
            for i in range(5):
                ns=snap(f"error-{i}")
                if any(n.get("name")==warning and visible(n) for n in subtree(ns)): break
                time.sleep(.22)
            require(len(rows(ns,dialog_name,"dialog"))==1,"dialog did not persist after invalid input")
            dialog,=rows(ns,dialog_name,"dialog")
            errors=[n for n in subtree(ns) if n.get("name")==warning and visible(n)]
            rec["errorRow"]={"count":len(errors),"name":warning if errors else None,"roles":[n.get("role") for n in errors],
                             "dialogName":dialog["name"],"dialogBounds":dialog["bounds"]}
            rec.setdefault("frames",{})["invalid"]=capture("invalid",dialog["bounds"])
            ns=snap("after-invalid-capture")
        set_and_submit(ns,f"{line}:{col}")
        return poll("located-"+tag,lambda ns:not subtree(ns) and active(ns,tag) and position(ns)==[status(line,col)])
    def stable(tag,line,col,phase):
        ns=poll(phase,lambda tree:active(tree,tag) and position(tree)==[status(line,col)] and not subtree(tree))
        rec.setdefault("endpoints",{})[phase]={"document":titles[tag],"status":position(ns)[0]}
        rec.setdefault("frames",{})[phase]=capture(phase,None)
        ns=snap(phase+"-after-capture")
        require(active(ns,tag) and position(ns)==[status(line,col)],"endpoint changed during capture")
        return ns
    rec["stage"]="source-goto-error-and-valid"
    ns=goto("A",7,2,True)
    rec["validGoto"]={"document":titles["A"],"status":position(ns)[0],"byte":145}
    goto("A",61,2)
    ns=stable("A",61,2,"A-before")
    rec["stage"]="set-second-source-anchor"
    invoke(ns,titles["B"])
    goto("B",37,5)
    ns=stable("B",37,5,"B-before")
    rec["stage"]="restore-by-tab-only"
    invoke(ns,titles["A"]);ns=stable("A",61,2,"A-after")
    invoke(ns,titles["B"]);stable("B",37,5,"B-after")
    rec["stage"]="source-tabs-confirmed"

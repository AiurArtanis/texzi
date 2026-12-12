"""One private named file and one unsaved Source draft in the same R21 process."""
import hashlib
import json
import re
import time

TEXT="QA71draft"


def observe(rec,snap,invoke,visible,ad,check,require,root,private,app,wid,row,autoid,project,files,file_id,Refused):
    def frame(tag, switch, body):
        rec["stage"]=tag
        time.sleep(.45)
        nodes=snap(tag)
        tree=tag+"-owned-tree.json"
        (root/"evidence"/tree).write_text(json.dumps(nodes[0],ensure_ascii=False),"utf8")
        png=tag+"-owned-window.png"
        dst=private/png
        require(not dst.exists(),"capture collision")
        check()
        info=ad("screenshot","--app",app.name,"--window-id",wid,str(dst))
        check()
        raw=dst.read_bytes()
        require(info.get("format")=="png" and raw[:8]==bytes.fromhex("89504e470d0a1a0a"),"owned PNG absent")
        (root/"evidence"/png).write_bytes(raw)
        fields=[n for n in nodes if n.get("role")=="textfield" and visible(n) and "SetValue" in n.get("available_actions",[]) and not {"readonly","read_only","protected"}.intersection(n.get("states",[]))]
        buttons=[n for n in nodes if n.get("role")=="button" and visible(n)]
        def buttons_for(name):return [n for n in buttons if n.get("name")==name]
        tabs=[n for n in buttons if "Click" in n.get("available_actions",[]) and re.fullmatch(r".+（(?:已保存|未落盘|未保存)）",n.get("name",""))]
        selected=[n["name"] for n in tabs if "selected" in n.get("states",[])]
        expected="未命名-1（"+("未保存" if body else "未落盘")+"）"
        unchanged=[file_id(p) for p in files]==rec["originalFiles"] and sorted(project.rglob("*"))==sorted([*files,files[1].parent])
        status={"title":row()["title"],"tree":tree,"image":png,"pngSHA":hashlib.sha256(raw).hexdigest(),"fields":len(fields),
                "selected":selected,"tabs":[n["name"] for n in tabs],"unchanged":unchanged,"layoutControlCount":len(buttons_for(switch))}
        rec.setdefault("frames",{})[tag]=status
        require(unchanged and len(tabs)==2 and set(status["tabs"])=={"QA71.md（已保存）",expected} and selected==[expected] and len({n["ref_id"] for n in tabs})==2 and "Select" in buttons_for(expected)[0]["available_actions"],"document, draft, or active tab changed")
        require(status["layoutControlCount"]==1 and not any(n.get("role") in ("dialog","alert") and visible(n) for n in nodes),"layout or modal state")
        rectangles=[n for n in buttons if autoid(n)=="texzi.source.rectangle-selection"]
        status["sourceRectangles"]=len(rectangles)
        if len(fields)==len(rectangles)==1:
            f=fields[0]
            box=rectangles[0]["bounds"]
            b=f["bounds"]
            status["inSource"]=all(box[k]<=b[k] and b[k]+b[m]<=box[k]+box[m] for k,m in (("x","width"),("y","height")))
            status["nameMatches"]=(f.get("name") or "")==body
            status["focused"]="focused" in f.get("states",[])
            status["caretMatches"]=len(buttons_for(f"转到行与列，当前第 1 行第 {len(body)+1} 列，快捷键 Ctrl+G"))==1
            if body:require(status["nameMatches"] and status["inSource"],"draft content missing from Source")
            ref=f.get("ref_id") or ""
            if tag=="empty" and status["focused"] and status["nameMatches"] and status["inSource"] and status["caretMatches"] and not f.get("identity_unproven") and re.fullmatch(r"@[^:]+:e\d+",ref):
                check()
                got=ad("get",ref,"--property","value")
                check()
                status["readEmpty"]=got.get("ref")==ref and got.get("property")=="value" and got.get("value")==""
                if status["readEmpty"]:return nodes,ref
        elif body:
            require(False,"unique Source draft disappeared")
        return nodes,None

    book,modern="切换到书架布局","切换到现代布局"
    nodes,ref=frame("empty",book,"")
    rec["writeAttempted"]=bool(ref)
    if ref:
        check()
        action={"ref":ref,"attempts":1,"action":"set-value","returned":False}
        rec.setdefault("actions",[]).append(action)
        try:
            reply=ad("set-value",ref,TEXT)
        except Refused as exc:
            action["error"]=exc.report
            raise
        action.update(returned=True,disposition=reply.get("disposition"))
        check()
        nodes,_=frame("filled",book,TEXT)
    invoke(nodes,book)
    nodes,_=frame("bookshelf",modern,TEXT if ref else "")
    invoke(nodes,modern)
    frame("returned",book,TEXT if ref else "")
    rec["stage"]="layout-draft-retained" if ref else "layout-tabs-only"


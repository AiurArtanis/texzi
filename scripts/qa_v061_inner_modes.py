"""Internal empty Blitz draft: only semantic open, select Source, and close."""
import ctypes as C
from ctypes import wintypes as W
import re
import struct
import time


def run(ad,check,snap,inventory,walk,visible,autoid,require,desk,proc,app,root,private,main_id,main_title,instance,tick,session,rec):
    theme=rec["case"].split("-")[-1]
    def button(ns,label):
        hits=[n for n in ns if n.get("name")==label and n.get("role")=="button" and visible(n)]
        require(len(hits)==1,"button not unique or visible: "+label)
        n=hits[0]
        require("Click" in (n.get("available_actions") or []) and re.fullmatch(r"@[^:]+:e\d+",n.get("ref_id") or ""),"button is not addressable")
        return n
    def click(n):
        require(n["name"] in ("闪写","纯文本","关闭闪写"),"unexpected action")
        action={"name":n["name"],"ref":n["ref_id"],"returned":False}
        rec.setdefault("actions",[]).append(action)
        try: result=ad("click",n["ref_id"])
        except Exception as exc:
            action["error"]=getattr(exc,"report",{"class":type(exc).__name__})
            raise
        action.update(returned=True,disposition=result.get("disposition"))
    def owned(key):
        require(re.fullmatch(r"w-\d+",key or ""),"invalid window identity")
        pid=W.DWORD(); tid=desk.owner(int(key[2:]),C.byref(pid))
        require(tid and pid.value==proc.pid and desk.object_name(desk.desktop(tid)).lower()=="default","wrong window owner")
        return tid
    def child():
        require(desk.generation(proc)==tick and desk.check()==session,"session or generation changed")
        rows=inventory()
        require(isinstance(rows,list) and all(r["pid"]==proc.pid and r["process_instance"]==instance for r in rows),"different generation")
        main=[r for r in rows if r["id"]==main_id and r["title"]==main_title]
        require(len(main)==1 and owned(main_id),"main changed")
        others=[r for r in rows if r["id"]!=main_id]
        if not others: return None
        require(len(others)==1 and others[0]["title"]=="闪写" and others[0].get("visible"),"unidentified secondary")
        owned(others[0]["id"])
        return others[0]
    rec["stage"]="internal-launcher"
    ns=snap("main-before")
    trigger=button(ns,"闪写")
    check();click(trigger)
    for _ in range(12):
        row=child()
        if row: break
        time.sleep(.2)
    require(row,"no unique owned Blitz window")
    wid=row["id"]
    rec["blitzIdentity"]={"window":wid,"main":main_id,"pid":proc.pid,"creationFiletime":tick,
                         "tid":owned(wid),"ownerIsMain":desk.owner_window(int(wid[2:]),4)==int(main_id[2:])}
    def assert_child():
        current=child()
        require(current and current["id"]==wid,"Blitz generation changed")
        return current
    def tree(tag):
        assert_child()
        data=ad("snapshot","--window-id",wid,"--include-bounds","--max-depth","48")
        assert_child()
        require(data.get("complete") and data["window"]["id"]==wid and data["tree"]["name"]=="闪写","incomplete or stale secondary tree")
        nodes=list(walk(data["tree"]))
        require(not any(n.get("role")=="button" and n.get("name")=="回写" for n in nodes),"external target present")
        if tag: (root/"evidence"/f"{theme}-{tag}-tree.json").write_text(__import__("json").dumps(data,ensure_ascii=False),"utf8")
        return nodes
    def state(tag):
        ns=tree(tag)
        buttons=[button(ns,label) for label in ("富文本","纯文本")]
        require([autoid(n) for n in buttons]==["texzi.blitz.rich","texzi.blitz.source"],"mode identities changed")
        rs=[n["bounds"] for n in buttons]
        require(rs[0]["x"]+rs[0]["width"]<=rs[1]["x"] and all(r["width"]>0 and r["height"]>0 for r in rs),"mode bounds overlap")
        selected=["selected" in (n.get("states") or []) for n in buttons]
        rec.setdefault("modes",{})[tag]={"selected":selected,"bounds":rs,"refs":[n["ref_id"] for n in buttons],"noWriteback":True}
        require(selected==([True,False] if tag=="rich" else [False,True]),"mode selection mismatch")
        current=assert_child();name=f"{theme}-{tag}-owned-window.png"; target=private/name
        require(not target.exists(),"screenshot destination exists")
        try: meta=ad("screenshot","--app",app.name,"--window-id",wid,str(target))
        except Exception as exc:
            rec["modes"][tag]["captureError"]=getattr(exc,"report",{"type":type(exc).__name__})
            assert_child()
            return buttons
        assert_child()
        raw=target.read_bytes()
        require(raw[:8]==b"\x89PNG\r\n\x1a\n" and tuple(struct.unpack(">II",raw[16:24]))==(meta["width"],meta["height"]),"not a bound PNG")
        (root/"evidence"/name).write_bytes(raw)
        rec["modes"][tag].update(file=name,sha256=__import__("hashlib").sha256(raw).hexdigest(),windowBounds=current.get("bounds"))
        return buttons
    try:
        rec["stage"]="rich-state"
        state("rich")
        rec["stage"]="select-source"
        nodes=tree(None);source=button(nodes,"纯文本")
        require("selected" not in (source.get("states") or []),"source unexpectedly active")
        assert_child();click(source)
        rec["stage"]="source-state"
        state("source")
    finally:
        nodes=tree(None);close=button(nodes,"关闭闪写");assert_child();click(close)
        for _ in range(12):
            if child() is None: break
            time.sleep(.15)
        require(child() is None,"secondary did not close")
        rec["blitzClosed"]=True
        check()
    rec["stage"]="internal-blitz-modes-confirmed"

"""Only the private R22 rich document view and two named tabs."""
import hashlib
import json
import re
import time


def seed_views(root,seed,wide):
    out={}
    tabs=[]
    for tag,anchor,column,requested in (("A",17,4,555),("B",10,6,260)):
        file=root/("QA117-"+tag+".md")
        paragraphs=[("# " if i%5==1 else "")+f"{tag}{i:02d} paragraph {tag} section {i:02d}." for i in range(1,49)]
        text="\n\n".join(paragraphs)+"\n"
        assert not paragraphs[anchor-1].startswith("#")
        source=text.index(paragraphs[anchor-1])+column-1
        file.write_bytes(text.encode("ascii"))
        tabs.append({"id":21+len(tabs),"path":wide(file),"draft":None,"blank":None,"view":{"rich":True,"wrap":None,"tabs":None,"selection":[[[source,source]],0],"scroll":[0.,float(requested)]}})
        out[tag]={"file":file.name,"source":source,"line":anchor*2-1,"column":column,"scroll":requested,"sha":hashlib.sha256(file.read_bytes()).hexdigest()}
    seed.update(active=21,tabs=tabs,sidebar=False,folder=None)
    return out


def observe(rec,snap,invoke,visible,ad,check,require,root,private,app,wid,autoid,walk,Refused):
    def inspect(ns,tag):
        title=rec["anchors"][tag]
        status=f"转到行与列，当前第 {title['line']} 行第 {title['column']} 列，快捷键 Ctrl+G"
        surface=[n for n in ns if autoid(n)=="rich-editor-document-scroll"]
        if len(surface)!=1 or not visible(surface[0]):return None
        ss=list(walk(surface[0]))
        buttons=[n for n in ns if n.get("role")=="button" and visible(n)]
        labels=[n["name"] for n in buttons if "selected" in n.get("states",[]) and (n.get("name") or "").endswith("（已保存）")]
        bodies=[n for n in ss if n.get("role")=="button" and (n.get("name") or "").startswith(f"{tag}01 paragraph {tag} section 01.")]
        focus=[n for n in ns if n.get("role")=="textfield" and "focused" in n.get("states",[]) and visible(n)]
        if len(bodies)!=1 or labels!=[title["file"]+"（已保存）"] or sum(n.get("name")==status for n in buttons)!=1 or sum(n.get("name")=="切换到纯文本" for n in buttons)!=1:
            return None
        landmarks={n.get("name"):n["bounds"]["y"] for n in ss if visible(n) and autoid(n)=="rich-editor-leading-fold"}
        s=surface[0];view=s["bounds"]
        return {"tag":tag,"active":labels,"status":status,"viewport":view,"document":bodies[0]["bounds"],"offset":view["y"]-bodies[0]["bounds"]["y"],
                "landmarks":landmarks,"fieldInBody":len(focus)==1 and all(view[k]<=focus[0]["bounds"][k] and focus[0]["bounds"][k]+focus[0]["bounds"][dim]<=view[k]+view[dim] for k,dim in (("x","width"),("y","height"))),
                "focus":[n["bounds"] for n in focus]}
    def read(tag,label):
        rec["stage"]=label
        for i in range(7):
            ns=snap(label+str(i));state=inspect(ns,tag)
            if state and state["fieldInBody"] and state["landmarks"]:break
            time.sleep(.2)
        tree=label+"-owned-tree.json";(root/"evidence"/tree).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
        png=label+"-owned-window.png";dst=private/png
        require(not dst.exists(),"duplicate shot")
        check()
        info=ad("screenshot","--app",app.name,"--window-id",wid,str(dst))
        check()
        raw=dst.read_bytes()
        require(info.get("format")=="png" and raw[:8]==bytes.fromhex("89504e470d0a1a0a"),"owned PNG unavailable")
        (root/"evidence"/png).write_bytes(raw)
        rec.setdefault("frames",{})[label]={"tree":tree,"png":png,"sha256":hashlib.sha256(raw).hexdigest(),"state":state}
        require(state,"rich selection or mode not proven")
        ns=snap(label+"-confirmed");current=inspect(ns,tag)
        require(current and current["status"]==state["status"] and current["landmarks"]==state["landmarks"] and current["offset"]==state["offset"],"unstable rich readback")
        return ns,state
    ns,a=read("A","A-initial")
    surf,=[n for n in ns if autoid(n)=="rich-editor-document-scroll"]
    ref=surf.get("ref_id") or ""
    if re.fullmatch(r"@[^:]+:e\d+",ref) and not surf.get("identity_unproven") and "Scroll" in surf.get("available_actions",[]) and a["landmarks"]:
        rec["stage"]="A-scroll"
        check()
        rec["scroll"]={"ref":ref,"attempts":1}
        try:reply=ad("scroll",ref,"--direction","down","--amount","1")
        except Refused as exc:
            rec["scroll"]["error"]=exc.report
            raise
        rec["scroll"].update(returned=True,disposition=reply.get("disposition"))
        check()
        ns,b=read("A","A-baseline")
        common=set(a["landmarks"])&set(b["landmarks"])
        rec["scroll"]["deltas"]={k:b["landmarks"][k]-a["landmarks"][k] for k in common}
        require(common and all(v<0 for v in rec["scroll"]["deltas"].values()),"no matching moved landmark")
    else:b=a
    for tag,phase in (("B","B-active"),("A","A-return")):
        title=rec["anchors"][tag]["file"]+"（已保存）"
        hits=[n for n in ns if n.get("role")=="button" and n.get("name")==title]
        require(len(hits)==1 and visible(hits[0]) and "selected" not in hits[0].get("states",[]) and not hits[0].get("identity_unproven"),"tab not qualified")
        invoke(ns,title)
        ns,state=read(tag,phase)
    rec["samePosition"]=state["landmarks"]==b["landmarks"] and state["offset"]==b["offset"]
    rec["stage"]="rich-return-observed"

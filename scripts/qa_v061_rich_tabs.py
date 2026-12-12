"""Only the private R25 rich document view and two named tabs."""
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
        layout="切换到现代布局" if rec["case"]=="rich-shelf" else "切换到书架布局"
        if ns[0].get("name")!=title["file"]+" — texzi" or not any(n.get("name")==layout for n in buttons):return None
        if any(n.get("role") in ("dialog","alert") and visible(n) for n in ns):return None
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
        label=rec["case"]+"-"+label
        tree=label+"-owned-tree.json";(root/"evidence"/tree).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
        png=label+"-owned-window.png";dst=private/png
        require(not dst.exists(),"duplicate shot")
        check()
        info=ad("screenshot","--app",app.name,"--window-id",wid,str(dst))
        check()
        raw=dst.read_bytes()
        require(info.get("format")=="png" and raw[:8]==bytes.fromhex("89504e470d0a1a0a"),"owned PNG unavailable")
        (root/"evidence"/png).write_bytes(raw)
        rec.setdefault("frames",{})[label.removeprefix(rec["case"]+"-")]={"tree":tree,"png":png,"sha256":hashlib.sha256(raw).hexdigest(),"state":state}
        require(state,"rich selection or mode not proven")
        ns=snap(label+"-confirmed");current=inspect(ns,tag)
        require(current and current["status"]==state["status"] and current["landmarks"]==state["landmarks"] and current["offset"]==state["offset"],"unstable rich readback")
        require(current["fieldInBody"] and state["fieldInBody"],"no sole focused Rich editor")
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
    else:require(False,"unique scroll capability missing")
    require(b["offset"]>a["offset"]>0 and b["landmarks"],"no positive viewport movement")
    def single(ns,label,selected):
        hits=[n for n in ns if n.get("role")=="button" and n.get("name")==label]
        require(len(hits)==1 and visible(hits[0]),"no unique visible tab")
        n=hits[0]; ref=n.get("ref_id") or ""
        require(("selected" in n.get("states",[]))==selected and {"Click","Select"}<=set(n.get("available_actions",[])) and not n.get("identity_unproven") and re.fullmatch(r"@[^:]+:e\d+",ref) and sum(x.get("ref_id")==ref for x in ns)==1,"wrong tab state or ambiguous ref")
        require(all(ref.split(":")[0]!=x["ref"].split(":")[0] for x in rec.get("actions",[])+[rec["scroll"]]),"expired tab snapshot")
        invoke(ns,label)
    rec["stage"]="selected-tab"
    single(ns,"QA117-A.md（已保存）",True)
    ns,again=read("A","A-clicked")
    rec["sameActive"]={k:b[k]==again[k] for k in ("status","active","document","viewport","offset","landmarks","fieldInBody","focus")}
    require(all(rec["sameActive"].values()),"changed A on reactivation")

    if rec['case']=="rich-modern":
        from pathlib import Path
        import runpy
        lib=runpy.run_path(str(Path(__file__).with_name("qa_v061_scoped_views.py")))
        unique,actionable,panel,SPOT=(lib[n] for n in ("unique","actionable","panel","SPOT"))
        rec["stage"]="spotlight-open"
        button=unique(ns,lambda n:n.get("role")=="button" and n.get("name")==SPOT)
        actionable(ns,button,visible,"Click")
        invoke(ns,SPOT)
        def sheet(label):
            for i in range(6):
                ns=snap(label+str(i))
                try:
                    refs=panel(ns,"QA117-A.md（已保存）",visible)
                except ValueError:
                    refs=None
                if refs:break
                time.sleep(.18)
            frame=rec["case"]+"-"+label
            tree=frame+"-owned-tree.json"
            (root/"evidence"/tree).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
            png=frame+"-owned-window.png";dest=private/png
            require(not dest.exists(),"duplicate proof path")
            check()
            reply=ad("screenshot","--app",app.name,"--window-id",wid,str(dest))
            check()
            raw=dest.read_bytes()
            require(reply.get("format")=="png" and raw[:8]==bytes.fromhex("89504e470d0a1a0a"),"not owned PNG")
            (root/"evidence"/png).write_bytes(raw)
            rec.setdefault("panel",{})[label]={"refs":refs,"tree":tree,"png":png,"sha256":hashlib.sha256(raw).hexdigest()}
            require(refs,"unproven panel or query focus")
            ns=snap(label+"-confirmed")
            current=panel(ns,"QA117-A.md（已保存）",visible)
            require(("tab" in refs)==("tab" in current),"panel inconsistent")
            return ns,current
        ns,refs=sheet("opened")
        rec["stage"]="spotlight-underlay"
        if "tab" in refs:
            single(ns,"QA117-A.md（已保存）",True)
            ns,updated=sheet("after-underlay")
            require(refs["query"].split(":")[0]!=updated["query"].split(":")[0],"same panel snapshot")
        else:
            rec["panelUntargetable"]=True
        rec["stage"]="spotlight-toolbar-close"
        invoke(ns,SPOT)
        ns,closed=read("A","A-closed")
        require(not any(n.get("role")=="textfield" and n.get("name")==SPOT for n in ns),"query retained")
        rec["sameClosed"]={k:b[k]==closed[k] for k in ("status","active","document","viewport","offset","landmarks","fieldInBody","focus")}
        require(all(rec["sameClosed"].values()),"changed A on closing panel")

    for tag,phase in (("B","B-active"),("A","A-return")):
        title=rec["anchors"][tag]["file"]+"（已保存）"
        single(ns,title,False)
        ns,state=read(tag,phase)
    rec["sameReturn"]={k:b[k]==state[k] for k in ("status","active","document","viewport","offset","landmarks","fieldInBody","focus")}
    rec["stage"]="rich-return-observed"

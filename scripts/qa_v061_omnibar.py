"""Observe a fixed modern Omnibar while alternating two owned synthetic documents."""
import ctypes as C
from ctypes import wintypes as W
from pathlib import Path
import hashlib
import struct
import time


def stage(private, project, seed, wide, width):
    from copy import deepcopy
    parent=project/"Inside"/"Nested"
    outside=project.parent/(project.name+"-external")/"An-extra-long-external-directory"/"Another-long-component"
    for directory in (parent,outside):
        directory.mkdir(parents=True)
        for path in (directory,*directory.parents):
            if path==private: break
            if not path.resolve().is_relative_to(private) or path.stat().st_file_attributes & 0x400:
                raise ValueError("unowned fixture path")
        else: raise ValueError("outside private tree")
    a=parent/"A.md";b=outside/"B.md"
    assert a.is_relative_to(project) and not b.is_relative_to(project) and b.is_relative_to(private)
    a.write_bytes(b"# Omnibar A\n\nPrivate nested document.\n")
    b.write_bytes(b"# Omnibar B\n\nPrivate external document.\n")
    seed.update(folder=wide(project),sidebar=False)
    seed["placement"]["bounds"]["size"]["width"]=962 if width==960 else width
    first=seed["tabs"][0];first["path"]=wide(a)
    second=deepcopy(first);second.update(id=22,path=wide(b))
    seed["tabs"].append(second)
    return a,b


def observe(ad,check,snap,invoke,visible,autoid,walk,require,rec,root,private,project,doc,other,hwnd,wid,app,row):
    u=C.WinDLL("user32",use_last_error=True)
    def func(name,rt,*args):
        fn=getattr(u,name);fn.argtypes=args;fn.restype=rt;return fn
    rect=func("GetClientRect",W.BOOL,W.HWND,C.POINTER(W.RECT))
    dpi_for=func("GetDpiForWindow",W.UINT,W.HWND)
    def extent():
        check();b=W.RECT();require(rect(hwnd,C.byref(b)),"client rectangle unavailable")
        dpi=dpi_for(hwnd);require(dpi>0,"window DPI unavailable")
        return {"px":[b.right-b.left,b.bottom-b.top],"dpi":dpi,"widthDIP":(b.right-b.left)*96/dpi}
    width=rec["requestedWidth"]
    geometry=extent();rec["client"]=geometry
    expected={"A":" › ".join([project.name,*doc.relative_to(project).parts]),"B":str(other)}
    rec["expectedPaths"]=expected
    require(abs(geometry["widthDIP"]-width)<0.01,"restored client width outside requested band")
    def slim(n):
        return {key:n.get(key) for key in ("name","role","bounds","states","ref_id","available_actions")}|{"id":autoid(n)}
    def frame(phase):
        check(); name=f"omni-{width}-{phase}-owned-window.png"; target=private/name
        require(not target.exists(),"screenshot destination exists")
        binding=row();info=ad("screenshot","--app",app.name,"--window-id",wid,str(target))
        check();raw=target.read_bytes()
        require(raw[:8]==b"\x89PNG\r\n\x1a\n" and struct.unpack(">II",raw[16:24])==(info["width"],info["height"]),"invalid capture")
        (root/"evidence"/name).write_bytes(raw)
        return {"file":name,"sha256":hashlib.sha256(raw).hexdigest(),"size":[info["width"],info["height"]],"scale":info.get("scale_factor"),"windowBounds":binding.get("bounds")}
    def capture(tag,phase):
        label=tag+".md（已保存）"
        for i in range(8):
            nodes=snap(phase+"-"+str(i))
            selected=[n for n in nodes if n.get("name")==label and n.get("role")=="button" and visible(n) and "selected" in (n.get("states") or [])]
            if len(selected)==1:break
            time.sleep(.15)
        else: raise ValueError("active document not observed")
        # Keep the real row if exposed, as well as each breadcrumb and the split button.
        hits=[n for n in nodes if n.get("name")==expected[tag] and n.get("role")=="group"]
        splits=[n for n in nodes if n.get("role")=="button" and n.get("name") in ("向右拆分编辑组","向下拆分编辑组") and visible(n)]
        ids=["texzi.workbench.omnibar","texzi.workbench.omnibar.split","texzi.workbench.breadcrumbs"]
        crumbs=[n for n in nodes if (n.get("name") or "").startswith("浏览：") or n.get("name") in ("外部","显示中间目录")]
        near=[]
        if hits:
            group=hits[0]["bounds"]
            mid=group["y"]+group["height"] / 2
            for n in nodes:
                b=n.get("bounds") or {}
                if b and b["height"]<=44 and b["y"]<=mid<b["y"]+b["height"]:
                    near.append(slim(n))
        views=rec.setdefault("views",{})
        views[phase]={"rowNodes":near,"document":tag,"selected":slim(selected[0]),"client":extent(),"pathGroups":[slim(n) for n in hits],
                      "splitButtons":[slim(n) for n in splits],"containers":[slim(n) for n in nodes if autoid(n) in ids],
                      "crumbs":[slim(n) for n in crumbs],"shot":frame(phase)}
        # A safe tab switch is independently bound by the active tab and exact window identity.
        return nodes
    ns=capture("A","inside")
    invoke(ns,"B.md（已保存）");ns=capture("B","outside")
    invoke(ns,"A.md（已保存）");capture("A","returned")
    rec["stage"]="omnibar-three-views-collected"

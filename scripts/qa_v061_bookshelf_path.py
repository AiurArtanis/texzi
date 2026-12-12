"""R22 bookshelf, two private profiles. Never persist unredacted absolute path labels."""
from hashlib import sha256
import struct
import time


def stage(private, project, seed, wide, trusted_pair, single):
    if not single:
        return trusted_pair(private, project, seed, wide, 960)
    parent = project / "Inside" / "Nested"
    parent.mkdir(parents=True)
    for path in (project, parent.parent, parent):
        if path.resolve(strict=True) != path or not path.is_relative_to(private) or path.stat().st_file_attributes & 0x400:
            raise ValueError("unowned fixture")
    doc = parent / "A.md"
    with doc.open("xb") as out:
        out.write(b"# Omnibar A\n\nPrivate nested document.\n")
    seed.update(folder=None, sidebar=False)
    seed["tabs"][0]["path"] = wide(doc)
    return doc, None


def observe(ad, check, snap, invoke, visible, walk, require, rec, root, private, project, doc, other, wid, app, row):
    single = other is None
    title_end = " — texzi" if single else " — "+project.name+" — texzi"
    rec.update(layout="bookshelf", workspace=not single, frames=[], menus=[])

    def owned_png(tag):
        name = rec["case"]+"-"+tag+"-owned-window.png"
        dst = private/name
        require(not dst.exists(), "capture target exists")
        check()
        result = ad("screenshot", "--app", app.name, "--window-id", wid, str(dst))
        check()
        raw = dst.read_bytes()
        size = struct.unpack(">II", raw[16:24])
        require(raw[:8]==b"\x89PNG\r\n\x1a\n" and size==(result["width"], result["height"]), "capture invalid")
        (root/"evidence"/name).write_bytes(raw)
        return dict(file=name, size=size, sha256=sha256(raw).hexdigest())

    def select(ns, label, roles):
        return [n for n in ns if n.get("name")==label and n.get("role") in roles]

    def one(ns, label, roles):
        hits = select(ns, label, roles)
        return len(hits)==1 and visible(hits[0])

    def action(ns, name, role, verb):
        found = select(ns, name, (role,))
        require(len(found)==1 and visible(found[0]) and not found[0].get("identity_unproven"), "ambiguous target")
        invoke(ns, name, (role,), verb)

    roles = ("menuitem","menuitemradio","radiomenuitem")
    def app_items(ns):
        bars = [n for n in ns if n.get("role")=="menu" and n.get("name")=="System"
                and n.get("native_id")=={"kind":"automation_id","value":"SystemMenuBar"}]
        system = [c for b in bars for c in b.get("children",[]) if c.get("role")=="menuitem" and
                  c.get("name")=="System" and "haspopup" in c.get("states",[]) and "expanded" not in c["states"]]
        require(len(bars)<=1 and len(system)<=1, "multiple system bars")
        return [n for n in ns if n.get("role") in roles and all(n is not x for x in system)],len(system)

    def capture(tag, active):
        rec["stage"] = "observe-"+tag
        relative = active == doc and not single
        expected = " › ".join((project.name, *active.relative_to(project).parts)) if relative else str(active)
        leaf = "浏览："+active.name
        header = active.name+title_end
        for i in range(6):
            ns = snap(tag+"-"+str(i))
            groups = [n for n in select(ns, expected, ("group",)) if visible(n)]
            named = ns[0].get("name")==header and row()["title"]==header
            leaves = [n for n in select(ns, leaf, ("button","menubutton")) if visible(n)]
            if named and len(groups)==len(leaves)==1:
                break
            time.sleep(.2)
        book = one(ns, "切换到现代布局", ("button",)) and one(ns, "打开的文件", ("menubutton",))
        app,system = app_items(ns)
        clear = not any(visible(n) for n in app) and not any(visible(n) and n.get("role") in ("dialog","alert") for n in ns)
        rec.setdefault("gates",[]).append(dict(tag=tag,named=named,book=book,systemChildren=system,clear=clear))
        require(named and book and clear, "unconfirmed active bookshelf")
        group = groups[0] if len(groups)==1 else None
        children = list(walk(group)) if group else []
        body = "Omnibar "+active.stem
        frame = dict(tag=tag, document=active.name, exactTitle=named, titleSHA=sha256(header.encode()).hexdigest(),
                     workspaceRelative=relative, exactGroups=len(groups), visibleLeaves=len(leaves),
                     expectedSHA=sha256(expected.encode()).hexdigest(),
                     visibleBodyLabel=any(body in (n.get("name") or "") and visible(n) for n in ns),
                     externalBadge=any(n.get("name")=="外部" and visible(n) for n in ns),
                     exactLeafInGroup=any(n.get("name")==leaf and visible(n) for n in children),
                     leaf=leaf if len(leaves)==1 else None, leafRoles=[n["role"] for n in leaves], leafBounds=[n["bounds"] for n in leaves],
                     layoutControl=book, shot=owned_png(tag))
        if group:
            frame.update(actualSHA=sha256(group["name"].encode()).hexdigest(), groupBounds=group["bounds"],
                         redacted=group["name"] if relative else "<private>\\"+str(active.relative_to(private)))
        rec["frames"].append(frame)
        require(row()["title"]==header, "title changed during observation")
        return ns

    def switch(ns, start, dest):
        rec["stage"] = "open-files-"+start.stem
        action(ns, "打开的文件", "menubutton", "expand")
        prev, target = [x.name+"（已保存）" for x in (start,dest)]
        for idx in range(5):
            menu = snap("files-"+start.stem+"-"+str(idx))
            if all(one(menu, label, roles) for label in (prev,target)):
                break
            time.sleep(.15)
        require(menu[0]["name"]==row()["title"]==start.name+title_end, "activity changed before switch")
        entries,system = app_items(menu)
        require(not any(visible(n) and n.get("role") in ("dialog","alert") for n in menu),"modal present")
        rec["menus"].append([dict(name=n["name"],role=n["role"],systemChildren=system,states=n.get("states",[]),ref=n.get("ref_id"),bounds=n.get("bounds"),
                                  visible=visible(n),actions=n.get("available_actions")) for n in entries if n.get("name") in (prev,target)])
        require(len(entries)==2 and all(one(menu, x, roles) for x in (prev,target)), "file menu mismatch")
        rec["stage"] = "activate-"+dest.stem
        action(menu, target, select(menu,target,roles)[0]["role"], "click")

    ns = capture("unrooted" if single else "inside", doc)
    if not single:
        switch(ns, doc, other)
        ns = capture("outside", other)
        switch(ns, other, doc)
        capture("returned", doc)
    rec["stage"] = "path-frames-acquired"


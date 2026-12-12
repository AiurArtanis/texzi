import re,time,json,hashlib

ROW=r"富文第 (\d+) 行，源码第 (\d+) 行"
def body_mapping(doc):
    return [[int(r),int(c)] for r,c in re.findall(ROW,doc.get("name") or "")]

def observe_goto(ad,check,snap,invoke,position,walk,visible,require,document,rec,capture,autoid,root):
    raw=document.read_bytes()
    require(raw==b"# A\n\nchild\n\n# B\n\nend\n" and raw.splitlines(keepends=True)[3]==b"\n","unexpected fixture")
    rec["sourceByte4"]=sum(len(line) for line in raw.splitlines(keepends=True)[:3])
    caption="转到行与列";label="目标行号或行:列";accept="转到指定行列"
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
        guard(nodes,matches[0],"SetValue")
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

    def guard(ns,n,cap):
        ref=n.get("ref_id")
        require(visible(n) and ref and cap in n.get("available_actions",[]) and not n.get("identity_unproven") and
                not any(a.get("ref")==ref for a in rec.get("actions",[])) and sum(x.get("ref_id")==ref for x in ns)==1,"ineligible fresh reference")
    def freeze(ns,tag):
        rec.setdefault("frames",{})[tag]=capture(tag,{})
        (root/"evidence"/(tag+"-owned-tree.json")).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
        require(document.read_bytes()==raw,"file changed")
    def pick(nodes,name):
        hits=[n for n in nodes if n.get("name")==name and n.get("role")=="button"]
        require(len(hits)==1,"ambiguous or absent "+name)
        guard(nodes,hits[0],"Click")
        return hits[0]
    def read_rich(tag,verb):
        rec["stage"]=tag
        for i in range(6):
            ns=snap(tag+"-"+str(i))
            scrolls=[n for n in ns if autoid(n)=="rich-editor-document-scroll" and visible(n)]
            if len(scrolls)==1:
                direct=[n for n in scrolls[0].get("children",[]) if n.get("role")=="button" and visible(n)]
                if len(direct)==1 and any(n.get("name")==verb and visible(n) for n in walk(direct[0])) and body_mapping(direct[0]):break
            time.sleep(.2)
        freeze(ns,tag)
        require(len(scrolls)==1 and len(direct)==1 and not dialogs(ns),"unproven Rich scope")
        require(sum(n.get("name")==document.name+"（已保存）" and "selected" in n.get("states",[]) for n in ns)==1,"active tab changed")
        body=direct[0]
        mapping=body_mapping(body)
        rec["frames"][tag]["rows"]=mapping
        n=pick(ns,verb)
        require(autoid(n)=="rich-editor-leading-fold" and any(x is n for x in walk(body)),"wrong heading")
        require(any(n.get("name")=="富文本模式" and "selected" in n.get("states",[]) for n in ns),"not Rich")
        if tag=="before":require(mapping==[[1,1],[2,3],[3,5],[4,7]],"initial labels missing")
        return ns,n
    ns,n=read_rich("before","折叠正文 · A")
    invoke([n],n["name"])
    ns,n=read_rich("folded","展开正文 · A")
    invoke([n],n["name"])
    ns,n=read_rich("expanded","折叠正文 · A")
    ns=snap("before-goto")
    pos=position(ns)
    require(len(pos)==1 and not dialogs(ns),"missing current position")
    n=pick(ns,pos[0])
    rec["stage"]="goto-dialog"
    invoke([n],pos[0])
    nodes=refresh("open",lambda ns:len(dialogs(ns))==1 and len(fields(field_nodes(ns)))==1)
    after=set_target(nodes,"4:1")
    rec["stage"]="confirm"
    n=pick(after,accept)
    require(any(x is n for x in field_nodes(after)),"outside dialog")
    invoke([n],accept)
    rec["stage"]="read-source"
    goal="转到行与列，当前第 4 行第 1 列，快捷键 Ctrl+G"
    for i in range(6):
        ns=snap("source-"+str(i))
        if not dialogs(ns) and position(ns)==[goal] and any(n.get("role")=="textfield" and "focused" in n.get("states",[]) and visible(n) for n in ns):break
        time.sleep(.18)
    freeze(ns,"source")
    rec["sourceStatus"]=position(ns)
    require(position(ns)==[goal] and not dialogs(ns) and not any(autoid(n)=="rich-editor-document-scroll" and visible(n) for n in ns),"goto not confirmed")
    rec["stage"]="line-four"

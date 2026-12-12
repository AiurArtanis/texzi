"""Pure checks. Live caller supplies only complete fresh snapshots from the verified owner."""
import re
A="QA117-A.md（已保存）"
B="QA117-B.md（已保存）"
SPOT="命令面板（Spotlight）"

def unique(ns,role,name):
    rows=[n for n in ns if n.get("role")==role and n.get("name")==name]
    if len(rows)!=1:raise ValueError("missing or ambiguous "+role)
    return rows[0]

def active(ns,name):
    saved=[n.get('name') for n in ns if n.get('role')=='button' and n.get('name') in (A,B) and 'selected' in n.get('states',[])]
    if saved!=[name] or ns[0].get("name")!=name.removesuffix("（已保存）")+" — texzi":
        raise ValueError("current document mismatch")

def fresh(ns,n,visible,ability,used):
    ref=n.get("ref_id") or ""
    if not (visible(n) and ability in n.get("available_actions",[]) and not n.get("identity_unproven") and re.fullmatch(r"@[^:]+:e\d+",ref) and sum(t.get("ref_id")==ref for t in ns)==1):
        raise ValueError("unavailable or ambiguous ref")
    if ref.split(":")[0] in {x.split(":")[0] for x in used}:
        raise ValueError("snapshot already used")
    return ref

def tab_ref(ns,name,visible,used=(),selected=True):
    if name not in (A,B):raise ValueError("unknown synthetic name")
    active(ns,name if selected else (B if name==A else A))
    node=unique(ns,"button",name)
    if ("selected" in node.get("states",[]))!=selected:raise ValueError("wrong selected state")
    return fresh(ns,node,visible,"Click",used)

def sheet(ns,visible,used=()):
    if ns[0].get("role")!="window" or ns[0].get("name")!="QA117-A.md — texzi":raise ValueError("not the expected A root")
    if any(n.get("role") in ("alert","dialog") and visible(n) for n in ns):raise ValueError("another layer")
    query=unique(ns,"textfield",SPOT)
    control=unique(ns,"button",SPOT)
    qr=fresh(ns,query,visible,"SetValue",used)
    cr=fresh(ns,control,visible,"Click",used)
    if qr.split(":")[0]!=cr.split(":")[0]:raise ValueError("mixed snapshots")
    if [x for x in ns[1:] if "focused" in x.get("states",[])]!=[query]:
        raise ValueError("search lost focus")
    result={"peerCount":sum(n.get("name")==B for n in ns),"query":qr,"close":cr,"state":None}
    rows=[x for x in ns if x.get("name")==A]
    if not rows:
        if any(n.get("role")=="button" and (n.get("name") or "").startswith("QA117-A.md") for n in ns):
            raise ValueError("changed document label")
        result["state"]="absent-from-complete-tree"
        return result
    tab=unique(ns,"button",A)
    if "disabled" in tab.get("states",[]):
        result["state"]="disabled"
    elif "offscreen" in tab.get("states",[]) or not visible(tab):
        result["state"]="offscreen-unknown"
    elif "Click" not in tab.get("available_actions",[]):
        result["state"]="no-click-capability"
    else:
        result["tab"]=tab_ref(ns,A,visible,used)
        if qr.split(":")[0]!=result['tab'].split(":")[0]:raise ValueError("mixed actions")
        result["state"]="exposed"
    return result

def closed(ns,visible,used=()):
    if any(n.get("role")=="textfield" and n.get("name")==SPOT for n in ns):raise ValueError("query still mounted")
    focused=[n for n in ns[1:] if "focused" in n.get("states",[])]
    if len(focused)!=1 or focused[0].get("role")!="textfield" or not visible(focused[0]):raise ValueError("focus mismatch")
    return tab_ref(ns,A,visible,used)

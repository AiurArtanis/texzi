"""One hosted disposable Windows VM. No tokens, raw UI, path or exception output."""
import base64
import ctypes as c
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
from threading import Timer
import time
import urllib.parse
import urllib.request
import zipfile

HERE = Path(__file__).resolve().parent
PINS = json.loads((HERE / "releases.json").read_text(encoding="ascii"))
A, B = "0.7.4", "0.7.5"
PUBLIC = "0c8jmtORi2G+rZPyOGuaeRQGD9TvV6MC9sUrB4v7Yxg="
REPO = "AiurArtanis/texzi"
REF = "refs/heads/codex/v075-upgrade-qa"
WEB = "https://github.com/" + REPO + "/releases/"
API = "https://api.github.com/repos/" + REPO + "/"
CUA = ("https://github.com/trycua/cua/releases/download/cua-driver-rs-v0.73.7/"
       "cua-driver-rs-0.73.7-windows-x86_64.zip")
ZIP = "d8a984cfad3207abab60fdf80e14b9aeefb81f7676d6f71941611efa264abf7c"
EXE = "343d6e7667e2851e3c914c43bbdc9589220c9369e686665595c49f868e185042"
APP = "texzi-app.exe"
INVENTORY = "texzi-install.sha256"
SETUP = "texzi-v0.7.4-win-x64-setup.exe"
OWNER = r"Software\Texzi\Installer"
UNINSTALL = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Texzi.Windows.x64_is1"
VERBS = (r"Software\Classes\Directory\shell\Texzi",
         r"Software\Classes\Directory\Background\shell\Texzi")
# Additional arm only. No recovery/profile fixtures are forged: both windows
# are created by the verified public 0.7.4 installation in a fresh hosted user profile.
MARK = "QA310Target"
FIRST = "QA310Start"
PEER = "QA311Peer"
TAIL = "QA310End"
PARTS = [f"Anchor {i:03} QA310" for i in range(150)]
PARTS[0], PARTS[75], PARTS[-1] = "# " + FIRST, "## " + MARK, "## " + TAIL
FIXTURE = "\n\n".join(PARTS) + "\n"
REMOVED = FIXTURE.replace(PARTS[75] + "\n\n", "")
MID = FIXTURE.index(MARK)
NOTICE = "关闭通知：已保留近似阅读位置"


def has_fixture(text):
    return {"H1 " + FIRST, "H2 " + MARK, "H2 " + TAIL, "proof.md（已保存）"} <= text


def clear_tab(tree, peer=False):
    name = "history.md" if peer else "proof.md"
    text = labels(tree)
    return (tree.get("window_title") == name + " — texzi" and name + "（已保存）" in text
            and name + "（未保存）" not in text and "关闭设置标签" not in text
            and not any(e.get("is_password") or e["role"] in ("Menu", "Dialog") for e in tree["elements"])
            and not any("未保存）" in s for s in text))


def in_frame(tree, label, selected=False):
    rows = [e for e in tree["elements"] if e.get("role") == "Button" and e.get("label") == label]
    if len(rows) != 1:
        return False
    e, = rows
    f, w = e.get("frame") or {}, tree["window_bounds"]
    return (e.get("enabled") is True and not e.get("offscreen") and not e.get("is_password")
            and (not selected or e.get("selected") is True) and f.get("w", 0)>0 and f.get("h", 0)>0
            and w["x"] <= f["x"] and f["x"]+f["w"] <= w["x"]+w["width"]
            and w["y"] <= f["y"] and f["y"]+f["h"] <= w["y"]+w["height"])


def view_flags(t):
    w=labels(t)
    return dict(clean=clear_tab(t), headers=has_fixture(w),
                outline=in_frame(t, "H2 " + MARK, True), body=in_frame(t, "折叠正文 · " + MARK),
                caret="转到行与列，当前第 151 行第 4 列，快捷键 Ctrl+G" in w,
                noFallback=NOTICE not in w)


def history():
    return doc.parent/"history.md"


def check_files(data):
    settings_ok(True, data)
    for p, expect in ((doc,data),(history(),PEER)):
        require(plain(p).stat().st_nlink==1 and p.read_bytes()==expect.encode(), "draft-disk")
        require(file_id(p)==file_ids[p], "fixture-generation")


def file_id(p):
    st=plain(p).stat()
    require(st.st_ino and st.st_nlink==1, "file-id")
    return st.st_dev,st.st_ino


def checkpoint(pair=None):
    # Only exact, single-tab history documents from this initially absent root.
    folder=plain(prefs.parent/"recovery")
    result={}
    for p in folder.glob("*.json"):
        require(re.fullmatch(r"[0-9-]{1,68}\.json",p.name) and plain(p).stat().st_nlink==1
                and p.stat().st_size<65536, "unexpected-checkpoint")
        data=json.loads(p.read_bytes())
        require(data["version"]==1 and len(data["tabs"])==1, "window-record")
        tab,=data["tabs"]
        require(data["active"]==tab["id"] and tab.get("draft") is None and tab.get("blank") is None, "not-clean")
        allowed=[q for q in [doc,history()] if tab.get("path")==list(map(ord,"\\\\?\\"+str(q)))]
        require(len(allowed)==1 and allowed[0] not in result, "record-source")
        split=data.get("split")
        if split is not None:
            require(pair is not None and not pair and allowed[0]==doc and split["id"]==tab["id"]
                    and split["down"] is False and split["active"] is True, "unexpected-split")
            pair.append(split["view"])
        result[allowed[0]]=(p.name,tab["view"])
    return result


def exact_view(view):
    place=(view.get("reading_place") or {}).get("place",{})
    return (view.get("rich") is True and view.get("selection")==[[[MID,MID]],0]
            and (view.get("scroll") or [0,0])[1]>0
            and (view.get("reading_anchor") or {}).get("Rich",{}).get("position",0)>0
            and (place.get("line"),place.get("within"),place.get("byte"),place.get("bytes"))==
                (150,3,MID,len(FIXTURE.encode())))


def sample(target, tag, data, deleted=False):
    end=time.monotonic()+12
    observed=0
    while time.monotonic()<end:
        t=state(target)
        w=labels(t)
        if deleted:
            flags=dict(clean=clear_tab(t), originalGone=not any(MARK in s for s in w),
                       surrounding={"H1 "+FIRST,"H2 "+TAIL}<=w, notice=in_frame(t,NOTICE))
            report["notice_seen"]=report.get("notice_seen",False) or flags["notice"]
        else:
            flags=view_flags(t)
        report.setdefault(tag+"_first",flags)
        report[tag+"_last"]=flags
        if (deleted and flags["clean"] and flags["originalGone"] and flags["surrounding"]) or (
                not deleted and all(flags.values())):
            check_files(data)
            now=checkpoint()
            require(set(now)=={doc,history()} and all(now[p][0]==history_ids[p] for p in now), "history-identity")
            v=now[doc][1]
            if deleted:
                j=(v.get("reading_place") or {}).get("place",{})
                flags["near"]=v.get("rich") is True and j.get("bytes")==len(data.encode()) and (
                        148<=j.get("line",-1)<=152) and (v.get("scroll") or [0,0])[1]>0
                match=flags["near"] and report["notice_seen"]
            else:
                flags["checkpoint"]=exact_view(v)
                match=flags["checkpoint"]
            observed=observed+1 if match else 0
            if observed>=2:
                require(process_ids()==[target[0]] and window(*target[:2])==target[2], "extra-instance")
                report["checks"].append(tag+"-same-doc-and-history")
                stage(tag+"-stable")
                return v
        else:
            observed=0
        time.sleep(.25)
    raise Stop(tag+"-unconfirmed")


SPLIT_RIGHT = "向右拆分编辑组"


def pair_tabs(tree, settings=False):
    names = [f"编辑组 {i}：{doc}（已保存）" for i in (1, 2)]
    tabs = [e for e in tree["elements"] if e["role"] == "Button"
            and (e.get("label") or "").endswith(("（已保存）", "（未保存）", "（未落盘）"))]
    return ([e["label"] for e in tabs] == names and all(in_frame(tree, n) for n in names)
            and not tabs[0].get("selected") and bool(tabs[1].get("selected")) == (not settings)
            and not any("未保存）" in s for s in labels(tree))
            and not any(e.get("is_password") or e["role"] in ("Menu", "Dialog") for e in tree["elements"]))


def pair_ui(t):
    editors = [e for e in t["elements"] if e["role"] == "Edit"]
    flags = dict(groups=pair_tabs(t), clean=t.get("window_title") == "proof.md — texzi",
                 noSettings="关闭设置标签" not in labels(t), noFallback=NOTICE not in labels(t),
                 caret=in_frame(t, "转到行与列，当前第 151 行第 4 列，快捷键 Ctrl+G"),
                 two=len(editors) == 2, bodies=False, horizontal=False)
    if flags["two"]:
        def full(e):
            text = {e[k] for k in ("label", "value") if e.get(k)}
            return (text == {FIXTURE} and e.get("enabled") is True and not e.get("offscreen")
                    and not e.get("is_password"))
        flags["bodies"] = all(full(e) for e in editors)
        w = t["window_bounds"]
        a, b = sorted((e.get("frame") or {} for e in editors), key=lambda f: f.get("x", 0))
        flags["horizontal"] = (all(f.get("w", 0) > 0 and f.get("h", 0) > 0
                               and w["y"] <= f["y"] and f["y"]+f["h"] <= w["y"]+w["height"]
                               for f in (a, b)) and w["x"] <= a["x"] and a["x"]+a["w"] <= b["x"]
                               and b["x"]+b["w"] <= w["x"]+w["width"])
    return flags


def source_position(v):
    # The viewport starts above the caret. Check each pane against its own saved row.
    anchor = (v.get("reading_anchor") or {}).get("Source", {})
    saved = v.get("reading_place") or {}
    p = saved.get("place") or {}
    n, col = anchor.get("line"), anchor.get("column")
    lines = FIXTURE.encode().split(b"\n")
    return (v.get("rich") is False and v.get("selection") == [[[MID, MID]], 0]
            and saved.get("identity") is not None and type(n) is int and 0 <= n <= 150
            and type(col) is int and 0 <= col <= len(lines[n]) and (n != 150 or col <= 3)
            and (p.get("line"), p.get("within"), p.get("bytes")) == (n, col, len(FIXTURE.encode()))
            and p.get("byte") == sum(len(x)+1 for x in lines[:n])+col
            and p.get("line_hash") == list(hashlib.sha256(lines[n]).digest())
            and v.get("scroll") is not None and v["scroll"][1] >= 0)


def pair_disk():
    check_files(FIXTURE)
    pair = []
    records = checkpoint(pair)
    require(set(records) == set(history_ids) and all(records[p][0] == history_ids[p] for p in records),
            "split-history")
    require(records[history()][1] == closed_peer, "changed-peer")
    if not pair:  # The last unsplit checkpoint can still be on disk during first layout.
        return None
    return records[doc][1], pair[0], records[history()][1]


def pane_reading(v):
    anchor = (v.get("reading_anchor") or {}).get("Source", {})
    row, offset = anchor.get("line"), anchor.get("offset")
    scroll = v.get("scroll")
    def finite(x):
        return type(x) in (float, int) and math.isfinite(x)
    y = scroll[1] if isinstance(scroll, list) and len(scroll) == 2 else None
    measured = finite(y) and 0 <= y
    valid_row = type(row) is int and 0 <= row <= 150
    valid = (measured and valid_row and finite(scroll[0]) and finite(offset)
             and (y > 0 or row == 0) and source_position(v))
    identity = (v.get("reading_place") or {}).get("identity")
    return dict(valid=valid, y=y if measured else None, positive=measured and y > 0,
                row=row if type(row) is int and 0 <= row <= FIXTURE.count("\n") else None,
                 at_least_75=valid_row and row >= 75,
                original_file=identity is not None and identity == source_identity)


def pair_reading(observed, expected):
    if observed is None:
        return dict(record=False, same_file=False, middle=False, same=False, valid=False)
    left, right, peer = observed
    a, b = pane_reading(left), pane_reading(right)
    ident = (left.get("reading_place") or {}).get("identity")
    same_file = ident is not None and ident == (right.get("reading_place") or {}).get("identity")
    flags = dict(record=True, left=a, right=b, same_file=same_file)
    if expected is not None:
        flags.update(left_equal=left == expected[0], right_equal=right == expected[1],
                     peer_equal=peer == expected[2])
    flags["same"] = expected is None or observed == expected
    flags["valid"] = (a["valid"] and b["valid"] and same_file
                      and a["original_file"] and b["original_file"] and flags["same"])
    # A preserved split does not by itself prove that the right viewport was in the middle.
    flags["middle"] = flags["valid"] and b["positive"] and b["at_least_75"] and same_file
    return flags


def confirm_pair(tag, reason):
    observed = pair_disk()
    flags = pair_reading(observed, frozen_pair)
    report[tag] = flags
    require(flags["valid"] and observed == frozen_pair, reason)


def pair_sample(target, tag, expected_pair=None):
    end = time.monotonic()+12
    previous = None
    consecutive = 0
    while time.monotonic() < end:
        tree = state(target)
        ui = pair_ui(tree)
        observed = pair_disk()
        reading = pair_reading(observed, expected_pair)
        ready = all(ui.values()) and reading["valid"]
        consecutive = (consecutive + 1 if previous == observed else 1) if ready else 0
        previous = observed if ready else None
        flags = dict(ui, **reading, consecutive=consecutive,
                     as_is_stable=consecutive >= 2, middle_stable=consecutive >= 2 and reading["middle"])
        report.setdefault(tag+"_first", flags)
        report[tag+"_last"] = flags
        if observed:
            report.setdefault(tag+"_first_record", flags)
            require(reading["same_file"] and reading["left"]["original_file"]
                    and reading["right"]["original_file"], "split-identity")
        if flags["as_is_stable"]:
            require(process_ids() == [target[0]] and window(*target[:2]) == target[2], "split-instance")
            group = "right-middle" if flags["middle_stable"] else "as-is-only"
            if expected_pair is None:
                report["split_group"] = group
            else:
                require(report["split_group"] == group, "split-group-changed")
            stage(tag+"-stable")
            return tree, observed
        time.sleep(.25)
    raise Stop(tag+"-unconfirmed")


def peer_ready(tree, phase):
    rows = tree["elements"]
    words = labels(tree)
    name = "history.md（已保存）"
    panes = [e for e in rows if e["role"] == "Pane" and e.get("label") == "rich-editor-document-scroll"]
    pane = panes[0] if len(panes) == 1 else {}
    index = pane.get("element_index")
    unique = type(index) is int and sum(e.get("element_index") == index for e in rows) == 1
    bodies = [e for e in rows if unique and e["role"] == "Button" and e.get("parent_index") == index]
    body = bodies[0] if len(bodies) == 1 else {}
    label = body.get("label")
    exact = label == PEER
    numbered = label == PEER + " 源码第 1 行"
    tabs = [e.get("label") for e in rows if e["role"] == "Button"
            and (e.get("label") or "").endswith(("（已保存）", "（未保存）"))]
    flags = dict(clean=clear_tab(tree, True), title=tree.get("window_title") == "history.md — texzi",
                 tab=name in words, only_tab=tabs == [name], tab_visible=in_frame(tree, name, True),
                 no_main="proof.md（已保存）" not in words,
                 pane=unique and pane.get("enabled") is True and not pane.get("offscreen"),
                 child=len(bodies) == 1, body_visible=(exact or numbered) and in_frame(tree, label))
    sample = dict(flags, standalone=exact, source_line_one=numbered)
    report.setdefault("peer_first", sample)
    report[phase] = sample
    return all(flags.values())


def wait_peer(peer):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        tree = state(peer)
        if peer_ready(tree, "peer_last"):
            return tree
        time.sleep(.15)
    raise Stop("peer-unconfirmed")


def close_own(target, tag):
    tree=state(target)
    if tag=="close-upgraded":
        require(all(pair_ui(tree).values()), "split-before-close")
        confirm_pair("before_close", "split-before-close")
    elif tag=="close-peer":
        require(clear_tab(tree,True), "not-own-clean")
        require(peer_ready(tree, "peer_close"), "peer-identity")
        check_files(FIXTURE)
    else:
        raise Stop("unexpected-close")
    invoke(target,tree,tag,caption(tree))
    require(kernel.WaitForSingleObject(P(target[1]),20000)==0,"close-timeout")
    code=c.c_ulong()
    require(kernel.GetExitCodeProcess(P(target[1]),c.byref(code)) and code.value==0,"close-code")


def create_history(target):
    global history_ids, closed_peer, source_identity
    stage("other-clean-window")
    check_files(FIXTURE)
    require(process_ids()==[target[0]] and clear_tab(state(target)) and sha(plain(gui).read_bytes())==PINS[A]["pe"]["gui"])
    peer=first_window(*launch("peer",gui,[str(history())]))
    require(peer[0]!=target[0] and peer[2]!=target[2] and
            sorted(process_ids())==sorted([target[0],peer[0]]),"peer-generation")
    other=wait_peer(peer)
    require(clear_tab(other,True) and clear_tab(state(target)), "two-clean-windows")
    check_files(FIXTURE)
    close_own(peer,"close-peer")
    require(not live(peer[1]) and process_ids()==[target[0]],"peer-still-live")
    check_files(FIXTURE)
    now=checkpoint()
    require(set(now)=={doc,history()}, "two-histories")
    history_ids={p:v[0] for p,v in now.items()}
    closed_peer = now[history()][1]
    report["checks"].append("real-clean-history-exited")
    stage("before-outline")
    t=state(target)
    require(clear_tab(t) and has_fixture(labels(t)) and in_frame(t,"H2 "+MARK)
            and in_frame(t,"H1 "+FIRST,True) and not in_frame(t,"折叠正文 · "+MARK),"outline-origin")
    invoke(target,t,"jump","H2 "+MARK)
    view = sample(target,"source-place",FIXTURE)
    source_identity = view["reading_place"].get("identity")
    wide = (source_identity or {}).get("Wide", {})
    file_key = wide.get("file")
    require(type(wide.get("volume")) is int and isinstance(file_key, list) and len(file_key) == 16
            and all(type(n) is int and 0 <= n <= 255 for n in file_key), "missing-source-identity")
    return state(target)


def delete_case(target):
    sample(target,"replacement-place",FIXTURE)
    inventory(B)
    check_files(FIXTURE)
    close_own(target,"close-upgraded")
    require(not process_ids() and not live(target[1]),"not-closed")
    check_files(FIXTURE)
    saved=checkpoint()
    require(set(saved)==set(history_ids) and all(saved[p][0]==history_ids[p] for p in saved)
            and exact_view(saved[doc][1]),"final-checkpoint")
    stage("closed-exact-target")
    require(not process_ids() and sha(plain(gui).read_bytes())==PINS[B]["pe"]["gui"])
    with plain(doc).open("r+b") as f:
        st=os.fstat(f.fileno())
        require((st.st_dev, st.st_ino)==file_ids[doc] and st.st_nlink==1
                and f.read()==FIXTURE.encode(), "before-removal")
        f.seek(0)
        require(f.write(REMOVED.encode())==len(REMOVED.encode()))
        f.truncate()
        f.flush()
        os.fsync(f.fileno())
    check_files(REMOVED)
    require(not process_ids())
    stage("removed-one-heading-while-closed")
    after=first_window(*launch("after-delete",gui,[]))
    require(after[0]!=target[0] and process_ids()==[after[0]],"deletion-generation")
    sample(after,"deleted-place",REMOVED,True)
    check_files(REMOVED)
    confirm_no_repeat(after)


def hot_view(tree):
    # Compare the actual document offset in the two UIA surfaces on this VM.
    panes=[e for e in tree["elements"] if e["role"]=="Pane"
           and e.get("label")=="rich-editor-document-scroll" and not e.get("offscreen")]
    if len(panes)!=1:
        return None
    pane,=panes
    body=[e for e in tree["elements"] if e.get("parent_index")==pane["element_index"]
          and e["role"]=="Button" and "Anchor " in (e.get("label") or "")]
    if len(body)!=1:
        return None
    p,b=pane.get("frame") or {},body[0].get("frame") or {}
    if not all(type(f.get(k)) in (float,int) for f in (p,b) for k in ("x","y","w","h")):
        return None
    offset=p["y"]-b["y"]
    if not (p["w"]==b["w"]>0 and p["x"]==b["x"] and b["h"]>p["h"]>0
            and 0<offset<=b["h"]-p["h"]):
        return None
    return p["w"],p["h"],b["h"],offset


def saved_position(view):
    # Synthetic UTF-8 ASCII lines only. Derive the new position after deletion.
    anchor=(view.get("reading_anchor") or {}).get("Rich") or {}
    saved=view.get("reading_place") or {}
    place=saved.get("place") or {}
    n=place.get("line")
    offset=place.get("within")
    lines=REMOVED.encode().split(b"\n")
    if not (type(n) is int and 148<=n<=152 and type(offset) is int
            and 0<=offset<=len(lines[n])):
        return False
    def digest_line(i):
        return list(hashlib.sha256(lines[i]).digest())
    return (view.get("rich") is True and saved.get("identity") is not None
            and place.get("bytes")==len(REMOVED.encode())
            and place.get("byte")==sum(len(x)+1 for x in lines[:n])+offset
            and place.get("line_hash")==digest_line(n)
            and place.get("previous")==digest_line(n-1) and place.get("next")==digest_line(n+1)
            and place.get("headings")==[FIRST] and anchor.get("position",0)>0
            and (view.get("scroll") or [0,0])[1]>0)


def repeat_snapshot():
    check_files(REMOVED)
    records=checkpoint()
    require(set(records)==set(history_ids) and all(records[p][0]==history_ids[p] for p in records),
            "history-replaced")
    return records[doc][1],records[history()][1]


def observed_after(target, mode, since):
    t=state(target)
    labels_now=labels(t)
    flags=dict(clean=clear_tab(t), removed=not any(MARK in s for s in labels_now),
               headings={"H1 "+FIRST,"H2 "+TAIL}<=labels_now,
               notice=NOTICE in labels_now or "原段落无法精确定位，已保留近似阅读位置。" in labels_now,
               paused="已暂停倒计时" in labels_now,
               scrolled=hot_view(t) is not None)
    item=report[mode]
    item.setdefault("first",flags)
    item["last"]=flags
    item["samples"]+=1
    item["observed_ms"]=round((time.monotonic()-since)*1000)
    if flags["paused"]:
        item["pause_observed"]=True
    if flags["notice"]:
        item["visible_seen"]=True
        item["last_visible_ms"]=item["observed_ms"]
    elif flags["clean"] and flags["headings"]:
        item.setdefault("first_absent_ms",item["observed_ms"])
    require(process_ids()==[target[0]],"extra-instance")
    view,peer=repeat_snapshot()
    item["record_valid"]=saved_position(view)
    return t,flags,view,peer


def confirm_no_repeat(target):
    require(report["notice_seen"] and "deleted-place-same-doc-and-history" in report["checks"],
            "missing-deletion-proof")
    report["dismissal"]=dict(samples=0, hover="unknown", visible_seen=True)
    stage("observe-dismissal")
    start=time.monotonic()
    prior=None
    while time.monotonic()-start<14:
        t,flags,view,peer=observed_after(target,"dismissal",start)
        require(flags["clean"] and flags["removed"] and flags["headings"],"changed-after-delete")
        ready=not flags["notice"] and flags["scrolled"] and saved_position(view)
        sample_now=(hot_view(t),view,peer)
        if ready and sample_now==prior:
            break
        prior=sample_now if ready else None
        time.sleep(.25)
    else:
        raise Stop("dismissal-unconfirmed")
    stage("notice-cleared")
    require(sha(plain(gui).read_bytes())==PINS[B]["pe"]["gui"] and process_ids()==[target[0]])
    t=state(target)
    require(clear_tab(t) and NOTICE not in labels(t) and not any(MARK in s for s in labels(t))
            and {"H1 "+FIRST,"H2 "+TAIL}<=labels(t) and hot_view(t)==prior[0]
            and "原段落无法精确定位，已保留近似阅读位置。" not in labels(t),"unstable-close")
    invoke(target,t,"close-after-delete",caption(t))
    require(kernel.WaitForSingleObject(P(target[1]),20000)==0,"close-timeout")
    code=c.c_ulong()
    require(kernel.GetExitCodeProcess(P(target[1]),c.byref(code)) and code.value==0
            and not live(target[1]) and not process_ids(),"unclean-close")
    frozen,other=repeat_snapshot()
    require(saved_position(frozen) and peer==other and frozen==view,"close-record-changed")
    stage("post-delete-checkpoint-confirmed")
    require(not process_ids() and sha(plain(gui).read_bytes())==PINS[B]["pe"]["gui"])
    again=first_window(*launch("reopen-unchanged",gui,[]))
    require(again[0]!=target[0] and process_ids()==[again[0]], "reopen-generation")
    report["unchanged"]=item=dict(samples=0,visible_seen=False)
    stage("observe-unchanged")
    start=time.monotonic()
    matches=0
    while time.monotonic()-start<12:
        t,flags,v,peer=observed_after(again,"unchanged",start)
        equal=dict(identity=(v.get("reading_place") or {}).get("identity")==
                   frozen["reading_place"]["identity"], place=v.get("reading_place")==frozen["reading_place"],
                   anchor=v.get("reading_anchor")==frozen["reading_anchor"],
                   selection=v.get("selection")==frozen.get("selection"), scroll=v.get("scroll")==frozen["scroll"],
                   layout=hot_view(t)==prior[0], peer=peer==other, full=v==frozen)
        item["same"]=equal
        if flags["notice"]:
            item.setdefault("at_notice",equal)
        if flags["clean"] and flags["removed"] and flags["headings"] and all(equal.values()):
            matches+=1
        else:
            matches=0
        if matches>=2 and time.monotonic()-start>=7:
            break
        time.sleep(.25)
    else:
        raise Stop("unchanged-position-unconfirmed")
    require(not item["visible_seen"],"notice-observed-on-unchanged-document")
    require(window(*again[:2])==again[2] and process_ids()==[again[0]],"reopen-ownership")
    report["checks"].append("unchanged-same-anchor-no-notice")
    stage("unchanged-stable")


PREFS = {"blitz.globalShortcut": "", "updates.checkOnStartup": True,
         "appearance.theme": "light", "appearance.uiLanguage": "zh-CN",
         "session.restoreOnStartup": True, "editor.minimap": "right", "markdown.outlineRange": [1,6], "files.autoSave": "off", "workbench.layout": "modern"}
report = {"passed": False, "stages_ms": {}, "actions": {}, "checks": []}
P = c.c_void_p


class Stop(Exception):
    pass


def require(ok, reason="condition"):
    if not ok:
        raise Stop(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def guard(env, checkout):
    require(env.get("GITHUB_REPOSITORY_ID") == "1459030387" and env.get("GITHUB_REF_TYPE") == "branch", "repo")
    require(set(PINS) == {A, B} and PINS[A]["release"] == 499234250
            and PINS[A]["commit"] == "4fcc0acc988d6c9334107ee0d6e5e9bc6873d9f4", "base-release")
    require(isinstance(PINS[B], dict) and PINS[B]["tag"] == "v" + B
            and PINS[B]["release"] > PINS[A]["release"] and PINS[B]["run"] > PINS[A]["run"]
            and PINS[B]["pe"]["gui"] != PINS[A]["pe"]["gui"], "target-not-frozen")
    require(env.get("GITHUB_ACTIONS") == "true" and env["QA_ENVIRONMENT"] == "github-hosted")
    require(env.get("RUNNER_OS") == "Windows", "runner-os")
    require(env.get("RUNNER_ARCH") == "X64", "runner-arch")
    require(env.get("ImageOS") in ("win25", "win25-vs2026"), "runner-image")
    require(env.get("GITHUB_RUN_ATTEMPT") == "1", "runner-attempt")
    version = sys.getwindowsversion()
    require((version.major, version.minor, version.build) == (10, 0, 26100), "runner-build")
    require(version.product_type == 3, "runner-server")
    require(env["GITHUB_EVENT_NAME"] == "workflow_dispatch" and env["GITHUB_REPOSITORY"] == REPO)
    require(env["GITHUB_REF"] == REF and env["GITHUB_WORKFLOW_REF"] == REPO + "/.github/workflows/tx00.yml@" + REF)
    require(re.fullmatch("[0-9a-f]{40}", checkout) and re.fullmatch("[0-9]+", env["GITHUB_RUN_ID"]))
    require(env["GITHUB_SHA"] == env["QA_APPROVED"] == env["GITHUB_WORKFLOW_SHA"] == checkout)
    require(not any(env.get(k) for k in ("GH_TOKEN", "GITHUB_TOKEN", "ACTIONS_ID_TOKEN_REQUEST_TOKEN")))


def stage(name):
    report["stage"] = name
    report["stages_ms"].setdefault(name, (time.monotonic_ns() - start) // 1_000_000)
    receipt.write_text(json.dumps(report, indent=2), encoding="ascii")


def valid_url(url):
    p = urllib.parse.urlparse(url)
    return p.scheme == "https" and not p.username and not p.password and p.port in (443, None) and p.hostname in {
        "api.github.com", "github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"}


class Redirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        require(valid_url(newurl), "redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def read(url, ceiling, timeout=60):
    require(valid_url(url))
    req = urllib.request.Request(url, headers={"User-Agent": "texzi-qa-adjacent-20"})
    with urllib.request.build_opener(Redirect).open(req, timeout=timeout) as reply:
        require(reply.status == 200 and valid_url(reply.geturl()))
        content = reply.read(ceiling + 1)
        require(len(content) <= ceiling and int(reply.headers.get("Content-Length", len(content))) == len(content))
        return content


def api(path):
    return json.loads(read(API + path, 1 << 20))


def first_dispatch(data, sha_id, run_id):
    # Validate the full identity again for each observation, even when queued.
    require(type(data) is dict, "dispatch-response")
    rows = data.get("workflow_runs")
    require(type(data.get("total_count")) is int and data["total_count"] == 1
            and type(rows) is list and len(rows) == 1, "not-single-dispatch")
    row, = rows
    require(type(row) is dict, "dispatch-row")
    require(row.get("path") == ".github/workflows/tx00.yml", "dispatch-path")
    require(row.get("workflow_id") == 419658612, "dispatch-workflow")
    require(row.get("id") == run_id, "dispatch-run")
    require(type(row.get("run_attempt")) is int and row["run_attempt"] == 1, "dispatch-attempt")
    require(row.get("head_sha") == sha_id, "dispatch-head")
    require(row.get("event") == "workflow_dispatch", "dispatch-event")
    require(row.get("head_branch") == "codex/v075-upgrade-qa", "dispatch-branch")
    for key, reason in (("repository", "dispatch-repo"), ("head_repository", "dispatch-source")):
        repo = row.get(key)
        require(type(repo) is dict and repo.get("full_name") == REPO and repo.get("id") == 1459030387, reason)
    status = row.get("status")
    require(status in ("queued", "pending", "in_progress"), "dispatch-status")
    return status


def await_dispatch(query):
    # No app, artifact download or user action before an in-progress response.
    deadline = time.monotonic() + 20
    samples = report["dispatch_states"] = []
    for i in range(6):
        if i:
            time.sleep(1)
        remaining = deadline - time.monotonic()
        require(remaining > 0, "dispatch-timeout")
        try:
            data = json.loads(read(API + "actions/workflows/tx00.yml/runs?" + query,
                                   1 << 20, timeout=min(remaining, 8)))
        except (OSError, ValueError, Stop):
            raise Stop("dispatch-read") from None
        status = first_dispatch(data, report["head"], report["run"])
        samples.append(status)
        require(time.monotonic() < deadline, "dispatch-timeout")
        if status == "in_progress":
            return
    raise Stop("dispatch-not-started")


def release(v, data):
    pin = PINS[v]
    require(data["id"] == pin["release"] and data["tag_name"] == "v" + v and data["published_at"])
    require(data["target_commitish"] == pin["commit"] and data["html_url"] == WEB + "tag/v" + v)
    require(data["prerelease"] is False and data["draft"] is False and len(data["assets"]) == 6)
    urls = {}
    for row in data["assets"]:
        name = row["name"]
        ident, size, digest = pin["assets"][name]
        url = WEB + "download/v" + v + "/" + name
        require(row["browser_download_url"] == url and row["state"] == "uploaded")
        require((row["id"], row["size"], row["digest"]) == (ident, size, "sha256:" + digest))
        urls[name] = url
    require(len(urls) == len(pin["assets"]) == 6)
    return urls


def provenance(v, ref, tag, commit):
    pin = PINS[v]
    require(ref["ref"] == "refs/tags/v" + v and ref["object"]["type"] == "tag")
    require(ref["object"]["sha"] == tag["sha"] == pin["tagObject"] and tag["tag"] == "v" + v)
    require(tag["object"]["type"] == "commit" and tag["object"]["sha"] == commit["sha"] == pin["commit"])
    require(commit["tree"]["sha"] == pin["tree"])


def payload(v, files):
    pin = PINS[v]
    require(files.keys() == pin["assets"].keys())
    for name, data in files.items():
        require([len(data), sha(data)] == pin["assets"][name][1:], "asset-digest")
    sums = "SHA256SUMS.txt"
    require(sorted(files[sums].decode("utf-8-sig").splitlines()) ==
            sorted(sha(b).upper() + "  " + n for n, b in files.items() if n != sums))
    name = "texzi-v" + v + "-win-x64.nsh.zip"
    target = {"size": len(files[name]), "sha256": sha(files[name]), "url": WEB + "download/v" + v + "/" + name}
    require(json.loads(files["latest.json"]) == {"id": "dev.texzi.windows", "version": v,
                                                  "platforms": {"windows-x86_64": target}})
    require(len(base64.b64decode(files["latest.json.sig"], validate=True)) == 64)
    require(sha(base64.b64decode(PUBLIC, validate=True)) ==
            "0b98888a4f7928b995eaa22fcb0fd3cd1687e4f7eb69c326f5f02b09db2a40c5")
    portable = "texzi-" + pin["commit"][:7] + "-win-x64.zip"
    with zipfile.ZipFile(io.BytesIO(files[name])) as z, zipfile.ZipFile(io.BytesIO(files[portable])) as p:
        require(len(p.namelist()) == len({n.lower() for n in p.namelist()}))
        hashes = {it.filename: sha(p.read(it)) for it in p.infolist() if not it.is_dir()}
        require(hashes[APP] == pin["pe"]["gui"] and hashes["texzi.exe"] == pin["pe"]["cli"])
        require(PUBLIC.encode() in p.read(APP))
        build = dict(row.split("=", 1) for row in p.read("build-identity.txt").decode("utf-8-sig").splitlines())
        require((build["version"], build["commit"], build["run"], build["attempt"], build["target"]) ==
                (v, pin["commit"], str(pin["run"]), "1", "x86_64-pc-windows-msvc"))
        index = "dev.texzi.windows\nx86_64-pc-windows-msvc\n" + v + "\n"
        for n in sorted(hashes):
            require(":" not in n and "\\" not in n and not {"", ".", ".."}.intersection(n.split("/")))
            require(sha(z.read("App/" + n)) == hashes[n])
            index += hashes[n] + "  " + n + "\n"
        require(z.read("App/" + INVENTORY) == index.encode())
        hashes[INVENTORY] = sha(index.encode())
        require(len(z.namelist()) == len(hashes) and set(z.namelist()) == {"App/" + n for n in hashes})
    return hashes


def verify_signature(files):
    # Only the pinned public key, Node's standard Ed25519 verification and public bytes.
    code = """
const c = require('node:crypto');
const [pub, bytes, sig] = process.argv.slice(1).map(x => Buffer.from(x, 'base64'));
const key = c.createPublicKey({key:Buffer.concat([Buffer.from('302a300506032b6570032100','hex'),pub]),
                              type:'spki',format:'der'});
const msg = Buffer.concat([Buffer.from('nsh-updater-manifest'),Buffer.from([0]),bytes]);
if(key.asymmetricKeyType !== 'ed25519' || !c.verify(null,msg,key,sig)) process.exit(1);
"""
    sp.run([node, "-e", code, PUBLIC, base64.b64encode(files["latest.json"]).decode(),
            files["latest.json.sig"].decode("ascii")], check=True, timeout=12,
           stdout=sp.DEVNULL, stderr=sp.DEVNULL, env=env, cwd=root)


def prepare():
    stage("single-dispatch")
    query = urllib.parse.urlencode(dict(event="workflow_dispatch", head_sha=report["head"],
                                        branch="codex/v075-upgrade-qa", per_page=2))
    await_dispatch(query)
    stage("stable-channel")
    release(B, api("releases/latest"))
    expected = {}
    for v, pin in PINS.items():
        stage("public-" + v)
        provenance(v, api("git/ref/tags/v" + v), api("git/tags/" + pin["tagObject"]),
                   api("git/commits/" + pin["commit"]))
        urls = release(v, api("releases/tags/v" + v))
        files = {n: read(url, pin["assets"][n][1]) for n, url in urls.items()}
        expected[v] = payload(v, files)
        verify_signature(files)
        if v == A:
            with (root / SETUP).open("xb") as f:
                f.write(files[SETUP])
        del files
        report["checks"].append("signed-" + v)
    stage("cua-archive")
    data = read(CUA, 200 * 1024**2)
    require(sha(data) == ZIP)
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        names = set()
        for part in z.infolist():
            n = part.filename.replace("\\", "/").rstrip("/")
            require(not {"", ".", ".."}.intersection(n.split("/")) and ":" not in n)
            require(n.lower() not in names and (part.external_attr >> 16) & 0o170000 != 0o120000)
            names.add(n.lower())
        z.extractall(root / "driver")
    return expected

def plain(path):
    require(path.is_absolute() and path.resolve(strict=True) == path)
    for part in [path, *path.parents]:
        require(not (part.lstat().st_file_attributes & 0x400), "reparse")
    return path


def reg(key, name=None):
    import winreg
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key, 0, winreg.KEY_READ | winreg.KEY_WOW64_64KEY) as h:
            if name is None:
                return True
            value, kind = winreg.QueryValueEx(h, name)
            require(kind == winreg.REG_SZ)
            return value
    except FileNotFoundError:
        return None


def inventory(v):
    stage("app-inventory-" + v)
    require(Path(reg(OWNER, "AppRoot")) == app and reg(OWNER, "OwnDefault") == "1")
    require(reg(OWNER, "DefaultBlitzShortcut") == "Ctrl+Win+B" and reg(OWNER, "OwnVerbs") == "1")
    require(all(reg(x + r"\command", "") == '"' + str(gui) + '" "--workspace" "%V\\."' for x in VERBS))
    uninstall = reg(UNINSTALL, "UninstallString")
    require(uninstall and uninstall == '"' + str(app.parent / "unins000.exe") + '"')
    plain(app.parent / "unins000.exe")
    require(plain(app).is_dir())
    actual = {}
    for item in app.rglob("*"):
        plain(item)
        if item.is_file():
            require(item.stat().st_nlink == 1)
            actual[item.relative_to(app).as_posix()] = sha(item.read_bytes())
    require(actual == expected[v], "installed-bytes")
    report["checks"].append("exact-app-and-registration-" + v)


def session(pid):
    value = c.c_ulong()
    require(kernel.ProcessIdToSessionId(pid, c.byref(value)) and value.value > 0)
    return value.value


def identity(handle):
    token = P()
    adv = c.windll.advapi32
    require(adv.OpenProcessToken(P(handle), 8, c.byref(token)))
    try:
        def sid(kind):
            data = c.create_string_buffer(256)
            length = c.c_ulong()
            require(adv.GetTokenInformation(token, kind, data, len(data), c.byref(length)))
            ptr = P.from_buffer(data)
            require(ptr.value and adv.IsValidSid(ptr))
            return c.string_at(ptr, adv.GetLengthSid(ptr))
        label = sid(25)
        require(len(label) == 12 and label[:8] == bytes([1, 1, 0, 0, 0, 0, 0, 16]))
        return int.from_bytes(label[8:], "little"), sid(1)
    finally:
        kernel.CloseHandle(token)


def desktop(thread):
    def name(handle):
        value, size = c.create_unicode_buffer(256), c.c_ulong()
        require(handle and user.GetUserObjectInformationW(P(handle), 2, value, c.sizeof(value), c.byref(size)))
        return value.value.casefold()
    h = user.OpenInputDesktop(0, False, 1)
    require(h)
    try:
        require(name(user.GetProcessWindowStation()) == "winsta0")
        require(name(h) == name(user.GetThreadDesktop(kernel.GetCurrentThreadId()))
                == name(user.GetThreadDesktop(thread)) == "default")
    finally:
        user.CloseDesktop(P(h))


def process_ids():
    # Filter by exact executable basename only. Never collect titles or command lines.
    query = "[Diagnostics.Process]::GetProcessesByName('texzi-app') | ForEach-Object { $_.Id }"
    text = sp.check_output([pwsh, "-NoProfile", "-NonInteractive", "-Command", query],
                           cwd=root, timeout=10, stderr=sp.DEVNULL, env=env)
    return [int(n) for n in text.split()]


def stamp():
    value = c.c_ulonglong()
    kernel.GetSystemTimePreciseAsFileTime(c.byref(value))
    return value.value


def process(pid, since, path):
    require(type(pid) is int and pid > 0 and session(pid) == session(driver.pid) == session(os.getpid()))
    h = kernel.OpenProcess(0x101000, False, pid)
    require(h, "no-process")
    handles.append(h)
    times = [c.c_ulonglong() for _ in range(4)]
    require(kernel.GetProcessTimes(P(h), *(c.byref(t) for t in times)))
    require(since <= times[0].value <= stamp(), "generation")
    name = c.create_unicode_buffer(32768)
    length = c.c_ulong(len(name))
    require(kernel.QueryFullProcessImageNameW(P(h), 0, name, c.byref(length)))
    require(Path(name.value) == path and plain(path).samefile(name.value), "image")
    require(identity(h) == (8192, account), "not-medium")
    return h


def live(h):
    value = kernel.WaitForSingleObject(P(h), 0)
    require(value in (0, 258))
    return value == 258


def rpc(method, params, notify=False):
    packet = dict(jsonrpc="2.0", method=method, params=params)
    if not notify:
        packet["id"] = time.monotonic_ns()
    driver.stdin.write(json.dumps(packet).encode() + b"\n")
    driver.stdin.flush()
    if notify:
        return
    timer = Timer(65 if params.get("name") == "check_permissions" else 35, driver.kill)
    timer.start()
    try:
        while True:
            line = driver.stdout.readline()
            if not line:
                raise TimeoutError()
            reply = json.loads(line)
            if reply.get("id") == packet["id"]:
                return reply["result"]
    finally:
        timer.cancel()


def call(name, **args):
    require(name in ("get_guide", "check_permissions", "launch_app", "list_windows",
                     "get_window_state", "run_steps"))
    if "session" in schema[name]:
        args["session"] = "upgrade20"
    result = rpc("tools/call", dict(name=name, arguments=args))
    require(not result.get("isError"), "driver-error")
    if name == "get_guide":
        return
    if "structuredContent" in result:
        return result["structuredContent"]
    return json.loads(result["content"][0]["text"])


def connect():
    global schema
    hello = rpc("initialize", dict(protocolVersion="2025-06-18", capabilities={},
                                   clientInfo=dict(name="texzi-qa", version="1")))
    require(hello["serverInfo"]["version"] == "0.73.7")
    rpc("notifications/initialized", {}, True)
    schema = {t["name"]: t["inputSchema"].get("properties", {}) for t in rpc("tools/list", {})["tools"]}
    require({"check_permissions", "launch_app", "list_windows", "get_window_state",
             "click", "run_steps", "get_guide"} <= schema.keys())
    for tool in ("click", "run_steps"):
        require({"pid", "window_id", "delivery_mode"} <= schema[tool].keys())
        require("background" in schema[tool]["delivery_mode"]["enum"])
    require("foreground_fallback" in schema["run_steps"] and "element_token" in schema["click"])
    require({"path", "additional_arguments"} <= schema["launch_app"].keys())
    call("get_guide", topic="overview")
    caps = call("check_permissions", prompt=False)
    level, who = identity(int(driver._handle))
    require(session(driver.pid) == session(os.getpid()) and (level, who) == identity(-1))
    require(level in (8192, 12288) and caps.get("uia") and caps.get("integrity_level_rid") == level)
    require(caps.get("elevated") is (level == 12288))
    report["driver"] = "0.73.7"
    report["controller"] = "Medium" if level == 8192 else "High"
    stage("driver-ready")


def once(tag):
    require(tag not in report["actions"], "repeat")
    report["actions"][tag] = "pending"
    stage(tag + "-request")


def launch(tag, path, arguments):
    once(tag)
    since = stamp()
    reply = call("launch_app", path=str(path), start_minimized=False, additional_arguments=arguments)
    pid = reply["pid"]
    h = process(pid, since, path)
    report["actions"][tag] = "medium"
    stage(tag + "-identified")
    return pid, h


def window(pid, h, hwnd=None):
    require(driver.poll() is None and live(h) and kernel.GetProcessId(P(h)) == pid)
    require(session(pid) == session(driver.pid))
    if hwnd is None:
        data = call("list_windows", pid=pid, on_screen_only=True)
        rows = data if isinstance(data, list) else data["windows"]
        require(len(rows) <= 1, "unexpected-window")
        if not rows:
            return None
        hwnd = int(rows[0]["window_id"])
    owner = c.c_ulong()
    tid = user.GetWindowThreadProcessId(P(hwnd), c.byref(owner))
    require(tid and owner.value == pid and user.GetAncestor(P(hwnd), 2) == hwnd)
    require(user.IsWindowVisible(P(hwnd)) and not user.IsIconic(P(hwnd))
            and user.IsWindowEnabled(P(hwnd)) and not user.GetWindow(P(hwnd), 4))
    desktop(tid)
    return hwnd


def first_window(pid, h):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        hwnd = window(pid, h)
        if hwnd:
            return pid, h, hwnd
        time.sleep(.1)
    raise TimeoutError()


def state(target):
    pid, h, hwnd = target
    window(*target)
    tree = call("get_window_state", pid=pid, window_id=hwnd, tree_format="elements",
                include_screenshot=False, max_image_dimension=0, max_elements=1000, timeout_ms=4000)
    require(tree["pid"] == pid and int(tree["window_id"]) == hwnd)
    require(not tree.get("truncated") and tree.get("elements_complete", True))
    window(*target)
    return tree


def labels(tree):
    return {str(row.get(key) or "") for row in tree["elements"] + tree.get("observations", [])
            for key in ("label", "value", "description")}


def token(tree, label):
    rows = [x for x in tree["elements"] if x["role"] == "Button" and x.get("label") == label]
    require(len(rows) == 1, "not-unique")
    row = rows[0]
    require(row.get("enabled") is True and not row.get("offscreen") and not row.get("is_password"))
    # Only this exact split control also exposes Expand. Use its default Invoke once.
    actions = ["invoke", "expand"] if label == SPLIT_RIGHT else ["invoke"]
    require(row["actions"] == actions and row["element_token"].startswith(tree["snapshot_id"] + ":"))
    require(row["element_token"] == tree["snapshot_id"] + ":" + str(row["element_index"])
            and sum(e.get("element_token") == row["element_token"] for e in tree["elements"]) == 1, "token-mismatch")
    return row["element_token"]


def acknowledged(data):
    if not isinstance(data, dict) or data.get("ok") is not True or data.get("executed") != 1 or data.get("total") != 1:
        return False
    if data.get("failed_step") is not None or len(data.get("steps", [])) != 1:
        return False
    row, = data["steps"]
    return (row.get("ok") is True and row.get("index") == 0 and row.get("tool") == "click"
            and "performed uia invoke" in str(row.get("message", "")).casefold())


def invoke(target, tree, tag, label):
    pid, h, hwnd = target
    control = token(tree, label)
    require(window(*target) == hwnd and live(h))
    once(tag)
    exact = dict(pid=pid, window_id=hwnd, delivery_mode="background")
    since = stamp()
    reply = call("run_steps", **exact, foreground_fallback=False,
                 steps=[dict(tool="click", args=dict(**exact, element_token=control))])
    require(acknowledged(reply), "uncertain-invoke")
    report["actions"][tag] = "uia-invoke"
    stage(tag + "-ack")
    return since


def settings_ok(checked, disk=FIXTURE):
    data = json.loads(plain(prefs).read_text(encoding="utf-8-sig"))
    require(all(data["user"].get(k) == val for k, val in PREFS.items()), "settings-changed")
    if checked:
        require(type(data["updateState"]["lastCheck"]) is int and data["updateState"]["lastCheck"] > 0)
    require(plain(doc).read_bytes() == disk.encode(), "fixture-changed")
    return data


def download(pid):
    # The native updater creates exactly one per-process temporary folder.
    matches = set()
    # TEMP may use an 8.3 alias. Enumerate only preverified long roots.
    profile, runner = plain(local / "Temp"), plain(root.parent)
    directories = {profile}
    for key in ("TEMP", "TMP"):
        raw = Path(env[key])
        require(raw.is_absolute() and raw.drive in (profile.drive, runner.drive)
                and ".." not in raw.parts, "temp-path")
        for part in [*reversed(raw.parents), raw]:
            require(not (part.lstat().st_file_attributes & 0x400), "temp-reparse")
        resolved = raw.resolve(strict=True)
        require(resolved in (profile, runner) and raw.samefile(resolved), "temp-identity")
        directories.add(resolved)
    for directory in directories:
        for candidate in directory.glob(f"texzi-update-{pid}-*"):
            if re.fullmatch(r"texzi-update-\d+-\d+-\d+", candidate.name):
                f = plain(candidate) / "texzi-update.nsh.zip"
                if f.is_file():
                    matches.add(plain(f))
    require(len(matches) < 2, "multiple-downloads")
    if matches:
        f, = matches
        stage("native-download-observed")
        return f


def await_offer(target):
    pid = target[0]
    deadline = time.monotonic() + 85
    seen = False
    while time.monotonic() < deadline:
        tree = state(target)
        text = labels(tree)
        if not seen and has_fixture(text):
            stage("original-readable")
            seen = True
        if "正在检查更新…" in text:
            stage("visible-checking")
        if "正在下载 v0.7.5" in text:
            stage("visible-download")
        if "正在核验 SHA-256、安装包身份和签名…" in text:
            stage("visible-verification")
        if any("无法检查更新" in item or "安装包校验失败" in item for item in text):
            raise Stop("visible-error")
        f = download(pid)
        if seen and "查看更新" in text and ("更新已就绪" in text or "成功：更新已就绪" in text):
            stage("visible-ready-on-startup")
            require(f is not None, "no-package")
            size, digest = PINS[B]["assets"]["texzi-v0.7.5-win-x64.nsh.zip"][1:]
            require(f.stat().st_size == size and sha(f.read_bytes()) == digest, "download-mismatch")
            settings_ok(True)
            report["checks"].append("app-downloaded-signed-target")
            invoke(target, tree, "view", "查看更新")
            return
        time.sleep(.15)
    raise TimeoutError()


def native_offer(text):
    return {"Texzi v0.7.4 · Windows x64 安装版", "更新已就绪 · v0.7.5", "立即升级并重启", "稍后提醒",
            "已验证官方清单签名、版本、架构和 SHA-256。选择稍后不会在退出时安装。"} <= text


def await_choice(target, defer, saved=False):
    deadline = time.monotonic() + (9 if defer else 85)
    while time.monotonic() < deadline:
        tree = state(target)
        words = labels(tree)
        if any("无法检查更新" in s or "安装包校验失败" in s for s in words):
            raise Stop("visible-error")
        if native_offer(words):
            stage("signed-target-ready" if defer else "saved-target-ready" if saved else "manual-target-ready")
            release(B, api("releases/latest"))
            settings_ok(True, CHANGED if saved else FIXTURE)
            require(process_ids() == [target[0]] and window(*target[:2]) == target[2])
            f = download(target[0])
            size, digest = PINS[B]["assets"][f"texzi-v{B}-win-x64.nsh.zip"][1:]
            require(f and f.stat().st_size == size and sha(f.read_bytes()) == digest, "download-mismatch")
            check = state(target)
            require(native_offer(labels(check)))
            if defer:
                invoke(target, check, "later", "稍后提醒")
                return
            require(saved and not defer,"unarmed")
            check_files(FIXTURE)
            confirm_pair("before_upgrade", "split-checkpoint-lost")
            check=state(target)
            require(native_offer(labels(check)),"no-longer-ready")
            require(pair_tabs(check, settings=True)
                    and {"关闭设置标签", "关于与更新"} <= labels(check), "missing-clean-tab")
            require(sha(plain(gui).read_bytes()) == PINS[A]["pe"]["gui"] and
                    window(*target[:2]) == target[2] and process_ids() == [target[0]], "source-changed")
            report["checks"].append("saved-download-verified")
            return invoke(target, check, "upgrade", "立即升级并重启")
        time.sleep(.2)
    raise TimeoutError()


def deferred(data, first, last=None):
    update = data["updateState"]
    pending = update.get("reminder")
    require(isinstance(pending, dict) and pending.get("version") == B
            and type(pending.get("after")) is int
            and first + 86400 <= pending["after"] <= int(time.time()) + 86400
            and pending["after"] > int(time.time())
            and not update.get("awaitingResult") and not update.get("skippedVersion"), "not-deferred")
    require(last is None or last == pending["after"], "reminder-changed")
    return pending["after"]


def caption(tree):
    es = tree["elements"]
    bars = [e for e in es if e["role"] == "TitleBar"]
    menus = [e for e in es if e["role"] == "MenuItem"]
    closes = [e for e in es if e["role"] == "Button" and e.get("label") in ("Close", "关闭")]
    require(len(bars) == len(menus) == len(closes) == 1, "caption-count")
    bar, menu, close = bars[0], menus[0], closes[0]
    require(not any(e["role"] in ("Menu", "Dialog") for e in es), "unexpected-menu")
    require(bar["depth"] == 1 and bar["element_index"] == 0 and bar.get("parent_index") is None
            and bar.get("label") == tree["window_title"] and bool(tree["window_title"]), "caption-root")
    require((menu.get("label"), close.get("label")) in (("System", "Close"), ("系统", "关闭")), "caption-locale")
    require(menu["parent_index"] == close["parent_index"] == bar["element_index"] and
            menu["element_index"] == 1 and menu["depth"] == 3 and close["depth"] == 2 and
            menu["actions"] in (["expand"], ["invoke", "expand"]) and not menu.get("expanded")
            and close["actions"] == ["invoke"] and all(e.get("enabled") is True and not e.get("offscreen")
            and not e.get("is_password") for e in (bar, menu, close)), "caption-role")
    require(not any(e.get("parent_index") == menu["element_index"] for e in es), "menu-child")
    return close["label"]


def idle(words):
    return (f"Texzi v{A} · Windows x64 安装版" in words and "检查更新" in words
            and not {"稍后提醒", "立即升级并重启", "正在检查更新…", "查看更新"}.intersection(words))


def until_state(target, condition, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        tree = state(target)
        if condition(labels(tree)):
            return tree
        time.sleep(.15)
    raise TimeoutError()


def defer_close(old):
    first = int(time.time())
    await_choice(old, True)
    # Native 0.7.4 dismisses the notification but keeps the verified package Ready
    # in this session. Idle is required only after a clean close and a fresh check.
    tree = until_state(old, native_offer)
    require(not idle(labels(tree)) and process_ids() == [old[0]] and window(*old[:2]) == old[2])
    f = download(old[0])
    size, digest = PINS[B]["assets"][f"texzi-v{B}-win-x64.nsh.zip"][1:]
    require(f and f.stat().st_size == size and sha(f.read_bytes()) == digest, "retained-download")
    stage("later-ready-retained")
    settings = settings_ok(True)
    until = deferred(settings, first)
    checked = settings["updateState"]["lastCheck"]
    tree = state(old)
    require(native_offer(labels(tree)) and "查看更新" not in labels(tree), "still-notifying")
    stage("deferred-on-disk")
    invoke(old, tree, "close-settings", "关闭设置标签")
    tree = until_state(old, lambda w: has_fixture(w) and "关闭设置标签" not in w)
    require("立即升级并重启" not in labels(tree) and not tree["window_title"].startswith("●"))
    require(process_ids() == [old[0]] and window(*old[:2]) == old[2])
    deferred(settings_ok(True), first, until)
    tree = state(old)
    require(has_fixture(labels(tree)) and "关闭设置标签" not in labels(tree)
            and not tree["window_title"].startswith("●"), "original-lost")
    invoke(old, tree, "close", caption(tree))
    require(kernel.WaitForSingleObject(P(old[1]), 20000) == 0, "close-timeout")
    code = c.c_ulong()
    require(kernel.GetExitCodeProcess(P(old[1]), c.byref(code)) and code.value == 0, "close-failed")
    stage("normal-source-exit")
    for _ in range(2):
        time.sleep(1.0)
        require(not process_ids() and not live(old[1]), "unexpected-restart")
        require(not os.path.lexists(app.parent / f".nsh-updater-staged-{old[0]}-App") and
                not os.path.lexists(app.parent / f"retained-gui-{old[0]}.bak"), "unexpected-staging")
        deferred(settings_ok(True), first, until)
    inventory(A)
    report["checks"].append("later-clean-exit-still-source")
    stage("deferred-source-intact")
    return first, until, checked


def reopen(old, first, until, checked):
    require(not process_ids() and not live(old[1]))
    require(sha(plain(gui).read_bytes()) == PINS[A]["pe"]["gui"])
    target = first_window(*launch("reopen", gui, []))
    require(target[0] != old[0] and process_ids() == [target[0]], "reopen-generation")
    stage("reopened-source-visible")
    deadline = time.monotonic() + 55
    while time.monotonic() < deadline:
        data = settings_ok(True)
        deferred(data, first, until)
        require(download(target[0]) is None, "auto-downloaded-after-later")
        tree = state(target)
        words = labels(tree)
        require(not {"查看更新", "立即升级并重启", "更新已就绪", "成功：更新已就绪"}.intersection(words),
                "auto-ready-after-later")
        if has_fixture(words) and data["updateState"]["lastCheck"] > checked:
            break
        time.sleep(.2)
    else:
        raise Stop("deferred-reopen-not-observed")
    require(sha(plain(gui).read_bytes()) == PINS[A]["pe"]["gui"])
    stage("reopened-document-and-fresh-check")
    tree = create_history(target)
    require(clear_tab(tree) and all(view_flags(tree).values()),"lost-source")
    global frozen_pair
    check_files(FIXTURE)
    require(in_frame(tree, SPLIT_RIGHT) and process_ids() == [target[0]], "split-control")
    invoke(target, tree, "split-right", SPLIT_RIGHT)
    tree, frozen_pair = pair_sample(target, "old-split")
    invoke(target, tree, "settings", "设置")
    tree = until_state(target, lambda w: "关闭设置标签" in w and "关于与更新" in w)
    invoke(target, tree, "about", "关于与更新")
    tree = until_state(target, idle)
    require(window(*target[:2]) == target[2] and process_ids() == [target[0]])
    release(B, api("releases/latest"))
    deferred(settings_ok(True), first, until)
    require(download(target[0]) is None, "unexpected-download")
    tree = state(target)
    require(idle(labels(tree)), "source-not-idle")
    report["checks"].append("source-reopened-no-automatic-download")
    stage("reopened-source-idle")
    invoke(target, tree, "manual", "检查更新")
    return target



CHANGED = FIXTURE


def handoff(old, since):
    stage("observe-transition")
    pid, h, hwnd = old
    scratch = app.parent / f".nsh-updater-staged-{pid}-App"
    backup = app.parent / f"retained-gui-{pid}.bak"
    deadline = time.monotonic() + 70
    while live(h) and time.monotonic() < deadline:
        if scratch.is_dir():
            stage("staging-directory-seen")
        if backup.is_file():
            stage("old-gui-retained")
        if user.IsWindow(P(hwnd)) and user.IsWindowVisible(P(hwnd)) and user.IsWindowEnabled(P(hwnd)):
            try:
                text = labels(state(old))
            except Exception:
                # A read can race the old window closing. No new input is ever sent.
                if live(h) and user.IsWindow(P(hwnd)):
                    raise
                stage("old-window-closed-in-read")
            else:
                if "正在保护会话并准备安装更新…" in text:
                    stage("visible-preparing")
                if any(s.startswith(("请关闭其他 Texzi 窗口", "请先保存文稿", "更新已停")) for s in text):
                    raise Stop("guarded")
        time.sleep(.08)
    require(not live(h), "source-not-exited")
    stage("source-exit")
    code = c.c_ulong()
    require(kernel.GetExitCodeProcess(P(h), c.byref(code)))
    report["clean_exit"] = code.value == 0
    require(report["clean_exit"], "old-exit-code")
    while time.monotonic() < deadline:
        ids = process_ids()
        if ids:
            require(len(ids) == 1 and ids[0] != pid, "replacement-count")
            other = process(ids[0], since, gui)
            stage("new-generation")
            require(sha(gui.read_bytes()) == PINS[B]["pe"]["gui"], "wrong-relaunch")
            target = first_window(ids[0], other)
            stage("target-visible")
            break
        time.sleep(.25)
    else:
        raise TimeoutError()
    inventory(B)
    # Dedicated split scene. The earlier deletion/reopen scene is not repeated.
    pair_sample(target, "new-split", frozen_pair)
    close_own(target, "close-upgraded")
    require(not process_ids() and not live(target[1]), "not-closed")
    confirm_pair("after_exit", "split-final-checkpoint")
    report["checks"].append("same-split-views-and-closed-history-after-exit")
    stage("closed-exact-split")


def exercise():
    stage("clean-vm")
    require(not process_ids() and not any(reg(k) for k in (OWNER, UNINSTALL, *VERBS)))
    for path in (app.parent, prefs.parent, Path(env["APPDATA"]) / "texzi", doc.parent):
        require(not os.path.lexists(path), "not-blank")
    plain(local)
    if (local / "Programs").exists():
        plain(local / "Programs")
    setup = plain(root / SETUP)
    require(sha(setup.read_bytes()) == PINS[A]["assets"][SETUP][2])
    _, installer = launch("setup", setup, ["/VERYSILENT", "/NORESTART", "/SP-"])
    require(kernel.WaitForSingleObject(P(installer), 90_000) == 0, "installer-wait")
    code = c.c_ulong()
    require(kernel.GetExitCodeProcess(P(installer), c.byref(code)) and code.value == 0, "setup-exit")
    inventory(A)
    require(not process_ids())
    require(not os.path.lexists(prefs.parent) and not os.path.lexists(doc.parent), "changed-profile")
    prefs.parent.mkdir()
    doc.parent.mkdir()
    plain(prefs.parent)
    plain(doc.parent)
    with prefs.open("x", encoding="ascii") as f:
        json.dump({"version": 1, "folders": {}, "user": PREFS}, f)
    with doc.open("xb") as f:
        f.write(FIXTURE.encode())
    with history().open("xb") as f:
        f.write(PEER.encode())
    global file_ids
    file_ids={p:file_id(p) for p in [doc,history()]}
    require(len(set(file_ids.values()))==2)
    settings_ok(False)
    stage("cold-start")
    target = first_window(*launch("app", gui, [str(doc)]))
    stage("source-visible")
    await_offer(target)
    previous = defer_close(target)
    second = reopen(target, *previous)
    since = await_choice(second, False, saved=True)
    handoff(second, since)
    require(report["actions"] == {**{k:"medium" for k in ("setup","app","reopen","peer")},
              **{k:"uia-invoke" for k in ("view","later","close-settings","close","close-peer","jump","split-right",
                                          "settings","about","manual","upgrade","close-upgraded")}})
    report["split_outcome"] = dict(as_is_preserved=True,
                                   right_middle_preserved=report["split_group"] == "right-middle")
    report["passed"] = True
    stage("verified")


def run():
    global driver, account, expected, node, pwsh, kernel, user, local, app, gui, prefs, doc, env, handles
    kernel, user = c.windll.kernel32, c.windll.user32
    for fn in (kernel.OpenProcess, user.GetProcessWindowStation, user.OpenInputDesktop,
               user.GetThreadDesktop, user.GetWindow, user.GetAncestor):
        fn.restype = P
    handles = []
    require(session(os.getpid()) > 0)
    desktop(kernel.GetCurrentThreadId())
    _, account = identity(-1)
    local = plain(Path(os.environ["LOCALAPPDATA"]))
    app = local / "Programs/Texzi/App"
    gui = app / APP
    prefs = local / "texzi/settings.json"
    doc = local / "Temp" / ("qa20-" + os.urandom(12).hex()) / "proof.md"
    profile = plain(Path(os.environ["USERPROFILE"]))
    require(local == profile / "AppData/Local" and plain(Path(os.environ["APPDATA"])) == profile / "AppData/Roaming")
    plain(doc.parent.parent)
    env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR", "COMSPEC", "USERPROFILE", "ProgramFiles",
           "ProgramData", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA")}
    system = Path(env["SystemRoot"]) / "System32"
    env["PATH"] = os.pathsep.join(map(str, [system, system / "WindowsPowerShell/v1.0"]))
    pwsh, node = (Path(shutil.which(n)).resolve(strict=True) for n in ("pwsh.exe", "node.exe"))
    require(pwsh.name.lower() == "pwsh.exe" and node.name.lower() == "node.exe")
    require(all(not p.is_relative_to(HERE.parents[1]) and not p.is_relative_to(root) for p in (pwsh, node)))
    expected = prepare()
    stage("driver-preflight")
    binary, = (root / "driver").rglob("cua-driver.exe")
    require(sha(plain(binary).read_bytes()) == EXE)
    options = dict(cwd=root, env=env, stderr=sp.DEVNULL, stdout=sp.PIPE)
    version = sp.run([binary, "--version"], **options, timeout=10, check=True)
    require(version.stdout.strip() == b"cua-driver 0.73.7")
    sp.run([binary, "doctor"], **options, timeout=20, check=True)
    driver = sp.Popen([binary, "mcp"], stdin=sp.PIPE, **options)
    try:
        connect()
        exercise()
    finally:
        for handle in handles:
            kernel.CloseHandle(P(handle))
        try:
            driver.stdin.close()
            driver.wait(4)
        except sp.TimeoutExpired:
            driver.kill()
            driver.wait(3)


if __name__ == "__main__":
    # Refuse before touching any user installation, profile or registry on a local machine.
    if os.name != "nt" or os.environ.get("QA_ENVIRONMENT") != "github-hosted":
        sys.exit(2)
    guard(os.environ, (HERE.parents[1] / ".git/HEAD").read_text(encoding="ascii").strip())
    root = plain(Path(os.environ["RUNNER_TEMP"])) / "qa-upgrade310"
    root.mkdir()
    receipt = root / "result.json"
    start = time.monotonic_ns()
    report.update(split_group="unconfirmed", split_outcome=None)
    report.update(scene="long-split",head=os.environ["GITHUB_SHA"], run=int(os.environ["GITHUB_RUN_ID"]), attempt=1,
                  releases=[PINS[v]["release"] for v in (A, B)], pins=sha((HERE/"releases.json").read_bytes()
                      .replace(b"\r\n", b"\n")), assisted=False)
    stage("start")
    try:
        run()
    except Exception as exc:
        report["passed"] = False
        if type(exc) is Stop:
            report["failure"] = exc.args[0]
        else:
            report["failure"] = "timeout" if isinstance(exc, (TimeoutError, sp.TimeoutExpired)) else "unverified"
        tb = exc.__traceback__
        while tb:
            if tb.tb_frame.f_code.co_filename == __file__ and tb.tb_frame.f_code.co_name != "require":
                report["line"] = tb.tb_lineno
            tb = tb.tb_next
        stage(report["stage"])
        sys.exit(1)

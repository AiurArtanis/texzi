"""Stage only two synthetic documents and their recovery input in a fresh directory."""
from pathlib import Path
from hashlib import sha256
import json
import sys

CASES = (("A", 21, 61, 2), ("B", 22, 37, 5))


def stage(root):
    root = Path(root).absolute()
    root.mkdir(parents=False, exist_ok=False)
    tabs, cases = [], {}
    for tag, tab_id, line, column in CASES:
        name = f"QA117-{tag}.md"
        path = root / name
        lines = [f"{tag}{n:03d}  source {tag}  row {n:03d}" for n in range(1, 97)]
        raw = ("\n".join(lines) + "\n").encode("ascii")
        path.write_bytes(raw)
        offset = sum(len(s.encode("ascii")) + 1 for s in lines[:line - 1]) + column - 1
        assert raw[offset:offset+1] == lines[line-1][column-1:column].encode()
        assert len(lines) == len(set(lines)) == 96 and path.read_bytes() == raw
        wide = ("\\\\?\\" + str(path)).encode("utf-16-le")
        tabs.append({"id":tab_id, "path":[int.from_bytes(wide[i:i+2],"little") for i in range(0,len(wide),2)],
                     "blank":None, "draft":None, "view":{"rich":False,"wrap":False,"tabs":None,
                     "selection":[[[0,0]],0],"scroll":None}})
        cases[tag]={"file":name,"sha256":sha256(raw).hexdigest(),"bytes":len(raw),"lines":len(lines),
                    "line":line,"column":column,"sourceByte":offset,"nearCaret":lines[line-1][:column-1]+"|"+lines[line-1][column-1:],
                    "targetRow":lines[line-1],"status":f"转到行与列，当前第 {line} 行第 {column} 列，快捷键 Ctrl+G"}
    seed={"version":1,"folder":None,"sidebar":False,"sidebar_width":228,"placement":{"mode":"normal","bounds":{
          "origin":{"x":32,"y":32},"size":{"width":960,"height":640}}},"active":21,"tabs":tabs,"split":None}
    (root/"recovery-input.json").write_text(json.dumps(seed),encoding="utf8")
    return cases


if __name__=="__main__":
    print(json.dumps(stage(sys.argv[1]),ensure_ascii=True,indent=2))

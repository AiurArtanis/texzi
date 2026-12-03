import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time


STACKS = {"retina": "Fira Code Retina,微软雅黑", "regular": "Fira Code,微软雅黑", "yahei": "微软雅黑"}
EXPECTED_PRIMARY = {"retina": {"Fira Code Retina"}, "regular": {"Fira Code"},
                    "yahei": {"微软雅黑", "Microsoft YaHei"}}
FIRST_LINE = "制度"
SAMPLE = f"{FIRST_LINE}\r\nA制度B 012\r\n".encode()
APP_SHA = "74b518686550584fa00d87eaa37fac7ab08c701157910d2cc47e1ea3da48c846"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def wide_path(path):
    raw = ("\\\\?\\" + str(path)).encode("utf-16-le")
    return [int.from_bytes(raw[index:index + 2], "little") for index in range(0, len(raw), 2)]


def flatten(node):
    yield node
    for child in node.get("children", []):
        yield from flatten(child)


def matching(nodes, name, role):
    return [node for node in nodes if node.get("name") == name and node.get("role") == role
            and node.get("ref_id") and "offscreen" not in (node.get("states") or [])]


class Workbench:
    def __init__(self, tool, app, scratch, evidence, scene):
        self.tool = tool
        self.evidence = evidence / scene
        self.evidence.mkdir()
        self.scratch = scratch / scene
        self.project = self.scratch / "issue45-synthetic"
        self.project.mkdir(parents=True)
        self.profile = self.scratch / "profile"
        self.state = self.scratch / "agent-state"
        self.env = os.environ | {"AGENT_DESKTOP_HOME": str(self.state)}
        self.image = app.with_name(f"texzi-font45-synthetic-{scene}.exe")
        shutil.copyfile(app, self.image)
        if digest(self.image) != APP_SHA:
            raise RuntimeError("Unexpected Texzi image")
        self.pid = None
        self.window = None
        self.files = [self.project / f"sample.{ext}" for ext in ("txt", "md")]
        self.result = {"scene": scene, "stack": STACKS[scene], "appSha256": APP_SHA, "captures": {}}

    def call(self, *arguments, allow_error=False):
        args = [str(value) for value in arguments]
        run = subprocess.run([self.tool, *args], env=self.env, capture_output=True, timeout=28)
        try:
            reply = json.loads(run.stdout)
        except ValueError:
            reply = {"ok": False, "error": {"stdout": run.stdout.decode("utf-8", errors="replace"),
                                              "stderr": run.stderr.decode("utf-8", errors="replace"),
                                              "returncode": run.returncode}}
        with (self.evidence / "commands.jsonl").open("a", encoding="utf-8") as log:
            log.write(json.dumps({"args": args, "reply": reply}, ensure_ascii=False) + "\n")
        if not reply.get("ok") and not allow_error:
            raise RuntimeError(f"{args[0]}: {reply.get('error')}")
        return reply

    def prepare(self):
        for path in self.files:
            path.write_bytes(SAMPLE)
        self.expected = {path.name: digest(path) for path in self.files}
        view = {"rich": False, "wrap": None, "tabs": None, "scroll": None, "selection": [[(len(FIRST_LINE.encode()),) * 2], 0]}
        tabs = [{"id": index, "path": wide_path(path), "blank": None, "draft": None, "view": view}
                for index, path in enumerate(self.files, 21)]
        write_json(self.profile / "texzi/settings.json", {"version": 1, "user": {
            "files.autoSave": "off", "editor.fontFamily": STACKS[self.result["scene"]],
            "editor.fontSize": 16, "markdown.defaultView": "source", "appearance.theme": "light"}, "folders": {}})
        write_json(self.profile / "texzi/recovery/95711.json", {"version": 1,
            "folder": wide_path(self.project), "sidebar": False, "sidebar_width": 228,
            "placement": None, "active": 21, "split": None, "tabs": tabs})
        status = self.call("status")
        version = subprocess.run([self.tool, "--version"], env=self.env,
                                 capture_output=True, timeout=15, check=True)
        self.result["observerVersion"] = version.stdout.decode("utf-8").strip()
        if self.result["observerVersion"] != "agent-desktop 1.3.1":
            raise RuntimeError("Unexpected Agent Desktop version")
        write_json(self.evidence / "agent-status.json", status)
        for topic in ("desktop", "platform", "desktop commands-observation", "desktop commands-interaction"):
            run = subprocess.run([self.tool, "skills", "get", *topic.split()], env=self.env,
                                 capture_output=True, timeout=15, check=True)
            (self.evidence / ("skill-" + topic.replace(" ", "-") + ".txt")).write_bytes(run.stdout)

    def windows(self):
        return self.call("list-windows", "--app", self.image.name, "--timeout-ms", 2500)["data"]

    def owned_windows(self):
        return [window for window in self.windows() if window.get("pid") == self.pid
                and window.get("visible") and "texzi" in (window.get("title") or "").lower()]

    def verify_window(self):
        windows = self.owned_windows()
        if len(windows) != 1 or windows[0]["id"] != self.window:
            raise RuntimeError("Owned Texzi window is no longer unambiguous")

    def wait_for(self, observe, limit=12):
        end = time.monotonic() + limit
        while time.monotonic() < end:
            current = observe()
            if current:
                return current
            time.sleep(0.2)
        raise RuntimeError("Observation deadline expired")

    def snapshot(self, condition):
        def observe():
            self.verify_window()
            reply = self.call("snapshot", "--window-id", self.window, "--include-bounds",
                              "--max-depth", 28, "--timeout-ms", 4500)
            nodes = list(flatten(reply["data"]["tree"]))
            return nodes if condition(nodes) else None
        return self.wait_for(observe)

    def click(self, label):
        nodes = self.snapshot(lambda items: len(matching(items, label, "button")) == 1)
        target = matching(nodes, label, "button")[0]
        self.verify_window()
        self.call("click", target["ref_id"])

    def shot(self, name, condition):
        nodes = self.snapshot(condition)
        self.verify_window()
        path = self.evidence / f"{name}.png"
        info = self.call("screenshot", "--window-id", self.window, path)["data"]
        write_json(self.evidence / f"{name}-uia.json", nodes)
        self.result["captures"][name] = {"png": path.name, "width": info["width"], "height": info["height"],
            "scaleFactor": info.get("scale_factor"), "pngSha256": digest(path), "rootBounds": nodes[0].get("bounds")}
        editor = [node for node in nodes if node.get("role") == "textfield"
                  and (node.get("name") or "").splitlines()[:1] == [FIRST_LINE] and node.get("bounds")]
        if len(editor) == 1:
            self.result["captures"][name]["editorFirstLineBounds"] = editor[0]["bounds"]
        return nodes

    def run(self):
        self.prepare()
        if self.windows():
            raise RuntimeError("Synthetic app name was already active")
        launched = self.call("launch", self.image, "--no-attach", "--timeout", 8500,
            "--cwd", self.project, "--env", f"APPDATA={self.profile}",
            "--env", f"LOCALAPPDATA={self.profile}", allow_error=True)
        self.pid = (launched.get("data") or {}).get("pid")
        if not launched.get("ok") or not self.pid:
            raise RuntimeError(f"Agent Desktop could not launch an identifiable process: {launched.get('error')}")
        windows = self.wait_for(lambda: existing if len(existing := self.owned_windows()) == 1 else None)
        self.window = windows[0]["id"]
        self.result.update(pid=self.pid, window=self.window, initialWindow=windows[0])
        body = lambda items: any(FIRST_LINE in (entry.get("name") or "") for entry in items)
        self.shot("txt", lambda items: body(items) and (items[0].get("name") or "").startswith("sample.txt"))
        self.click("sample.md（已保存）")
        self.shot("md-source", lambda items: body(items) and matching(items, "返回所见即所得", "button"))
        self.click("返回所见即所得")
        self.shot("md-rich", lambda items: body(items) and matching(items, "切换到源码", "button"))
        self.click("切换到源码")
        self.shot("md-return", lambda items: body(items) and matching(items, "返回所见即所得", "button"))
        self.click("设置")
        settings = self.shot("settings", lambda items: (items[0].get("name") or "").startswith("设置"))
        if not any("当前字体 · " in (item.get("name") or "") for item in settings):
            search = [item for item in settings if item.get("role") == "textfield"
                      and "搜索" in (item.get("name") or "") and item.get("ref_id")
                      and "offscreen" not in (item.get("states") or [])]
            if len(search) != 1:
                raise RuntimeError("No unambiguous semantic settings search field")
            self.verify_window()
            reply = self.call("set-value", search[0]["ref_id"], "源码与代码字体", allow_error=True)
            if not reply.get("ok") and reply.get("error", {}).get("disposition", {}).get("retry") == "safe":
                raise RuntimeError(reply["error"])
        status = self.shot("font-status", lambda items: any("当前字体 · " in (item.get("name") or "") for item in items))
        family = next(item["name"].split(" · ", 1)[1] for item in status if "当前字体 · " in (item.get("name") or ""))
        if family not in EXPECTED_PRIMARY[self.result["scene"]]:
            raise RuntimeError(f"Unexpected active source font: {family}")
        self.result.update(activeSourceFamily=family, observation="passed")

    def finish(self):
        if self.pid and self.window:
            self.verify_window()
            self.call("close-app", self.image.name)
            self.wait_for(lambda: not self.owned_windows())
            self.result["windowClosed"] = True
        if hasattr(self, "expected"):
            self.result["syntheticFilesAfter"] = {path.name: digest(path) for path in self.files}
            if self.result["syntheticFilesAfter"] != self.expected:
                raise RuntimeError("Synthetic test files changed")


if __name__ == "__main__":
    tool, app, scratch, evidence = map(Path, sys.argv[1:5])
    for scene in STACKS:
        workbench = Workbench(tool, app, scratch, evidence, scene)
        try:
            workbench.run()
        except Exception as failure:
            workbench.result["failure"] = str(failure)
            raise
        finally:
            try:
                workbench.finish()
            finally:
                write_json(workbench.evidence / "result.json", workbench.result)

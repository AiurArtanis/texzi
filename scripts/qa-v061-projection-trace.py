"""Read only a supplied child-stderr pipe. QPC intervals describe delivery into that pipe."""
import ctypes
from ctypes import wintypes
import msvcrt
import os
import re
import threading
import time

SIZES = (524288, 1048576, 2097152)
PREFIX = rb"\[INFO texzi_app::rich_projection\] RICH_PROJECTION action="
START = re.compile(PREFIX + rb"full_parse bytes=(\d{1,12})")
END = re.compile(PREFIX + rb"phase_timing ast_us=(\d{1,12}) import_us=(\d{1,12})")
MODE_PREFIX = b"[INFO texzi_app::rich_owner] RICH_PROJECTION action=mode_selection "
PAIR = rb"\(\d+, \d+\)"
MODE = re.compile(re.escape(MODE_PREFIX) + rb"source=\[" + PAIR + rb"\] rich=" + PAIR + rb" mapped=\[" + PAIR + rb"\]")


class ProjectionTrace:
    def __init__(self, launch_begin):
        self.lower = launch_begin
        self.partial = b""
        self.active = None
        self.awaiting_mode = None
        self.issues = set()
        self.events = []
        self.finished = threading.Event()

    def empty(self, poll_begin):
        if not self.partial:
            self.lower = poll_begin

    def feed(self, data, observed):
        parts = (self.partial + data).split(b"\n")
        self.partial = parts.pop()
        if len(self.partial) > 65536:
            raise ValueError("oversized stderr line")
        for line in parts:
            line = line.rstrip(b"\r")
            start = START.fullmatch(line.rstrip(b"\r"))
            end = END.fullmatch(line.rstrip(b"\r"))
            if start:
                if self.awaiting_mode in SIZES:
                    self.issues.add("next-start-before-mode")
                self.awaiting_mode = None
                if self.active is not None:
                    self.issues.add("interleaved-starts")
                self.active = int(start[1])
                if self.active in SIZES:
                    self.events.append(dict(stage="start",bytes=self.active))
            elif end:
                if self.active is None:
                    self.issues.add("unpaired-end")
                elif self.active in SIZES:
                    self.events.append(dict(stage="checked-root",bytes=self.active,
                                            astUs=int(end[1]),importUs=int(end[2])))
                self.awaiting_mode, self.active = self.active, None
            elif line.startswith(MODE_PREFIX):
                if self.active in SIZES:
                    self.issues.add("mode-before-phase")
                if self.awaiting_mode in SIZES:
                    if MODE.fullmatch(line):
                        self.events.append(dict(stage="mode-selection",bytes=self.awaiting_mode))
                    else:
                        self.issues.add("mode-selection-shape")
                elif self.awaiting_mode is None and self.events:
                    self.issues.add("unbound-mode")
                self.awaiting_mode = None
            elif line.startswith(b"thread ") and b"panicked at " in line:
                self.issues.add("rust-panic")
            elif line.startswith(b"[ERROR js]") and b"a binding failed" in line:
                self.issues.add("js-binding-failure")
            if len(self.events)>64:
                raise ValueError("event budget")
        if self.complete():
            self.finished.set()

    def complete(self):
        return not self.issues and self.active is None and all(
            sum(e["bytes"]==size and e["stage"]==stage for e in self.events)==1
            for size in SIZES for stage in ("start","checked-root","mode-selection"))

    def read(self, pipe, deadline):
        kernel=ctypes.WinDLL("kernel32",use_last_error=True)
        peek=kernel.PeekNamedPipe
        peek.argtypes=[wintypes.HANDLE,wintypes.LPVOID,wintypes.DWORD,ctypes.POINTER(wintypes.DWORD),
                       ctypes.POINTER(wintypes.DWORD),ctypes.POINTER(wintypes.DWORD)]
        peek.restype=wintypes.BOOL
        fd=pipe.fileno()
        handle=msvcrt.get_osfhandle(fd)
        try:
            while time.monotonic()<deadline:
                available=wintypes.DWORD()
                begin=time.perf_counter_ns()
                if not peek(handle,None,0,None,ctypes.byref(available),None):
                    if ctypes.get_last_error()==109:
                        if self.partial: self.issues.add("incomplete-line-at-eof")
                        return
                    raise OSError("pipe status unavailable")
                if available.value:
                    data=os.read(fd,min(available.value,16384))
                    self.feed(data,time.perf_counter_ns())
                else:
                    self.empty(begin)
                    time.sleep(.01)
            self.issues.add("reader-deadline")
        except (ValueError,OSError):
            self.issues.add("reader-failure")
        finally:
            self.finished.set()

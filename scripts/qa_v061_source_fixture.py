"""Scoped fixture and same-handle measurements from expert-87-hosted-source-write-01."""
import ctypes as C
from ctypes import wintypes as W
import hashlib,json,msvcrt,os,stat,sys
from pathlib import Path
from types import SimpleNamespace
TEXT = b'QA87ACTIVE ABCD\nQA87TAIL 314159\n'
NEIGHBOR = b'QA87 GUARD 271828\n'
A, B = 'QA87-A.md', 'QA87-B.md'
STROKE = '~'
ROW = 'texzi.editor.document-ink.'
SCENARIOS = ('small-workspace', 'empty-named', 'blank-window')


def require(test, message):
    if not test:
        raise ValueError(message)

def sha(path):
    with Path(path).open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest().upper()

def parse(path):
    return json.loads(Path(path).read_bytes())

def interval(value):
    require(len(value) == 2 and all(type(x) is int and x >= 0 for x in value)
            and value[0] <= value[1], "invalid QPC interval")
    return value

def created_qpc(trial, hz):
    launch = interval(trial["launch"])
    before, after = trial["clock"]
    t0, t1 = interval(before["qpc"]), interval(after["qpc"])
    require(t0[1] <= launch[0] <= launch[1] <= t1[0], "calibration does not bracket launch")
    require(before["frequency"] == hz == after["frequency"], "clock frequency mismatch")
    birth = trial["process"]["creationFiletime"]
    require(type(birth) is int and before["filetime"] <= birth <= after["filetime"],
            "process generation predates launch or calibration")
    # Convert the two independent QPC-bracketed UTC observations. Expand by
    # one QPC tick for conversion rounding and reject disjoint clock bridges.
    limits = []
    for sample in (before, after):
        delta = (birth - sample["filetime"]) * hz
        start, end = sample["qpc"]
        limits.append((start + delta // 10_000_000 - 1, end - (-delta // 10_000_000) + 1))
    lo = max(launch[0], *(r[0] for r in limits))
    hi = min(launch[1], *(r[1] for r in limits))
    require(lo <= hi, "FILETIME/QPC bridge discontinuity or process outside launch")
    return lo, hi

def sized(bounds):
    return isinstance(bounds, dict) and bounds.get("width", 0) > 0 and bounds.get("height", 0) > 0

def elapsed(point, origin, hz):
    lower = max(0, point[0] - origin[1]) * 1000 / hz
    upper = max(0, point[1] - origin[0]) * 1000 / hz
    return [round(lower, 4), round(upper, 4)]

def clock_sample():
    require(os.name == "nt", "Windows QPC required")
    from ctypes import WinDLL, byref, c_int64
    kernel = WinDLL("kernel32", use_last_error=True)
    frequency, start, utc, end = (c_int64() for _ in range(4))
    require(kernel.QueryPerformanceFrequency(byref(frequency)) and
            kernel.QueryPerformanceCounter(byref(start)), "Windows QPC failed")
    kernel.GetSystemTimePreciseAsFileTime(byref(utc))
    require(kernel.QueryPerformanceCounter(byref(end)), "Windows QPC failed")
    return {"frequency": frequency.value, "qpc": [start.value, end.value], "filetime": utc.value}

def digest(raw):
    return hashlib.sha256(raw).hexdigest().upper()

def json_new(path, doc):
    with path.open('x', encoding='utf-8') as stream:
        json.dump(doc, stream, indent=2, ensure_ascii=True)
        stream.write('\n')

def plain(path):
    t.require(path == path.resolve(strict=True), 'use a resolved, existing owned path')
    for part in (path, *path.parents):
        t.require(not part.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT, 'redirected fixture path')

def wide(path):
    raw = str(path).encode('utf-16le')
    return [int.from_bytes(raw[index:index + 2], 'little') for index in range(0, len(raw), 2)]

def seed(case, scenario):
    plain(case.parent)
    case.mkdir()
    folder, local, roaming, temp = (case / sub for sub in ('workspace', 'local', 'roaming', 'temp'))
    for directory in (folder, local, roaming, temp):
        directory.mkdir()
    recovery = local / 'texzi/recovery'
    recovery.mkdir(parents=True)
    json_new(recovery.parent / 'settings.json', {'version': 1, 'user': {
        'files.autoSave': 'afterDelay', 'session.restoreOnStartup': True}, 'folders': {}})
    (folder / B).write_bytes(NEIGHBOR)
    old = None
    if scenario != 'blank-window':
        old = TEXT if scenario == 'small-workspace' else b''
        (folder / A).write_bytes(old)
        names = (A, B) if scenario == 'small-workspace' else (A,)
        tabs = [{'id': i, 'path': wide(folder / name), 'view': {
            'rich': False, 'selection': [[[0, 0]], 0], 'scroll': [0, 0]}, 'draft': None, 'blank': None}
            for i, name in enumerate(names, 1)]
        json_new(recovery / '900000087.json', {'version': 1, 'folder': wide(folder), 'sidebar': False,
                 'sidebar_width': 240, 'tabs': tabs, 'active': 1, 'split': None, 'placement': None})
    report = {'scenario': scenario, 'settingsSha256': t.sha(recovery.parent / 'settings.json'),
              'recoverySha256': t.sha(recovery / '900000087.json') if old is not None else None,
              'selectedFile': A if old is not None else None,
              'oldSha256': digest(old) if old is not None else None,
              'goldenSha256': digest(STROKE.encode() + old) if old is not None else None,
              'neighborSha256': digest(NEIGHBOR), 'sourceBytes': len(old) if old is not None else None,
              'env': {'LOCALAPPDATA': str(local), 'APPDATA': str(roaming), 'TEMP': str(temp), 'TMP': str(temp)}}
    json_new(case / 'seed.json', report)
    return report

def file_read(path):
    """Same-handle bytes and NTFS identity, with read/write/delete sharing."""
    plain(path.parent)
    t.require(path.name in (A, B), 'only the two synthetic fixture names are allowed')
    kernel = C.WinDLL('kernel32', use_last_error=True)
    kernel.CreateFileW.argtypes = (W.LPCWSTR, W.DWORD, W.DWORD, C.c_void_p, W.DWORD, W.DWORD, W.HANDLE)
    kernel.CreateFileW.restype = W.HANDLE
    kernel.GetFileInformationByHandleEx.argtypes = (W.HANDLE, C.c_int, C.c_void_p, W.DWORD)
    kernel.GetFileInformationByHandleEx.restype = W.BOOL

    class FileId(C.Structure):
        _fields_ = (('volume', C.c_uint64), ('identifier', C.c_ubyte * 16))

    handle = kernel.CreateFileW(str(path), 0x80000000, 7, None, 3, 0x00200000, None)
    if handle == C.c_void_p(-1).value:
        error = C.get_last_error()
        if error in (2, 3, 32, 33):
            return {'unavailable': error}
        raise C.WinError(error)
    with os.fdopen(msvcrt.open_osfhandle(handle, os.O_RDONLY | os.O_BINARY), 'rb') as stream:
        actual = FileId()
        t.require(kernel.GetFileInformationByHandleEx(handle, 18, C.byref(actual), C.sizeof(actual)),
                  'FileIdInfo unavailable')
        t.require(not os.fstat(stream.fileno()).st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT,
                  'redirected fixture file')
        raw = stream.read(4096)
        t.require(len(raw) < 4096, 'not the owned short fixture')
    return {'path': str(path), 'size': len(raw), 'sha256': digest(raw),
            'tailSha256': digest(raw[1:]), 'firstByte': raw[:1].hex().upper(),
            'volume': f'{actual.volume:016X}', 'fileId': bytes(actual.identifier).hex().upper()}

def disk_sample(directory):
    plain(directory)
    report = t.parse(directory.parent / 'seed.json')
    t.require(directory.name == 'workspace' and report['scenario'] in SCENARIOS
              and report['env']['LOCALAPPDATA'] == str(directory.parent / 'local')
              and report['neighborSha256'] == digest(NEIGHBOR), 'not a seeded private workspace')
    first = t.clock_sample()
    rows = [file_read(directory / filename) for filename in (A, B)]
    last = t.clock_sample()
    t.require(first['frequency'] == last['frequency'], 'disk clock changed')
    return {'qpc': [first['qpc'][0], last['qpc'][1]], 'frequency': first['frequency'], 'a': rows[0], 'b': rows[1]}

def ready_payload(scene, scenario, before):
    old = TEXT if scenario == 'small-workspace' else b''
    t.require(scenario in ('small-workspace', 'empty-named') and scene.get('sinkEmpty')
              and scene.get('caretAtStart') and (scene.get('beforeBody') or scenario == 'empty-named')
              and not scene.get('afterBody'), 'named Source sink and pre-edit anchor not uniquely established')
    t.require(before['a'].get('sha256') == digest(old) and before['b'].get('sha256') == digest(NEIGHBOR),
              'fresh disk baseline mismatch')
    return {'command': 'set-value', 'args': {'ref_id': scene['sink'], 'text': STROKE}}

def exact_disk(before, row, stable, scenario):
    old = TEXT if scenario == 'small-workspace' else b''
    desired = STROKE.encode() + old
    a = row['a']
    return (a == stable['a'] and row['b'] == stable['b'] == before['b']
            and a.get('path') == before['a']['path'] and a.get('volume') == before['a']['volume']
            and bool(a.get('fileId')) and a.get('size') == len(desired)
            and a.get('sha256') == digest(desired) and a.get('tailSha256') == digest(old)
            and a.get('firstByte') == '7E')

t = SimpleNamespace(require=require,sha=sha,parse=parse,clock_sample=clock_sample)

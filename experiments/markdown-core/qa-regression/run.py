"""No cargo or shell. Python >=3.11. Use a frozen workbench libtest and a fresh output."""
import argparse
from pathlib import Path
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from links import bindings
from scope import NAMES, SEEDS, GENERATORS, all_groups

def digest(path):
    with path.open('rb') as fp:
        return hashlib.file_digest(fp, 'sha256').hexdigest()

def dump(path, data):
    with path.open('x',encoding='utf8',newline='\n') as f:
        json.dump(data,f,indent=2,ensure_ascii=False)

def check(p):
    if any(x.is_symlink() or (x.exists() and getattr(x.lstat(),'st_file_attributes',0)&1024)
           for x in (p,*p.parents)):
        raise ValueError(p)

def named(out, exe, env, cwd, g):
    names = (HERE/('names.txt' if g=='named' else g+'.txt')).read_text('utf8').splitlines()
    assert len(names)==len(set(names))==NAMES[g] and all(re.fullmatch('[A-Za-z0-9_:]+',n) for n in names)
    listing = (out/'list.log').read_bytes()
    listed=listing.decode().splitlines()
    assert all(listed.count(n+': test')==1 for n in names)
    directory=out/g
    directory.mkdir()
    dump(directory/'exact.json',names)
    for i in range(0,len(names),48):
        group = names[i:i+48]
        dest=directory/str(i)
        dest.mkdir()
        with (dest/'stdout.log').open('xb') as stdout,(dest/'stderr.log').open('xb') as stderr:
            result = subprocess.run([exe,'--test-threads=1','--nocapture','--exact',*group],
                                    cwd=cwd,env=env,stdout=stdout,stderr=stderr,timeout=900)
        dump(dest/'result.json',dict(names=group,exit=result.returncode))
        print('component',i,len(group),result.returncode,flush=True)

def main():
    if not __debug__:
        raise RuntimeError('Run without -O')
    ap=argparse.ArgumentParser()
    ap.add_argument('--exe',type=Path,required=True)
    ap.add_argument('--sha',help='SHA256 of supplied fixed test executable')
    ap.add_argument('--out',type=Path,required=True)
    ap.add_argument('--scratch',type=Path,help='fresh temporary root (defaults to OUT/scratch)')
    ap.add_argument('--groups',nargs='+',help='only run selected groups')
    a=ap.parse_args()
    out=a.out.absolute()
    scratch=(a.scratch or out/'scratch').absolute()
    for p in [out,a.exe.absolute(),scratch]:
        check(p)
    assert not out.exists() and not scratch.exists() and not out.is_relative_to(scratch)
    sha=digest(a.exe)
    if a.sha:
        assert sha==a.sha.lower()
    data=json.loads((HERE/'baseline.json').read_bytes())
    allowed=all_groups(data)
    groups=a.groups or allowed
    assert len(set(groups))==len(groups) and set(groups)<=set(allowed)
    if 'bindings' in groups:
        assert groups.index('links')<groups.index('bindings')
    out.mkdir(parents=True)
    scratch.mkdir(parents=True)
    exe=scratch/'tests.exe'
    shutil.copyfile(a.exe,exe)
    assert digest(exe)==sha
    env={k:v for k,v in os.environ.items() if not k.upper().startswith('TEXZI_')}
    for k in ['TEMP','TMP','TMPDIR','LOCALAPPDATA','APPDATA','USERPROFILE','XDG_CONFIG_HOME']:
        (scratch/k).mkdir()
        env[k]=str(scratch/k)
    listing=subprocess.check_output([exe,'--list'],env=env,cwd=scratch,timeout=60)
    (out/'list.log').write_bytes(listing)
    names=listing.decode().splitlines()
    for name in groups:
        if name not in NAMES:
            leaf='replay' if name=='syntax-actions' else 'sequence'
            assert names.count('quiet_input_tests::syntax_matrix::'+leaf+': test')==1
    runner=out/'run-matrix.py'
    shutil.copyfile(HERE.parent.parent/'quiet-input'/'run-matrix.py',runner)
    proof=dict(input=str(a.exe.absolute()),copy=str(exe),sha=sha,runner=digest(runner),groups=groups)
    dump(out/'before.json',proof)
    with (out/'progress.ndjson').open('x') as progress:
        for name in groups:
            if name in NAMES:
                named(out,exe,env,scratch,name)
                continue
            if name=='bindings':
                src=out/'bindings.json'
                dump(src,list(bindings(out)))
            elif name in GENERATORS:
                src=out/(name+'.json')
                dump(src,list(GENERATORS[name]()))
            elif name in SEEDS:
                src=HERE/'seeds'/(name+'.json')
            else:
                src=HERE/'seeds'/(name+'.json')
                assert digest(src)==data[name]['sha']
            cmd=[sys.executable,'-I','-B','-X','utf8',str(runner),'--exe',str(exe),
                 '--cases',str(src),'--out',str(out/name)]
            with (out/(name+'.out')).open('xb')as stdout,(out/(name+'.err')).open('xb')as stderr:
                run=subprocess.run(cmd,env=env,cwd=scratch,stdout=stdout,stderr=stderr)
            summary=json.loads((out/name/'summary.json').read_bytes())
            assert summary['binarySha256']==sha and summary['casesSha256']==digest(src)
            rec=dict(group=name,exit=run.returncode,counts=summary['outcomes'])
            progress.write(json.dumps(rec)+'\n')
            progress.flush()
            print(rec,flush=True)
    assert digest(a.exe)==digest(exe)==sha
    dump(out/'finished.json',dict(proof,complete=True))
    return subprocess.call([sys.executable,'-I','-B','-X','utf8',str(HERE/'audit.py'),
                            str(out),'--out',str(out/'report'),'--expect',*groups],env=env,cwd=scratch)

if __name__=='__main__':
    try:
        sys.exit(main())
    except Exception as error:
        print('Incomplete:',repr(error),file=sys.stderr)
        sys.exit(2)

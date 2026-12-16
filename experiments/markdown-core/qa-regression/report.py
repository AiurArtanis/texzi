"""Offline report. Only captured JSON and relative log links, no network assets."""
from collections import Counter, defaultdict
from pathlib import Path
import json
import os

DIFF = {
    'P0-FENCE-LIVE-BACKSPACE': '探针只注入反引号，末符转义。此探针未发退格。',
    'P0-FENCE-KEYS': '按键形成带结束符的围栏。',
    'P0-UL-LIVE-BACKSPACE': '项目内保留转义的连字符和空格实体。探针未发退格。',
    'P0-EMPTY-PARAGRAPH-CONTROL': '空段按两个换行分隔。',
    'P0-CROSS-LINK-BACKSPACE': '保留左端粗体闭合符。',
    'P0-SLASH-NO-MATCH': '未命中命令，回车建立新段。',
    'P0-CALLOUT-LITERAL': '空格按实体保存，需区别输入文本和真实对象。',
    'MD02-atx-empty': '空标题边界的退格降段、删除并段或行首录入。见相邻标题的空格实体。',
    'MD07-rule': '直接输入另起段落，左移后键入替换分隔线。单次删除仅选中。',
    'MD10-atom-cross': '跨单元格替换保留两列，左格置空，右格写 q。',
    'X01-MARKS': '跨标记替换保留粗体边界和右端代码。',
    'h2-0': '额外调查。无既有行尾，首次写换行采用 CRLF。',
    'h2-11': '额外调查。无既有行尾，首次写换行采用 CRLF。',
}

def render(out, rows, summary):
    payload=[]
    coverage=defaultdict(Counter)
    for r in rows:
        row=dict(r)
        path=Path(row['path']).absolute()
        row['link']=Path(os.path.relpath(path,out)).as_posix()
        if r['group']=='syntax-actions':
            coverage[r['case'].split('-')[0]][r['outcome']]+=1
        row['compare']=('原盘面差异' if row.get('baseline')=='mismatch' and row['group'] in ('qa-literal','syntax-actions') else
                        '另查行尾' if row.get('baseline')=='mismatch' and row['group']=='h2' else
                        '原拒写转写入' if row.get('transition') else '其他')
        row['note']=('旧字面拼接预期会改网址。实际改了显示文字，目标、邻文和历史已另核。'
                     if row.get('transition') and row['case']=='MD08-auto' and not row['errors'] else
                     '旧件拒绝，本件已写入' if row.get('transition') else
                     DIFF.get(row['case'],'') if row['outcome']=='mismatch' else '')
        row['bucket']=('需复查' if row['errors'] else
                       '独立判据通过' if row.get('transition') and row.get('exit') else
                       '历史观察' if row.get('exit') else
                       '保护' if row['outcome']=='protected-unchanged' else
                       '选择' if row['outcome']=='selection-only' else '通过')
        payload.append(row)
    body=json.dumps([payload,summary,coverage],ensure_ascii=False).replace('<','\\u003c')
    link = ''
    side = out.parent.parent / 'objects'
    if (side/'index.html').is_file() and (side/'verified.json').is_file():
        receipt = json.loads((side/'verified.json').read_bytes())
        if receipt['before']['sha'] == summary['sha']:
            link = '<p><a href="../../objects/index.html">同映像源码原位与对象编辑补验</a>（单独计数，不改变原调查）</p>'
    (out/'index.html').write_text(PAGE.replace('@@OBJECTS@@',link).replace('@@DATA@@',body),'utf8')

PAGE="""<!doctype html><html lang="zh"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Texzi · Markdown 回归</title>
<style>
*{box-sizing:border-box}body{font:15px/1.55 system-ui;color:#202d40;background:#f7f8fa;margin:2%}
h1{font-size:26px;margin-bottom:6px}small{color:#576270;overflow-wrap:anywhere}
input,select,button{font:inherit;border:1px solid #ccd3da;border-radius:5px;padding:.35em;background:white;margin:.2em}
table{width:100%;border-collapse:collapse;background:white}td,th{padding:7px;text-align:left;vertical-align:top;border-bottom:1px solid #e4e7ea;overflow-wrap:anywhere}
th{background:#e8eef6;font-size:14px}nav{padding:6px;background:#f7f8fa;position:sticky;top:0}
pre{white-space:pre-wrap;overflow-wrap:anywhere;font-size:13px;margin:0}a{color:#1557a0}
.warn{color:#b24a17}.bad{color:#b91631}summary{cursor:pointer;padding:.5em 0}
#main{table-layout:fixed}#main td:first-child{width:24%}#main td:nth-child(2){width:19%}#main td:last-child{width:26%}
</style>
<h1>Markdown 编辑回归</h1><b id="total"></b><br><small id="hash"></small>
@@OBJECTS@@
<p>“历史观察”含旧盘面差异、无法定位、拒绝和未见编辑。“独立判据通过”另查目标与原文，保留原始非零退出。保护与仅选择单列。
组件项链接整组记录，按全名查找。保存点按实际捕获计数。换行用转义表示，未采集显示“—”。</p>
<details><summary>按语法查普通位置调查（点行首编号筛选）</summary><table id="coverage"></table></details>
<nav><input type="search" placeholder="编号、动作或断言" id="q">
<select id="compare"><option value="">对照基线</option></select>\n<select id="group"><option value="">所有组</option></select>
<select id="kind"><option value="">所有动作</option></select>
<select id="bucket"><option value="">所有结论</option></select>
<select id="result"><option value="">所有结果</option></select>
<button id="prev">上一页</button><span id="count"></span><button id="next">下一页</button></nav>
<table id="main"><tbody id="body"></tbody></table>
<script>
const [rows,meta,cov]=@@DATA@@;
const $=s=>document.getElementById(s);
function add(parent,tag,text,cls=''){let el=document.createElement(tag);el.textContent=text;el.className=cls;parent.append(el);return el}
$('total').textContent='退出码 '+meta.code+'　'+rows.length+' 条　'+meta.checks+' 个盘面检查点　需复查 '+meta.issues+'　历史观察 '+meta.legacy_observations+'（含未定位 '+meta.not_mapped+'）　原拒写转写入 '+meta.recovered+'（含另验目标 '+meta.accepted_literal_differences+'）';
$('hash').textContent='测试映像 SHA-256  '+meta.sha;
let headers=[...new Set(Object.values(cov).flatMap(x=>Object.keys(x)))];
let tr=add($('coverage'),'tr','');for(let x of ['编号',...headers])add(tr,'th',x);
for(let [k,v] of Object.entries(cov)){tr=add($('coverage'),'tr','');
add(add(tr,'td',''),'button',k).onclick=()=>{$('q').value=k+'-';$('group').value='syntax-actions';for(let id of ['kind','bucket','result','compare'])$(id).value='';show(0)};
for(let h of headers)add(tr,'td',v[h]||0)}
const filters={compare:'compare',group:'group',kind:'action',bucket:'bucket',result:'outcome'};
for(let [id,key] of Object.entries(filters)){for(let value of [...new Set(rows.map(r=>r[key]))].sort())add($(id),'option',value).value=value;$(id).onchange=()=>show(0)}
let page=0;
function show(n){
let q=$('q').value.toLowerCase();
let data=rows.filter(r=>Object.entries(filters).every(([id,key])=>!$(id).value||$(id).value===r[key])&&[r.case,r.action,r.note,r.first,r.errors,r.keys,r.status,r.transition].join(' ').toLowerCase().includes(q));
page=Math.max(0,Math.min(n,Math.ceil(data.length/60)-1));
$('count').textContent='第 '+(page+1)+' 页 · '+data.length+' 条';
let tb=$('body');tb.replaceChildren();let head=add(tb,'tr','');
for(let title of ['用例 / 原件','动作 / 结论','编辑前 → 编辑后','判据及差异'])add(head,'th',title);
for(let r of data.slice(page*60,page*60+60)){let tr=add(tb,'tr','');let t=add(tr,'td','');
add(t,'small',r.group+' '+(r.eol||'')+(r.level?' ×'+r.level:''));add(t,'div',r.case);
add(t,'a','原日志').href=r.link;
if(r.action==='component')add(t,'a',' · 诊断').href=r.link.replace('stdout.log','stderr.log');
t=add(tr,'td','');add(t,'b',r.bucket,r.errors.length?'bad':r.exit?'warn':'');
add(t,'div',r.keys||r.action);add(t,'small',r.outcome+' · 盘面 '+r.checks+(r.exit==null?'':' · exit '+r.exit));
t=add(tr,'td','');for(let value of [r.before,r.after])add(t,'pre',value==null?'—':JSON.stringify(value));
t=add(tr,'td','');add(t,'b',r.errors.join(' / '),'bad');add(t,'div',r.note||r.status?.[0]||'');if(r.diskBefore!=null&&r.diskAfter!=null){let d=add(t,'details','');add(d,'summary','初稿（据种子还原）与实际保存');for(let v of [r.diskBefore,r.diskAfter])add(d,'pre',JSON.stringify(v))}if(r.first){let d=add(t,'details','');add(d,'summary','首断言');add(d,'pre',r.first)}
}}
$('q').oninput=()=>show(0);$('prev').onclick=()=>show(page-1);$('next').onclick=()=>show(page+1);show(0)
</script></html>"""

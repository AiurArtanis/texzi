import assert from 'node:assert/strict';

const numbers = s => (s.match(/-?[\d.]+/g) || []).map(Number);
function progress(t, curve) {
  if (curve === 'linear') return t;
  const [x, y, a, b] = curve === 'ease-out' ? [0,0,.58,1] :
    curve === 'ease-in-out' ? [.42,0,.58,1] : numbers(curve);
  assert(Number.isFinite(b), curve);
  const bezier = (p,q,u) => 3*(1-u)**2*u*p + 3*(1-u)*u*u*q + u**3;
  let lo = 0, hi = 1;
  for (let i = 0; i < 20; i++) {
    const u = (lo + hi) / 2;
    if (bezier(x,a,u) < t) lo = u;
    else hi = u;
  }
  return bezier(y,b,lo);
}

// The native path parser doesn't normalize pathLength. Measure the pinned
// absolute coordinates, subdividing the two curved command arrows.
function length(tag) {
  if (tag.startsWith('<line')) {
    const [x,y,a,b] = [...tag.matchAll(/[xy][12]="([\d.]+)"/g)].map(m => +m[1]);
    return Math.hypot(a-x,b-y);
  }
  let x = 0, y = 0, sum = 0;
  const step = (a,b) => { sum += Math.hypot(a-x,b-y); x=a; y=b; };
  for (const [,op,args] of tag.match(/ d="([^"]+)"/)[1].matchAll(/([A-Za-z])([^A-Za-z]*)/g)) {
    const [a,b,c,d,e,f] = numbers(args);
    if (op === 'M') { x=a; y=b; }
    else if (op === 'H') step(a,y);
    else if (op === 'V') step(x,a);
    else if (op === 'L') step(a,b);
    else {
      assert.equal(op,'C');
      const X=x, Y=y;
      for (let i=1; i<=32; i++) {
        const u=i/32, v=1-u;
        step(v**3*X+3*v*v*u*a+3*v*u*u*c+u**3*e,v**3*Y+3*v*v*u*b+3*v*u*u*d+u**3*f);
      }
    }
  }
  return sum;
}

function sample(track, t, tag) {
  const { keys, origin, curve } = track;
  const end = keys.findIndex(k => k.at >= t);
  if (end < 1) return '';
  const l = keys[end-1], r = keys[end];
  const u = progress((t-l.at)/(r.at-l.at), l['animation-timing-function'] || curve);
  const mix = (a,b) => +(a*(1-u)+b*u).toFixed(4);
  let attrs = '';
  if (l.transform) {
    const next = numbers(r.transform);
    let tf = l.transform.replace(/-?[\d.]+(?:px|deg)?/g, n => mix(parseFloat(n),next.shift() ?? 0))
      .replace(/translateX\(([^)]+)\)/g,'translate($1 0)').replace(/translateY\(([^)]+)\)/g,'translate(0 $1)')
      .replace(/scaleX\(([^)]+)\)/g,'scale($1 1)').replace(/scaleY\(([^)]+)\)/g,'scale(1 $1)');
    if (origin) {
      const [x,y] = origin;
      tf = 'translate('+x+' '+y+') '+tf+' translate('+(-x)+' '+(-y)+')';
    }
    assert(!tf.includes('NaN'), tf);
    attrs += ' transform="'+tf+'"';
  }
  if (l.opacity) attrs += ' opacity="'+mix(+l.opacity,+r.opacity)+'"';
  if (l['stroke-dashoffset']) {
    const n = length(tag);
    assert(n > 0, tag);
    const offset = mix(+l['stroke-dashoffset'],+r['stroke-dashoffset']);
    attrs += ' stroke-dasharray="'+n+'" stroke-dashoffset="'+(n*offset/100)+'"';
  }
  return attrs;
}

export function lineStrip(css, source, id) {
  const tracks = new Map(), origins = new Map();
  for (const [,sel,decl] of css.matchAll(/([^{}]+)\{([^{}]+)\}/g)) {
    const origin = decl.match(/transform-origin:\s*([^;]+)/);
    const anim = decl.match(/animation:\s*([\w-]+) calc\((\d+)ms .*?\)\)\s*([^;]+?) forwards/);
    if (!origin && !anim) continue;
    for (const selector of sel.split(',')) {
      const cls = selector.trim().match(/\.(tx-[\w-]+)$/)?.[1];
      if (!cls || !source.includes(cls)) continue;
      if (origin) origins.set(cls,numbers(origin[1]));
      if (!anim) continue;
      const keys = [];
      const body = css.match(new RegExp('@keyframes '+anim[1]+'\\s*\\{((?:[^{}]|\\{[^{}]*\\})*)\\}'))[1];
      for (const [,at,props] of body.matchAll(/([\d%,.\s]+)\{([^}]+)\}/g)) {
        const fields = Object.fromEntries([...props.matchAll(/([\w-]+):\s*([^;]+)/g)].map(m => m.slice(1)));
        for (const pct of numbers(at)) keys.push({at:pct/100,...fields});
      }
      keys.sort((a,b) => a.at - b.at);
      const [,curve,delay] = anim[3].match(/^(.*?)(?:\s+(\d+)ms)?$/);
      tracks.set(cls,{ keys, duration:+anim[2], delay:+(delay || 0), curve });
    }
  }
  let duration = 0;
  const parts = source.split(/(<[^>]+ data-track="[^"]+"[^>]*>)/).map(tag => {
    const classes = tag.match(/ data-track="([^"]+)"/)?.[1].split(' ') || [];
    const plain = tag.replace(/ data-track="[^"]+"/,'');
    const cls = classes.find(name => tracks.has(name));
    if (!cls) return () => plain;
    const track = tracks.get(cls);
    track.origin = origins.get(cls);
    duration = Math.max(duration, track.delay + track.duration);
    // CSS holds a delayed part in its resting pose until its own start.
    return ms => ms <= track.delay || ms >= track.delay + track.duration ? plain :
      plain.replace(/^<[\w-]+/, name => name + sample(track,(ms-track.delay)/track.duration,plain));
  });
  assert(duration > 0, id);
  const last = Math.ceil(duration*.06);
  const frames = Array.from({length:last+1},(_,i) => parts.map(fn => fn(i*duration/last)).join(''));
  assert(new Set(frames).size >= 3, id + ' motion collapsed');
  const strips = [[duration,...frames]];
  // The chevron hover lives on the path. Activation rotates its parent,
  // independently, so the active hover must retain the parent's rotation.
  if (id === 'chevron-down' || id === 'chevron-right') {
    const cls = id === 'chevron-down' ? 'tx-chev-d-flip' : 'tx-chev-r-flip';
    const degrees = id === 'chevron-down' ? 180 : 90;
    assert(css.includes('.tx-trigger.is-active .'+cls+' { transform: rotate('+degrees+'deg); }'));
    const rule = css.match(/\.tx-chev-d-flip, \.tx-chev-r-flip\s*\{([^}]+)\}/)[1];
    assert(rule.includes('transform-origin: 12px 12px;'));
    const [,ms,curve] = rule.match(/transition: transform calc\((\d+)ms .*?\) (cubic-bezier\([^)]+\))/);
    const rotate = (frame, t) => t === 0 ? frame :
      frame.replace(/<g\s*>/, '<g transform="rotate(' + +(degrees*t).toFixed(5) + ' 12 12)">');
    strips.push([duration,...frames.map(frame => rotate(frame,1))]);
    const steps = Math.ceil(+ms*.06);
    for (const activate of [true,false]) {
      strips.push([+ms,...Array.from({length:steps+1},(_,i) => {
        const t = i === 0 ? 0 : i === steps ? 1 : progress(i/steps,curve);
        return rotate(frames[0],activate ? t : 1-t);
      })]);
    }
  }
  return {svg:frames[0],frames:strips.map(strip => strip.join('\n')).join('\n\n')+'\n'};
}

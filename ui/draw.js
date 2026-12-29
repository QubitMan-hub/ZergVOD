// Drawing on the video: arrows, zones, roles and calls, kept with the recording.

const Ink = (() => {
  const INK = {ally: '#3fa9ff', enemy: '#ff4d4d', call: '#ffd34d', white: '#ffffff'};
  const INK_NAME = {ally: 'Ally', enemy: 'Enemy', call: 'Call', white: 'White'};
  const GLYPH = {
    shield: 'M12 2.5 20 6v5.5c0 5-3.4 8.6-8 10.5-4.6-1.9-8-5.5-8-10.5V6z',
    plus: 'M9.5 3h5v6.5H21v5h-6.5V21h-5v-6.5H3v-5h6.5z',
    sword: 'M21 3v4.5L11.5 17l-1.7-1.7-2.3 2.3 1.4 1.4-1.6 1.6-1.4-1.4L3.6 21.5 2.5 20.4l2.3-2.3-1.4-1.4 1.6-1.6 1.4 1.4 2.3-2.3L7 12.5 16.5 3z',
    star: 'M12 2.5l2.9 6 6.6.9-4.8 4.6 1.2 6.5L12 17.4l-5.9 3.1 1.2-6.5-4.8-4.6 6.6-.9z',
    crown: 'M2.5 7.5l5 4L12 4l4.5 7.5 5-4-2 12h-15z',
    target: 'M12 1.5a10.5 10.5 0 1 0 0 21 10.5 10.5 0 1 0 0-21zm0 4a6.5 6.5 0 1 1 0 13 6.5 6.5 0 1 1 0-13zm0 4a2.5 2.5 0 1 0 0 5 2.5 2.5 0 1 0 0-5z'
  };
  const ROLES = {
    tank: {label: 'Tank', fill: '#3b7ddd', g: 'shield', def: 'Frontline. Opens the fight with crowd control (stuns, roots, knock-ups) and soaks damage so the group can follow up.'},
    healer: {label: 'Healer', fill: '#22a55a', g: 'plus', def: 'Keeps the party alive. Divers go for them first, so peel and stay in their range.'},
    dps: {label: 'DPS', fill: '#d9483b', g: 'sword', def: 'Damage. Follows the engage and bombs or focuses the called target.'},
    support: {label: 'Support', fill: '#9b5de5', g: 'star', def: 'Utility: shields, purges, cleanses and buffs (Locus, Oathkeepers, Rootbound...). Times cooldowns with the engage.'},
    caller: {label: 'Caller', fill: '#d4a514', g: 'crown', def: 'Shotcaller. Picks the engage, the targets and when to reset.'},
    focus: {label: 'Focus', fill: '#c81e1e', g: 'target', def: 'Kill target. Everyone puts damage on this player.'}
  };
  const ZONES = {
    danger: {label: 'Danger', c: '#ff4d4d', def: 'Enemy AoE or bomb landing here. Get out or don\'t walk in.'},
    bomb: {label: 'Bomb', c: '#ff8a3d', def: 'Drop your burst AoE here, on the clumped enemy right after the engage lands.'},
    stack: {label: 'Stack', c: '#4ade80', def: 'Clump up here, inside healer range and group shields.'},
    hold: {label: 'Hold', c: '#3fa9ff', def: 'Hold this spot. Don\'t chase past it.'}
  };
  const ARROWS = {
    move: {label: 'Move', w: .55, def: 'Rotate or reposition the group this way.'},
    engage: {label: 'Engage', w: 1, def: 'Tanks go in with crowd control; everyone follows up on the lock.'},
    kite: {label: 'Kite', w: .55, dash: [2.4, 1.6], def: 'Back off while dealing damage. Keep your distance from melee.'},
    route: {label: 'Route', def: 'The path to take. Follows your mouse.'}
  };
  const CALLS = {
    Engage: 'Tanks open with crowd control. Follow it immediately.',
    Bomb: 'Everyone dumps burst AoE into the clumped group, usually on the tank lock.',
    Focus: 'All damage on one called target.',
    Peel: 'Protect your backline: CC or chase off divers on your healers and DPS.',
    Dive: 'Go past their frontline onto the enemy backline.',
    Kite: 'Back off while dealing damage; don\'t let melee catch you.',
    Reset: 'Pull back, regroup and wait for cooldowns before going again.',
    Disengage: 'Break off the fight and leave.',
    Stack: 'Clump up for heals and shields.',
    Spread: 'Spread out so one bomb can\'t hit everyone.',
    Purge: 'Strip the enemy\'s buffs: shields, heals over time, resistances.',
    'Hold CDs': 'Don\'t use key cooldowns yet; wait for the call.'
  };
  const TOOLS = [
    ['pen', 'Pen', 'M4 20l3.5-.8L19 7.7 16.3 5 4.8 16.5zM14.5 6.8l2.7 2.7'],
    ['arrow', 'Arrow', 'M5 19 19 5M10 5h9v9'],
    ['zone', 'Zone', 'M12 3a9 9 0 1 0 .01 0M12 9.5a2.5 2.5 0 1 0 .01 0'],
    ['role', 'Role', 'M12 3 19 6v5c0 4.4-3 7.8-7 9.6C8 18.8 5 15.4 5 11V6z'],
    ['call', 'Call', 'M3.5 6.5h12l5 5.5-5 5.5h-12z'],
    ['eraser', 'Eraser', 'M8.5 20H20M4.6 15.4l9.8-9.8 5 5L13 17l-3 3H8.6l-4-4z']
  ];
  const UNDO = 'M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11';
  const gIcon = (r, team) => `<svg class="g" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="11" fill="${ROLES[r].fill}" stroke="${team === 'enemy' ? INK.enemy : '#fff'}" stroke-width="2"/><path d="${GLYPH[ROLES[r].g]}" fill="#fff" fill-rule="evenodd" transform="translate(5.5 5.5) scale(.54)"/></svg>`;
  const paths = {};
  const P2 = k => paths[k] || (paths[k] = new Path2D(GLYPH[k]));
  const PEN = .65;
  const HOW = {pen: 'Drag to draw', arrow: 'Drag to draw', zone: 'Drag out from the center', role: 'Click to place. Red makes it an enemy.', call: 'Click to place', eraser: 'Click a drawing to remove it'};

  // Nothing may be drawn or saved before the saved drawings are here, or it would replace them.
  let loaded = false;
  let marks = [], edit = null, on = false, tool = 'pen', ink = 'ally';
  const pick = {arrow: 'engage', zone: 'bomb', role: 'tank', call: 'Bomb'};
  let live = null, undo = [], redo = [], prevT = 0, skipHit = null, armed = false, saveTimer = 0;
  let v, pl, cv, g, W = 0, H = 0, R = {x: 0, y: 0, w: 1, h: 1}, ro;

  function attach() {
    v = $('#v'); pl = $('#pl'); cv = $('#ink'); g = cv.getContext('2d');
    loaded = false; marks = [];
    on = false; edit = null; live = null; skipHit = null; armed = false; prevT = 0; clearTimeout(saveTimer);
    if (ro) ro.disconnect(); ro = new ResizeObserver(fit); ro.observe(pl);
    ['loadedmetadata', 'seeked', 'pause', 'play'].forEach(e => v.addEventListener(e, show));
    v.addEventListener('timeupdate', () => { if (!on && marks.some(m => m.shapes.length)) show(); });
    v.addEventListener('loadedmetadata', fit);
    v.addEventListener('seeking', () => { prevT = v.currentTime; if (skipHit && Math.abs(v.currentTime - skipHit.t) > 0.1) skipHit = null; });
    v.addEventListener('play', () => { prevT = v.currentTime; arm(); show(); });
    cv.addEventListener('pointerdown', down);
    cv.addEventListener('pointermove', move);
    cv.addEventListener('pointerup', up);
    cv.addEventListener('pointercancel', up);
  }

  // Playback stops on each callout, like a coach pausing the tape.
  const DRAW_HOLD = 3.5, DRAW_FADE = 0.5;
  function arm() { if (!armed && v.requestVideoFrameCallback) { armed = true; v.requestVideoFrameCallback(tick); } }
  function tick(now, md) {
    armed = false;
    const t = md.mediaTime;
    if (!on && !v.paused) {
      if (skipHit && t > skipHit.t + 0.08) skipHit = null;
      const hit = marks.find(m => m !== skipHit && m.shapes.length && m.t > prevT + .01 && m.t <= t + .02);
      if (hit) { skipHit = hit; v.pause(); v.currentTime = hit.t; prevT = hit.t; show(); return; }
      prevT = t;
      if (marks.some(m => m.shapes.length)) show();
    }
    if (!v.paused) arm();
  }

  function fit() {
    const dpr = devicePixelRatio || 1;
    const host = $('#zw') || pl;
    W = host.clientWidth; H = host.clientHeight;
    cv.width = Math.round(W * dpr); cv.height = Math.round(H * dpr);
    const vw = v.videoWidth || 16, vh = v.videoHeight || 9, s = Math.min(W / vw, H / vh);
    R = {x: (W - vw * s) / 2, y: (H - vh * s) / 2, w: vw * s, h: vh * s};
    show();
  }

  const near = () => marks.find(m => m.shapes.length && Math.abs(m.t - v.currentTime) < .35);
  function visibleAt(t) {
    // The newest one that is still up. It stays for 3.5 s and fades at the end.
    let best = null;
    for (const m of marks) {
      if (!m.shapes.length) continue;
      if (t >= m.t - 0.08 && t <= m.t + DRAW_HOLD) {
        if (!best || m.t > best.t) best = m;
      }
    }
    if (!best) return null;
    const rem = best.t + DRAW_HOLD - t;
    const alpha = v.paused ? 1 : Math.max(0, Math.min(1, rem / DRAW_FADE));
    return {m: best, alpha};
  }
  function show() {
    if (!g) return;
    const dpr = devicePixelRatio || 1;
    g.setTransform(dpr, 0, 0, dpr, 0, 0); g.clearRect(0, 0, W, H);
    if (on) {
      if (edit) paint(g, live ? edit.shapes.concat([live]) : edit.shapes, R);
      return;
    }
    const t = v ? v.currentTime : 0;
    const vis = v.paused ? (near() ? {m: near(), alpha: 1} : visibleAt(t)) : visibleAt(t);
    if (vis && vis.alpha > 0.01) {
      g.save();
      g.globalAlpha = vis.alpha;
      paint(g, vis.m.shapes, R);
      g.restore();
    }
  }

  // The same for the screen, pictures and clips.
  function paint(c, shapes, r) {
    const u = r.h / 100, P = p => [r.x + p[0] * r.w, r.y + p[1] * r.h];
    c.save();
    c.lineCap = 'round'; c.lineJoin = 'round';
    for (const s of shapes) {
      c.save();
      c.shadowColor = 'rgba(0,0,0,.55)'; c.shadowBlur = u * .8;
      const col = INK[s.c] || INK.white;
      if (s.k === 'pen' || s.k === 'route') {
        const pts = s.pts.map(P);
        c.strokeStyle = col; c.lineWidth = u * (s.w || .6);
        c.beginPath(); c.moveTo(pts[0][0], pts[0][1]);
        for (let i = 1; i < pts.length - 1; i++) c.quadraticCurveTo(pts[i][0], pts[i][1], (pts[i][0] + pts[i + 1][0]) / 2, (pts[i][1] + pts[i + 1][1]) / 2);
        const e = pts[pts.length - 1]; c.lineTo(e[0], e[1]);
        if (s.k === 'route') {
          c.setLineDash([u * 1.6, u * 1.3]); c.stroke(); c.setLineDash([]);
          let j = pts.length - 1; while (j > 0 && Math.hypot(e[0] - pts[j][0], e[1] - pts[j][1]) < u * 2.5) j--;
          head(c, pts[j], e, u * 2.6, col);
        } else c.stroke();
      } else if (s.k === 'arrow') {
        const a = P(s.a), b = P(s.b), st = ARROWS[s.st] || ARROWS.move, lw = st.w * u, hs = Math.max(u * 2.6, lw * 3);
        const ang = Math.atan2(b[1] - a[1], b[0] - a[0]);
        c.strokeStyle = col; c.lineWidth = lw;
        if (st.dash) c.setLineDash(st.dash.map(x => x * u));
        c.beginPath(); c.moveTo(a[0], a[1]); c.lineTo(b[0] - Math.cos(ang) * hs * .8, b[1] - Math.sin(ang) * hs * .8); c.stroke();
        c.setLineDash([]);
        head(c, a, b, hs, col);
        if (s.st === 'engage') { // A second head: go in hard.
          const m = [b[0] - Math.cos(ang) * hs * 1.1, b[1] - Math.sin(ang) * hs * 1.1];
          head(c, a, m, hs * .85, col);
        }
      } else if (s.k === 'zone') {
        const z = ZONES[s.z] || ZONES.danger, o = P(s.a), rad = s.r * r.h;
        c.fillStyle = z.c + '33'; c.strokeStyle = z.c; c.lineWidth = u * .4;
        if (s.z === 'danger') c.setLineDash([u * 1.4, u]);
        c.beginPath(); c.arc(o[0], o[1], rad, 0, Math.PI * 2); c.fill(); c.stroke(); c.setLineDash([]);
        c.shadowBlur = 0;
        pill(c, z.label.toUpperCase(), o[0], o[1] - rad, u * 1.9, 'rgba(10,10,10,.78)', z.c);
      } else if (s.k === 'role') {
        const ro = ROLES[s.r] || ROLES.dps, p = P(s.p), rad = u * 3;
        c.beginPath(); c.arc(p[0], p[1], rad + u * .55, 0, Math.PI * 2); c.fillStyle = 'rgba(0,0,0,.6)'; c.fill();
        c.shadowBlur = 0;
        c.beginPath(); c.arc(p[0], p[1], rad, 0, Math.PI * 2); c.fillStyle = ro.fill; c.fill();
        c.lineWidth = u * .45; c.strokeStyle = s.team === 'enemy' ? INK.enemy : '#fff'; c.stroke();
        const sc = rad * 1.25 / 24;
        c.translate(p[0] - 12 * sc, p[1] - 12 * sc); c.scale(sc, sc); c.fillStyle = '#fff'; c.fill(P2(ro.g), 'evenodd');
      } else if (s.k === 'call') {
        c.shadowBlur = u * .6;
        pill(c, s.text, P(s.p)[0], P(s.p)[1], u * 2.6, col, s.c === 'enemy' ? '#fff' : '#111');
      }
      c.restore();
    }
    c.restore();
  }
  function head(c, a, b, size, col) {
    const ang = Math.atan2(b[1] - a[1], b[0] - a[0]);
    c.fillStyle = col; c.beginPath(); c.moveTo(b[0], b[1]);
    c.lineTo(b[0] - Math.cos(ang - .45) * size, b[1] - Math.sin(ang - .45) * size);
    c.lineTo(b[0] - Math.cos(ang + .45) * size, b[1] - Math.sin(ang + .45) * size);
    c.closePath(); c.fill();
  }
  function pill(c, text, x, y, fs, bg, fg) {
    c.font = `600 ${fs}px "Segoe UI Variable Text","Segoe UI",sans-serif`;
    const w = c.measureText(text).width + fs * 1.3, h = fs * 1.7;
    c.fillStyle = bg; c.beginPath(); c.roundRect(x - w / 2, y - h / 2, w, h, h / 2); c.fill();
    c.shadowBlur = 0; c.fillStyle = fg; c.textAlign = 'center'; c.textBaseline = 'middle'; c.fillText(text, x, y + fs * .05);
    return [w, h];
  }

  function localXY(e) {
    const cr = cv.getBoundingClientRect();
    return [(e.clientX - cr.left) * (W / Math.max(1, cr.width)), (e.clientY - cr.top) * (H / Math.max(1, cr.height))];
  }
  const norm = e => { const [lx, ly] = localXY(e); return [Math.min(1, Math.max(0, (lx - R.x) / R.w)), Math.min(1, Math.max(0, (ly - R.y) / R.h))]; };
  const px = p => [R.x + p[0] * R.w, R.y + p[1] * R.h];
  function down(e) {
    if (!on || e.button > 0) return;
    cv.setPointerCapture(e.pointerId);
    const p = norm(e);
    if (tool === 'eraser') { live = {k: 'erase'}; erase(e); return; }
    if (tool === 'pen') live = {k: 'pen', c: ink, w: PEN, pts: [p]};
    else if (tool === 'arrow' && pick.arrow === 'route') live = {k: 'route', c: ink, pts: [p]};
    else if (tool === 'arrow') live = {k: 'arrow', st: pick.arrow, c: ink, a: p, b: p};
    else if (tool === 'zone') live = {k: 'zone', z: pick.zone, a: p, r: 0};
    else if (tool === 'role') { commit({k: 'role', r: pick.role, team: ink === 'enemy' ? 'enemy' : 'ally', p}); return; }
    else if (tool === 'call') { commit({k: 'call', text: pick.call, c: ink === 'white' ? 'white' : ink, p}); return; }
    pl.classList.add('inking');
    show();
  }
  function move(e) {
    if (!live) return;
    if (live.k === 'erase') { erase(e); return; }
    const p = norm(e);
    if (live.pts) { const l = live.pts[live.pts.length - 1]; if (Math.hypot((p[0] - l[0]) * R.w, (p[1] - l[1]) * R.h) > 3) live.pts.push(p); }
    else if (live.k === 'arrow') live.b = p;
    else if (live.k === 'zone') live.r = Math.hypot((p[0] - live.a[0]) * R.w, (p[1] - live.a[1]) * R.h) / R.h;
    show();
  }
  function up() {
    pl.classList.remove('inking');
    if (!live) return;
    const s = live; live = null;
    if (s.k === 'erase') return;
    const ok = s.pts ? s.pts.length > 1 : s.k === 'arrow' ? Math.hypot((s.b[0] - s.a[0]) * R.w, (s.b[1] - s.a[1]) * R.h) > 12 : s.r * R.h > 8;
    if (ok) commit(s); else show();
  }
  function commit(s) { snapshot(); edit.shapes.push(s); changed(); }
  function snapshot() { undo.push(JSON.stringify(edit.shapes)); if (undo.length > 100) undo.shift(); redo = []; }
  function erase(e) {
    const [x, y] = localXY(e), u = R.h / 100;
    for (let i = edit.shapes.length - 1; i >= 0; i--) {
      if (hit(edit.shapes[i], x, y, u)) { snapshot(); edit.shapes.splice(i, 1); changed(); return; }
    }
  }
  function hit(s, x, y, u) {
    const d = (p, q) => Math.hypot(p[0] - q[0], p[1] - q[1]), m = [x, y], tol = u * 2;
    const seg = (a, b) => { const l = d(a, b) ** 2; if (!l) return d(m, a); let t = ((x - a[0]) * (b[0] - a[0]) + (y - a[1]) * (b[1] - a[1])) / l; t = Math.max(0, Math.min(1, t)); return d(m, [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]); };
    if (s.pts) { const p = s.pts.map(px); for (let i = 1; i < p.length; i++) if (seg(p[i - 1], p[i]) < tol) return true; return false; }
    if (s.k === 'arrow') return seg(px(s.a), px(s.b)) < tol;
    if (s.k === 'zone') return d(m, px(s.a)) < s.r * R.h + tol;
    if (s.k === 'role') return d(m, px(s.p)) < u * 3.8;
    if (s.k === 'call') { const p = px(s.p); return Math.abs(x - p[0]) < (s.text.length * u * 1.5 + u * 3.4) / 2 + u && Math.abs(y - p[1]) < u * 2.8; }
  }

  function changed() { show(); bar(); clearTimeout(saveTimer); saveTimer = setTimeout(() => save(false), 400); }
  function save(keepalive) {
    clearTimeout(saveTimer);
    if (!cur || !loaded) return;
    const forId = cur.id;
    const keep = marks.filter(m => m.shapes.length).sort((a, b) => a.t - b.t);
    cur.drawings = keep;
    Timeline.render();
    return api('/api/draw?id=' + forId, {method: 'POST', body: JSON.stringify(keep), keepalive: !!keepalive}).catch(e => toast('The drawing is not saved: ' + e.message));
  }

  function enter() {
    if (!loaded || !v || !v.videoWidth) { toast('Wait a moment for the video to load.'); return; }
    Shr.close();
    Pov.close();
    v.pause(); on = true;
    edit = near() || marks.find(m => !m.shapes.length && Math.abs(m.t - v.currentTime) < .3);
    if (!edit) { edit = {t: Math.round(v.currentTime * 1000) / 1000, shapes: []}; marks.push(edit); }
    else if (Math.abs(v.currentTime - edit.t) > .01) v.currentTime = edit.t;
    undo = []; redo = [];
    pl.classList.add('drawing');
    $('#drawbar').hidden = false;
    const b = $('#draw'); if (b) { b.textContent = 'Done'; b.classList.add('primary'); }
    Player.update();
    bar(); show();
  }
  function exit() {
    if (!on) return;
    on = false; live = null;
    marks = marks.filter(m => m.shapes.length); edit = null;
    pl.classList.remove('drawing', 'erase', 'inking');
    const db = $('#drawbar'); if (db) db.hidden = true;
    const b = $('#draw'); if (b) { b.textContent = 'Draw'; b.classList.remove('primary'); }
    Player.update();
    save(); moments(); show();
  }
  const toggle = () => on ? exit() : enter();

  function bar() {
    const box = $('#drawbar'); if (!box || !on) return;
    pl.classList.toggle('erase', tool === 'eraser');
    const none = edit.shapes.length ? '' : 'disabled';
    let h = '<div class="drow">' + TOOLS.map((x, i) => `<button class="tool" data-tool="${x[0]}" aria-pressed="${tool === x[0]}" title="${x[1]} (${i + 1})" aria-label="${x[1]}">${icon(x[2])}</button>`).join('') + '<span class="sep"></span>';
    h += Object.keys(INK).map(k => `<button class="sw" data-ink="${k}" aria-pressed="${ink === k}" title="${INK_NAME[k]}" aria-label="${INK_NAME[k]} color"><i style="background:${INK[k]}"></i></button>`).join('');
    h += `<span class="sep"></span><button class="tool" id="undo" title="Undo (Ctrl+Z)" aria-label="Undo" ${undo.length ? '' : 'disabled'}>${icon(UNDO)}</button>
      <button class="tool" id="clear" title="Remove all of it" aria-label="Remove all of it" ${none}>${icon(ICON.trash)}</button><span class="sub how">${HOW[tool]}</span><span class="grow"></span>
      <button class="tool quiet" id="clipCall" title="A clip that stops on this drawing" ${none}>Clip</button><button class="tool quiet" id="copy" title="The picture with the drawing, for Discord (Ctrl+C)" ${none}>Copy</button></div>`;
    const chips = (obj, key, fmt) => Object.keys(obj).map(k => `<button class="chip" data-pick="${key}" data-v="${esc(k)}" aria-pressed="${pick[key] === k}" title="${esc(obj[k].def || obj[k])}">${fmt ? fmt(k) : ''}${esc(obj[k].label || k)}</button>`).join('');
    const opts = {
      arrow: () => chips(ARROWS, 'arrow'),
      zone: () => chips(ZONES, 'zone', k => `<svg class="g" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="${ZONES[k].c}55" stroke="${ZONES[k].c}" stroke-width="2"/></svg>`),
      role: () => chips(ROLES, 'role', k => gIcon(k, ink === 'enemy' ? 'enemy' : 'ally')),
      call: () => chips(CALLS, 'call') + `<input class="custom" id="custom" maxlength="28" placeholder="Your own call..." value="${CALLS[pick.call] ? '' : esc(pick.call)}" aria-label="Your own call">`
    }[tool];
    if (opts) h += `<div class="drow">${opts()}</div>`;
    box.innerHTML = h;
    box.querySelectorAll('[data-tool]').forEach(b => b.onclick = () => { tool = b.dataset.tool; bar(); });
    box.querySelectorAll('[data-ink]').forEach(b => b.onclick = () => { ink = b.dataset.ink; if (tool === 'eraser') tool = 'pen'; bar(); });
    box.querySelectorAll('[data-pick]').forEach(b => b.onclick = () => { pick[b.dataset.pick] = b.dataset.v; bar(); });
    const own = $('#custom');
    if (own) own.oninput = () => { const x = own.value.trim(); if (x) { pick.call = x; box.querySelectorAll('[data-pick=call]').forEach(c => c.setAttribute('aria-pressed', 'false')); } };
    $('#undo').onclick = doUndo;
    $('#clear').onclick = () => { snapshot(); edit.shapes = []; changed(); };
    $('#clipCall').onclick = () => { const t = edit.t; if (Player.full) Player.toggle(); exit(); Shr.openAround(t); };
    $('#copy').onclick = () => copy(edit);
  }
  function doUndo() { if (!undo.length) return; redo.push(JSON.stringify(edit.shapes)); edit.shapes = JSON.parse(undo.pop()); changed(); }
  function doRedo() { if (!redo.length) return; undo.push(JSON.stringify(edit.shapes)); edit.shapes = JSON.parse(redo.pop()); changed(); }

  function summary(m) {
    const parts = [], roles = {};
    for (const s of m.shapes) {
      if (s.k === 'call') parts.push(s.text || 'Call');
      else if (s.k === 'zone') parts.push((ZONES[s.z] || ZONES.danger).label + ' zone');
      else if (s.k === 'arrow' && s.st !== 'move') parts.push((ARROWS[s.st] || ARROWS.move).label);
      else if (s.k === 'role') { const k = (s.team === 'enemy' ? 'enemy ' : '') + (ROLES[s.r] || ROLES.dps).label.toLowerCase(); roles[k] = (roles[k] || 0) + 1; }
    }
    for (const k in roles) parts.push(roles[k] > 1 ? `${roles[k]} ${k}${/s$/.test(k) ? '' : 's'}` : k);
    const uniq = [...new Set(parts)];
    return uniq.length ? uniq.join(', ').replace(/^./, c => c.toUpperCase()) : 'Drawing';
  }
  /** Takes a drawing away. `m` is one of `cur.drawings`. */
  function drop(m) { marks = marks.filter(x => x.t !== m.t); save(); moments(); show(); }
  function go(at) {
    const m = marks.find(x => x.t === at.t);
    if (!m) return;
    if (on) exit();
    skipHit = m; v.pause(); prevT = m.t; v.currentTime = m.t; pl.scrollIntoView({behavior: 'smooth', block: 'nearest'});
  }
  /** The picture with the drawing on it, on the clipboard, or as a file if that fails. */
  async function copy(m) {
    if (!m.shapes.length || !v || !v.videoWidth) { toast('Wait a moment for the video to load.'); return; }
    const target = Math.max(0, Math.min(isFinite(v.duration) ? v.duration : m.t, m.t));
    if (Math.abs(v.currentTime - target) > .05) {
      v.pause();
      await new Promise(r => {
        const tm = setTimeout(r, 1500);
        v.addEventListener('seeked', () => { clearTimeout(tm); r(); }, {once: true});
        v.currentTime = target;
      });
    }
    const c = document.createElement('canvas'); c.width = v.videoWidth; c.height = v.videoHeight;
    const x = c.getContext('2d'); x.drawImage(v, 0, 0, c.width, c.height);
    paint(x, m.shapes, {x: 0, y: 0, w: c.width, h: c.height});
    const blob = await new Promise(r => c.toBlob(r, 'image/png'));
    try { await navigator.clipboard.write([new ClipboardItem({'image/png': blob})]); toast('Copied. Paste it into Discord with Ctrl+V.'); return; }
    catch (e) { /* fall through to saving */ }
    try {
      const {id} = await api(`/api/snapshot?id=${cur.id}&at=${target.toFixed(1)}`, {method: 'POST', body: blob});
      toast('It could not be copied, so it is saved in the Callouts folder.', 'Show', () => reveal(id));
    } catch (e) { complain(e); }
  }

  /** Keys while drawing. */
  function key(e, k) {
    if (e.altKey || e.metaKey) return false;
    if (e.ctrlKey) {
      if (k === 'z') e.shiftKey ? doRedo() : doUndo();
      else if (k === 'y') doRedo();
      else if (k === 'c') { if (edit.shapes.length) copy(edit); }
      else return false;
      return true;
    }
    if (k === 'f') Player.toggle();
    else if (k === ' ') { exit(); Player.togglePlay(); }
    else if (k === 'escape' || k === 'd') exit();
    else if (k >= '1' && k <= String(TOOLS.length)) { tool = TOOLS[+k - 1][0]; bar(); }
    else return false;
    return true;
  }
  addEventListener('pagehide', () => { if (on) save(true); });

  function overlays(a, b) {
    return marks.filter(m => m.shapes.length && m.t >= a && m.t < b).map(m => {
      const c = document.createElement('canvas'); c.width = v.videoWidth; c.height = v.videoHeight;
      paint(c.getContext('2d'), m.shapes, {x: 0, y: 0, w: c.width, h: c.height});
      return {t: m.t, png: c.toDataURL('image/png')};
    });
  }
  const count = (a, b) => marks.filter(m => m.shapes.length && m.t >= a && m.t < b).length;

  function load(d) {
    loaded = true;
    marks = (d || []).map(m => ({t: m.t, shapes: m.shapes || []}));
    show();
  }

  return {attach, load, toggle, exit, fit, overlays, count, summary, go, copy, drop, key, get on() { return on; }};
})();

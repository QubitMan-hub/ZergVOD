// The player: one bar of controls for the window and fullscreen, zoom, a second view, the sound tracks
// and the timeline.

const SPEEDS = [.25, .5, .75, 1, 1.5, 2];

/** Zoom and pan. The drawings lie on the picture and move with it. */
const Zoom = (() => {
  let z = 1, x = 0, y = 0, from = null;
  const stage = () => $('#stage');
  function apply() {
    const box = stage(), picture = $('#zw');
    if (!box) return;
    if (z < 1.01) z = 1;
    x = Math.min(0, Math.max(box.clientWidth * (1 - z), x));
    y = Math.min(0, Math.max(box.clientHeight * (1 - z), y));
    picture.style.transform = z === 1 ? '' : `translate(${x.toFixed(1)}px,${y.toFixed(1)}px) scale(${z.toFixed(3)})`;
    box.classList.toggle('zoomed', z > 1);
    $('#zoomLbl').textContent = `Zoom ${Math.round(z * 100)}%`;
    $('#zoomLbl').hidden = z === 1;
  }
  /** To `next` times the size, with the point `cx`, `cy` where it is. */
  function set(next, cx, cy) {
    const to = Math.max(1, Math.min(4, next)), ratio = to / z;
    z = to;
    x = cx - (cx - x) * ratio;
    y = cy - (cy - y) * ratio;
    apply();
  }
  function reset() { z = 1; x = y = 0; from = null; apply(); }
  function attach() {
    const box = stage();
    z = 1;
    x = y = 0;
    box.addEventListener('wheel', e => {
      if (!e.ctrlKey || Pov.on) return;
      e.preventDefault();
      const lines = [1, 32, 240][e.deltaMode], by = Math.max(-120, Math.min(120, e.deltaY * lines)), r = box.getBoundingClientRect();
      set(z * Math.exp(-by * .0022), e.clientX - r.left, e.clientY - r.top);
    }, {passive: false});
    box.addEventListener('pointerdown', e => {
      if (z === 1 || Ink.on || e.button) return;
      from = {x: x - e.clientX, y: y - e.clientY};
      box.setPointerCapture(e.pointerId);
    });
    box.addEventListener('pointermove', e => {
      if (!from) return;
      x = from.x + e.clientX;
      y = from.y + e.clientY;
      box.classList.add('panning');
      apply();
    });
    const end = () => { from = null; box.classList.remove('panning'); };
    box.addEventListener('pointerup', end);
    box.addEventListener('pointercancel', end);
  }
  return {attach, set, reset, apply, get scale() { return z; }};
})();

/** Play, volume, speed and fullscreen. */
const Player = (() => {
  let full = false, idleTimer = 0, osdTimer = 0, click = null;
  const v = () => $('#v');

  const html = () => `<div class="ctl" id="ctl">
    <div class="tline" id="tline" role="slider" tabindex="0" aria-label="Timeline" aria-valuemin="0"></div>
    <div class="crow">
      <button class="tool" id="play" title="Play or pause (Space)" aria-label="Play or pause"></button>
      <span class="vol"><button class="tool" id="mute" title="Mute (M)" aria-label="Mute"></button><input type="range" id="vol" min="0" max="100" aria-label="Volume"></span>
      <span class="time" id="time"></span>
      <button class="chip" id="zoomLbl" title="Back to the whole picture (0)" hidden></button>
      <span class="grow"></span>
      <span class="popwrap" id="sound" hidden><button class="tool quiet" id="soundBtn" aria-expanded="false" title="What you hear, and what is in the clips you make">Sound</button><div class="pop" id="soundBox" hidden></div></span>
      <select id="speed" title="Speed ([ and ])" aria-label="Speed">${SPEEDS.map(s => `<option value="${s}"${s === 1 ? ' selected' : ''}>${s}x</option>`).join('')}</select>
      <button class="tool quiet" id="fsDraw" title="Draw (D)"></button>
      <button class="tool" id="full" title="Fullscreen (F)" aria-label="Fullscreen"></button>
    </div></div>`;

  /** A sign in the middle of the picture for a moment. */
  function osd(sign) {
    const box = $('#osd');
    box.innerHTML = sign;
    box.classList.add('show');
    clearTimeout(osdTimer);
    osdTimer = setTimeout(() => box.classList.remove('show'), 480);
  }

  /** In fullscreen the controls leave when the mouse rests, also on a still picture: they lie over the skill bar. */
  function wake() {
    if (!full) return;
    $('#pl').classList.remove('idle');
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => {
      if (full && !Ink.on && !Sound.open && !Timeline.busy && !$('#ctl').matches(':hover')) $('#pl').classList.add('idle');
    }, 2200);
  }

  function update() {
    const video = v();
    if (!video) return;
    $('#play').innerHTML = video.paused ? PLAY : PAUSE;
    $('#time').textContent = `${clock(video.currentTime)} / ${clock(dur())}`;
    $('#speed').value = video.playbackRate;
    $('#fsDraw').textContent = Ink.on ? 'Done' : 'Draw';
    $('#full').innerHTML = icon(full ? ICON.window : ICON.fullscreen);
  }

  function togglePlay() {
    const video = v();
    if (video.paused) video.play().catch(() => {}); else video.pause();
    osd(video.paused ? PAUSE : PLAY);
  }
  function toggle() {
    if (full) document.exitFullscreen().catch(() => {});
    else if ($('#pl')) $('#pl').requestFullscreen().catch(() => {});
  }

  document.addEventListener('fullscreenchange', () => {
    // On its own, a WebView only fills its window.
    if (window.ipc) window.ipc.postMessage(document.fullscreenElement ? 'fullscreen' : 'window');
    (document.fullscreenElement || document.body).appendChild($('#toast'));
    const box = $('#pl');
    full = !!box && document.fullscreenElement === box;
    if (!box) return;
    box.classList.toggle('is-fs', full);
    box.classList.remove('idle');
    if (full) {
      if (document.activeElement) document.activeElement.blur();
      Shr.close();
      box.appendChild($('#drawbar'));
      wake();
    } else $('#panels').prepend($('#drawbar'));
    update();
    requestAnimationFrame(() => { Zoom.apply(); Ink.fit(); });
  });

  function attach() {
    const video = v(), box = $('#pl');
    full = false;
    click = null;
    for (const name of ['timeupdate', 'play', 'pause', 'ratechange', 'seeked', 'loadedmetadata']) video.addEventListener(name, update);
    video.addEventListener('play', wake);
    box.addEventListener('pointermove', wake);
    $('#play').onclick = togglePlay;
    $('#mute').onclick = Sound.mute;
    $('#vol').oninput = e => Sound.volume(e.target.value / 100);
    $('#speed').onchange = e => { video.playbackRate = +e.target.value; e.target.blur(); };
    $('#zoomLbl').onclick = Zoom.reset;
    $('#soundBtn').onclick = Sound.toggle;
    $('#fsDraw').onclick = () => { Ink.toggle(); wake(); };
    $('#full').onclick = toggle;
    // Space plays, also right after a click on another button.
    $('#ctl').addEventListener('click', e => { if (e.detail && e.target.closest('button')) document.activeElement.blur(); });
    // A click plays or pauses at once. In the window a fast second one opens fullscreen and takes the
    // first one back. In fullscreen every click counts: that is how people look at single moments.
    video.addEventListener('click', e => {
      if (Ink.on || Zoom.scale > 1) return;
      const fast = click && !full && performance.now() - click.at < 250 && Math.hypot(e.clientX - click.x, e.clientY - click.y) < 10;
      if (fast) {
        if (click.paused) video.pause(); else video.play().catch(() => {});
        click = null;
        toggle();
        return;
      }
      click = {at: performance.now(), x: e.clientX, y: e.clientY, paused: video.paused};
      togglePlay();
    });
    Sound.attach();
    update();
  }
  return {html, attach, toggle, togglePlay, osd, update, wake, get full() { return full; }};
})();

/** Which tracks are heard, and how loud. Clips get the same tracks. */
const Sound = (() => {
  let rows = [], loud = 1, muted = false;
  /** The sound files of single tracks, by number. */
  const single = new Map();
  const v = () => $('#v');
  /** As it was recorded: the full mix, which the video itself plays. */
  const plain = () => rows.every(r => r.on === r.usual && r.vol === 1);
  /** The numbers of the tracks for a clip. */
  const heard = () => plain() ? [0] : rows.filter(r => r.on).map(r => r.track);
  const names = () => plain() ? '' : rows.filter(r => r.on).map(r => r.name).join(' + ') || 'no sound';

  function drop(track) {
    const el = single.get(track);
    if (!el) return;
    single.delete(track);
    el.pause();
    el.removeAttribute('src');
    el.load();
  }
  function stop() {
    for (const track of [...single.keys()]) drop(track);
    rows = [];
  }

  /** Keeps the single tracks where the video is. */
  function follow(jumped) {
    const video = v();
    if (!video) return;
    for (const el of single.values()) {
      el.playbackRate = video.playbackRate;
      if (el.readyState && (jumped || Math.abs(el.currentTime - video.currentTime) > .08)) el.currentTime = video.currentTime;
      if (video.paused) el.pause();
      else if (el.paused) el.play().catch(() => {});
    }
  }

  function apply() {
    const video = v(), whole = plain();
    if (!video) return;
    video.volume = loud;
    video.muted = muted || !whole;
    for (const r of rows) {
      if (whole || !r.on) { drop(r.track); continue; }
      let el = single.get(r.track);
      if (!el) {
        el = new Audio(url('/audio', {id: cur.id, a: r.track}));
        el.preload = 'auto';
        el.addEventListener('canplay', () => follow(true), {once: true});
        el.addEventListener('error', () => { if (single.get(r.track) === el) toast(`${r.name} cannot be played.`); });
        single.set(r.track, el);
      }
      el.volume = loud * r.vol;
      el.muted = muted;
    }
    follow(true);
    const silent = muted || !loud;
    $('#mute').innerHTML = icon(silent ? ICON.muted : ICON.volume);
    $('#vol').value = silent ? 0 : loud * 100;
    $('#soundBtn').setAttribute('aria-pressed', !whole);
    Shr.refresh();
  }

  function volume(to) {
    loud = Math.max(0, Math.min(1, to));
    muted = !loud;
    apply();
    return Math.round(loud * 100);
  }
  function mute() {
    if (!loud) loud = 1;
    muted = !muted;
    apply();
    Player.osd(muted ? icon(ICON.muted) + 'Muted' : icon(ICON.volume) + Math.round(loud * 100) + '%');
  }

  function render() {
    $('#soundBox').innerHTML = rows.map((r, i) => `<label class="srow"><input type="checkbox" class="switch" data-on="${i}"${r.on ? ' checked' : ''}><span>${esc(r.name)}</span></label><input type="range" data-vol="${i}" min="0" max="100" value="${r.vol * 100}"${r.on ? '' : ' disabled'} aria-label="${esc(r.name)}: volume">`).join('')
      + `<button class="tool quiet" id="soundAll"${plain() ? ' disabled' : ''}>Reset</button>`;
    $('#soundBox').querySelectorAll('[data-on]').forEach(el => el.onchange = () => {
      const row = rows[+el.dataset.on];
      row.on = el.checked;
      // The full mix has the other ones in it.
      if (row.on && rows[0].track === 0) for (const r of rows) if ((r.track === 0) !== (row.track === 0)) r.on = false;
      apply();
      render();
    });
    $('#soundBox').querySelectorAll('[data-vol]').forEach(el => el.oninput = () => {
      rows[+el.dataset.vol].vol = el.value / 100;
      apply();
      $('#soundAll').disabled = plain();
    });
    $('#soundAll').onclick = () => { for (const r of rows) { r.on = r.usual; r.vol = 1; } apply(); render(); };
  }
  const isOpen = () => !!$('#soundBox') && !$('#soundBox').hidden;
  function close() { if (isOpen()) { $('#soundBox').hidden = true; $('#soundBtn').setAttribute('aria-expanded', false); } }
  function toggle() {
    if (isOpen()) { close(); return; }
    render();
    $('#soundBox').hidden = false;
    $('#soundBtn').setAttribute('aria-expanded', true);
  }
  document.addEventListener('pointerdown', e => { if (isOpen() && !e.target.closest('#sound')) close(); });

  function attach() {
    const video = v();
    for (const name of ['play', 'pause', 'seeking', 'seeked']) video.addEventListener(name, () => follow(true));
    for (const name of ['ratechange', 'timeupdate']) video.addEventListener(name, () => follow(false));
    apply();
  }
  /** Once the names of the tracks are known. With the game on its own, the full mix needs no row. */
  function load() {
    const all = cur.tracks || [], apart = all.some(name => /^albion/i.test(name));
    rows = all.map((name, track) => ({track, name: track ? name : 'Full mix', on: apart || !track, usual: apart || !track, vol: 1})).slice(apart ? 1 : 0);
    $('#sound').hidden = rows.length < 2;
    apply();
  }
  return {attach, load, stop, volume, mute, toggle, close, heard, names, plain, get level() { return loud; }, get open() { return isOpen(); }};
})();

/** A second recording next to this one, kept in step. */
const Pov = (() => {
  let on = false, offset = 0, file = null, muted = true, chosen = '';
  const v = () => $('#v'), v2 = () => $('#v2');
  function sync(jumped) {
    const a = v(), b = v2();
    if (!on || !a || !b.readyState) return;
    b.playbackRate = a.playbackRate;
    b.muted = muted;
    const wanted = a.currentTime - offset, t = Math.max(0, Math.min(wanted, b.duration || 0));
    if (jumped || Math.abs(b.currentTime - t) > .12) b.currentTime = t;
    if (a.paused || t !== wanted) b.pause();
    else if (b.paused) b.play().catch(() => {});
  }
  function attach() {
    for (const name of ['play', 'pause', 'seeking', 'seeked']) v().addEventListener(name, () => sync(true));
    for (const name of ['ratechange', 'timeupdate']) v().addEventListener(name, () => sync(false));
  }
  function load(src, name, later) {
    offset = later;
    $('#pov2Box').hidden = false;
    $('#stage').classList.add('dual');
    $('#pov2Tag').textContent = name;
    v2().addEventListener('loadedmetadata', () => sync(true), {once: true});
    v2().src = src;
    render();
  }
  const forget = () => { if (file) URL.revokeObjectURL(file); file = null; };

  function render() {
    // How much later the other one starts, for recordings of the same fight.
    const later = i => (i.start_unix_ms - cur.start_unix_ms) / 1000, near = i => Math.abs(later(i)) < 3600;
    const others = items.filter(i => i.id !== cur.id).sort((x, y) => Math.abs(later(x)) - Math.abs(later(y)));
    const signed = n => (n > 0 ? '+' : '') + n, loaded = !$('#pov2Box').hidden, bar = $('#povbar');
    bar.hidden = false;
    bar.innerHTML = `<div class="drow"><span class="lab">Compare</span>
      <select id="povSel" aria-label="The other recording"><option value="">Pick a recording</option>${others.map(i => `<option value="${i.id}"${i.id === chosen ? ' selected' : ''}>${esc(titleOf(i))}</option>`).join('')}</select>
      <label class="chip">Open a video file<input type="file" id="povFile" accept="video/*" hidden></label><span class="grow"></span><button class="tool quiet" id="povClose">Close</button></div>
      ${loaded ? `<div class="drow"><span class="lab">In step</span>${[-1, -.1].map(n => `<button class="chip" data-n="${n}">${n} s</button>`).join('')}<span class="sub" id="povOff">starts ${signed(offset.toFixed(1))} s</span>${[.1, 1].map(n => `<button class="chip" data-n="${n}">+${n} s</button>`).join('')}
      <span class="sep"></span><button class="chip" id="povMute" aria-pressed="${!muted}">Hear it too</button></div>` : ''}`;
    $('#povSel').onchange = e => {
      const other = items.find(i => i.id === e.target.value);
      if (!other) return;
      forget();
      chosen = other.id;
      load(url('/media', {id: other.id}), titleOf(other), near(other) ? Math.round(later(other) * 10) / 10 : 0);
    };
    $('#povFile').onchange = e => {
      const picked = e.target.files[0];
      if (!picked) return;
      forget();
      chosen = '';
      file = URL.createObjectURL(picked);
      load(file, picked.name.replace(/\.[^.]+$/, ''), 0);
    };
    bar.querySelectorAll('[data-n]').forEach(b => b.onclick = () => { offset = Math.round((offset + +b.dataset.n) * 10) / 10; sync(true); render(); });
    if (loaded) $('#povMute').onclick = () => { muted = !muted; sync(false); render(); };
    $('#povClose').onclick = close;
  }
  function open() {
    if (Ink.on) Ink.exit();
    Shr.close();
    Zoom.reset();
    on = true;
    render();
    $('#povbar').scrollIntoView({behavior: 'smooth', block: 'nearest'});
  }
  function close() {
    if (!on) return;
    on = false;
    chosen = '';
    const b = v2();
    b.pause();
    b.removeAttribute('src');
    b.load();
    forget();
    $('#pov2Box').hidden = true;
    $('#stage').classList.remove('dual');
    $('#povbar').hidden = true;
  }
  return {attach, open, close, sync, get on() { return on; }};
})();

/** Where the video is, what happened when, who talked, and the part to share. */
const Timeline = (() => {
  /** How near the mouse has to be to a sign, in pixels. */
  const NEAR = 6;
  let drag = '', wanted = null, signs = [];
  const el = () => $('#tline'), v = () => $('#v');
  const percent = t => Math.max(0, Math.min(100, t / Math.max(1, dur()) * 100));

  function find() {
    const review = cur.review || {}, all = [];
    for (const f of review.fights || []) all.push({t: f.t, back: 3, look: f.kill ? 'k' : 'd', text: f.kill ? `Kill: ${f.who}` : f.who});
    for (const m of cur.drawings || []) if (m.shapes && m.shapes.length) all.push({t: m.t, look: 'c', text: Ink.summary(m)});
    for (const m of cur.markers || []) all.push({t: m.t, back: 2, look: 'm', text: m.label || 'Marker'});
    return all.sort((x, y) => x.t - y.t);
  }
  const at = e => { const r = el().getBoundingClientRect(); return Math.max(0, Math.min(1, (e.clientX - r.left) / r.width)) * dur(); };
  /** What the mouse is on. Fights come first, where several signs lie on each other. */
  function signsAt(e) {
    const reach = NEAR * dur() / el().clientWidth, t = at(e), fight = s => s.back === 3;
    return signs.filter(s => Math.abs(s.t - t) <= reach).sort((x, y) => fight(y) - fight(x) || Math.abs(x.t - t) - Math.abs(y.t - t));
  }
  /** One jump per picture on screen, however fast the mouse is. */
  function seek(t) {
    if (wanted === null) requestAnimationFrame(() => { if (v()) { v().currentTime = wanted; head(); } wanted = null; });
    wanted = t;
  }

  function hover(e) {
    const t = at(e), here = drag ? [] : signsAt(e), tip = $('#tlTip');
    const loud = ((cur.peaks && cur.peaks.spikes) || []).some(s => Math.abs(s.t - t) <= NEAR * dur() / el().clientWidth);
    const talks = (cur.talk || []).filter(x => t >= x[0] && t <= x[1]).map(x => x[2]);
    tip.textContent = [clock(here.length ? here[0].t : t), ...here.map(s => s.text), !here.length && loud ? 'Engage' : '', !here.length && talks.length ? [...new Set(talks)].join(' and ') : ''].filter(Boolean).join(' \u00b7 ');
    const half = tip.offsetWidth / 2, x = e.clientX - el().getBoundingClientRect().left;
    tip.style.left = Math.max(half, Math.min(el().clientWidth - half, x)) + 'px';
  }
  function move(e) {
    const t = at(e);
    if (drag === 'seek') { seek(t); return; }
    Shr.dragTo(drag, t);
    range();
    seek(Shr.range()[drag === 'a' ? 0 : 1]);
  }
  function attach() {
    const box = el();
    drag = '';
    v().addEventListener('loadedmetadata', render);
    v().addEventListener('timeupdate', head);
    box.addEventListener('pointerdown', e => {
      if (e.button) return;
      const sign = !e.target.dataset.h && signsAt(e)[0];
      if (sign) {
        v().currentTime = Math.max(0, sign.t - (sign.back || 0));
        if (sign.back) v().play().catch(() => {}); else v().pause();
        return;
      }
      box.setPointerCapture(e.pointerId);
      drag = e.target.dataset.h || 'seek';
      move(e);
    });
    box.addEventListener('pointermove', e => { hover(e); if (drag) move(e); });
    const end = () => { const was = drag; drag = ''; if (was === 'a' || was === 'b') Shr.changed(); };
    box.addEventListener('pointerup', end);
    box.addEventListener('pointercancel', end);
    render();
  }

  function head() {
    if (!$('#tlHead')) return;
    const p = percent(v().currentTime) + '%';
    $('#tlHead').style.left = $('#tlFill').style.width = p;
    el().setAttribute('aria-valuemax', Math.round(dur()));
    el().setAttribute('aria-valuenow', Math.round(v().currentTime));
    el().setAttribute('aria-valuetext', clock(v().currentTime));
  }
  /** Moves the part to share without drawing everything again. */
  function range() {
    const [a, b] = Shr.range().map(percent), part = $('#tlPart');
    if (!part) return;
    part.style.left = a + '%';
    part.style.width = b - a + '%';
  }

  /** How loud the callers are. Orange where the voices get loud at once, as in an engage. */
  function wave() {
    const {bars = [], spikes = []} = cur.peaks || {}, hot = new Set(spikes.map(s => Math.floor(s.t / dur() * bars.length)));
    return `<div class="wave">${bars.map((x, i) => `<b${hot.has(i) ? ' class="hot"' : ''} style="height:${Math.round(Math.max(x, hot.has(i) ? .6 : 0) * 100)}%"></b>`).join('')}</div>`;
  }
  function lanes() {
    const talk = cur.talk || [];
    return ['Discord', 'TeamSpeak', 'You'].filter(who => talk.some(x => x[2] === who)).map(who =>
      `<div class="lane${who === 'You' ? ' you' : ''}">${talk.filter(x => x[2] === who).map(x => `<i style="left:${percent(x[0])}%;width:${percent(x[1] - x[0])}%"></i>`).join('')}</div>`).join('');
  }
  function render() {
    if (!el() || !cur) return;
    signs = find();
    el().innerHTML = `<div class="track"><div class="fill" id="tlFill"></div>${wave()}${signs.map(s => `<span class="sign ${s.look}" style="left:${percent(s.t)}%"></span>`).join('')}</div>${lanes()}
      ${Shr.on ? '<div class="part" id="tlPart"><span data-h="a"></span><span data-h="b"></span></div>' : ''}<div class="head" id="tlHead"></div><span class="tip" id="tlTip"></span>`;
    range();
    head();
  }
  return {attach, render, get busy() { return !!drag; }};
})();

// Clips to send: for Discord, as regear proof, upright, as a GIF or for YouTube.

/** One clip is made at a time. */
const Export = (() => {
  let busy = false;
  const cancel = () => post('/api/share/cancel').catch(complain);

  /** Makes a clip from recording `id` and resolves once it is done. `progress` gets 0 to 1. */
  async function run(id, body, progress) {
    if (busy) throw new Error('One clip at a time. The other one is still being made.');
    busy = true;
    try {
      const {job} = await post('/api/share?id=' + id, body);
      for (let misses = 0; ;) {
        await wait(400);
        let now;
        try { now = await api('/api/sharejob?job=' + job); misses = 0; }
        catch (e) { if (++misses >= 3) throw new Error('ZergVOD stopped answering, so there is no clip.'); continue; }
        if (now.state === 'done') return now;
        if (now.state === 'cancelled') return null;
        if (now.state === 'error') throw new Error(now.error);
        progress(now.progress || 0);
      }
    } finally { busy = false; }
  }

  /** The same with the progress in the message at the bottom. */
  async function quick(body, name) {
    try {
      const tell = p => toast(`${name}: ${Math.round(p * 100)}%`, 'Cancel', cancel, true);
      tell(0);
      const made = await run(cur.id, body, tell);
      if (!made) toast('Cancelled');
      return made;
    } catch (e) { complain(e); return null; }
  }
  return {run, quick, cancel, get busy() { return busy; }};
})();

const copiedText = (made, what) => made.copied
  ? `${what} copied (${size(made.bytes)}). Paste it into Discord with Ctrl+V.`
  : `${what} saved (${size(made.bytes)}). It could not be copied, so drag it from its folder.`;
const canExport = () => {
  const ready = cur && $('#v') && $('#v').videoWidth, silent = ready && !Sound.heard().length;
  if (!ready || silent) toast(silent ? 'Every track is off. Turn one on under Sound.' : 'Wait a moment for the video to load.');
  return ready && !silent;
};

/** 20 s before to 10 s after where the video is. */
async function quickClip() {
  if (!canExport()) return;
  const now = $('#v').currentTime, start = Math.max(0, now - 20), end = Math.min(dur(), Math.max(start + 1, now + 10));
  const made = await Export.quick({start, end, tracks: Sound.heard(), limit_mb: 10, label: cur.title || ''}, '30 s clip');
  if (made) toast(copiedText(made, '30 s clip'), 'Show', () => reveal(made.id));
}

const deathNear = t => {
  const deaths = ((cur && cur.review && cur.review.fights) || []).filter(f => !f.kill);
  return deaths.sort((x, y) => Math.abs(x.t - t) - Math.abs(y.t - t))[0];
};

/** A line at the bottom right, on a picture as large as the video. */
function stampPng(text) {
  const v = $('#v'), c = document.createElement('canvas'), g = c.getContext('2d');
  c.width = v.videoWidth;
  c.height = v.videoHeight;
  const fs = Math.round(c.height * .026), pad = Math.round(fs * .7);
  g.font = `600 ${fs}px "Segoe UI Variable Text","Segoe UI",system-ui,sans-serif`;
  const w = Math.min(c.width - fs * 2, g.measureText(text).width + pad * 2), h = fs + pad * 1.4, x = c.width - w - fs, y = c.height - h - fs;
  g.fillStyle = 'rgba(12,12,12,.72)';
  g.beginPath();
  g.roundRect(x, y, w, h, fs * .3);
  g.fill();
  g.fillStyle = '#fff';
  g.textBaseline = 'middle';
  g.fillText(text, x + pad, y + h / 2 + fs * .05, w - pad * 2);
  return c.toDataURL('image/png');
}

/** The death with who, what, how strong and when on it, small enough for any Discord. */
async function regearProof(fight) {
  if (!fight || !canExport()) return;
  const me = fight.me || {}, player = me.name || state.player || 'Player', ip = me.ip ? Math.round(me.ip) + ' IP' : '';
  const utc = new Date(cur.start_unix_ms + fight.t * 1000).toISOString().replace('T', ' ').slice(0, 16) + ' UTC';
  const start = Math.max(0, fight.t - 20), end = Math.min(dur(), Math.max(start + 2, fight.t + 5));
  const stamp = stampPng([player, me.weapon, ip, utc].filter(Boolean).join(' | '));
  const made = await Export.quick({start, end, tracks: Sound.heard(), limit_mb: 10, label: 'Regear_' + player, stamp}, 'Regear proof');
  if (!made) return;
  const text = [
    `**Regear request: ${player}**`,
    [me.weapon && `**Weapon:** ${me.weapon}`, ip && `**IP:** ${ip}`, fight.silver && feat('silver') && `**Gear:** ${silver(fight.silver)}`, fight.sub && `**Details:** ${fight.sub}`].filter(Boolean).join(' \u00b7 '),
    `**Fight:** ${fight.who} (\`${clock(fight.t)}\`), ${utc}`,
    fight.verdict && `> ${fight.verdict}`
  ].filter(Boolean).join('\n');
  toast(copiedText(made, 'Regear proof'), 'Copy the text', () => copyText(text, 'Regear text copied. Paste it with Ctrl+V.'));
}

function copySummary() {
  const review = cur.review, lines = [`**${titleOf(cur)}** (${mins(cur.dur)})`];
  if (cur.note) lines.push(`> ${cur.note}`);
  if (review) {
    const fame = [review.fameWon && `${Math.round(review.fameWon).toLocaleString()} kill fame`, review.fameLost && `${Math.round(review.fameLost).toLocaleString()} fame given`].filter(Boolean);
    lines.push(`**Killboard:** ${[`${review.kills}K / ${review.deaths}D`, ...fame].join(' \u00b7 ')}`);
    for (const t of (review.takeaways || []).slice(0, 4)) lines.push(`- ${t}`);
    const fights = (review.fights || []).slice(0, 12);
    if (fights.length) lines.push('**Fights:**');
    for (const f of fights) {
      const weapons = f.me && f.me.weapon && f.them && f.them.weapon ? ` (${f.me.weapon} vs ${f.them.weapon})` : '';
      lines.push(`- \`${clock(f.t)}\` **${f.kill ? 'Kill' : 'Death'}** ${f.who}${weapons}${f.sub ? ` \u00b7 ${f.sub}` : ''}`);
    }
  }
  const drawn = (cur.drawings || []).filter(m => m.shapes && m.shapes.length).slice(0, 15);
  if (drawn.length) lines.push('**Callouts:**', ...drawn.map(m => `- \`${clock(m.t)}\` ${Ink.summary(m)}`));
  const marks = (cur.markers || []).slice(0, 15);
  if (marks.length) lines.push('**Markers:**', ...marks.map(m => `- \`${clock(m.t)}\` ${m.label || 'Marker'}`));
  copyText(lines.join('\n'), 'Summary copied. Paste it into Discord with Ctrl+V.');
}

/** The panel below the player. */
const Shr = (() => {
  const MAKE = {
    clip: ['Clip', 'A clip on your clipboard, ready for Discord'],
    vertical: ['9:16', 'The middle of the picture, upright for phones'],
    gif: ['GIF', 'Up to 15 seconds without sound'],
    trim: ['Trim', 'A new clip in your library, with every sound track and no quality lost'],
    youtube: ['YouTube', 'Full quality, with a title and chapters']
  };
  const GO = {clip: 'Share', trim: 'Save trim', vertical: 'Make 9:16 clip', gif: 'Make GIF'};
  const SIZES = [[10, 'Under 10 MB', 'For everyone on Discord'], [50, 'Under 50 MB', 'With Nitro Basic'], [0, 'Full quality', 'As large as it gets']];
  const GIF_MAX = 15, FREEZE = 3;
  let on = false, a = 0, b = 0, limit = 10, freeze = true, make = 'clip', previewing = false;
  /** How far the export is, or null. Then what it made, or what went wrong. */
  let progress = null, done = null, failed = '';
  let title = '', text = '', titleEdited = false, textEdited = false, uploading = null;
  const v = () => $('#v');
  const fights = () => (cur && cur.review && cur.review.fights) || [];
  const callouts = () => make === 'trim' || make === 'gif' ? 0 : Ink.count(a, b);
  const length = () => b - a + (freeze ? callouts() * FREEZE : 0);

  /** YouTube takes the whole recording as it is. */
  const asItIs = () => a <= .5 && b >= dur() - .5 && Sound.plain() && !(freeze && callouts());

  function writeTexts() {
    if (!titleEdited) {
      const r = cur.review, kd = r && r.kills + r.deaths > 0 ? ` (${r.kills}K/${r.deaths}D)` : '';
      const date = new Date(cur.start_unix_ms).toLocaleDateString(undefined, {month: 'short', day: 'numeric'});
      title = (cur.title || `Albion Online ${cur.kind === 'session' ? 'ZvZ VOD' : 'clip'}${state.player ? ' - ' + state.player : ''}${kd} - ${date}`).slice(0, 100);
    }
    if (textEdited) return;
    const inside = t => t >= a && t <= b;
    const found = [
      ...fights().filter(f => inside(f.t)).map(f => ({t: f.t - a, label: `${f.kill ? 'Kill' : 'Death'}${f.who ? ': ' + f.who.replace(/^Killed by /i, '') : ''}`, first: 3})),
      ...(cur.markers || []).filter(m => inside(m.t)).map(m => ({t: m.t - a, label: m.label || 'Marker', first: 2})),
      ...(cur.drawings || []).filter(m => m.shapes && m.shapes.length && inside(m.t)).map(m => ({t: m.t - a, label: Ink.summary(m), first: 2}))
    ];
    if (found.length < 2) found.push(...((cur.peaks && cur.peaks.spikes) || []).filter(s => inside(s.t)).map(s => ({t: s.t - a, label: 'Engage', first: 1})));
    found.sort((x, y) => x.t - y.t || y.first - x.first);
    // YouTube wants the first chapter at 0:00, at least three of them, and 10 seconds for each.
    const chapters = [{t: 0, label: 'Start'}];
    for (const c of found) {
      const t = Math.floor(c.t);
      if (chapters.length < 25 && t >= chapters[chapters.length - 1].t + 10 && t <= b - a - 10) chapters.push({t, label: c.label});
    }
    const lines = cur.note ? [cur.note, ''] : [];
    if (chapters.length > 1) lines.push(...(chapters.length > 2 ? ['Chapters:'] : []), ...chapters.map(c => `${clock(c.t)} ${c.label}`), '');
    lines.push('Recorded with ZergVOD, the free Albion Online recorder: https://github.com/QubitMan-hub/ZergVOD');
    text = lines.join('\n').trim();
  }

  function fightNear(t) {
    const away = f => t < f.t - 25 ? f.t - 25 - t : t > f.t + 8 ? t - f.t - 8 : 0;
    return fights().slice().sort((x, y) => away(x) - away(y))[0];
  }
  function set(x, y) { const D = dur(); a = Math.max(0, Math.min(x, D - 1)); b = Math.min(D, Math.max(y, a + 1)); }
  function presetRange(k) {
    const t = v().currentTime || 0, D = Math.max(1, dur()), f = k === 'fight' && fightNear(t);
    let [x, y] = k === 'all' ? [0, D] : f ? [f.t - 25, f.t + 8] : k === 'around' ? [t - 20, t + 10]
      : k === 'in' ? [t, b > t + 1 ? b : t + 10] : k === 'out' ? [a < t - 1 ? a : t - 10, t] : [a, b];
    x = Math.max(0, Math.min(x, D - 1));
    y = Math.min(D, Math.max(y, x + 1));
    return [x, y];
  }
  const isPreset = k => { const r = presetRange(k); return Math.abs(a - r[0]) < 1.1 && Math.abs(b - r[1]) < 1.1; };
  /** What the server will aim at (`plan_size`), or null if it cannot fit. */
  function plan() {
    const own = v().videoHeight || 1080;
    if (!limit) return {h: own, fps: 60};
    const total = limit * 8 * 1024 * .92 / Math.max(1, length());
    const kbps = Math.min(14000, total - (total < 1100 ? 64 : limit <= 10 ? 96 : 128));
    if (kbps < 250) return null;
    const h = kbps >= 3000 ? 1080 : kbps >= 1100 ? 720 : kbps >= 550 ? 540 : 480;
    return {h: make === 'vertical' ? h : Math.min(h, own), fps: kbps >= 4500 ? 60 : 30, kbps: Math.round(kbps)};
  }
  const longest = () => Math.floor(limit * 8 * 1024 * .92 / (250 + 64));

  function open(what) {
    if (!canExport()) return;
    if (Ink.on) Ink.exit();
    Pov.close();
    if (Player.full) Player.toggle();
    make = what || 'clip';
    v().pause();
    if (!on) {
      done = null;
      failed = '';
      const t = v().currentTime, D = dur(), f = fightNear(t);
      if (cur.kind === 'clip' && D <= 120) set(0, D);
      else if (f && t >= f.t - 25 && t <= f.t + 8) set(f.t - 25, f.t + 8);
      else set(t - 20, t + 10);
    }
    on = true;
    if (make === 'youtube') { titleEdited = textEdited = false; uploading = null; set(0, dur()); }
    if (make === 'gif' && b - a > GIF_MAX) { const t = Math.max(a, Math.min(v().currentTime, b)); set(t - 8, t + 4); }
    $('#sharebar').hidden = false;
    $('#share').textContent = 'Close';
    changed();
    $('#sharebar').scrollIntoView({behavior: 'smooth', block: 'nearest'});
  }
  function close() {
    if (!on) return;
    on = false;
    if (previewing) { previewing = false; if (v()) v().pause(); }
    $('#sharebar').hidden = true;
    $('#share').textContent = 'Share';
    Timeline.render();
  }
  function reset() {
    close();
    done = uploading = null;
    failed = title = text = '';
    titleEdited = textEdited = false;
  }
  /** The start (`a`) or the end (`b`) of the part, by its handle. */
  function dragTo(which, t) {
    if (which === 'a') a = Math.max(0, Math.min(t, b - 1)); else b = Math.min(dur(), Math.max(t, a + 1));
    if ($('#sPart')) $('#sPart').textContent = partText();
  }
  const partText = () => `${clock(a)} to ${clock(b)}`;
  function changed() { done = null; failed = ''; uploading = null; render(); Timeline.render(); }

  function message(p) {
    const n = callouts(), drawn = (n && freeze ? ' \u00b7 with drawings' : '') + (Sound.names() ? ` \u00b7 ${esc(Sound.names())}` : '');
    if (progress !== null) return `<span class="spin"></span>${make === 'youtube' ? 'Getting it ready for YouTube' : 'Making it'}: ${Math.round(progress * 100)}%`;
    if (uploading) return '<b>YouTube is open and the file is marked in its folder.</b> Drag it there, then paste the title and the description.';
    if (done) return `<b>${esc(copiedText(done, done.name))}</b>`;
    if (failed) return `<b>That did not work.</b> ${esc(failed)}`;
    if (make === 'gif') return b - a > GIF_MAX + .05 ? `<b>Too long for a GIF.</b> Pick ${GIF_MAX} seconds or less.` : `${mins(b - a)} \u00b7 no sound \u00b7 on your clipboard for Discord`;
    if (make === 'trim') return `${mins(b - a)} \u00b7 every sound track \u00b7 no quality lost \u00b7 saved to your clips`;
    if (!p) return `<b>Too long for ${limit} MB.</b> Stay under ${mins(longest())} or pick a bigger size.`;
    if (!Sound.heard().length) return '<b>Every track is off.</b> Turn one on under Sound.';
    if (make === 'youtube') return `${v().videoHeight}p \u00b7 ${mins(length())}${drawn} \u00b7 ${asItIs() ? 'the recording as it is' : 'full quality'}`;
    const what = `${make === 'vertical' ? '9:16, ' : ''}${p.h}p \u00b7 ${mins(length())}${drawn}`;
    if (!limit) return `${what} \u00b7 full quality`;
    if (p.kbps < 900) return `<b>It will look poor (${p.h}p):</b> ${mins(length())} is a lot for ${limit} MB. Pick a shorter part or a bigger size.`;
    return `${what} \u00b7 ${p.fps} fps \u00b7 under ${limit} MB`;
  }

  function render() {
    const box = $('#sharebar');
    if (!box || !on) return;
    const busy = progress !== null, whole = isPreset('all');
    const p = make === 'youtube' ? {} : plan(), sized = make === 'clip' || make === 'vertical', n = callouts();
    const chip = (attributes, pressed, label, hint) => `<button class="chip" ${attributes} aria-pressed="${pressed}" title="${esc(hint)}">${label}</button>`;
    let h = `<div class="drow"><span class="lab">Part</span><b class="span" id="sPart" title="Drag the two handles on the timeline. I sets the start and O the end to where the video is.">${partText()}</b>
      ${fights().length ? chip('data-g="fight"', !whole && isPreset('fight'), 'This fight', '25 s before to 8 s after the nearest fight') : ''}
      ${chip('data-g="around"', !whole && isPreset('around'), 'Around here', '20 s before to 10 s after where the video is')}
      ${chip('data-g="all"', whole, `Whole ${cur.kind}`, 'From start to end')}
      <button class="tool quiet" id="sPrev" title="Play only this part">${previewing ? 'Stop' : 'Preview'}</button></div>`;
    h += `<div class="drow"><span class="lab">Make</span>${Object.entries(MAKE).map(([k, [label, hint]]) => chip(`data-make="${k}"`, make === k, label, hint)).join('')}</div>`;
    if (sized) h += `<div class="drow"><span class="lab">Size</span>${SIZES.map(([mb, label, hint]) => chip(`data-mb="${mb}"`, limit === mb, label, hint)).join('')}</div>`;
    if (n) h += `<div class="drow"><span class="lab"></span>${chip('id="sFz"', freeze, `Pause on drawings (${n})`, 'Stops for 3 s on each drawing, so people can read it')}</div>`;
    if (make === 'youtube') {
      writeTexts();
      h += `<div class="yt-card">
        <div class="yt-row"><label class="lab" for="ytTitle">Title</label><input class="yt-in" id="ytTitle" maxlength="100" value="${esc(title)}"><button class="chip" id="ytCopyT">Copy</button></div>
        <div class="yt-row top"><label class="lab" for="ytDesc">Text</label><textarea class="yt-ta" id="ytDesc" rows="5">${esc(text)}</textarea><button class="chip" id="ytCopyD">Copy</button></div>
      </div>`;
    }
    h += `<div class="drow last"><p class="hint">${message(p)}</p>`;
    if (busy) h += '<button class="btn" id="sCancel">Cancel</button>';
    else if (uploading) h += '<button class="btn" id="ytAgain">Open YouTube again</button>';
    else if (done) h += '<button class="btn" id="sAgain">Copy again</button><button class="btn" id="sShow">Show in folder</button>';
    else {
      const ready = make === 'gif' ? b - a <= GIF_MAX + .05 : make === 'trim' || (p && Sound.heard().length);
      h += `<button class="btn primary" id="sGo" title="${make === 'youtube' ? 'Opens YouTube Studio and marks the file in its folder' : ''}" ${ready ? '' : 'disabled'}>${GO[make] || (asItIs() ? 'Open YouTube' : 'Get it ready')}</button>`;
    }
    h += '</div>';
    if (busy) h += `<div class="pbar"><i style="width:${Math.max(3, Math.round(progress * 100))}%"></i></div>`;
    box.innerHTML = h;
    bind(box);
  }

  function bind(box) {
    const click = (id, run) => { const el = $(id); if (el) el.onclick = run; };
    box.querySelectorAll('[data-g]').forEach(el => el.onclick = () => { set(...presetRange(el.dataset.g)); changed(); });
    box.querySelectorAll('[data-make]').forEach(el => el.onclick = () => open(el.dataset.make));
    box.querySelectorAll('[data-mb]').forEach(el => el.onclick = () => { limit = +el.dataset.mb; changed(); });
    click('#sFz', () => { freeze = !freeze; changed(); });
    click('#sPrev', preview);
    click('#sGo', start);
    click('#sCancel', Export.cancel);
    click('#sAgain', () => post('/api/copyfile?id=' + done.id).then(() => toast('Copied. Paste it into Discord with Ctrl+V.'), complain));
    click('#sShow', () => reveal(done.id));
    click('#ytCopyT', () => copyText(title, 'Title copied'));
    click('#ytCopyD', () => copyText(text, 'Description copied'));
    click('#ytAgain', () => upload(uploading));
    if (make === 'youtube') {
      $('#ytTitle').oninput = e => { title = e.target.value; titleEdited = true; };
      $('#ytDesc').oninput = e => { text = e.target.value; textEdited = true; };
    }
  }

  async function upload(id) {
    try {
      if (text) await post('/api/copytext', {text}).catch(() => {});
      await post('/api/youtube?id=' + id);
      uploading = id;
      toast('The description is copied. Paste it with Ctrl+V.', 'Copy the title', () => copyText(title, 'Title copied'));
    } catch (e) { complain(e); }
    if (on) render();
  }

  function preview() {
    const video = v();
    if (previewing) { video.pause(); return; }
    const stop = () => {
      video.removeEventListener('timeupdate', check);
      video.removeEventListener('pause', stop);
      previewing = false;
      if (on) render();
    };
    const check = () => { if (video.currentTime >= b) video.pause(); };
    previewing = true;
    render();
    video.currentTime = a;
    video.play().then(() => {
      video.addEventListener('timeupdate', check);
      video.addEventListener('pause', stop);
    }, stop);
  }

  function label() {
    const f = fights().find(x => x.t >= a && x.t <= b);
    return f ? (f.kill ? 'Kill_' : 'Death_') + (f.who || '').replace(/^Killed by /i, '') : cur.title || '';
  }

  async function start() {
    if (progress !== null) return;
    const id = cur.id, still = () => on && cur && cur.id === id;
    if (!v().paused) v().pause();
    if (make === 'youtube' && asItIs()) { upload(id); return; }
    progress = 0;
    done = null;
    failed = '';
    render();
    try {
      if (make === 'trim') {
        const made = await post('/api/trim?id=' + id, {start: a, end: b});
        progress = null;
        if (still()) close();
        await refresh();
        toast(`Saved to your clips (${mins(made.dur)}).`, 'Open', () => select(made.id));
        return;
      }
      const freezes = freeze && callouts() ? Ink.overlays(a, b) : [];
      const body = {start: a, end: b, tracks: Sound.heard(), limit_mb: make === 'youtube' ? 0 : limit, label: make === 'youtube' ? title : label(), format: make === 'clip' || make === 'youtube' ? 'video' : make, freezes};
      const youtube = make === 'youtube';
      const made = await Export.run(id, body, p => { progress = p; if (still()) render(); });
      progress = null;
      if (!made) toast('Cancelled');
      else if (youtube) { await upload(made.id); return; }
      else { done = made; if (!still()) toast(copiedText(made, 'Your clip'), 'Show', () => reveal(made.id)); }
    } catch (e) {
      failed = e.message;
      if (!still()) complain(e);
    } finally { progress = null; }
    if (still()) render();
  }

  function key(k, target) {
    const press = id => { const button = $(id); if (button && !button.disabled) button.click(); };
    if (k === 'escape' || k === 's') close();
    else if (k === 'i' || k === 'o') { set(...presetRange(k === 'i' ? 'in' : 'out')); changed(); }
    else if (k === 'enter' && !target.closest('button,a')) press('#sGo');
    else return false;
    return true;
  }

  /** Around a drawing. */
  function openAround(t) { open('clip'); freeze = true; set(t - 8, t + 4); changed(); }

  /** After another sound track was picked. */
  const refresh = () => { if (on) render(); };

  return {open, openAround, close, reset, dragTo, changed, refresh, key, range: () => [a, b], get on() { return on; }};
})();

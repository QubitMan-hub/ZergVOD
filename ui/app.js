// The library: the list, the open recording with its review, stats, and what the server tells.

let filter = 'all', query = '', version = null, chosen = 0, renaming = false;
/** `stats` or `settings` in place of a recording. */
let page = null;

const silver = n => n >= 1e6 ? (n / 1e6).toFixed(1) + 'M silver' : Math.round(n / 1000) + 'K silver';

/** Frees the video, or its file could not be deleted. */
function unloadMedia() {
  const v = $('#v');
  if (!v) return;
  Sound.stop();
  Pov.close();
  v.pause();
  v.removeAttribute('src');
  v.load();
}

/** Ends everything that belongs to the open recording. */
function leave() {
  if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
  if (Ink.on) Ink.exit();
  Shr.reset();
  unloadMedia();
  cur = null;
}

/** Lays `stats` or `settings` over the recording. Null goes back to it, just as it was. */
function openPage(name) {
  if (name && $('#v')) { if (Ink.on) Ink.exit(); $('#v').pause(); }
  page = name;
  $('#main').hidden = !!name;
  $('#page').hidden = !name;
  $('#page').innerHTML = '';
  $('#statsBtn').setAttribute('aria-pressed', name === 'stats');
  $('#setBtn').setAttribute('aria-pressed', name === 'settings');
  setFilter(filter);
  if (name === 'stats') showStats();
  if (name === 'settings') Settings.open();
  if (!name) showLibrary();
}

function showLibrary() {
  if (cur) return;
  const last = items.find(i => i.id === location.hash.slice(1)) || items[0];
  if (last) select(last.id); else emptyState();
}

// ---- The list ----

function setFilter(name) {
  filter = name;
  document.querySelectorAll('[data-f]').forEach(b => b.setAttribute('aria-pressed', page !== 'stats' && b.dataset.f === name));
  renderList();
}
document.querySelectorAll('[data-f]').forEach(b => b.onclick = () => { if (page === 'stats') openPage(null); setFilter(b.dataset.f); });
$('#search').oninput = e => { query = e.target.value.trim().toLowerCase(); renderList(); };

const fits = item => filter === 'all' || (filter === 'star' ? item.star : item.kind === filter);
function matches(item) {
  if (!fits(item)) return false;
  if (!query) return true;
  const words = [item.title, item.note, item.name, item.tags, day(item), time(item), item.star && 'starred kept favourite favorite', item.kills && 'kill', item.deaths && 'death'];
  const text = words.filter(Boolean).join(' ').toLowerCase();
  return query.split(/\s+/).every(word => text.includes(word));
}

const NOTHING = {all: '', star: 'Nothing starred yet. Right-click a recording to star it.', clip: 'No clips yet.', session: 'No sessions yet.'};
let listed = '';
function renderList() {
  if (renaming) return;
  let html = '', last = '';
  for (const i of items.filter(matches)) {
    const d = day(i);
    if (d !== last) html += `<li class="group" role="presentation">${esc(last = d)}</li>`;
    const kd = i.kills + i.deaths ? ` \u00b7 <span class="kd" title="${count(i.kills, 'kill')}, ${count(i.deaths, 'death')}"><span class="k">+${i.kills}</span> / <span class="d">-${i.deaths}</span></span>`
      : i.job === 'running' ? ' \u00b7 reviewing...' : '';
    const picture = i.thumb ? `<img src="${url('/thumb', {id: i.id, v: i.mt || 0})}" alt="" loading="lazy" decoding="async">` : `<div class="ph" data-id="${i.id}" data-t="${Math.min(i.dur * .3, 90)}"></div>`;
    html += `<li class="item" role="option" tabindex="-1" data-id="${i.id}">${picture}
      <span><b>${esc(i.title || kindName(i))}${i.star ? `<span class="star" title="Starred, so it is never removed">${starIcon(true)}</span>` : ''}</b><small>${esc(time(i))} \u00b7 ${mins(i.dur)}</small><small>${size(i.size)}${kd}</small></span></li>`;
  }
  const list = $('#list');
  // The same rows stay, so nothing flickers.
  if (html !== listed) {
    listed = html;
    list.innerHTML = html || `<li class="note" role="presentation">${query ? 'Nothing found.' : NOTHING[filter]}</li>`;
    Thumbs.fill(list);
  }
  list.querySelectorAll('.item').forEach(row => row.setAttribute('aria-selected', !!cur && cur.id === row.dataset.id));
}

const rowOf = e => e.target.closest('.item'), itemOf = row => items.find(i => i.id === row.dataset.id);
$('#list').addEventListener('click', e => { const row = rowOf(e); if (row && !renaming) { if (page) openPage(null); select(row.dataset.id); } });
$('#list').addEventListener('dblclick', e => { const row = rowOf(e); if (row && e.target.closest('b')) renameRow(row); });
$('#list').addEventListener('contextmenu', e => { const row = rowOf(e); if (row) { e.preventDefault(); Ctx.open(itemOf(row), e.clientX, e.clientY); } });
$('#list').addEventListener('keydown', e => {
  if (renaming || Player.full) return;
  const rows = [...document.querySelectorAll('.item')], at = rows.findIndex(r => r.getAttribute('aria-selected') === 'true');
  if (!rows.length) return;
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    const row = rows[Math.max(0, Math.min(rows.length - 1, at + (e.key === 'ArrowDown' ? 1 : -1)))];
    row.focus();
    select(row.dataset.id);
  } else if (e.key === 'F2' && at >= 0) renameRow(rows[at]);
  else if (e.key === 'ContextMenu' && at >= 0) { const r = rows[at].getBoundingClientRect(); Ctx.open(itemOf(rows[at]), r.left + 60, r.top + 40); }
  else return;
  e.preventDefault();
  e.stopPropagation();
});

/** Puts a text field in the place of `el`. `done` gets the new text, or null if nothing changes. */
function editInPlace(el, value, hint, done) {
  const field = document.createElement('input');
  field.className = 'title-ed';
  field.maxLength = 80;
  field.value = value;
  field.placeholder = hint;
  el.replaceWith(field);
  renaming = true;
  field.focus();
  field.select();
  const finish = keep => {
    if (!renaming) return;
    renaming = false;
    const text = field.value.trim();
    field.replaceWith(el);
    done(keep && text !== value ? text : null);
  };
  field.onblur = () => finish(true);
  field.onclick = field.ondblclick = e => e.stopPropagation();
  field.onkeydown = e => {
    if (e.key === 'Enter' || e.key === 'Escape') { e.preventDefault(); finish(e.key === 'Enter'); }
    e.stopPropagation();
  };
}
function renameRow(row) {
  const item = itemOf(row);
  editInPlace(row.querySelector('b'), item.title, kindName(item), text => text !== null && saveTexts(item, {title: text}));
}

async function saveTexts(item, change) {
  try {
    const now = await post('/api/meta?id=' + item.id, {title: item.title, note: item.note, ...change});
    for (const known of [item, items.find(i => i.id === item.id), cur]) if (known && known.id === item.id) Object.assign(known, now);
    if (cur && cur.id === item.id) { $('#vtitle').textContent = titleOf(cur); $('#vmeta').innerHTML = facts(cur); }
    renderList();
  } catch (e) { complain(e); }
}

/** At once on screen, and back if the server says no. */
async function setStar(item, star) {
  const show = on => {
    for (const known of [item, items.find(i => i.id === item.id), cur]) if (known && known.id === item.id) known.star = on;
    renderList();
    if (cur) actions();
  };
  show(star);
  try {
    await post(`/api/star?id=${item.id}&on=${star ? 1 : 0}`);
    toast(star ? 'Starred. It is never removed on its own.' : 'Star removed.');
  } catch (e) { show(!star); complain(e); }
}

async function remove(id) {
  const at = items.findIndex(i => i.id === id), open = cur && cur.id === id;
  if (open) { leave(); $('#main').innerHTML = ''; }
  try {
    await post('/api/delete?id=' + id);
    items = items.filter(i => i.id !== id);
    renderList();
    toast('Moved to the Recycle Bin.');
    const next = items[Math.min(at, items.length - 1)];
    if (open && next) select(next.id); else showLibrary();
  } catch (e) {
    complain(e);
    if (open) select(id);
  }
}

/** What can be done with a recording: a right click in the list, or the three dots below the video. */
const Ctx = (() => {
  const box = $('#ctx');
  let item = null, below = false, sure = false;
  function close() {
    if (!item) return;
    item = null;
    box.hidden = true;
    document.querySelectorAll('.ctx-open').forEach(row => row.classList.remove('ctx-open'));
    if ($('#more')) $('#more').setAttribute('aria-expanded', false);
  }
  function rename() {
    const row = document.querySelector(`.item[data-id="${item.id}"]`);
    if (below) $('#vtitle').click(); else renameRow(row);
  }
  function render() {
    const {id, star} = item, entries = [
      ...(below ? [['Add a marker here', ICON.flag, addMarker, 'B'], ['Compare with another recording', ICON.pair, Pov.open], null]
        : [[star ? 'Remove the star' : 'Star, so it stays', ICON.star, () => setStar(item, !star)]]),
      ['Rename', ICON.pen, rename], ['Show in folder', ICON.folder, () => reveal(id)], null,
      [sure ? 'Move to the Recycle Bin?' : 'Delete', ICON.trash, () => remove(id)]
    ];
    box.innerHTML = entries.map(e => e ? `<button role="menuitem">${icon(e[1], e[1] === ICON.star && star ? 'full' : '')}<span>${e[0]}</span>${e[3] ? `<kbd>${e[3]}</kbd>` : ''}</button>` : '<hr>').join('');
    const buttons = box.querySelectorAll('button'), last = buttons[buttons.length - 1];
    entries.filter(Boolean).forEach((e, i) => { buttons[i].onclick = () => { e[2](); close(); }; });
    last.className = 'danger' + (sure ? ' arm' : '');
    if (!sure) last.onclick = () => { sure = true; render(); };
  }
  /** `under` the three dots, or at a point. */
  function open(what, x, y, under) {
    close();
    item = what;
    below = !!under;
    sure = false;
    const row = document.querySelector(`.item[data-id="${item.id}"]`);
    if (row && !below) row.classList.add('ctx-open');
    render();
    box.hidden = false;
    const r = box.getBoundingClientRect();
    box.style.left = Math.max(6, Math.min(below ? x - r.width : x, innerWidth - r.width - 8)) + 'px';
    box.style.top = Math.max(6, Math.min(y, innerHeight - r.height - 8)) + 'px';
  }
  document.addEventListener('pointerdown', e => { if (item && !box.contains(e.target) && !e.target.closest('#more')) close(); });
  for (const name of ['resize', 'blur']) addEventListener(name, close);
  for (const part of ['#list', '#main']) $(part).addEventListener('scroll', close);
  return {open, close, get on() { return !!item; }};
})();

// ---- The open recording ----

function emptyState() {
  const keys = state.hotkeys || {};
  $('#main').innerHTML = `<div class="empty"><div><h2>No recordings yet</h2>
    <p>Press <kbd>${esc(keys.session || 'Alt+F9')}</kbd> in Albion to start recording, and again to stop.<br><kbd>${esc(keys.clip || 'Alt+F10')}</kbd> saves the last ${mins(state.clip_secs || 120)} as a clip.</p></div></div>`;
}

async function select(id) {
  const row = items.find(i => i.id === id);
  if (!row) return;
  const turn = ++chosen, same = !!cur && cur.id === id;
  history.replaceState(null, '', location.pathname + location.search + '#' + id);
  if (!same) {
    leave();
    cur = {...row, chapters: [], markers: [], tracks: [], drawings: null, peaks: null, whole: false};
    renderList();
    showPlayer();
  }
  let item;
  try { item = await api('/api/item?id=' + id); } catch (e) { return; }
  if (turn !== chosen || !cur || cur.id !== id) return;
  const first = !cur.whole;
  cur = {...row, ...item, peaks: cur.peaks, whole: true};
  if (first) { Sound.load(); loadPeaks(id); }
  if (!Ink.on) Ink.load(cur.drawings);
  actions();
  analysis();
  Timeline.render();
}

/** Measured once for recordings that have none yet, which takes a moment. */
async function loadPeaks(id) {
  for (let tries = 0; tries < 60; tries++) {
    let peaks;
    try { peaks = await api('/api/peaks?id=' + id); } catch (e) { return; }
    if (!cur || cur.id !== id) return;
    if (!peaks || !peaks.pending) { cur.peaks = peaks; Timeline.render(); return; }
    await wait(1000);
  }
}

function showPlayer() {
  $('#main').innerHTML = `<div class="wrap">
    <div class="player" id="pl">
      <div class="stage" id="stage">
        <div class="zoom-wrap" id="zw"><video id="v" preload="auto" disablepictureinpicture src="${url('/media', {id: cur.id})}"></video><canvas id="ink"></canvas></div>
        <div class="pov2-box" id="pov2Box" hidden><video id="v2" preload="auto"></video><span class="pov2-tag" id="pov2Tag"></span></div>
        <div class="osd" id="osd" aria-hidden="true"></div>
      </div>${Player.html()}</div>
    <div class="titlebar"><div class="titles">
      <h2><button id="vtitle" title="Click to rename">${esc(titleOf(cur))}</button></h2>
      <div class="under"><p class="meta" id="vmeta">${facts(cur)}</p><input class="note-in" id="vnote" maxlength="240" placeholder="Add a note" value="${esc(cur.note)}" aria-label="Note"></div>
    </div><div class="actions" id="acts"></div></div>
    <div id="panels"><div class="panel" id="drawbar" hidden></div><div class="panel" id="sharebar" hidden></div><div class="panel" id="povbar" hidden></div></div>
    <div id="analysis"></div><div id="moments"></div></div>`;
  $('#main').scrollTop = 0;
  const v = $('#v'), title = $('#vtitle'), note = $('#vnote');
  title.onclick = () => { const item = cur; editInPlace(title, item.title, titleOf({...item, title: ''}), text => text !== null && saveTexts(item, {title: text})); };
  note.onchange = () => saveTexts(cur, {note: note.value});
  note.onkeydown = e => { if (e.key === 'Enter') note.blur(); };
  Zoom.attach();
  Pov.attach();
  Timeline.attach();
  Ink.attach();
  Player.attach();
  v.addEventListener('timeupdate', follow);
  v.addEventListener('error', () => {
    if (offline || !v.getAttribute('src') || $('#vmeta .bad')) return;
    const why = cur.codec === 'hevc' ? 'Install "HEVC Video Extensions" from the Microsoft Store to play it here.' : 'It cannot be played here.';
    $('#vmeta').insertAdjacentHTML('beforeend', ` <span class="bad">\u00b7 ${why}</span>`);
  });
  actions();
}

/** Below the title, with the day only if it is not in there already. */
const facts = item => [item.title && `${esc(day(item))} \u00b7 ${esc(time(item))}`, mins(item.dur), size(item.size), item.height + 'p'].filter(Boolean).join(' \u00b7 ');

function actions() {
  const box = $('#acts');
  if (!box || !cur) return;
  const item = cur, died = deathNear(0);
  box.innerHTML = (died ? '<button class="btn red" id="regear" title="Your nearest death with name, build and time on it, under 10 MB">Regear Proof</button>' : '')
    + `<button class="btn" id="quick" title="20 s before to 10 s after here, on your clipboard for Discord (C)">30 s clip</button>
      <button class="btn${Ink.on ? ' primary' : ''}" id="draw" title="Draw on the video (D)">${Ink.on ? 'Done' : 'Draw'}</button>
      <button class="btn primary" id="share" title="Pick a part and share it (S)">${Shr.on ? 'Close' : 'Share'}</button>
      <button class="tool" id="star" aria-pressed="${!!item.star}" title="${item.star ? 'Starred, so it is never removed' : 'Star it, so it is never removed'}" aria-label="Star">${starIcon(item.star)}</button>
      <button class="tool" id="more" aria-haspopup="menu" aria-expanded="false" title="More" aria-label="More">${icon(ICON.more, 'dots')}</button>`;
  if (died) $('#regear').onclick = () => regearProof(deathNear($('#v').currentTime));
  $('#quick').onclick = quickClip;
  $('#draw').onclick = Ink.toggle;
  $('#share').onclick = () => Shr.on ? Shr.close() : Shr.open();
  $('#star').onclick = () => setStar(item, !item.star);
  $('#more').onclick = () => {
    if (Ctx.on) { Ctx.close(); return; }
    const r = $('#more').getBoundingClientRect();
    Ctx.open(item, r.right, r.bottom + 6, true);
    $('#more').setAttribute('aria-expanded', true);
  };
}

/** Adds a marker where the video is, or takes one away. */
async function changeMarkers(change) {
  const id = cur.id;
  try {
    const now = await post('/api/markers?id=' + id, change);
    if (!cur || cur.id !== id) return;
    Object.assign(cur, now);
    Timeline.render();
    moments();
  } catch (e) { complain(e); }
}
async function addMarker() {
  const t = $('#v').currentTime;
  await changeMarkers({t});
  toast(`Marker at ${clock(t)}`);
}

/** A moment before `t`, to see how it came to it. */
function seek(t) {
  const v = $('#v');
  if (!v) return;
  v.currentTime = Math.max(0, t - 3);
  v.play().catch(() => {});
  v.scrollIntoView({behavior: 'smooth', block: 'nearest'});
}

/** Marks the fight that is on screen. */
function follow() {
  const t = $('#v').currentTime;
  let now = null;
  const all = document.querySelectorAll('.fight');
  all.forEach(f => { if (+f.dataset.t - 20 <= t && t <= +f.dataset.t + 8) now = f; });
  all.forEach(f => f.classList.toggle('now', f === now));
}

// ---- The review ----

const jump = (t, html) => `<li><button data-t="${t}"><span class="t">${clock(t)}</span><span>${html}</span></button></li>`;

function battles() {
  const all = cur.battles;
  if (!feat('battles') || !all || !all.length) return '';
  return '<h3>ZvZ battles <span class="sub">\u00b7 from the official battle reports</span></h3>' + all.map(b => {
    const guilds = (b.guilds || []).map(g => `<tr class="${g.mine ? 'mine' : ''}"><td>${esc(g.name)}${g.alliance ? ` <span class="sub">[${esc(g.alliance)}]</span>` : ''}</td><td class="n k">${g.kills}</td><td class="n d">${g.deaths}</td></tr>`).join('');
    const deaths = (b.deaths || []).map(d => jump(Math.max(0, d.t), `${esc(d.name)} <span class="sub">by ${esc(d.by)}${d.byGuild ? ` [${esc(d.byGuild)}]` : ''}</span>`)).join('');
    return `<div class="battle"><ul class="chapters">${jump(Math.max(0, b.t), `<b>Battle</b> \u00b7 ${count(b.players, 'player')} \u00b7 ${count(b.kills, 'kill')} \u00b7 ${Math.round(b.fame).toLocaleString()} fame`)}</ul>
      <p class="sub link"><a href="https://albiononline.com/killboard/battles/${encodeURIComponent(b.id)}" target="_blank" rel="noopener">Battle report</a></p>
      <div class="cols"><table class="tbl"><tr><th>Guild</th><th class="n">Kills</th><th class="n">Deaths</th></tr>${guilds}</table>
      ${deaths ? `<div><p class="sub">Guildmates who died</p><ul class="chapters">${deaths}</ul></div>` : '<p class="note">No guildmate died.</p>'}</div></div>`;
  }).join('');
}

const itemPicture = name => `<img src="https://render.albiononline.com/v1/item/${encodeURIComponent(name)}.png?size=64" alt="" loading="lazy">`;
function fighter(p) {
  if (!p || !p.name) return '';
  const gear = p.gear && p.gear.length ? p.gear : p.icon ? [p.icon] : [];
  const text = [`<b>${esc(p.name)}</b>` + (p.weapon ? ', ' + esc(p.weapon) : ''), p.ip && `${Math.round(p.ip)} IP`].filter(Boolean).join(' \u00b7 ');
  return `<div class="side">${gear.map(itemPicture).join('')}<span>${text}</span></div>`;
}

function fightCard(f, i) {
  const at = Math.max(0, f.t - 1).toFixed(1);
  const facts = [esc(f.sub), f.silver && feat('silver') && silver(f.silver) + (f.kill ? ' destroyed' : ' lost')].filter(Boolean).join(' \u00b7 ');
  return `<li class="fight" data-t="${f.t}" tabindex="0"><div class="time">${clock(f.t)}</div>
    <div class="ph shot" data-id="${cur.id}" data-t="${at}" data-at="${at}"></div>
    <div><h4><span class="tag ${f.kill ? 'k' : 'd'}">${f.kill ? 'Kill' : 'Death'}</span>${esc(f.who)}<span class="sub">${facts}</span>${f.kill ? '' : `<button class="chip red" data-rg="${i}" title="This death with name, build and time on it, under 10 MB">Regear Proof</button>`}</h4>
    <p class="verdict">${esc(f.verdict)}</p><ul class="notes">${(f.notes || []).map(n => `<li>${esc(n)}</li>`).join('')}</ul>
    <div class="gear">${[fighter(f.me), fighter(f.them)].join('')}</div>
    ${(f.comms || []).map(c => `<p class="quote">&ldquo;${esc(c)}&rdquo;</p>`).join('')}</div></li>`;
}

function reviewPart() {
  const r = cur.review, job = cur.job || '', running = job === 'running';
  if (running) return `<h3>Review</h3><p class="note"><span class="spin"></span>Reading your kills and deaths from the Albion killboard. They can take some minutes to appear there.</p>`;
  const problem = job && job !== 'done' ? job.replace(/^partial: /, '') : '';
  if (!r) {
    if (cur.kind !== 'session' || !feat('review')) return '';
    const why = problem || (state.player ? 'Your fights become chapters with a breakdown here, from the public killboard.' : 'Enter your character name in Settings to get a review of every fight.');
    const button = cur.can_review ? '<button class="btn primary" id="build">Build the review</button>' : state.player ? '' : '<button class="btn" id="toSettings">Open Settings</button>';
    return `<h3>Review</h3><p class="note">${esc(why)}</p>${button && `<p>${button}</p>`}`;
  }
  const money = feat('silver') ? [r.silverWon && `${silver(r.silverWon)} destroyed`, r.silverLost && `${silver(r.silverLost)} lost`] : [];
  const score = [`<b class="k">${r.kills}</b> ${r.kills === 1 ? 'kill' : 'kills'}`, `<b class="d">${r.deaths}</b> ${r.deaths === 1 ? 'death' : 'deaths'}`,
    `${Math.round(r.fameWon).toLocaleString()} kill fame`, `${Math.round(r.fameLost).toLocaleString()} fame given`, ...money].filter(Boolean);
  const extras = [['copySum', 'Copy for Discord'], (r.fights || []).length > 1 && cur.kind === 'session' && ['reel', 'Make a highlights video'], cur.can_review && ['build', 'Review again']];
  return `<div class="score-row"><p class="score">${score.join(' &nbsp;\u00b7&nbsp; ')}</p><div class="extras">${extras.filter(Boolean).map(([id, text]) => `<button class="tool quiet" id="${id}">${text}</button>`).join('')}</div></div>${problem ? `<p class="note">${esc(problem)}</p>` : ''}
    ${(r.takeaways || []).length ? `<h3>Takeaways</h3><ul class="take">${r.takeaways.map(t => `<li>${esc(t)}</li>`).join('')}</ul>` : ''}
    ${(r.fights || []).length ? `<h3>Fights <span class="sub">\u00b7 click one to jump to it</span></h3><ol class="fights">${r.fights.map(fightCard).join('')}</ol>` : ''}`;
}

function analysis() {
  const box = $('#analysis');
  if (!box || !cur || !cur.whole) return;
  box.innerHTML = reviewPart() + battles();
  Thumbs.fill(box);
  box.querySelectorAll('.fight').forEach(f => {
    f.onclick = e => { if (!e.target.closest('button')) seek(+f.dataset.t); };
    f.onkeydown = e => { if (e.key === 'Enter' && e.target === f) seek(+f.dataset.t); };
  });
  box.querySelectorAll('[data-rg]').forEach(b => b.onclick = () => regearProof(cur.review.fights[+b.dataset.rg]));
  box.querySelectorAll('.chapters button').forEach(b => b.onclick = () => seek(+b.dataset.t));
  const id = cur.id, on = (name, run) => { if ($(name)) $(name).onclick = run; };
  on('#build', async () => { try { cur.job = (await post('/api/analyze?id=' + id)).job; analysis(); } catch (e) { complain(e); } });
  on('#toSettings', () => Settings.show('albion'));
  on('#copySum', copySummary);
  on('#reel', async () => {
    toast('Making the highlights...', 'Cancel', Export.cancel, true);
    try {
      const made = await post('/api/highlights?id=' + id);
      await refresh();
      toast(`Highlights saved to your clips (${mins(made.dur)}).`, 'Open', () => select(made.id));
    } catch (e) { complain(e); }
  });
  moments();
}

/** Markers and drawings, in order. */
function moments() {
  const box = $('#moments');
  if (!box || !cur) return;
  const all = [
    ...(cur.markers || []).map(m => ({t: m.t, text: m.label || 'Marker', look: 'm', drop: () => changeMarkers({t: m.t, remove: true})})),
    ...(cur.drawings || []).map(m => ({t: m.t, text: Ink.summary(m), look: 'c', drawing: m, drop: () => Ink.drop(m)}))
  ].sort((x, y) => x.t - y.t);
  box.innerHTML = all.length ? `<h3>Moments</h3><ul class="chapters">${all.map((m, i) => `<li><button data-go="${i}"><span class="t">${clock(m.t)}</span><span class="sign ${m.look}"></span>${esc(m.text)}</button>
    ${m.drawing ? `<button class="tool quiet" data-clip="${i}" title="A clip that stops on this drawing">Clip</button><button class="tool quiet" data-copy="${i}" title="The picture with the drawing, for Discord">Copy</button>` : ''}<button class="tool" data-drop="${i}" title="Remove" aria-label="Remove">${icon(ICON.trash)}</button></li>`).join('')}</ul>` : '';
  const each = (name, run) => box.querySelectorAll(`[data-${name}]`).forEach(b => b.onclick = () => run(all[+b.dataset[name]]));
  each('go', m => m.drawing ? Ink.go(m.drawing) : seek(m.t));
  each('clip', m => Shr.openAround(m.t));
  each('copy', m => Ink.copy(m.drawing));
  each('drop', m => m.drop());
}

// ---- Stats ----

$('#statsBtn').onclick = () => openPage(page === 'stats' ? null : 'stats');
$('#setBtn').onclick = () => openPage(page === 'settings' ? null : 'settings');

async function showStats() {
  $('#page').innerHTML = '<div class="wrap"><h2>Stats</h2><p class="note"><span class="spin"></span>Loading...</p></div>';
  let st;
  try { st = await api('/api/stats'); } catch (e) { complain(e); return; }
  if (page !== 'stats') return;
  const none = '<p class="note">Not enough fights yet.</p>';
  const table = (title, rows, first) => `<div><h3>${title}</h3>${rows && rows.length ? `<table class="tbl"><tr><th>${first}</th><th class="n">Kills</th><th class="n">Deaths</th></tr>${rows.map(r => `<tr><td>${esc(r.label)}</td><td class="n k">${r.kills}</td><td class="n d">${r.deaths}</td></tr>`).join('')}</table>` : none}</div>`;
  let html = '<div class="wrap"><h2>Stats</h2>';
  if (!st || !st.total) html += '<p class="meta">Your kills and deaths collect here while ZergVOD runs, from the public killboard. Play a while and come back.</p>';
  else {
    const money = st.silver ? ` &nbsp;\u00b7&nbsp; ${silver(st.silver.lost)} lost &nbsp;\u00b7&nbsp; ${silver(st.silver.destroyed)} destroyed` : '';
    const killers = (st.repeatKillers || []).map(r => `<tr><td>${esc(r.label)}</td><td class="sub">${esc(r.weapon)}</td><td class="n d">${r.deaths}</td></tr>`).join('');
    html += `<p class="meta">${count(st.total, 'fight')} since ${new Date(st.since).toLocaleDateString(undefined, {day: 'numeric', month: 'short', year: 'numeric'})}</p>
      <p class="score"><b class="k">${st.kills}</b> kills &nbsp;\u00b7&nbsp; <b class="d">${st.deaths}</b> deaths${money}</p><div class="cols">
      ${table('Against these weapons', st.byFoeWeapon, 'Enemy weapon')}${table('Your builds', st.byBuild, 'Your weapon')}
      ${table('Item power', st.byGear, 'Gear gap')}${table('Fight size', st.bySize, 'Fight')}
      <div><h3>Players who keep killing you</h3>${killers ? `<table class="tbl"><tr><th>Player</th><th>Last weapon</th><th class="n">Deaths</th></tr>${killers}</table>` : '<p class="note">Nobody has killed you twice yet.</p>'}</div>
      ${st.byActivity && st.byActivity.length ? table('By activity', st.byActivity, 'Activity') : ''}</div>`;
  }
  $('#page').innerHTML = html + '</div>';
}

// ---- Keys ----

function playerKey(k, onButton) {
  const v = $('#v'), move = s => { v.currentTime = Math.max(0, Math.min(dur(), v.currentTime + s)); if (Math.abs(s) >= 1) Player.osd(`${s > 0 ? '+' : '-'}${Math.abs(s)} s`); };
  const volume = d => Player.osd(`Volume ${Sound.volume(Math.round((Sound.level + d) * 10) / 10)}%`);
  const speed = d => {
    const at = SPEEDS.indexOf(v.playbackRate);
    v.playbackRate = SPEEDS[Math.max(0, Math.min(SPEEDS.length - 1, at + d))];
    Player.osd(`Speed ${v.playbackRate}x`);
  };
  if (k === 'k' || (k === ' ' && (!onButton || Player.full))) Player.togglePlay();
  else if (k === ',' || k === '.') { v.pause(); move((k === '.' ? 1 : -1) / (cur.fps || 60)); }
  else if (k === 'j' || k === 'arrowleft') move(-5);
  else if (k === 'l' || k === 'arrowright') move(5);
  else if (k === '[' || k === ']') speed(k === ']' ? 1 : -1);
  else if (k === 'm') Sound.mute();
  else if (k === 'escape' && Player.full) Player.toggle();
  else if (k === '0') { Zoom.reset(); Player.osd('Zoom 100%'); }
  else if (k === 'arrowup' && Player.full) volume(.1);
  else if (k === 'arrowdown' && Player.full) volume(-.1);
  else return false;
  if (k !== ',' && k !== '.') Player.wake();
  return true;
}

function viewerKey(k) {
  if (k === 'f') Player.toggle();
  else if (k === 'd') Ink.toggle();
  else if (k === 's') Shr.open();
  else if (k === 'y') Shr.open('youtube');
  else if (k === 'c') quickClip();
  else if (k === 'b') addMarker();
  else return false;
  return true;
}

document.addEventListener('keydown', e => {
  const k = e.key.toLowerCase(), handled = () => e.preventDefault();
  if (k === 'escape' && (Ctx.on || Sound.open)) { Ctx.close(); Sound.close(); handled(); return; }
  if (e.target.closest('input:not([type=range]),textarea,select')) {
    if (k === 'escape') { if (e.target.id === 'search') { e.target.value = query = ''; renderList(); } e.target.blur(); }
    return;
  }
  if (Settings.key(e)) { handled(); return; }
  if (k === '/' && !e.ctrlKey && !e.altKey) { $('#search').focus(); $('#search').select(); handled(); return; }
  if (page) { if (k === 'escape') openPage(null); return; }
  if (!cur || !$('#v')) return;
  if (Ink.on) { if (Ink.key(e, k)) handled(); return; }
  if (e.ctrlKey || e.altKey || e.metaKey) return;
  const onButton = !!e.target.closest('button,a');
  if ((Shr.on && Shr.key(k, e.target)) || playerKey(k, onButton) || viewerKey(k)) handled();
});

// ---- What the server tells ----

async function refresh() {
  const known = new Set(items.map(i => i.id)), had = items.length > 0;
  items = await api('/api/list');
  renderList();
  const added = had && items.find(i => !known.has(i.id));
  if (added && !matches(added)) toast(`New ${added.kind} saved`, 'Show', () => {
    $('#search').value = query = '';
    setFilter('all');
    select(added.id);
  });
  else if (added) $('#list').scrollTop = 0;
  if (cur && !items.some(i => i.id === cur.id)) { leave(); $('#main').innerHTML = ''; }
  if (cur) select(cur.id); else showLibrary();
}

let app = null, later = null, updating = false;
function showUpdate() {
  const u = state.update, box = $('#upd');
  $('#chkUpdBtn').hidden = !u;
  box.hidden = !u || u.version === later;
  if (box.hidden) return;
  const failed = u.status.startsWith('error: ');
  if (failed) updating = false;
  const loading = updating || u.status === 'downloading';
  $('#updT').textContent = `ZergVOD ${u.version} is out`;
  $('#updN').textContent = u.notes || '';
  $('#updN').hidden = !u.notes || failed || loading;
  $('#updP').textContent = failed ? u.status.slice(7) : loading ? 'Downloading. ZergVOD restarts on its own in a few seconds.' : 'It takes a few seconds. Your settings and recordings stay as they are.';
  $('#updGo').disabled = loading;
}
$('#chkUpdBtn').onclick = () => { later = null; showUpdate(); };
$('#updLater').onclick = () => { later = state.update && state.update.version; showUpdate(); };
$('#updGo').onclick = async () => {
  updating = true;
  if (state.update) state.update.status = '';
  showUpdate();
  try { await post('/api/update'); } catch (e) { updating = false; showUpdate(); complain(e); }
};

function showLive() {
  const recording = state.state === 'recording', holds = recording || state.state === 'buffering', saving = state.saving > 0;
  $('#status').textContent = saving ? 'Saving...' : recording ? `Recording \u00b7 ${clock(state.elapsed_secs)}` : holds ? 'Ready for a clip' : state.status;
  $('#status').title = state.status;
  $('#dot').className = 'dot' + (recording ? ' rec' : holds ? ' live' : state.state === 'error' ? ' bad' : '');
  const keys = state.hotkeys || {}, rec = $('#recBtn'), clip = $('#clipBtn');
  rec.textContent = recording ? 'Stop' : 'Record';
  rec.classList.toggle('on', recording);
  rec.title = `${recording ? 'Stop and save the session' : 'Start a session'} (${keys.session})`;
  clip.hidden = !holds;
  clip.title = `Save the last ${mins(state.clip_secs)} (${keys.clip})`;
  $('#statsBtn').hidden = !feat('stats');
  const st = state.storage;
  if (st) {
    const p = Math.min(100, st.used / Math.max(1, st.limit) * 100), box = $('#store');
    box.className = 'store' + (p > 95 ? ' full' : '');
    box.hidden = false;
    $('#storeText').textContent = `${size(st.used)} of ${size(st.limit)} used` + (st.from_before ? `, ${size(st.from_before)} older` : '');
    $('#storeBar').style.width = p + '%';
  }
}
/** `run` with the button off until it is over. */
const once = (button, run) => async () => { button.disabled = true; try { await run(); } catch (e) { complain(e); } finally { button.disabled = false; poll(); } };
$('#recBtn').onclick = once($('#recBtn'), async () => toast((await post('/api/record/toggle')).message));
$('#clipBtn').onclick = once($('#clipBtn'), async () => { const {id} = await post('/api/replay/save'); await refresh(); toast('Clip saved', 'Open', () => select(id)); });

let polling = false, features = '';
async function poll() {
  if (polling) return;
  polling = true;
  try {
    state = await api('/api/state');
    if (app && state.app !== app) { location.reload(); return; }
    app = state.app;
    if (offline) {
      offline = false;
      const v = $('#v');
      if (v && v.error) { const t = v.currentTime; v.load(); v.currentTime = t; }
    }
    showLive();
    showUpdate();
    const now = JSON.stringify([state.player, state.features]);
    if (features && now !== features && cur) { actions(); analysis(); }
    features = now;
    if (state.first_run) Welcome.open();
    if (state.v !== version) { await refresh(); version = state.v; }
    if (state.select) { if (!items.some(i => i.id === state.select)) await refresh(); if (page) openPage(null); select(state.select); }
    if (state.show_view) openPage(state.show_view === 'settings' ? 'settings' : null);
  } catch (e) {
    offline = true;
    $('#status').textContent = 'ZergVOD is not running';
    $('#dot').className = 'dot bad';
  } finally { polling = false; }
}
(async () => {
  if (API.initialView === 'settings') openPage('settings');
  for (;;) {
    if (!document.hidden) await poll();
    await wait(state.saving > 0 || state.state === 'recording' ? 800 : 2000);
  }
})();
document.addEventListener('visibilitychange', () => { if (!document.hidden) poll(); });
addEventListener('focus', () => poll());

'use strict';
// What every part of the page uses: the server, texts, icons, the message at the bottom.

const API = window.__ZERGVOD_API__;
const $ = s => document.querySelector(s);
const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'}[c]));
const wait = ms => new Promise(done => setTimeout(done, ms));

async function api(path, options = {}) {
  const answer = await fetch(API.baseUrl + path, {...options, headers: {Authorization: 'Bearer ' + API.token}});
  const body = await answer.json().catch(() => null);
  if (!answer.ok) throw new Error((body && body.error) || 'ZergVOD did not answer');
  return body;
}
const post = (path, body) => api(path, {method: 'POST', body: body === undefined ? undefined : JSON.stringify(body)});
const url = (path, query) => API.baseUrl + path + '?' + new URLSearchParams({...query, token: API.token});

const clock = s => {
  s = Math.max(0, Math.floor(s || 0));
  const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, x = String(s % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${x}` : `${m}:${x}`;
};
const mins = s => {
  if (s < 59.5) return Math.round(s) + ' s';
  // To the second while it is short, as for the length of a clip.
  if (s < 600) return Math.floor(Math.round(s) / 60) + ' min' + (Math.round(s) % 60 ? ` ${Math.round(s) % 60} s` : '');
  const m = Math.round(s / 60);
  return m < 60 ? m + ' min' : Math.floor(m / 60) + ' h ' + m % 60 + ' min';
};
const size = b => b >= 1e9 ? (b / 1e9).toFixed(b < 1e11 && b % 1e9 ? 1 : 0) + ' GB' : Math.max(1, Math.round(b / 1e6)) + ' MB';
const day = item => new Date(item.start_unix_ms).toLocaleDateString(undefined, {weekday: 'short', day: 'numeric', month: 'short'});
const time = item => new Date(item.start_unix_ms).toLocaleTimeString(undefined, {hour: '2-digit', minute: '2-digit'});
const kindName = item => item.kind === 'session' ? 'Session' : 'Clip';
const titleOf = item => item.title || `${kindName(item)} \u00b7 ${day(item)} \u00b7 ${time(item)}`;
const count = (n, one, many) => `${n} ${n === 1 ? one : many || one + 's'}`;

const ICON = {
  star: 'M12 3.3l2.7 5.6 6.1.8-4.5 4.2 1.2 6.1-5.5-3-5.5 3 1.2-6.1-4.5-4.2 6.1-.8z',
  folder: 'M3.5 6h6l2 2.5h9v10h-17z',
  trash: 'M4 7h16M9.5 7V4h5v3M6 7l1 13h10l1-13',
  more: 'M5.5 12h.01M12 12h.01M18.5 12h.01',
  pen: 'M4 20l3.5-.8L19 7.7 16.3 5 4.8 16.5zM14.5 6.8l2.7 2.7',
  flag: 'M7 20.5V4h10.5l-2.6 4 2.6 4H7',
  pair: 'M3.5 6h7.5v12H3.5zM13 6h7.5v12H13z',
  fullscreen: 'M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5',
  window: 'M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5',
  volume: 'M4 10v4h4l5 4V6l-5 4zM16.5 8.5a5 5 0 0 1 0 7M19 6a8.5 8.5 0 0 1 0 12',
  muted: 'M4 10v4h4l5 4V6l-5 4zM16 9l5 6M21 9l-5 6'
};
const icon = (d, cls) => `<svg class="i${cls ? ' ' + cls : ''}" viewBox="0 0 24 24" aria-hidden="true"><path d="${d}"/></svg>`;
const starIcon = on => icon(ICON.star, on ? 'full' : '');
const PLAY = '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="M7 5l12 7-12 7z" fill="currentColor" stroke="none"/></svg>';
const PAUSE = '<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="M7 5h3v14H7zM14 5h3v14h-3z" fill="currentColor" stroke="none"/></svg>';

/** The rows of the list, the open recording, and what `/api/state` said last. */
let items = [], cur = null, state = {}, offline = false;
const feat = name => !!(state.features || {})[name];
const dur = () => { const v = $('#v'); return (v && isFinite(v.duration) && v.duration) || (cur && cur.dur) || 1; };

let toastTimer;
/** `stay` keeps the message until the next one, for work that goes on. */
function toast(text, action, run, stay) {
  const box = $('#toast');
  // In fullscreen, only what is inside the player is on screen.
  (document.fullscreenElement || document.body).appendChild(box);
  box.innerHTML = `<span>${esc(text)}</span>${action ? `<button>${esc(action)}</button>` : ''}`;
  if (action) box.querySelector('button').onclick = run;
  box.classList.add('show');
  clearTimeout(toastTimer);
  if (!stay) toastTimer = setTimeout(() => box.classList.remove('show'), Math.max(3500, text.length * 60));
}
const complain = error => toast(error.message);

async function copyText(text, said) {
  try { await post('/api/copytext', {text}); toast(said); }
  catch (e) { complain(e); }
}
const reveal = id => post('/api/reveal?id=' + id).catch(complain);

/** Pictures for the list and the fights, made from the video the first time they are on screen. */
const Thumbs = (() => {
  const queue = [];
  let busy = false;
  const watch = new IntersectionObserver(seen => seen.forEach(entry => {
    if (!entry.isIntersecting) return;
    watch.unobserve(entry.target);
    queue.push(entry.target);
    work();
  }));

  /** Puts pictures into the `.ph` boxes below `root`: `data-id`, `data-t` (seconds), `data-at` for a fight. */
  const fill = root => root.querySelectorAll('.ph[data-id]').forEach(box => watch.observe(box));

  function show(box, src) {
    const img = new Image();
    img.className = box.className.replace(/\bph\b/, '').trim();
    img.alt = '';
    img.src = src;
    return img.decode().then(() => box.replaceWith(img));
  }

  async function work() {
    if (busy) return;
    busy = true;
    for (let box; (box = queue.shift());) {
      if (!box.isConnected) continue;
      const {id, t, at} = box.dataset, place = at === undefined ? {id} : {id, at};
      try {
        if (!await show(box, url('/thumb', place)).then(() => true, () => false)) {
          const jpeg = await grab(id, +t, at === undefined);
          await api('/api/thumb?' + new URLSearchParams(place), {method: 'POST', body: jpeg});
          const row = at === undefined && items.find(i => i.id === id);
          if (row) row.thumb = true;
          await show(box, url('/thumb', {...place, n: Date.now()}));
        }
      } catch (e) { /* The empty box stays. The next look at the list tries again. */ }
    }
    busy = false;
  }

  /** The picture at `t`. With `any`, another one if that is a black loading screen. */
  async function grab(id, t, any) {
    const v = document.createElement('video');
    v.muted = true;
    v.preload = 'auto';
    const event = name => new Promise((done, fail) => {
      v.addEventListener(name, done, {once: true});
      v.addEventListener('error', () => fail(new Error('This video cannot be read')), {once: true});
      setTimeout(() => fail(new Error('This video takes too long')), 15000);
    });
    try {
      const loaded = event('loadeddata');
      v.src = url('/media', {id});
      await loaded;
      const c = document.createElement('canvas'), dark = document.createElement('canvas');
      c.width = 336;
      c.height = 189;
      dark.width = dark.height = 8;
      const small = dark.getContext('2d');
      for (const place of any ? [t, v.duration * .6, v.duration * .85] : [t]) {
        const seeked = event('seeked');
        v.currentTime = Math.max(.05, Math.min(place, v.duration - .1));
        await seeked;
        small.drawImage(v, 0, 0, 8, 8);
        if (small.getImageData(0, 0, 8, 8).data.reduce((sum, x, i) => i % 4 === 3 ? sum : sum + x, 0) > 192 * 16) break;
      }
      const s = Math.min(c.width / v.videoWidth, c.height / v.videoHeight), w = v.videoWidth * s, h = v.videoHeight * s;
      c.getContext('2d').drawImage(v, (c.width - w) / 2, (c.height - h) / 2, w, h);
      return await new Promise(done => c.toBlob(done, 'image/jpeg', .82));
    } finally {
      v.removeAttribute('src');
      v.load();
    }
  }
  return {fill};
})();

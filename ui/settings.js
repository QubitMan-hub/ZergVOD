// Settings, which are saved as soon as they are changed, and the questions of the first start.

const Settings = (() => {
  const TABS = {recording: 'Recording', sound: 'Sound', hotkeys: 'Hotkeys', albion: 'Albion', app: 'App'};
  let tab = 'recording', cfg = null, probe = null, system = null, targets = null, listening = null, pausing = Promise.resolve();

  const value = path => path.split('.').reduce((o, k) => o[k], cfg);
  const patch = (path, v) => path.split('.').reverse().reduce((o, k) => ({[k]: o}), v);

  // ---- Parts ----
  const row = (label, control, hint) => `<div class="set"><div class="what"><b>${label}</b>${hint ? `<small>${hint}</small>` : ''}</div><div class="how">${control}</div></div>`;
  const toggle = (path, label, hint, off) => `<label class="set"><span class="what"><b>${label}</b>${hint ? `<small>${hint}</small>` : ''}</span><input type="checkbox" class="switch" data-k="${path}"${value(path) ? ' checked' : ''}${off ? ' disabled' : ''}></label>`;
  /** `options`: [value, text]. A saved value that is not among them is kept and shown. */
  function choice(path, label, options, hint, off) {
    const now = JSON.stringify(value(path));
    const all = options.map(([v, text, no]) => [JSON.stringify(v), text, no]);
    if (!all.some(([v]) => v === now)) all.push([now, typeof value(path) === 'object' && value(path) ? 'Saved device (not connected)' : `${value(path)}`]);
    const list = all.map(([v, text, no]) => `<option value="${esc(v)}"${v === now ? ' selected' : ''}${no ? ' disabled' : ''}>${esc(text)}</option>`).join('');
    return row(label, `<select data-k="${path}" aria-label="${label}"${off ? ' disabled' : ''}>${list}</select>`, hint);
  }
  /** A list for several settings at once. `options`: [what to save, text, whether it is chosen]. */
  let bundles = [];
  const bundle = (label, options, hint) => {
    const at = bundles.push(options) - 1;
    return row(label, `<select data-bundle="${at}" aria-label="${label}">${options.map(([, text, on], i) => `<option value="${i}"${on ? ' selected' : ''}>${esc(text)}</option>`).join('')}</select>`, hint);
  };
  const button = (id, text, cls) => `<button class="btn${cls ? ' ' + cls : ''}" id="${id}">${text}</button>`;
  const heading = text => `<h3>${text}</h3>`;
  const seconds = n => [n, n < 120 && n % 60 ? `${n} seconds` : count(n / 60, 'minute')];

  // ---- Pages ----
  function recording() {
    const kbps = state.kbps || 20000, sound = 4 * cfg.audio.bitrate_kbps, secs = cfg.replay_duration_secs + 5;
    // Long fights stay a fifth above the bitrate, short ones take 20 seconds of it more. Same as replay_ring_mb().
    const perHour = (kbps * 1.2 + sound) * 3600 / 8 / 1e6;
    const ram = Math.min(cfg.replay_max_ram_mb, Math.round((kbps * (secs * 1.2 + 20) + sound * secs) / 8 / 1024 + 8));
    const has = codec => !probe || probe.encoders.some(e => e.codec === codec), format = (codec, text) => [codec, text + (has(codec) ? '' : ' (not on this PC)'), !has(codec)];
    const hdr = probe && probe.monitors.some(m => m.is_hdr), auto = cfg.capture_target.mode === 'auto_albion', fixed = cfg.video_bitrate_kbps;
    const st = state.storage || {}, limits = [20, 50, 100, 200, 500, 1000].map(n => [n, `${n} GB`]);
    return heading('What to record') + target()
      + toggle('instant_replay_enabled', 'Always ready for a clip', `${auto ? 'While Albion is open. ' : ''}In memory, never on the disk. Off: clips only while a session is recorded.`)
      + choice('replay_duration_secs', 'Clip length', [30, 60, 120, 180, 300].map(seconds), `Up to ${ram} MB of memory.`)
      + (auto ? toggle('albion.auto_record', 'Record every session', 'Starts when Albion opens and ends when it closes.') : '')
      + heading('Picture')
      + bundle('Quality', [...[['balanced', 'Balanced, smaller files'], ['high', 'High'], ['ultra', 'Ultra, large files']].map(([q, text]) => [{video_quality: q, video_bitrate_kbps: 0}, text, !fixed && cfg.video_quality === q]),
        ...[...new Set([8, 16, 25, 40, 60, 80, fixed / 1000])].filter(Boolean).sort((x, y) => x - y).map(n => [{video_bitrate_kbps: n * 1000}, `${n} Mbps`, fixed === n * 1000])], `Up to ${perHour.toFixed(1)} GB per hour in busy fights.`)
      + choice('fps', 'Frame rate', [[30, '30 fps'], [60, '60 fps'], [120, '120 fps']])
      + choice('video_codec', 'Format', [['h264', 'H.264, plays everywhere'], format('hevc', 'HEVC, smaller files'), format('av1', 'AV1, smallest files')], state.codec_fallback ? `${esc(state.codec_fallback.toUpperCase())} did not start on this PC, so ZergVOD records another format.` : '')
      + (hdr || cfg.hdr_mode !== 'tone_map_sdr' ? choice('hdr_mode', 'HDR', [['tone_map_sdr', 'Convert to normal colors'], ['preserve_hdr10', 'Keep HDR10 (HEVC or AV1)']]) : '')
      + heading('Storage')
      + row('Folder', `<span class="path" title="${esc(cfg.output_dir || '')}"><bdi>${esc(folder())}</bdi></span>${button('pickFolder', 'Change...')}`)
      + choice('storage.limit_gb', 'Use up to', [[0, `Automatic${st.limit && !cfg.storage.limit_gb ? `, ${size(st.limit)}` : ''}`], ...limits], `${size(st.used || 0)} used. After that the oldest go to the Recycle Bin. Starred ones${st.from_before ? ` and the ${size(st.from_before)} from before version 5` : ''} always stay.`)
      + choice('storage.session_keep_days', 'Remove sessions after', [[7, '7 days'], [14, '14 days'], [30, '30 days'], [90, '90 days'], [0, 'Never']]);
  }
  const folder = () => cfg.output_dir || (state.os === 'windows' ? 'Videos\\ZergVOD' : 'Videos/ZergVOD');

  /** The value of the list, and what it stands for. */
  function target() {
    const now = cfg.capture_target, mode = now.mode, t = targets || {monitors: [], windows: []};
    const list = [['auto_albion', 'Albion Online, by itself']];
    const screens = t.monitors.length > 1 ? t.monitors.map(m => [`monitor:${m.id}`, `${m.name}, ${m.width}x${m.height}`]) : [];
    list.push(['primary_monitor', 'The main screen'], ...screens);
    const names = new Map(t.windows.map(w => [w.process_name || w.title, w.title]));
    for (const [name, title] of names) list.push([`window:${name}`, `Window: ${title.slice(0, 60)}`]);
    if (mode === 'region') list.push(['region', `Part of the screen, ${now.width}x${now.height}`]);
    list.push(t.desktop_picks_screen ? ['pickScreen', 'Choose the screen...'] : ['pickRegion', 'Part of the screen...']);
    const key = mode === 'monitor' ? `monitor:${now.id}` : mode === 'window' ? `window:${now.title_hint}` : mode;
    if (!list.some(([k]) => k === key)) list.push([key, `${now.title_hint || now.id} (not open)`]);
    const options = list.map(([k, text]) => `<option value="${esc(k)}"${k === key ? ' selected' : ''}>${esc(text)}</option>`).join('');
    const hint = {
      auto_albion: 'Finds the game by itself. Only its picture is recorded, never what else is on the screen.',
      region: 'Everything in this part of the screen is recorded.', window: 'Waits until this program is open.'
    }[mode] || 'Everything on this screen is recorded, other programs too.';
    return row('Record', `<select id="target" aria-label="What to record">${options}</select>`, hint);
  }

  function sound() {
    const devices = input => ((probe && probe.audio_devices) || []).filter(d => d.is_input === input).map(d => [input ? {specific: d.id} : d.id, d.name + (d.is_bluetooth ? ' (Bluetooth)' : '')]);
    const apart = !probe || probe.app_audio_supported, a = cfg.audio;
    const apps = ((probe && probe.audio_apps) || []).filter(name => !/^(albion|discord|ts3client|teamspeak|zergvod)/i.test(name)).map(name => [name, name.replace(/\.exe$/i, '')]);
    const tracks = [['track_game', 'Albion'], ['track_discord', 'Discord'], ['track_teamspeak', 'TeamSpeak'], ['track_mic', 'Microphone']];
    return heading('Sound') + row('Tracks of their own', tracks.map(([k, name]) => `<button class="chip" data-flip="audio.${k}" aria-pressed="${a[k]}"${apart || k === 'track_mic' ? '' : ' disabled'}>${name}</button>`).join(''), apart ? 'Lets you mute the voices or the game later. All of it is always in the full mix.' : 'Needs Windows 11 or a newer Windows 10.')
      + choice('audio.excluded_app_hint', 'Leave one app out', [[null, 'None'], ...(apps.some(([app]) => /^spotify/i.test(app)) ? [] : [['Spotify.exe', 'Spotify']]), ...apps], 'For music.', !apart)
      + choice('audio.output_device_id', 'Playback device', [[null, 'Windows default'], ...devices(false)])
      + choice('audio.system_gain_db', 'Game and voices', [-9, -6, -3, 0, 3].map(decibels))
      + heading('Microphone')
      + choice('audio.mic_mode', 'Microphone', [['auto_safe', 'Windows default'], ['none', 'Off'], ...devices(true)], probe && probe.bluetooth_warning ? `<span class="heed">${esc(probe.bluetooth_warning)}</span>` : '')
      + (a.mic_mode === 'none' ? '' : choice('audio.mic_gain_db', 'Volume', [-6, 0, 3, 6, 9, 12].map(decibels))
      + toggle('audio.clean_mic_rnnoise', 'Remove background noise', 'Fans, keyboards and hum.')
      + toggle('audio.mic_gate_enabled', 'Mute it while you do not talk')
      + toggle('audio.xlr_auto_center', 'Fix a microphone on one side only', 'For audio interfaces that record on the left.'));
  }
  const decibels = n => [n, n ? `${n > 0 ? '+' : ''}${n} dB` : 'Normal'];

  const KEYS = {save_replay: 'Save a clip', toggle_record: 'Start or stop a session', add_bookmark: 'Add a marker'};
  function hotkeys() {
    const taken = state.hotkey_conflicts || [];
    return heading('Hotkeys') + '<p class="note">Click one, then press the keys. Backspace clears it.</p>'
      + Object.entries(KEYS).map(([k, label]) => row(label, `<button class="keybox${listening === k ? ' on' : ''}" data-key="${k}">${listening === k ? 'Press the keys...' : esc(!cfg.hotkeys[k] || cfg.hotkeys[k] === 'None' ? 'Not set' : cfg.hotkeys[k])}</button>`, taken.includes(k) ? '<span class="heed">Another program uses this one too, so both react to it.</span>' : '')).join('')
      + heading('How you know it worked') + toggle('sounds', 'Sounds', 'Not in the recording of the game.')
      + (state.os === 'linux' ? '' : bundle('Sign on the screen', [[{show_hud_pill: false}, 'Off', !cfg.show_hud_pill], ...[['top-center', 'Top center'], ['top-left', 'Top left'], ['top-right', 'Top right'], ['bottom-left', 'Bottom left'], ['bottom-right', 'Bottom right']]
        .map(([at, text]) => [{show_hud_pill: true, hud_position: at}, text, cfg.show_hud_pill && cfg.hud_position === at])], 'A window of its own, so Albion is never touched. Not in the video.'));
  }

  function albion() {
    const a = cfg.albion, needs = a.player_name ? '' : ' Needs your character name.', post = [a.webhook, a.webhook_kills, a.webhook_deaths];
    const activities = [['open', 'Open world'], ['hellgate', 'Hellgates'], ['corrupted', 'Corrupted dungeons'], ['mists', 'Mists'], ['arena', 'Crystal arenas']];
    const posts = [['Off', false], ['Kills and deaths', true, true, true], ['Kills only', true, true, false], ['Deaths only', true, false, true]];
    return heading('Your character') + '<p class="note">From the public killboard and the Albion Data Project. The game itself is never read or changed.</p>'
      + row('Name', `<input class="text" id="player" value="${esc(a.player_name)}" placeholder="Name in the game" maxlength="40" spellcheck="false">${button('checkPlayer', 'Check')}`, '<span id="playerSays"></span>')
      + choice('albion.server', 'Server', [['americas', 'Americas'], ['europe', 'Europe'], ['asia', 'Asia']])
      + heading('After the fight')
      + toggle('albion.review', 'Review', 'Your kills and deaths with builds and a verdict.' + needs)
      + toggle('albion.silver', 'Silver', 'What the gear in each fight was worth.')
      + toggle('albion.battles', 'ZvZ battles', 'Kills and deaths of your guild.' + needs)
      + toggle('albion.stats', 'Stats', 'What keeps killing you, over all sessions.' + needs)
      + toggle('albion.auto_clips', 'Clip every kill and death', needs.trim())
      + (a.auto_clips ? choice('albion.clip_pre_secs', 'Seconds before', [10, 15, 20, 25, 30, 45].map(n => [n, `${n} seconds`])) + choice('albion.clip_post_secs', 'Seconds after', [4, 8, 12, 20].map(n => [n, `${n} seconds`])) : '')
      + bundle('What you play', [[{albion: {activities: false}}, 'Anything', !a.activities], ...activities.map(([k, text]) => [{albion: {activities: true, activity: k}}, text, a.activities && a.activity === k])], 'Fits the clip length and sessions to it. Also in the tray menu.')
      + heading('Discord')
      + bundle('Post to a channel', posts.map(([text, on, kills, deaths]) => [{albion: on ? {webhook: true, webhook_kills: kills, webhook_deaths: deaths} : {webhook: false}}, text, on ? post[0] && post[1] === kills && post[2] === deaths : !post[0]]), needs.trim())
      + (a.webhook ? row('Webhook address', `<input class="text wide" id="webhook" value="${esc(a.webhook_url)}" placeholder="https://discord.com/api/webhooks/..." spellcheck="false">${button('testWebhook', 'Test')}`, 'In Discord: channel settings, Integrations, Webhooks.') : '');
  }

  function about() {
    const s = system || {}, own = (id, label, hint) => `<label class="set"><span class="what"><b>${label}</b>${hint ? `<small>${hint}</small>` : ''}</span><input type="checkbox" class="switch" id="${id}"${s[id] ? ' checked' : ''}></label>`;
    return heading(`ZergVOD ${esc(state.app)}`)
      + row('Updates', button('checkUpdate', 'Check now'), '<span id="updateSays">Only signed versions from GitHub are installed.</span>')
      + toggle('check_updates', 'Tell me about new versions')
      + (state.os === 'macos' ? '' : own('autostart', `Start with ${state.os === 'windows' ? 'Windows' : 'the computer'}`, 'Waits in the tray and takes no processor time until Albion opens.'))
      + (s.shortcut_supported ? own('shortcut', 'Icon on the Desktop') : '')
      + heading('Help')
      + row('Something is wrong', `${button('diagnostics', 'Copy diagnostics')}<a class="btn" href="https://github.com/QubitMan-hub/ZergVOD" target="_blank" rel="noopener">Open GitHub</a>`, 'Diagnostics have no names or addresses in them.')
      + (state.os === 'windows' && s.installed ? row('Uninstall', button('uninstall', 'Uninstall...', 'danger'), 'Your recordings stay.') : '')
      + '<p class="note">Made by QubitMan and Evelynn89. Free and open source.</p>';
  }

  // ---- Work ----
  function render() {
    if (page !== 'settings' || !cfg) return;
    const focused = document.activeElement && document.activeElement.dataset && (document.activeElement.dataset.k || document.activeElement.dataset.key || document.activeElement.dataset.flip);
    const top = $('#page').scrollTop, parts = {recording, sound, hotkeys, albion, app: about};
    bundles = [];
    $('#page').innerHTML = `<div class="wrap settings"><div class="set-head"><h2>Settings</h2><button class="btn" id="setBack" title="Back to the recording (Esc)">Done</button></div>
      <div class="seg" role="tablist">${Object.entries(TABS).map(([k, name]) => `<button role="tab" data-tab="${k}" aria-selected="${k === tab}" aria-pressed="${k === tab}">${name}</button>`).join('')}</div>${parts[tab]()}</div>`;
    $('#page').scrollTop = top;
    bind();
    if (focused) { const el = $(`[data-k="${focused}"],[data-key="${focused}"],[data-flip="${focused}"]`); if (el) el.focus({preventScroll: true}); }
  }

  async function save(part) {
    try { cfg = await post('/api/config', part); } catch (e) { complain(e); }
    await poll();
    render();
  }

  function bind() {
    const on = (id, event, run) => { const el = $(id); if (el) el[event] = run; };
    const press = (id, run) => { const el = $(id); if (el) el.onclick = once(el, run); };
    on('#setBack', 'onclick', () => openPage(null));
    document.querySelectorAll('[data-tab]').forEach(b => b.onclick = () => { listen(null); tab = b.dataset.tab; $('#page').scrollTop = 0; render(); });
    document.querySelectorAll('[data-k]').forEach(el => el.onchange = () => save(patch(el.dataset.k, el.type === 'checkbox' ? el.checked : JSON.parse(el.value))));
    document.querySelectorAll('[data-bundle]').forEach(el => el.onchange = () => save(bundles[+el.dataset.bundle][+el.value][0]));
    document.querySelectorAll('[data-flip]').forEach(b => b.onclick = () => save(patch(b.dataset.flip, !value(b.dataset.flip))));
    document.querySelectorAll('[data-key]').forEach(b => { b.onclick = () => listen(listening === b.dataset.key ? null : b.dataset.key); });
    on('#target', 'onchange', async e => {
      const picked = e.target.value, [mode] = picked.split(':'), name = picked.slice(mode.length + 1);
      if (mode === 'pickRegion' || mode === 'pickScreen') {
        try { await post(mode === 'pickRegion' ? '/api/region/select' : '/api/screen/pick'); } catch (err) { complain(err); }
        backInFront();
        await load();
      } else save({capture_target: mode === 'monitor' ? {mode, id: name} : mode === 'window' ? {mode, title_hint: name} : mode === 'region' ? cfg.capture_target : {mode}});
    });
    press('#pickFolder', async () => { const {path} = await post('/api/folder/pick'); backInFront(); if (path) await save({output_dir: path}); });
    on('#player', 'onchange', e => save({albion: {player_name: e.target.value.trim()}}));
    press('#checkPlayer', async () => {
      const name = $('#player').value.trim(), says = text => { if ($('#playerSays')) $('#playerSays').textContent = text; };
      if (!name) { says('Enter your name first.'); return; }
      says('Looking...');
      try {
        const found = await post('/api/player/check', {name, server: cfg.albion.server});
        says(found.found ? `Found${found.guild ? `, in ${found.guild}` : ''}.` : 'No such character on this server.');
      } catch (e) { says(e.message); }
    });
    on('#webhook', 'onchange', e => save({albion: {webhook_url: e.target.value.trim()}}));
    press('#testWebhook', async () => { await post('/api/webhook/test', {url: $('#webhook').value.trim()}); toast('Sent. Look in your Discord channel.'); });
    for (const name of ['autostart', 'shortcut']) on('#' + name, 'onchange', async e => {
      try { system = await post('/api/system', {[name]: e.target.checked}); } catch (err) { complain(err); }
      render();
    });
    press('#checkUpdate', async () => {
      const says = text => { if ($('#updateSays')) $('#updateSays').textContent = text; };
      says('Looking...');
      const answer = await post('/api/checkupdate');
      says(answer.result === 'latest' ? 'This is the newest version.' : answer.result === 'error' ? answer.error : `Version ${answer.version} is out.`);
      later = null;
    });
    press('#diagnostics', async () => toast((await post('/api/diagnostics/copy')).copied ? 'Copied. Paste it into your bug report.' : 'It could not be copied.'));
    on('#uninstall', 'onclick', () => ask('Uninstall ZergVOD', `Removes ZergVOD, its icons and its start with Windows. Your recordings in ${folder()} stay.`, 'Uninstall', () => post('/api/uninstall')));
  }
  /** After a dialog of the system, the window would stay behind others. */
  const backInFront = () => { if (window.ipc) window.ipc.postMessage('focus'); };

  /** The hotkeys pause meanwhile, or pressing one would run it. */
  function listen(key) {
    if (listening === key) return;
    listening = key;
    pausing = pausing.then(() => post('/api/hotkeys/pause', {paused: !!key})).catch(() => {});
    render();
  }
  addEventListener('blur', () => listen(null));

  /** The name of the keys, or null while only Ctrl, Alt or Shift are down. */
  function combination(e) {
    const typed = /^(?:Digit|Key)([0-9A-Z])$/.exec(e.code);
    // Shift+1 types "!", and with Alt other layouts type other characters.
    let key = /^Digit/.test(e.code) || (typed && !/^[a-z]$/i.test(e.key)) ? typed[1] : e.key;
    if (key === ' ') key = 'Space';
    else if (key.length === 1 || /^F\d+$/i.test(key)) key = key.toUpperCase();
    else if (!['Insert', 'Delete', 'Home', 'End', 'Pause', 'PrintScreen'].includes(key)) return null;
    const held = [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift'].filter(Boolean);
    return held.length || /^(F\d+|Pause|PrintScreen)$/.test(key) ? [...held, key].join('+') : null;
  }
  function key(e) {
    if (!listening) return false;
    const combo = e.key === 'Backspace' ? 'None' : combination(e), name = listening;
    if (e.key === 'Escape') listen(null);
    else if (combo) { listen(null); pausing.then(() => save({hotkeys: {[name]: combo}})); }
    return true;
  }

  async function load() {
    try {
      [cfg, targets, system] = await Promise.all([api('/api/config'), api('/api/targets'), api('/api/system')]);
      if (!state.app) state = await api('/api/state');
    } catch (e) { complain(e); return; }
    render();
    // Asks the graphics driver, which takes a moment.
    if (!probe) { probe = await api('/api/probe').catch(() => null); render(); }
  }
  function open() { cfg = null; probe = null; load(); }
  function show(name) { tab = name; openPage('settings'); }

  return {open, show, key};
})();

/** Asks before something that cannot be taken back. */
function ask(title, text, yes, run) {
  const box = $('#ask');
  $('#askTitle').textContent = title;
  $('#askText').textContent = text;
  $('#askYes').textContent = yes;
  $('#askYes').onclick = once($('#askYes'), async () => { box.close(); await run(); });
  $('#askNo').onclick = () => box.close();
  box.showModal();
}

/** The questions of the first start. */
const Welcome = (() => {
  let shown = false;
  async function open() {
    if (shown) return;
    shown = true;
    const system = await api('/api/system').catch(() => ({})), windows = state.os === 'windows';
    const box = $('#welcome'), option = (v, text) => `<option value="${v}">${text}</option>`;
    box.innerHTML = `<form method="dialog"><h2>Welcome to ZergVOD</h2><p class="meta">You can change all of this in Settings later.</p>
      <div class="set"><div class="what"><b>Your character</b><small>To find your kills and deaths on the public killboard. Can stay empty.</small></div><div class="how"><input class="text" id="wName" placeholder="Name in the game" maxlength="40" spellcheck="false" aria-label="Character name"><select id="wServer" aria-label="Server">${option('americas', 'Americas')}${option('europe', 'Europe')}${option('asia', 'Asia')}</select></div></div>
      ${state.os === 'macos' ? '' : `<label class="set"><span class="what"><b>Start with ${windows ? 'Windows' : 'the computer'}</b><small>Waits in the tray and takes no processor time until Albion opens.</small></span><input type="checkbox" class="switch" id="wStart" checked></label>`}
      ${system.can_install && !system.installed ? `<label class="set"><span class="what"><b>Install it, with an icon on the Desktop</b><small>Then you can delete the download.</small></span><input type="checkbox" class="switch" id="wInstall"${system.suggests_install ? ' checked' : ''}></label>` : ''}
      <div class="buttons"><button class="btn" id="wLater" type="button">Later</button><button class="btn primary" id="wGo" type="button">Start</button></div></form>`;
    $('#wGo').onclick = once($('#wGo'), async () => {
      const checked = id => !!($(id) && $(id).checked);
      const {restarts} = await post('/api/setup', {player_name: $('#wName').value.trim(), server: $('#wServer').value, autostart: checked('#wStart'), install: checked('#wInstall')});
      box.close();
      toast(restarts ? 'Installed. ZergVOD opens again in a moment.' : `All set. Open Albion and press ${state.hotkeys.session} to record.`);
    });
    const skip = () => { post('/api/config', {first_run_done: true}).catch(complain); };
    $('#wLater').onclick = () => { box.close(); skip(); };
    box.oncancel = skip;
    box.showModal();
    $('#wName').focus();
  }
  return {open};
})();

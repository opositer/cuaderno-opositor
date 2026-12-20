'use strict';
/* Cuaderno del opositor · webapp para el iPhone.
   Habla con la app del ordenador (a través de Tailscale) y guarda lo último que vio para poder
   usarse sin conexión: la clase del día se descarga para escucharla en cualquier sitio. */

const $ = s => document.querySelector(s);
const esc = v => String(v ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const LS = {
  get(k, d) { try { const v = localStorage.getItem(k); return v == null ? d : JSON.parse(v); } catch { return d; } },
  set(k, v) { try { localStorage.setItem(k, JSON.stringify(v)); } catch { /* almacenamiento lleno */ } },
  del(k) { try { localStorage.removeItem(k); } catch { } }
};
const MEDIA = 'clase-media-v1';
const pad = n => String(n).padStart(2, '0');
const localDate = (d = new Date()) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const addDays = (s, n) => { const d = new Date(s + 'T12:00:00'); d.setDate(d.getDate() + n); return localDate(d); };
const fmtDate = s => { try { return new Date(s + 'T12:00:00').toLocaleDateString('es-ES', { weekday: 'long', day: 'numeric', month: 'long' }); } catch { return s; } };
const whenDay = s => s === localDate() ? 'hoy' : s === addDays(localDate(), 1) ? 'mañana' : 'el ' + fmtDate(s);
const mmss = t => { t = Math.max(0, Math.floor(t || 0)); const h = Math.floor(t / 3600), m = Math.floor(t % 3600 / 60), s = t % 60; return h ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`; };
const mb = b => b ? (b / 1048576).toFixed(b > 10485760 ? 0 : 1) + ' MB' : '';
const standalone = () => window.navigator.standalone === true || matchMedia('(display-mode: standalone)').matches;

/* ---------- token (emparejado con el ordenador) ---------- */
let TOKEN = '';
(function initToken() {
  const u = new URL(location.href), k = u.searchParams.get('k');
  if (k) LS.set('k', k);
  TOKEN = LS.get('k', '') || '';
  if (TOKEN && !k) history.replaceState(null, '', '/?k=' + encodeURIComponent(TOKEN) + location.hash);
  if (TOKEN) { const m = document.querySelector('link[rel=manifest]'); if (m) m.href = '/manifest.webmanifest?k=' + encodeURIComponent(TOKEN); }
})();
const fileUrl = id => '/api/file/' + encodeURIComponent(id) + '?k=' + encodeURIComponent(TOKEN);
const mediaKey = id => '/media/' + encodeURIComponent(id);

/* ---------- red ---------- */
let ONLINE = true;
class ApiErr extends Error { constructor(m, status) { super(m); this.status = status; } }
function setOnline(v) { ONLINE = v; updNet(); }
function updNet() {
  const q = LS.get('queue', []).length, n = $('#net');
  if (!n) return;
  n.hidden = ONLINE && !q;
  n.textContent = ONLINE ? `Enviando ${q}…` : q ? `Sin conexión · ${q} por enviar` : 'Sin conexión';
}
async function api(path, opt = {}) {
  const ctl = new AbortController(), tm = setTimeout(() => ctl.abort(), opt.timeout || 20000);
  let r;
  try {
    r = await fetch(path, { method: opt.method || 'GET', cache: 'no-store', signal: ctl.signal,
      headers: Object.assign({ 'X-Token': TOKEN }, opt.body ? { 'Content-Type': 'application/json' } : {}),
      body: opt.body ? JSON.stringify(opt.body) : undefined });
  } catch (e) {
    setOnline(false);
    throw new ApiErr('Sin conexión con el ordenador. Comprueba que está encendido y que Tailscale está activo en el iPhone.', 0);
  } finally { clearTimeout(tm); }
  setOnline(true);
  let data = null; try { data = await r.json(); } catch { }
  if (r.status === 401) { TOKEN = ''; LS.del('k'); history.replaceState(null, '', '/' + location.hash); route(); throw new ApiErr('Este móvil no está emparejado.', 401); }
  if (!r.ok) throw new ApiErr((data && data.error) || ('Error ' + r.status), r.status);
  return data;
}
/* Lo que cambia datos (tareas, respuestas) se guarda en una cola si no hay conexión. */
function enqueue(path, body) { const q = LS.get('queue', []); q.push({ path, body }); LS.set('queue', q); updNet(); }
let flushing = false;
async function flush() {
  if (flushing || !TOKEN) return; flushing = true;
  try {
    let q = LS.get('queue', []);
    while (q.length) {
      try { await api(q[0].path, { method: 'POST', body: q[0].body }); }
      catch (e) { if (e.status === 0 || e.status === 401) break; /* el ordenador lo rechazó: se descarta */ }
      q = LS.get('queue', []); q.shift(); LS.set('queue', q);
    }
  } finally { flushing = false; updNet(); }
}
async function send(path, body) {
  if (LS.get('queue', []).length) { enqueue(path, body); flush(); return { queued: true }; }
  try { return await api(path, { method: 'POST', body }); }
  catch (e) { if (e.status === 0) { enqueue(path, body); return { queued: true }; } throw e; }
}

/* ---------- interfaz ---------- */
let toastT;
function toast(msg) {
  let t = $('.toast'); if (!t) { t = document.createElement('div'); t.className = 'toast'; document.body.append(t); }
  t.textContent = msg; t.hidden = false; clearTimeout(toastT); toastT = setTimeout(() => { t.hidden = true; }, 3200);
}
const setTitle = t => { $('#ttl').textContent = t; document.title = t + ' · Opositor'; };
let renderSeq = 0;
const view = html => { $('#view').innerHTML = html; };
const errCard = e => `<div class="card"><p>${esc(e.message || e)}</p><button class="btn" data-act="reload">Reintentar</button></div>`;
const loading = (t = 'Cargando…') => `<div class="empty"><span class="spin"></span> ${esc(t)}</div>`;

function inl(s) { return String(s).split('**').map((p, i) => i % 2 ? `<strong>${esc(p)}</strong>` : esc(p)).join(''); }
function md(src) {
  let out = '', stack = 0, table = false, rows = 0;
  const close = () => { while (stack > 0) { out += '</li></ul>'; stack--; } };
  for (const raw of String(src || '').split('\n')) {
    const l = raw.trim(); let m;
    if (!l) { close(); if (table) { out += '</table>'; table = false; } continue; }
    if (/^\|/.test(l)) {
      close(); const cells = l.replace(/^\||\|$/g, '').split('|').map(c => c.trim());
      if (cells.every(c => /^:?-{2,}:?$/.test(c))) continue;
      if (!table) { out += '<table>'; table = true; rows = 0; }
      const tag = rows++ ? 'td' : 'th'; out += '<tr>' + cells.map(c => `<${tag}>${inl(c)}</${tag}>`).join('') + '</tr>'; continue;
    }
    if (table) { out += '</table>'; table = false; }
    if ((m = l.match(/^#{1,4}\s+(.*)/))) { close(); out += `<h3>${inl(m[1])}</h3>`; continue; }
    if ((m = raw.match(/^(\s*)(?:[-*•]|\d+[.)])\s+(.*)/))) {
      const lvl = Math.floor(m[1].replace(/\t/g, '  ').length / 2) + 1;
      if (lvl > stack) { while (stack < lvl) { out += '<ul><li>'; stack++; } }
      else { while (stack > lvl) { out += '</li></ul>'; stack--; } out += '</li><li>'; }
      out += inl(m[2]); continue;
    }
    close(); out += `<p>${inl(l)}</p>`;
  }
  close(); if (table) out += '</table>';
  return out;
}

/* ---------- rutas ---------- */
const V = {};
async function route() {
  const seq = ++renderSeq;
  const [name, ...args] = (location.hash || '#hoy').slice(1).split('/').map(decodeURIComponent);
  const tab = { hoy: 'hoy', clase: 'clase', temas: 'temas', tema: 'temas', nota: 'temas', video: 'temas', recall: 'test', test: 'test' }[name] || 'hoy';
  document.querySelectorAll('#tabs a').forEach(a => a.classList.toggle('on', a.dataset.tab === tab));
  if (!TOKEN) return pairView();
  const fn = V[name] || V.hoy;
  window.scrollTo(0, 0);
  try { await fn(seq, ...args); } catch (e) { if (seq === renderSeq) view(errCard(e)); }
}
const current = seq => seq === renderSeq;
window.addEventListener('hashchange', route);

/* ---------- emparejar ---------- */
function pairView() {
  setTitle('Conectar');
  document.querySelectorAll('#tabs a').forEach(a => a.classList.remove('on'));
  view(`<div class="card"><h2>Conecta con tu ordenador</h2>
    <p class="mut small">En la app del ordenador, abre <b>Plan → Móvil</b>. Escanea el código QR con la cámara del iPhone, o escribe aquí el PIN de 6 cifras.</p>
    <input id="pin" class="pin" inputmode="numeric" autocomplete="one-time-code" maxlength="6" placeholder="······" aria-label="PIN">
    <div style="margin-top:12px"><button class="btn pri block" data-act="pair">Conectar</button></div></div>`);
  setTimeout(() => $('#pin')?.focus(), 200);
}
async function pair() {
  const pin = ($('#pin')?.value || '').replace(/\D/g, '');
  if (pin.length !== 6) return toast('El PIN tiene 6 cifras');
  try {
    const r = await api('/api/pair', { method: 'POST', body: { pin } });
    LS.set('k', r.token);
    location.replace('/?k=' + encodeURIComponent(r.token) + '#hoy');
  } catch (e) { toast(e.message); }
}

/* ---------- Hoy ---------- */
V.hoy = async seq => {
  setTitle('Hoy');
  const cached = LS.get('hoy', null);
  if (cached) renderHoy(cached); else view(loading());
  let d;
  try { d = await api('/api/hoy'); } catch (e) { if (!cached && current(seq)) view(errCard(e)); return; }
  LS.set('hoy', d);
  if (current(seq)) renderHoy(d);
  syncClase(d);
};
function resBtns(t) {
  return (t.res || []).map(r => {
    const l = esc(r.label);
    switch (r.type) {
      case 'audio': return `<button class="btn sm" data-act="play1" data-id="${esc(r.id)}" data-title="${esc(t.label)}">🎧 ${l}</button>`;
      case 'note': return `<a class="btn sm" href="#nota/${encodeURIComponent(r.id)}">${l}</a>`;
      case 'video': return `<a class="btn sm" href="#video/${encodeURIComponent(r.id)}">▶ ${l}</a>`;
      case 'img': case 'pdf': return `<a class="btn sm" href="${fileUrl(r.id)}" target="_blank" rel="noopener">${l}</a>`;
      case 'tema': return `<a class="btn sm" href="#tema/${encodeURIComponent(r.id)}">${l}</a>`;
      default: return '';
    }
  }).join('');
}
function taskLi(j, t, active) {
  const key = esc(j.id + '|' + t.id);
  const chk = active
    ? `<button class="chk${t.done ? ' on' : ''}" data-act="task" data-id="${key}" ${t.manual || t.done ? '' : 'disabled'} aria-label="${t.done ? 'Hecha' : 'Marcar como hecha'}">${t.done ? '✓' : ''}</button>`
    : `<span class="chk${t.done ? ' on' : ''}" aria-hidden="true">${t.done ? '✓' : ''}</span>`;
  const run = active && !t.done && t.runnable
    ? `<button class="btn sm pri" data-act="run" data-id="${key}" data-tipo="${esc(t.tipo)}" data-tema="${esc(t.temaId || '')}">${t.tipo === 'recall' ? 'Escribir' : 'Empezar'}</button>` : '';
  const meta = [`${t.min} min`, t.doneBy === 'movil' ? 'marcada en el iPhone' : t.doneBy === 'google' ? 'marcada en Google Tasks' : '', t.auto || '', !t.manual && !t.done ? 'se marca sola al terminar' : '', t.audioPending ? 'clase en audio generándose' : ''].filter(Boolean).join(' · ');
  return `<li class="${t.done ? 'done' : ''}">${chk}<div style="min-width:0;flex:1"><div class="tl">${esc(t.label)}</div><small class="mut">${esc(meta)}</small>
    <div class="row res">${run}${resBtns(t)}</div></div></li>`;
}
function renderHoy(d) {
  const r = d.readiness || {}, pct = (r.pct || 0) * 100;
  let h = `<div class="card"><div class="row between"><h2 style="margin:0">Oposición lista</h2><span class="big-pct">${pct.toFixed(1)} %</span></div>
    <div class="track"><i style="width:${pct.toFixed(2)}%"></i></div>
    <small class="mut">${r.hechas || 0} de ${r.total || 0} jornadas${r.fin ? ' · listo el ' + esc(fmtDate(r.fin)) : ''}${r.late ? ` · <span class="late">${r.late} día${r.late === 1 ? '' : 's'} de retraso</span>` : ''}</small></div>`;
  if (!standalone() && !LS.get('noInstall', false)) h += `<div class="card"><h2>Instálala en el iPhone</h2><p class="small mut">Pulsa <b>Compartir</b> (el cuadrado con la flecha) → <b>Añadir a pantalla de inicio</b>. Así se abre como una app, funciona sin conexión y la clase suena con la pantalla bloqueada.</p><button class="btn sm" data-act="noinstall">Entendido</button></div>`;
  const c = d.clase || {}, n = (c.items || []).length;
  if (n || c.pendientes) h += `<a class="card" href="#clase" style="display:block;color:inherit;text-decoration:none"><div class="row between"><h2 style="margin:0">🎧 ${c.jornada && c.jornada.estado !== 'activa' ? 'Clase de la próxima jornada' : 'Clase de hoy'}</h2><span class="tag now">${n ? n + ' audio' + (n === 1 ? '' : 's') : 'preparándose'}</span></div><small class="mut">${n ? 'Escúchala en formato podcast' : 'NotebookLM está generando el audio'}${c.pendientes && n ? ` · ${c.pendientes} más generándose` : ''}</small></a>`;
  if (d.jornada) {
    const j = d.jornada, done = j.tareas.filter(t => t.done).length;
    h += `<div class="card"><div class="row between"><h2 style="margin:0">Objetivos · Jornada ${j.n}</h2><span class="tag">${done}/${j.tareas.length}</span></div>
      <p class="small mut" style="margin:4px 0 6px">${esc(j.titulo || '')}${j.activadaEl && j.activadaEl < d.today ? ' · abierta ' + esc(whenDay(j.activadaEl)) + ': hasta terminarla no se abre la siguiente' : ''}</p>
      <ul class="tasks">${j.tareas.map(t => taskLi(j, t, true)).join('')}</ul></div>`;
  } else if (d.proxima) {
    const j = d.proxima, prep = j.estado !== 'lista';
    h += `<div class="card"><h2>${prep ? 'Preparando la jornada ' + j.n : 'Jornada ' + j.n + ' lista'}</h2>
      <p class="small">${prep ? `<span class="spin"></span> ${esc(j.prepMsg || 'En cola…')}` : `Se abrirá ${esc(whenDay(j.fecha > d.today ? j.fecha : addDays(d.today, 1)))}. ${esc(j.titulo || '')}`}</p>
      <ul class="tasks">${j.tareas.map(t => taskLi(j, t, false)).join('')}</ul></div>`;
  } else h += `<div class="card"><h2>Plan completado</h2><p>¡A por el examen!</p></div>`;
  const s = d.stats || {};
  h += `<div class="card"><h2>Banco de preguntas</h2><div class="row"><a class="btn sm" href="#test">${s.due || 0} tocan hoy</a><span class="tag">${s.bank || 0} en total</span><span class="tag">${s.fallos || 0} fallos por dominar</span></div></div>`;
  view(h);
}
async function toggleTask(key) {
  const [jid, tid] = key.split('|'), d = LS.get('hoy', null);
  const t = d && d.jornada && d.jornada.id === jid ? d.jornada.tareas.find(x => x.id === tid) : null;
  if (!t || !t.manual) return;
  t.done = !t.done; t.doneBy = 'movil'; LS.set('hoy', d); renderHoy(d);
  try {
    const r = await send('/api/task', { jid, tid, done: t.done });
    if (r.queued) toast('Sin conexión: se marcará al volver');
    else setTimeout(() => { if ((location.hash || '#hoy') === '#hoy') route(); }, 1500);
  } catch (e) { t.done = !t.done; LS.set('hoy', d); renderHoy(d); toast(e.message); }
}

/* ---------- Clase (podcast) ---------- */
const P = { list: [], i: -1, id: '', blob: '', rate: +LS.get('rate', 1) || 1, dragging: false };
const A = $('#audio');
const SILENT = (() => { // 0,1 s de silencio: «desbloquea» el audio de iOS dentro del toque
  const n = 800, b = new ArrayBuffer(44 + n * 2), v = new DataView(b), w = (o, s) => [...s].forEach((c, i) => v.setUint8(o + i, c.charCodeAt(0)));
  w(0, 'RIFF'); v.setUint32(4, 36 + n * 2, true); w(8, 'WAVE'); w(12, 'fmt '); v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
  v.setUint32(24, 8000, true); v.setUint32(28, 16000, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true); w(36, 'data'); v.setUint32(40, n * 2, true);
  return URL.createObjectURL(new Blob([b], { type: 'audio/wav' }));
})();
const pos = () => LS.get('pos', {});
const heard = () => LS.get('heard', {});
const cachedIds = () => LS.get('cached', {});

V.clase = async seq => {
  setTitle('Clase');
  const cached = LS.get('hoy', null);
  if (cached) renderClase(cached); else view(loading());
  try { const d = await api('/api/hoy'); LS.set('hoy', d); if (current(seq)) renderClase(d); syncClase(d); }
  catch (e) { if (!cached && current(seq)) view(errCard(e)); }
};
function renderClase(d) {
  const c = d.clase || {}, items = c.items || [], cj = c.jornada;
  const hd = cj ? (cj.estado === 'activa' ? `Clase de hoy · Jornada ${cj.n}` : `Jornada ${cj.n} · se abre ${esc(whenDay(cj.fecha > d.today ? cj.fecha : addDays(d.today, 1)))}`) : 'Clase';
  const cc = cachedIds(), hh = heard(), pp = pos();
  let h = `<div class="card"><h2>${hd}</h2><p class="small mut" style="margin:0 0 10px">${esc(cj?.titulo || '')}</p>`;
  if (items.length) {
    h += `<button class="btn pri block" data-act="playall">▶ Escuchar la clase</button>
      <ul class="list" style="margin-top:8px">${items.map((it, i) => {
        const tags = [it.kind === 'repaso' ? '<span class="tag">Repaso</span>' : '', hh[it.id] ? '<span class="tag ok">Escuchada</span>' : pp[it.id] ? `<span class="tag now">${mmss(pp[it.id])}</span>` : '', cc[it.id] ? '<span class="tag ok">Sin conexión ✓</span>' : `<span class="tag" data-dl="${esc(it.id)}">${ONLINE ? 'Descargando…' : 'No descargada'}</span>`].join(' ');
        return `<li><button class="it track-item${P.id === it.id ? ' playing' : ''}" data-act="playidx" data-id="${i}"><span style="min-width:0"><b>${P.id === it.id && !A.paused ? '🔊 ' : ''}${esc(it.title)}</b><span class="sub">${esc([it.tnum, it.tema].filter(Boolean).join(' · '))}${it.size ? ' · ' + mb(it.size) : ''}</span><span class="row" style="margin-top:4px">${tags}</span></span><span>▶</span></button></li>`;
      }).join('')}</ul>`;
  } else h += `<p class="empty">${c.pendientes ? '<span class="spin"></span> NotebookLM está generando la clase en audio (tarda unos minutos). Aparecerá aquí sola.' : 'Esta jornada no tiene clase en audio.'}</p>`;
  if (c.pendientes && items.length) h += `<p class="small mut"><span class="spin"></span> ${c.pendientes} audio${c.pendientes === 1 ? '' : 's'} más generándose.</p>`;
  h += `</div><div class="card small mut">La clase se descarga sola para escucharla sin conexión y sigue sonando con la pantalla bloqueada. Puedes cambiar la velocidad en el reproductor; se recuerda por dónde ibas.</div>`;
  view(h);
}
function unlockAudio() { try { A.src = SILENT; const p = A.play(); if (p) p.catch(() => { }); } catch { } }
async function srcFor(id) {
  if (cachedIds()[id] && 'caches' in window) {
    try { const r = await (await caches.open(MEDIA)).match(mediaKey(id)); if (r) return URL.createObjectURL(await r.blob()); } catch { }
  }
  return fileUrl(id);
}
async function playList(list, i) {
  if (!list[i]) return;
  unlockAudio(); // tiene que ir dentro del toque, antes de cualquier await
  P.list = list; await loadTrack(i, true);
}
async function loadTrack(i, autoplay) {
  const it = P.list[i]; if (!it) return;
  P.i = i; P.id = it.id;
  const src = await srcFor(it.id);
  if (P.id !== it.id) return; // se eligió otra mientras tanto
  if (P.blob) { URL.revokeObjectURL(P.blob); P.blob = ''; }
  if (src.startsWith('blob:')) P.blob = src;
  A.src = src; A.defaultPlaybackRate = P.rate; A.playbackRate = P.rate;
  showPlayer(it);
  if (autoplay) { try { await A.play(); } catch (e) { toast('No se pudo reproducir: ' + (e.message || e)); } }
  if ('mediaSession' in navigator) {
    navigator.mediaSession.metadata = new MediaMetadata({ title: it.title, artist: [it.tnum, it.tema].filter(Boolean).join(' · ') || 'Cuaderno del opositor', album: 'Clase del día',
      artwork: [{ src: '/icon-512.png', sizes: '512x512', type: 'image/png' }, { src: '/icon-192.png', sizes: '192x192', type: 'image/png' }] });
  }
  if ((location.hash || '#hoy') === '#clase') renderClase(LS.get('hoy', {}));
}
function showPlayer(it) {
  $('#player').hidden = false; document.body.classList.add('has-player');
  $('#plTitle').textContent = it.title; $('#plSub').textContent = [it.tnum, it.tema].filter(Boolean).join(' · ') || 'Clase';
  $('#plSpeed').textContent = P.rate + '×';
}
function savePos() { if (!P.id || A.src === SILENT || !isFinite(A.duration)) return; const p = pos(); p[P.id] = A.currentTime; LS.set('pos', p); }
A.addEventListener('loadedmetadata', () => {
  if (A.src === SILENT) return;
  const p = pos()[P.id];
  if (p > 5 && p < A.duration - 10) A.currentTime = p;
  A.playbackRate = P.rate; $('#plDur').textContent = mmss(A.duration);
});
let lastSave = 0;
A.addEventListener('timeupdate', () => {
  if (A.src === SILENT) return;
  if (!P.dragging && isFinite(A.duration) && A.duration > 0) { $('#plSeek').value = Math.round(A.currentTime / A.duration * 1000); }
  $('#plCur').textContent = mmss(A.currentTime);
  if (Date.now() - lastSave > 4000) { lastSave = Date.now(); savePos(); }
  if ('mediaSession' in navigator && navigator.mediaSession.setPositionState && isFinite(A.duration) && A.duration > 0) {
    try { navigator.mediaSession.setPositionState({ duration: A.duration, playbackRate: A.playbackRate, position: Math.min(A.currentTime, A.duration) }); } catch { }
  }
});
A.addEventListener('play', () => { if (A.src !== SILENT && A.playbackRate !== P.rate) A.playbackRate = P.rate; $('#plPlay').textContent = '❚❚'; $('#plPlay').setAttribute('aria-label', 'Pausa'); });
A.addEventListener('pause', () => { $('#plPlay').textContent = '▶'; $('#plPlay').setAttribute('aria-label', 'Reproducir'); savePos(); });
A.addEventListener('ended', () => {
  if (A.src === SILENT) return;
  const h = heard(); h[P.id] = true; LS.set('heard', h);
  const p = pos(); delete p[P.id]; LS.set('pos', p);
  if (P.i + 1 < P.list.length) loadTrack(P.i + 1, true);
  else if ((location.hash || '#hoy') === '#clase') renderClase(LS.get('hoy', {}));
});
A.addEventListener('error', () => { if (A.src && A.src !== SILENT) toast(ONLINE ? 'No se pudo cargar el audio.' : 'Sin conexión y este audio no está descargado.'); });
const seek = d => { if (isFinite(A.duration)) A.currentTime = Math.max(0, Math.min(A.duration - 0.5, A.currentTime + d)); };
$('#plSeek').addEventListener('input', () => { P.dragging = true; if (isFinite(A.duration)) $('#plCur').textContent = mmss($('#plSeek').value / 1000 * A.duration); });
$('#plSeek').addEventListener('change', () => { if (isFinite(A.duration)) A.currentTime = $('#plSeek').value / 1000 * A.duration; P.dragging = false; });
if ('mediaSession' in navigator) {
  const ms = navigator.mediaSession, set = (a, f) => { try { ms.setActionHandler(a, f); } catch { } };
  set('play', () => A.play()); set('pause', () => A.pause());
  set('seekbackward', e => seek(-(e && e.seekOffset || 15))); set('seekforward', e => seek(e && e.seekOffset || 30));
  set('previoustrack', () => { if (A.currentTime > 5 || P.i <= 0) A.currentTime = 0; else loadTrack(P.i - 1, true); });
  set('nexttrack', () => { if (P.i + 1 < P.list.length) loadTrack(P.i + 1, true); });
  set('seekto', e => { if (e && e.seekTime != null) A.currentTime = e.seekTime; });
}
/* Descarga la clase para escucharla sin conexión (Cache Storage) y borra las antiguas. */
let syncing = false;
async function syncClase(d) {
  if (syncing || !('caches' in window) || !d || !d.clase) return;
  syncing = true;
  try {
    if (navigator.storage && navigator.storage.persist) navigator.storage.persist().catch(() => { });
    const cache = await caches.open(MEDIA), items = d.clase.items || [];
    for (const it of items) {
      const cc = cachedIds();
      if (cc[it.id] && await cache.match(mediaKey(it.id))) continue;
      try {
        const r = await fetch(fileUrl(it.id), { cache: 'no-store' });
        if (!r.ok) continue;
        await cache.put(mediaKey(it.id), r);
        const c2 = cachedIds(); c2[it.id] = Date.now(); LS.set('cached', c2);
        const tag = document.querySelector(`[data-dl="${CSS.escape(it.id)}"]`); if (tag) { tag.className = 'tag ok'; tag.textContent = 'Sin conexión ✓'; tag.removeAttribute('data-dl'); }
      } catch { break; }
    }
    // Se guardan como mucho 12 audios: fuera los más antiguos que ya no están en la clase actual.
    const keep = new Set(items.map(i => i.id)), cc = cachedIds();
    const old = Object.entries(cc).filter(([id]) => !keep.has(id)).sort((a, b) => a[1] - b[1]);
    while (Object.keys(cc).length > 12 && old.length) { const [id] = old.shift(); await cache.delete(mediaKey(id)); delete cc[id]; }
    LS.set('cached', cc);
  } catch { } finally { syncing = false; }
}

/* ---------- Temas ---------- */
function drawTemas(list) {
  const q = (LS.get('tq', '') || '').toLowerCase();
  const f = list.filter(t => !q || (t.tnum + ' ' + t.title + ' ' + (t.block || '')).toLowerCase().includes(q));
  const html = `<div class="card" style="padding:4px 14px"><ul class="list">${f.map(t => `<li><a href="#tema/${encodeURIComponent(t.id)}"><span style="min-width:0"><b>${esc(t.tnum)}</b> ${esc(t.title)}<span class="sub">${t.notes} apuntes · ${t.media} mapas/vídeos/audios · ${t.bank} preguntas${t.acc != null ? ' · ' + Math.round(t.acc * 100) + ' % aciertos' : ''}</span></span><span class="mut">›</span></a></li>`).join('') || '<li class="empty">Ningún tema</li>'}</ul></div>`;
  const box = $('#tlist');
  if (box) { box.innerHTML = html; return; }
  view(`<input id="tq" type="search" placeholder="Buscar tema" value="${esc(LS.get('tq', ''))}" aria-label="Buscar tema" style="margin-bottom:12px"><div id="tlist">${html}</div>`);
}
V.temas = async seq => {
  setTitle('Temas');
  const cached = LS.get('temas', null);
  if (cached) drawTemas(cached); else view(loading());
  try { const d = await api('/api/temas'); LS.set('temas', d); if (current(seq)) drawTemas(d); }
  catch (e) { if (!cached && current(seq)) view(errCard(e)); }
};
document.addEventListener('input', e => {
  if (e.target.id === 'tq') { LS.set('tq', e.target.value); const l = LS.get('temas', null); if (l) drawTemas(l); }
});
V.tema = async (seq, id) => {
  const key = 'tema:' + id, cached = LS.get(key, null);
  const draw = t => {
    setTitle(t.tnum + ' · ' + t.title);
    const aud = t.files.filter(f => f.type === 'audio'), vid = t.files.filter(f => f.type === 'video'), img = t.files.filter(f => f.type === 'img'), pdf = t.files.filter(f => f.type === 'pdf');
    const name = f => esc(f.name.replace(/\.[a-z0-9]+$/i, ''));
    let h = `<a class="back" href="#temas">‹ Temas</a><div class="card"><h2>${esc(t.tnum)} · ${esc(t.title)}</h2><p class="small mut" style="margin:0 0 10px">${esc(t.block || '')} · ${t.bank} preguntas · ${t.due} tocan hoy</p>
      <div class="row"><button class="btn sm pri" data-act="testtema" data-id="${esc(t.id)}">Test de este tema</button><a class="btn sm" href="#recall/${encodeURIComponent(t.id)}">Recordar de memoria</a>${pdf.map(f => `<a class="btn sm" href="${fileUrl(f.id)}" target="_blank" rel="noopener">PDF</a>`).join('')}</div></div>`;
    if (aud.length) h += `<div class="card"><h2>🎧 Clases en audio</h2><ul class="list">${aud.map((f, i) => `<li><button class="it" data-act="playtema" data-id="${i}"><span style="min-width:0">${name(f)}<span class="sub">${esc(f.date || '')} · ${mb(f.size)}</span></span><span>▶</span></button></li>`).join('')}</ul></div>`;
    if (vid.length) h += `<div class="card"><h2>🎬 Vídeos</h2><ul class="list">${vid.map(f => `<li><a href="#video/${encodeURIComponent(f.id)}"><span style="min-width:0">${name(f)}<span class="sub">${esc(f.date || '')} · ${mb(f.size)}</span></span><span>▶</span></a></li>`).join('')}</ul></div>`;
    if (img.length) h += `<div class="card"><h2>🧠 Mapas mentales</h2><p class="small mut" style="margin:0 0 8px">Toca uno para verlo en grande y ampliarlo con dos dedos.</p>${img.map(f => `<a class="media" href="${fileUrl(f.id)}" target="_blank" rel="noopener" style="display:block;margin:10px 0;color:inherit;text-decoration:none"><img loading="lazy" src="${fileUrl(f.id)}" alt="${name(f)}"><small class="mut">${name(f)}</small></a>`).join('')}</div>`;
    h += `<div class="card"><h2>📝 Apuntes</h2>${t.notes.length ? `<ul class="list">${t.notes.map(n => `<li><a href="#nota/${encodeURIComponent(n.id)}"><span style="min-width:0">${esc(n.title)}<span class="sub">${esc(n.date || '')}</span></span><span class="mut">›</span></a></li>`).join('')}</ul>` : '<p class="mut small">Aún no hay apuntes de este tema: se crean el día que lo estudies.</p>'}</div>`;
    view(h);
    V._tema = t;
  };
  if (cached) draw(cached); else view(loading());
  try { const t = await api('/api/tema/' + encodeURIComponent(id)); LS.set(key, t); if (current(seq)) draw(t); }
  catch (e) { if (!cached && current(seq)) view(errCard(e)); }
};
V.nota = async (seq, id) => {
  const key = 'note:' + id, cached = LS.get(key, null);
  const draw = n => { setTitle(n.title || 'Apunte'); view(`<a class="back" href="javascript:history.back()">‹ Volver</a><div class="card"><h2>${esc(n.title)}</h2><small class="mut">${esc(n.date || '')}</small><div class="md">${md(n.body)}</div></div>`); };
  if (cached) draw(cached); else view(loading());
  try { const n = await api('/api/note/' + encodeURIComponent(id)); LS.set(key, n); if (current(seq)) draw(n); }
  catch (e) { if (!cached && current(seq)) view(errCard(e)); }
};
V.video = async (seq, id) => {
  setTitle('Vídeo');
  view(`<a class="back" href="javascript:history.back()">‹ Volver</a><div class="card media"><video controls playsinline preload="metadata" src="${fileUrl(id)}"></video><p class="small mut">Necesita conexión con el ordenador. Pulsa ⛶ para verlo a pantalla completa.</p></div>`);
};

/* ---------- Test ---------- */
let T = null;
V.test = async seq => {
  setTitle('Test');
  if (T) return renderTest();
  const d = LS.get('hoy', null), s = (d && d.stats) || {}, temas = LS.get('temas', []) || [];
  view(`<div class="card"><h2>Practicar</h2><p class="small mut">Las que falles volverán mañana; las que aciertes tardarán más en salir.</p>
    <div style="display:grid;gap:10px">
      <button class="btn pri block" data-act="tstart" data-id="repaso">Preguntas que tocan hoy (${s.due ?? '…'})</button>
      <button class="btn block" data-act="tstart" data-id="fallos">Banco de fallos (${s.fallos ?? '…'})</button>
      <button class="btn block" data-act="tstart" data-id="mixto">Test mezclado de 20</button>
      <button class="btn block" data-act="tstart" data-id="simulacro">Simulacro de 50 (con tiempo)</button>
    </div></div>
    <div class="card"><h2>Por tema</h2><select id="tsel" style="width:100%;font-size:16px;padding:11px;border-radius:12px;background:rgba(0,0,0,.25);color:var(--txt);border:1px solid var(--line)">${temas.filter(t => t.bank).map(t => `<option value="${esc(t.id)}">${esc(t.tnum)} · ${esc(t.title)} (${t.bank})</option>`).join('') || '<option value="">Abre «Temas» una vez con conexión</option>'}</select>
    <div style="margin-top:10px"><button class="btn block" data-act="tstarttema">Empezar test del tema</button></div></div>`);
};
async function startTest(params) {
  if (!ONLINE && !navigator.onLine) return toast('Para empezar un test necesitas conexión con el ordenador.');
  view(loading('Preparando el test…'));
  try {
    const q = new URLSearchParams(params).toString();
    const r = await api('/api/test?' + q, { timeout: 30000 });
    T = { ...r, i: 0, ans: [], shown: false, start: Date.now(), done: false, sent: false, exitArm: false };
    if (location.hash !== '#test') location.hash = '#test'; else renderTest();
  } catch (e) { toast(e.message); if (location.hash === '#test') V.test(renderSeq); }
}
let tTimer = null;
function renderTest() {
  clearInterval(tTimer);
  if (!T) return V.test(renderSeq);
  setTitle(T.title);
  const qs = T.questions;
  if (T.done) {
    const ok = qs.filter((q, i) => T.ans[i] === +q.correcta).length, wrong = qs.map((q, i) => [q, i]).filter(([q, i]) => T.ans[i] !== +q.correcta);
    view(`<div class="card"><h2>${esc(T.title)}</h2><div class="kpi">${ok}/${qs.length}</div><p class="mut">${Math.round(ok / Math.max(1, qs.length) * 100)} % de aciertos${T.exam ? ` · nota ${(ok / Math.max(1, qs.length) * 10).toFixed(1)} sobre 10` : ''}${T.queued ? ' · <span class="late">se guardará cuando vuelva la conexión</span>' : ''}</p>
      ${wrong.length ? `<h3>Repasa estos fallos</h3>${wrong.map(([q, i]) => `<div style="padding:10px 0;border-top:1px solid var(--line)"><b>${esc(q.pregunta)}</b><p class="small" style="margin:6px 0">Tu respuesta: <span class="late">${T.ans[i] == null ? 'en blanco' : esc(q.opciones[T.ans[i]])}</span><br>Correcta: <b>${esc(q.opciones[q.correcta])}</b></p><p class="small mut" style="margin:0">${esc(q.explicacion || '')}${q.cita ? ` · «${esc(q.cita)}»` : ''}</p></div>`).join('')}` : '<p>Sin fallos. ¡Muy bien!</p>'}
      <div class="row" style="margin-top:12px">${wrong.length ? '<button class="btn pri" data-act="tstart" data-id="fallos">Repetir fallos</button>' : ''}<button class="btn" data-act="tclose">Cerrar</button></div></div>`);
    return;
  }
  const q = qs[T.i], chosen = T.ans[T.i];
  const left = T.limit ? Math.max(0, T.limit * 60 - Math.round((Date.now() - T.start) / 1000)) : null;
  view(`<div class="card"><div class="row between"><span class="tag">${T.i + 1} / ${qs.length}</span>${left != null ? `<span class="tag now" id="tLeft">${mmss(left)}</span>` : ''}</div>
    <div class="track"><i style="width:${T.i / qs.length * 100}%"></i></div>
    <small class="mut">${esc([q.tnum, q.tema].filter(Boolean).join(' · '))}</small>
    <p class="qtext">${esc(q.pregunta)}</p>
    <div class="q-opts">${q.opciones.map((o, k) => { const cls = T.shown ? (k === +q.correcta ? ' ok' : k === chosen ? ' ko' : '') : (chosen === k ? ' sel' : ''); return `<button class="opt${cls}" data-act="tans" data-id="${k}" ${T.shown ? 'disabled' : ''}><b>${'abc'[k]})</b>${esc(o)}</button>`; }).join('')}</div>
    ${T.shown ? `<p class="small" style="margin-top:12px"><b>${chosen === +q.correcta ? '¡Correcto!' : 'Fallo.'}</b> ${esc(q.explicacion || '')}</p>${q.cita ? `<p class="small mut">Del temario: «${esc(q.cita)}»</p>` : ''}` : ''}
    <div class="row" style="margin-top:14px">${T.shown ? `<button class="btn pri" data-act="tnext">${T.i < qs.length - 1 ? 'Siguiente' : 'Terminar'}</button>` : ''}${T.exam ? '<button class="btn" data-act="tfinish">Entregar</button>' : ''}<button class="btn" data-act="texit">${T.exitArm ? '¿Salir? Toca otra vez' : 'Salir'}</button></div></div>`);
  if (left != null) tTimer = setInterval(() => {
    if (!T || T.done) return clearInterval(tTimer);
    const l = T.limit * 60 - Math.round((Date.now() - T.start) / 1000), e = $('#tLeft');
    if (e) e.textContent = mmss(Math.max(0, l));
    if (l <= 0) { clearInterval(tTimer); finishTest(); }
  }, 1000);
}
function answerQ(k) {
  if (!T || T.done || (T.shown && !T.exam)) return;
  const q = T.questions[T.i]; T.ans[T.i] = k;
  if (T.exam) { nextQ(); return; }
  T.shown = true; renderTest();
  send('/api/answers', { answers: [{ id: q.id, k, date: localDate() }] }).then(r => { if (r && r.queued) T.queued = true; }).catch(e => toast(e.message));
}
function nextQ() {
  if (!T) return; T.shown = false; T.exitArm = false;
  if (T.i < T.questions.length - 1) { T.i++; renderTest(); window.scrollTo(0, 0); } else finishTest();
}
async function finishTest() {
  if (!T || T.done) return; T.done = true; clearInterval(tTimer);
  const ids = T.questions.map(q => q.id), ans = T.questions.map((q, i) => T.ans[i] == null ? null : T.ans[i]);
  const body = { finish: { mode: T.mode, mins: Math.max(1, Math.round((Date.now() - T.start) / 60000)), date: localDate(), task: T.task || null, ids, ans } };
  if (T.exam) body.answers = ids.map((id, i) => ({ id, k: ans[i], date: localDate() }));
  renderTest();
  try {
    const r = await send('/api/answers', body);
    if (r.queued) { T.queued = true; renderTest(); }
    else if (r.taskDone) toast('Tarea completada');
    LS.del('hoy');
  } catch (e) { toast(e.message); }
}

/* ---------- Recordar de memoria ---------- */
V.recall = async (seq, temaId, jid, tid) => {
  const t = (LS.get('temas', []) || []).find(x => x.id === temaId);
  setTitle('Recordar de memoria');
  const draft = LS.get('rdraft:' + temaId, '');
  view(`<a class="back" href="javascript:history.back()">‹ Volver</a><div class="card"><h2>${esc(t ? t.tnum + ' · ' + t.title : 'Tema')}</h2>
    <p class="small mut">Sin mirar nada, escribe todo lo que recuerdes del tema: estructura, cifras, plazos, artículos. Recordar es lo que más fija lo estudiado. NotebookLM lo compara con el temario.</p>
    <textarea id="rIn" placeholder="Escribe aquí…">${esc(draft)}</textarea>
    <div style="margin-top:10px"><button class="btn pri block" data-act="rcheck" data-id="${esc([temaId, jid || '', tid || ''].join('|'))}">Corregir con NotebookLM</button></div></div><div id="rOut"></div>`);
};
document.addEventListener('input', e => { if (e.target.id === 'rIn') { const [, id] = (location.hash.split('/')); LS.set('rdraft:' + decodeURIComponent(id || ''), e.target.value); } });
async function recallCheck(key) {
  const [temaId, jid, tid] = key.split('|'), text = ($('#rIn')?.value || '').trim();
  if (text.length < 40) return toast('Escribe un poco más (al menos un par de frases).');
  const out = $('#rOut'), btn = document.querySelector('[data-act=rcheck]');
  if (btn) btn.disabled = true;
  out.innerHTML = loading('NotebookLM está comparando lo que has escrito con el tema (tarda un minuto)…');
  try {
    const r = await api('/api/recall', { method: 'POST', body: { temaId, text, jid: jid || null, tid: tid || null }, timeout: 300000 });
    out.innerHTML = `<div class="card"><h2>Corrección</h2><div class="md">${md(r.md)}</div></div>`;
    LS.del('rdraft:' + temaId);
    if (r.taskDone) { toast('Tarea completada'); LS.del('hoy'); }
  } catch (e) { out.innerHTML = errCard(e); }
  if (btn) btn.disabled = false;
}

/* ---------- acciones ---------- */
document.addEventListener('click', e => {
  const el = e.target.closest('[data-act]'); if (!el) return;
  const act = el.dataset.act, id = el.dataset.id;
  switch (act) {
    case 'reload': route(); break;
    case 'pair': pair(); break;
    case 'noinstall': LS.set('noInstall', true); route(); break;
    case 'task': toggleTask(id); break;
    case 'run': {
      const [jid, tid] = id.split('|');
      if (el.dataset.tipo === 'recall') location.hash = `#recall/${encodeURIComponent(el.dataset.tema)}/${encodeURIComponent(jid)}/${encodeURIComponent(tid)}`;
      else startTest({ jid, tid });
      break;
    }
    case 'play1': playList([{ id, title: el.dataset.title || 'Clase', tnum: '', tema: '' }], 0); break;
    case 'playall': { const it = (LS.get('hoy', {}).clase || {}).items || []; const h = heard(); const first = it.findIndex(x => !h[x.id]); playList(it, first < 0 ? 0 : first); break; }
    case 'playidx': {
      const it = (LS.get('hoy', {}).clase || {}).items || [], i = +id;
      if (it[i] && P.id === it[i].id && A.src !== SILENT) { A.paused ? A.play() : A.pause(); } else playList(it, i);
      break;
    }
    case 'playtema': { const t = V._tema; if (!t) break; const list = t.files.filter(f => f.type === 'audio').map(f => ({ id: f.id, title: f.name.replace(/\.[a-z0-9]+$/i, ''), tnum: t.tnum, tema: t.title })); playList(list, +id); break; }
    case 'goclase': location.hash = '#clase'; break;
    case 'toggle': if (!P.id) break; if (A.paused) A.play().catch(err => toast(err.message)); else A.pause(); break;
    case 'back': seek(-15); break;
    case 'fwd': seek(30); break;
    case 'speed': { const r = [1, 1.25, 1.5, 1.75, 2, 0.75], n = r[(r.indexOf(P.rate) + 1) % r.length]; P.rate = n; LS.set('rate', n); A.defaultPlaybackRate = n; A.playbackRate = n; $('#plSpeed').textContent = n + '×'; break; }
    case 'tstart': T = null; startTest({ mode: id, n: id === 'simulacro' ? 50 : 20 }); break;
    case 'tstarttema': { const v = $('#tsel')?.value; if (!v) return toast('Elige un tema'); T = null; startTest({ mode: 'tema', tema: v, n: 15 }); break; }
    case 'testtema': T = null; startTest({ mode: 'tema', tema: id, n: 15 }); break;
    case 'tans': answerQ(+id); break;
    case 'tnext': nextQ(); break;
    case 'tfinish': finishTest(); break;
    case 'texit': if (T && (T.exitArm || T.done)) { T = null; route(); } else if (T) { T.exitArm = true; renderTest(); } break;
    case 'tclose': T = null; route(); break;
    case 'rcheck': recallCheck(id); break;
  }
});
document.addEventListener('keydown', e => { if (e.key === 'Enter' && e.target.id === 'pin') pair(); });

/* ---------- arranque ---------- */
window.addEventListener('online', () => { flush(); });
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'visible' && TOKEN) {
    flush();
    const h = (location.hash || '#hoy').slice(1);
    if (!T && (h === 'hoy' || h === 'clase')) route();
  } else savePos();
});
window.addEventListener('pagehide', savePos);
if ('serviceWorker' in navigator) navigator.serviceWorker.register('/sw.js').catch(() => { });
updNet();
route();
flush();

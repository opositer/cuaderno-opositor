'use strict';
{
const T = window.__TAURI__, invoke = T.core.invoke, listen = T.event.listen, W = T.window.getCurrentWindow();
const $ = (s, r = document) => r.querySelector(s), $$ = (s, r = document) => [...r.querySelectorAll(s)];
const esc = v => String(v ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const pad = n => String(n).padStart(2, '0');
const ds = d => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const today = () => ds(new Date());
const parse = s => { const [y, m, d] = String(s).split('-').map(Number); return new Date(y, (m || 1) - 1, d || 1); };
const addD = (s, n) => { const d = parse(s); d.setDate(d.getDate() + n); return ds(d); };
const diffD = (a, b) => Math.round((parse(b) - parse(a)) / 864e5);
const fmt = (s, o = { weekday: 'short', day: 'numeric', month: 'short' }) => s ? parse(s).toLocaleDateString('es-ES', o) : '—';
const hm = m => { m = Math.round(m || 0); return m < 60 ? m + ' min' : Math.floor(m / 60) + ' h' + (m % 60 ? ' ' + m % 60 + '′' : ''); };
const num = v => { const n = parseFloat(String(v).replace(',', '.')); return isFinite(n) ? n : null; };
const avg = a => a.length ? a.reduce((x, y) => x + +y, 0) / a.length : null;
const f1 = v => v == null ? '—' : (Math.round(v * 10) / 10).toLocaleString('es-ES');
const isD = s => /^\d{4}-\d\d-\d\d$/.test(s || '');

const LISTS = ['temas', 'events', 'sessions', 'notes', 'files', 'health', 'sims', 'coach', 'notebooks', 'preguntas', 'tests', 'jornadas'];
const SYNCED = ['events', 'notes'];
const S = { profile: {}, gprimary: [] }; LISTS.forEach(k => S[k] = []);
const KINDS = { estudio: 'Estudio', repaso: 'Repaso', simulacro: 'Simulacro', academia: 'Academia', descanso: 'Descanso', otro: 'Otro' };
const STAT = { pendiente: 'Pendiente', estudiado: 'Estudiado', repasado: 'Repasado', dominado: 'Dominado' };
const PENS = [['0', 'Sin penalización'], ['2', '2 fallos restan 1 acierto'], ['3', '3 fallos restan 1 acierto'], ['4', '4 fallos restan 1 acierto']];
// Penalización indicada en Ajustes; con 3 opciones, a ciegas se gana de media 1/3 − (2/3)/pen (0 si pen = 2).
const penHint = largo => {
  const pen = String(S.profile.pen ?? ''), l = PENS.find(x => x[0] === pen)?.[1];
  if (!l) return 'Indica la penalización de tu examen en Ajustes → Mi oposición.';
  if (!largo) return pen === '0' ? 'Sin penalización: contesta siempre.' : `En tu examen, ${l}.`;
  return `Tu examen: <b>${l.toLowerCase()}</b>. ` + (pen === '0' ? 'Nunca dejes una en blanco: con 3 opciones, a ciegas aciertas 1 de cada 3, y si descartas una, 1 de cada 2.'
    : pen === '2' ? 'Con 3 opciones, contestar a ciegas ni suma ni resta de media; si descartas una, compensa contestar.'
    : 'Con 3 opciones, de media compensa contestar incluso a ciegas, y más si descartas una.');
};
const VIEWS_OK = ['hoy', 'calendario', 'temario', 'notas', 'archivos', 'salud', 'simulacros', 'coach', 'notebooklm', 'practicar', 'plan', 'ajustes'];
const ui = { cal: { y: new Date().getFullYear(), m: new Date().getMonth(), sel: today() }, tq: '', tf: '', tb: '', nq: '', nf: '', fq: '', folder: 'General', ftema: '', chat: [], aText: '', busy: false, gbusy: false };
const P = { mode: 'work', len: 25, left: 1500, running: false, end: 0, tema: '' };
let G = { connected: false }, AI = { hasKey: false }, syncing = false, cur = 'hoy', dirty = false, M = null;

let tt; function toast(m) { const t = $('#toast'); t.textContent = m; t.style.display = 'block'; clearTimeout(tt); tt = setTimeout(() => t.style.display = 'none', 4200); }

/* ---------- datos (en Rust) ---------- */
async function reload() {
  try {
    const d = await invoke('load_all');
    S.profile = d.profile || {}; LISTS.forEach(k => S[k] = d[k] || []);
    S.gprimary = await invoke('google_primary').catch(() => []);
  } catch (e) { toast('No se pudieron cargar los datos: ' + e); }
  render(); refreshStatus();
}
async function refreshStatus() {
  const before = JSON.stringify([G.connected, G.pending, G.lastError, G.hasSecret, G.drive, G.driveFolder, AI.hasKey]);
  try { G = await invoke('google_status'); AI = await invoke('ai_status'); } catch {}
  if (before !== JSON.stringify([G.connected, G.pending, G.lastError, G.hasSecret, G.drive, G.driveFolder, AI.hasKey])) render(); else drawSync();
}
function ago(iso) { if (!iso) return 'nunca'; const m = Math.round((Date.now() - new Date(iso)) / 60000); return m < 1 ? 'ahora' : m < 60 ? `hace ${m} min` : new Date(iso).toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit' }); }
function drawSync() {
  const d = $('#syncDot'), t = $('#syncTxt');
  if (syncing) { d.className = 'dot spin'; t.textContent = 'Sincronizando…'; }
  else if (!G.connected) { d.className = 'dot'; t.textContent = 'Conectar Google Calendar'; }
  else if (G.lastError) { d.className = 'dot bad'; t.textContent = 'Error al sincronizar'; }
  else if (G.pending) { d.className = 'dot warn'; t.textContent = `${G.pending} cambio${G.pending > 1 ? 's' : ''} por subir`; }
  else { d.className = 'dot ok'; t.textContent = 'Google: sincronizado ' + ago(G.lastSync); }
  $('#syncPill').title = G.lastError || 'Google Calendar';
  const n = due().length, c = $('#dueCount'); c.hidden = !n; c.textContent = n; const qn = qDueList().length, qc = $('#qDue'); if (qc) { qc.hidden = !qn; qc.textContent = qn; }
}
async function save(list, o) {
  try {
    const r = await invoke('save_item', { list, item: { ...o } });
    const a = S[list], i = a.findIndex(x => x.id === r.id); if (i >= 0) a[i] = r; else a.push(r);
    render(); if (SYNCED.includes(list)) refreshStatus();
    return r;
  } catch (e) { toast('No se pudo guardar: ' + e); }
}
async function remove(list, id) {
  try { await invoke('delete_item', { list, id }); S[list] = S[list].filter(x => x.id !== id); render(); refreshStatus(); }
  catch (e) { toast('No se pudo borrar: ' + e); }
}
async function saveProfile(p) { try { await invoke('save_profile', { profile: p }); S.profile = { ...p }; render(); toast('Guardado'); } catch (e) { toast('No se pudo guardar: ' + e); } }
async function syncNow() {
  if (!G.connected) { location.hash = '#ajustes'; return; }
  if (syncing) return; syncing = true; drawSync();
  try { const r = await invoke('google_sync'); toast(r.errores?.length ? r.errores[0] : `Sincronizado: ${r.subidos} subidos, ${r.recibidos} recibidos`); }
  catch (e) { toast(String(e)); }
  syncing = false; await reload();
}

/* ---------- utilidades de datos ---------- */
const mmap = () => { const m = {}; S.sessions.forEach(s => m[s.date] = (m[s.date] || 0) + (+s.minutes || 0)); return m; };
const temasSorted = () => [...S.temas].sort((a, b) => (+a.num || 0) - (+b.num || 0) || String(a.title).localeCompare(b.title));
const temaById = id => S.temas.find(t => t.id === id);
const temaName = id => { const t = temaById(id); return t ? `T${t.num} · ${t.title}` : ''; };
const temaOpts = () => [['', 'Sin tema'], ...temasSorted().map(t => [t.id, `T${t.num} · ${t.title}`])];
const optsHTML = (arr, v) => arr.map(([k, l]) => `<option value="${esc(k)}"${String(k) === String(v ?? '') ? ' selected' : ''}>${esc(l)}</option>`).join('');
function streak(mm) { let d = today(), n = 0; if (!mm[d]) d = addD(d, -1); while (mm[d] > 0) { n++; d = addD(d, -1); } return n; }
const monday = () => addD(today(), -((new Date().getDay() + 6) % 7));
const score = s => { const t = +s.total || 0; if (!t) return 0; const pen = +s.pen || 0; return Math.max(0, ((+s.ok || 0) - (pen ? (+s.ko || 0) / pen : 0)) / t * 10); };
const due = () => S.temas.filter(t => t.nextReview && t.nextReview <= today()).sort((a, b) => a.nextReview.localeCompare(b.nextReview));
const goalH = () => +S.profile.goalH || 5, sleepGoal = () => +S.profile.sleepGoal || 8;
const byTime = (a, b) => (a.date + (a.time || '99')).localeCompare(b.date + (b.time || '99'));

/* ---------- formularios (diálogo) ---------- */
const dlg = $('#dlg');
function fld(f, v) {
  const id = 'f_' + f.k, c = `fld${f.wide ? ' wide' : ''}`; v = v ?? (f.def ?? '');
  if (f.t === 'r5') return `<fieldset class="${c}"><legend>${esc(f.l)}</legend><div class="seg">${[1, 2, 3, 4, 5].map(i => `<label><input type="radio" name="${id}" value="${i}"${+v === i ? ' checked' : ''}><span>${esc(f.lab ? f.lab[i - 1] : i)}</span></label>`).join('')}</div></fieldset>`;
  const a = `id="${id}" name="${id}"${f.ph ? ` placeholder="${esc(f.ph)}"` : ''}`;
  let inner;
  if (f.t === 'textarea') inner = `<textarea ${a} rows="${f.rows || 4}">${esc(v)}</textarea>`;
  else if (f.t === 'select') inner = `<select ${a}>${optsHTML(f.o, v)}</select>`;
  else inner = `<input ${a} type="${f.t || 'text'}" value="${esc(v)}"${f.t === 'number' ? ` step="${f.step || 'any'}"` : ''}${f.min != null ? ` min="${f.min}"` : ''}${f.list ? ` list="${id}_l"` : ''}>` + (f.list ? `<datalist id="${id}_l">${f.list.map(x => `<option value="${esc(x)}">`).join('')}</datalist>` : '');
  return `<label class="${c}"><span>${esc(f.l)}</span>${inner}</label>`;
}
function collect(fs = []) { const o = {}; fs.forEach(f => { const id = 'f_' + f.k; if (f.t === 'r5') { const c = $(`input[name="${id}"]:checked`, dlg); o[f.k] = c ? +c.value : null; } else { const e = $('#' + id, dlg); if (e) o[f.k] = f.t === 'number' ? num(e.value) : e.value.trim(); } }); return o; }
function openForm(cfg) {
  M = cfg; $('#dtitle').textContent = cfg.title;
  $('#dbody').innerHTML = (cfg.intro ? `<p class="mut">${esc(cfg.intro)}</p>` : '') + (cfg.fields?.length ? `<div class="fg">${cfg.fields.map(f => fld(f, cfg.values?.[f.k])).join('')}</div>` : '') + (cfg.html || '');
  $('#dbtns').innerHTML = (cfg.save ? `<button class="btn pri" type="submit">${esc(cfg.saveLabel || 'Guardar')}</button>` : '') + (cfg.extra || []).map((x, i) => `<button class="btn" type="button" data-x="${i}">${esc(x.l)}</button>`).join('') + `<button class="btn" type="button" data-x="close">${cfg.save ? 'Cancelar' : 'Cerrar'}</button>` + (cfg.del ? `<button class="btn danger" type="button" data-x="del">Eliminar</button>` : '');
  if (!dlg.open) dlg.showModal();
  const first = $('#dbody input,#dbody textarea,#dbody select', dlg); if (first && !cfg.noFocus) first.focus();
}
function closeDlg() { if (dlg.open) dlg.close(); M = null; if (dirty) render(); }
dlg.addEventListener('close', () => { M = null; });
$('#dform').addEventListener('submit', async e => {
  e.preventDefault(); if (!M?.save) return;
  const miss = (M.fields || []).find(f => f.req && !collect([f])[f.k]); if (miss) { toast(`Falta: ${miss.l}`); $('#f_' + miss.k, dlg)?.focus(); return; }
  const b = $('#dbtns [type=submit]'); b.disabled = true; const m = M;
  try { const r = await m.save(collect(m.fields)); if (r !== false && M === m) closeDlg(); } finally { b.disabled = false; }
});
$('#dbtns').addEventListener('click', async e => {
  const b = e.target.closest('[data-x]'); if (!b || !M) return; const x = b.dataset.x;
  if (x === 'close') return closeDlg();
  if (x === 'del') { if (b.dataset.sure) { const m = M; await m.del(); if (M === m) closeDlg(); } else { b.dataset.sure = 1; b.textContent = '¿Seguro? Pulsa otra vez'; } return; }
  M.extra[+x].fn(collect(M.fields), b);
});

function evForm(id, date) {
  const e = S.events.find(x => x.id === id) || {};
  openForm({ title: e.id ? 'Editar evento' : 'Nuevo evento', values: { date: date || today(), kind: 'estudio', ...e }, fields: [
    { k: 'title', l: 'Título', req: 1, wide: 1, ph: 'Ej. Tema 12, primera vuelta' },
    { k: 'date', l: 'Fecha', t: 'date', req: 1 }, { k: 'time', l: 'Hora', t: 'time' },
    { k: 'kind', l: 'Tipo', t: 'select', o: Object.entries(KINDS) }, { k: 'dur', l: 'Duración (min)', t: 'number', min: 0 },
    { k: 'temaId', l: 'Tema', t: 'select', o: temaOpts(), wide: 1 },
    ...(e.id ? [] : [{ k: 'rep', l: 'Repetir cada semana durante (nº de semanas)', t: 'number', min: 0, wide: 1 }]),
    { k: 'notes', l: 'Notas', t: 'textarea', rows: 3, wide: 1 }],
    intro: e.jornadaId ? 'Es una jornada de tu plan: si cambias la fecha, el plan se mueve con ella.' : G.connected ? 'Se guardará también en tu calendario «Oposiciones» de Google.' : '',
    save: async v => {
      if (!isD(v.date)) { toast('Fecha no válida'); return false; }
      const n = Math.min(52, Math.max(0, Math.round(v.rep || 0))); delete v.rep;
      await save('events', { ...e, ...v });
      for (let i = 1; i <= n; i++) await save('events', { ...v, done: false, date: addD(v.date, 7 * i) });
      if (n) toast(`Repetido ${n} semanas más`);
    },
    del: e.id && !e.jornadaId && (() => remove('events', e.id)) });
}
function temaForm(id) {
  const t = S.temas.find(x => x.id === id) || {};
  openForm({ title: t.id ? 'Editar tema' : 'Nuevo tema', values: { num: Math.max(0, ...S.temas.map(x => +x.num || 0)) + 1, status: 'pendiente', ...t }, fields: [
    { k: 'num', l: 'Número', t: 'number', min: 0 }, { k: 'block', l: 'Bloque', list: [...new Set(S.temas.map(x => x.block).filter(Boolean))] },
    { k: 'title', l: 'Título del tema', req: 1, wide: 1 },
    { k: 'status', l: 'Estado', t: 'select', o: Object.entries(STAT) }, { k: 'nextReview', l: 'Próximo repaso', t: 'date' },
    { k: 'vueltas', l: 'Vueltas hechas', t: 'number', min: 0 }],
    save: v => save('temas', { ...t, ...v, vueltas: v.vueltas ?? t.vueltas ?? 0 }), del: t.id && (() => remove('temas', t.id)) });
}
function bulk() {
  openForm({ title: 'Pegar índice del temario', intro: 'Un tema por línea. Si la línea empieza por "Tema 7." o "7.", se usa ese número.', fields: [
    { k: 'block', l: 'Bloque (opcional)', wide: 1, ph: 'Ej. Derecho constitucional' }, { k: 'txt', l: 'Temas', t: 'textarea', rows: 12, wide: 1, req: 1, ph: '1. La Constitución española de 1978\n2. Derechos y deberes fundamentales' }],
    save: async v => {
      let n = Math.max(0, ...S.temas.map(t => +t.num || 0)); const L = v.txt.split('\n').map(s => s.trim()).filter(Boolean);
      for (const l of L) { const m = l.match(/^(?:tema\s*)?(\d+)\s*[.:\-–)]\s*(.+)$/i); let k; if (m) { k = +m[1]; n = Math.max(n, k); } else k = ++n; await save('temas', { num: k, title: (m ? m[2] : l).slice(0, 300), block: v.block || '', status: 'pendiente', vueltas: 0 }); }
      toast(`${L.length} temas añadidos`);
    } });
}
function review(id) {
  const t = temaById(id); if (!t) return;
  openForm({ title: `Repasar T${t.num} · ${t.title}`, intro: `Esta será la vuelta nº ${(t.vueltas || 0) + 1}. Según cómo lo lleves, el próximo repaso se programa solo (más tarde cuanto mejor lo domines).`, fields: [
    { k: 'conf', l: '¿Cómo lo llevas?', t: 'r5', wide: 1, lab: ['Nada', 'Flojo', 'Regular', 'Bien', 'Perfecto'] }, { k: 'min', l: 'Minutos dedicados (opcional)', t: 'number', min: 0, wide: 1 }],
    saveLabel: 'Guardar repaso',
    save: async v => {
      if (!v.conf) { toast('Elige cómo lo llevas'); return false; }
      const vu = (t.vueltas || 0) + 1, iv = Math.min(60, Math.round([1, 2, 4, 7, 12][v.conf - 1] * (1 + .5 * (vu - 1)))), nr = addD(today(), iv);
      await save('temas', { ...t, started: t.started || today(), vueltas: vu, lastReview: today(), nextReview: nr, conf: v.conf, status: v.conf >= 4 && vu >= 3 ? 'dominado' : v.conf >= 3 ? 'repasado' : 'estudiado', hist: [...(t.hist || []).slice(-19), { d: today(), c: v.conf }] });
      if (v.min > 0) await save('sessions', { date: today(), minutes: v.min, temaId: t.id, kind: 'repaso', ts: Date.now() });
      toast(`Próximo repaso: ${fmt(nr)}`);
    } });
}
function logForm() {
  openForm({ title: 'Registrar estudio', values: { date: today(), temaId: P.tema }, fields: [
    { k: 'date', l: 'Fecha', t: 'date', req: 1 }, { k: 'minutes', l: 'Minutos', t: 'number', min: 1, req: 1 }, { k: 'temaId', l: 'Tema', t: 'select', o: temaOpts(), wide: 1 }],
    save: v => { if (!(v.minutes > 0) || !isD(v.date)) { toast('Revisa fecha y minutos'); return false; } return save('sessions', { ...v, kind: 'manual', ts: Date.now() }); } });
}
function healthForm(date) {
  const h = S.health.find(x => x.id === (date || today())) || {};
  openForm({ title: 'Sueño, comida y ánimo', values: { date: date || today(), ...h }, fields: [
    { k: 'date', l: 'Día', t: 'date', req: 1 }, { k: 'sleepH', l: 'Horas dormidas anoche', t: 'number', min: 0, step: '0.25' },
    { k: 'bed', l: 'Me acosté a las', t: 'time' }, { k: 'wake', l: 'Me levanté a las', t: 'time' },
    { k: 'sleepQ', l: 'Calidad del sueño', t: 'r5', wide: 1, lab: ['Fatal', 'Mal', 'Normal', 'Bien', 'Genial'] },
    { k: 'breakfast', l: 'Desayuno' }, { k: 'lunch', l: 'Comida' }, { k: 'dinner', l: 'Cena' }, { k: 'snacks', l: 'Picoteo' },
    { k: 'water', l: 'Vasos de agua', t: 'number', min: 0 }, { k: 'exercise', l: 'Ejercicio (min)', t: 'number', min: 0 },
    { k: 'dietQ', l: '¿Cómo has comido?', t: 'r5', wide: 1, lab: ['Fatal', 'Mal', 'Normal', 'Bien', 'Genial'] },
    { k: 'mood', l: 'Ánimo', t: 'r5', wide: 1 }, { k: 'energy', l: 'Energía', t: 'r5', wide: 1 }, { k: 'stress', l: 'Estrés (5 = mucho)', t: 'r5', wide: 1 },
    { k: 'notes', l: 'Notas', t: 'textarea', rows: 2, wide: 1 }],
    save: v => {
      if (!isD(v.date)) { toast('Fecha no válida'); return false; }
      if (v.sleepH == null && v.bed && v.wake) { const [a, b] = v.bed.split(':').map(Number), [c, d] = v.wake.split(':').map(Number); v.sleepH = Math.round(((c * 60 + d) - (a * 60 + b) + 1440) % 1440 / 15) / 4; }
      const old = S.health.find(x => x.id === v.date) || {}; return save('health', { ...old, ...v, id: v.date });
    },
    del: h.id && (() => remove('health', h.id)) });
}
function simForm(id) {
  const s = S.sims.find(x => x.id === id) || {};
  openForm({ title: s.id ? 'Editar simulacro' : 'Nuevo simulacro', values: { date: today(), total: 100, pen: String(S.profile.pen ?? 3), ...s }, fields: [
    { k: 'title', l: 'Nombre', wide: 1, ph: 'Ej. Simulacro academia nº 4' }, { k: 'date', l: 'Fecha', t: 'date', req: 1 }, { k: 'mins', l: 'Duración (min)', t: 'number', min: 0 },
    { k: 'total', l: 'Preguntas', t: 'number', min: 1, req: 1 }, { k: 'ok', l: 'Aciertos', t: 'number', min: 0, req: 1 }, { k: 'ko', l: 'Fallos', t: 'number', min: 0 },
    { k: 'pen', l: 'Penalización', t: 'select', o: PENS }, { k: 'notes', l: 'Qué falló', t: 'textarea', rows: 2, wide: 1 }],
    save: v => { v.ko = v.ko || 0; if (!(v.total > 0) || v.ok == null || v.ok + v.ko > v.total) { toast('Revisa aciertos, fallos y total'); return false; } v.blank = v.total - v.ok - v.ko; return save('sims', { ...s, ...v }); },
    del: s.id && (() => remove('sims', s.id)) });
}
function openNote(id) {
  const n = S.notes.find(x => x.id === id) || {};
  openForm({ title: n.id ? 'Editar apuntes' : 'Nuevos apuntes', values: { temaId: ui.nf, date: today(), ...n }, fields: [
    { k: 'title', l: 'Título', wide: 1, req: 1 }, { k: 'temaId', l: 'Tema', t: 'select', o: temaOpts() }, { k: 'date', l: 'Día (en Google Calendar)', t: 'date' },
    { k: 'body', l: 'Apuntes', t: 'textarea', rows: 15, wide: 1 }],
    intro: G.connected ? 'Se guardan también como evento de día completo en tu calendario «Oposiciones · Apuntes».' : '',
    save: v => save('notes', { ...n, ...v, date: isD(v.date) ? v.date : today() }),
    extra: [{ l: 'Test con IA', fn: async v => { const note = { ...n, ...v }; if (!note.body) { toast('Escribe primero algo de apuntes'); return; } if (!note.title) note.title = 'Sin título'; const o = await save('notes', note); if (o) quiz(o); } }],
    del: n.id && (() => remove('notes', n.id)) });
}
function fileForm(id) {
  const f = S.files.find(x => x.id === id); if (!f) return;
  openForm({ title: 'Editar archivo', values: f, fields: [{ k: 'name', l: 'Nombre', wide: 1, req: 1 }, { k: 'folder', l: 'Carpeta', list: folders() }, { k: 'temaId', l: 'Tema', t: 'select', o: temaOpts() }],
    save: v => save('files', { ...f, ...v }), extra: [{ l: 'Abrir', fn: () => invoke('open_file', { id: f.id }).catch(e => toast(String(e))) }],
    del: () => remove('files', f.id) });
}

/* ---------- IA ---------- */
function context() {
  const t = today(), mm = mmap(), H = Object.fromEntries(S.health.map(h => [h.id, h])), d14 = [...Array(14)].map((_, i) => addD(t, i - 13));
  const c = {}; S.temas.forEach(x => c[x.status || 'pendiente'] = (c[x.status || 'pendiente'] || 0) + 1);
  return JSON.stringify({
    hoy: t, diaSemana: fmt(t, { weekday: 'long' }), oposicion: S.profile.opo || null, fechaOposicionLista: planEnd() || null, diasParaEstarListo: planEnd() ? diffD(t, planEnd()) : null, diasPospuestos: freeDays().length, notaSobreLaFecha: 'No hay fecha de examen fija: el objetivo es completar el plan de estudio. Cada día pospuesto retrasa un día la fecha de estar listo y no es un problema.', objetivoHorasDia: goalH(), objetivoSuenoH: sleepGoal(), notaObjetivo: S.profile.target ?? null,
    ultimos14dias: d14.map(d => { const h = H[d] || {}; return { fecha: d, estudioMin: mm[d] || 0, suenoH: h.sleepH ?? null, calidadSueno: h.sleepQ ?? null, acostarse: h.bed || null, dieta: h.dietQ ?? null, agua: h.water ?? null, ejercicioMin: h.exercise ?? null, animo: h.mood ?? null, energia: h.energy ?? null, estres: h.stress ?? null, comidas: [h.breakfast, h.lunch, h.dinner, h.snacks].filter(Boolean).join(' | ') || null }; }),
    temario: { total: S.temas.length, porEstado: c, temas: temasSorted().slice(0, 150).map(x => ({ n: x.num, titulo: x.title, bloque: x.block || null, estado: x.status, vueltas: x.vueltas || 0, proximoRepaso: x.nextReview || null })) },
    repasosAtrasados: due().slice(0, 20).map(x => ({ n: x.num, titulo: x.title, tocaba: x.nextReview })),
    simulacros: [...S.sims].sort((a, b) => String(a.date).localeCompare(b.date)).slice(-10).map(s => ({ fecha: s.date, nombre: s.title || null, nota: Math.round(score(s) * 100) / 100, aciertos: s.ok, fallos: s.ko, blancos: s.blank, total: s.total })),
    agendaProximos7dias: S.events.filter(e => e.date >= t && e.date <= addD(t, 7)).sort(byTime).map(e => ({ fecha: e.date, hora: e.time || null, titulo: e.title, tipo: e.kind, hecho: !!e.done })),
    examen: { tipo: 'test', opciones: +S.profile.opciones || 3, penalizacion: !S.profile.pen ? null : S.profile.pen !== '0' ? `1 acierto por cada ${S.profile.pen} fallos` : 'ninguna' },
    planDeHoy: (() => { const p = plan(); return { fase: p.phase, nuevosHoy: p.todayNew.map(x => 'T' + x.num + ' ' + x.title), nuevosPorSemana: p.weeklyNew, temasEmpezadosEstaSemana: p.newThisWeek, vueltasEstimadas: p.vueltas, preguntasPendientesBanco: p.qDue }; })(),
    tests: (() => { const t14 = addD(t, -13), T = S.tests.filter(x => x.date >= t14); const n = T.reduce((a, x) => a + x.n, 0), ok = T.reduce((a, x) => a + x.ok, 0); const pt = temaStats().filter(x => x.ans >= 6).sort((a, b) => a.acc - b.acc).slice(0, 6); return { ultimos14dias: { tests: T.length, preguntas: n, aciertoPct: n ? Math.round(ok / n * 100) : null, minutosTest: S.sessions.filter(x => x.date >= t14 && x.kind === 'test').reduce((a, x) => a + (+x.minutes || 0), 0), minutosOtroEstudio: S.sessions.filter(x => x.date >= t14 && x.kind !== 'test').reduce((a, x) => a + (+x.minutes || 0), 0) }, bancoPreguntas: S.preguntas.length, temasMasFlojos: pt.map(x => ({ tema: 'T' + x.num + ' ' + x.title, aciertoPct: Math.round(x.acc * 100), respondidas: x.ans })) }; })(),
    otrosCompromisosGoogle: S.gprimary.filter(e => e.date >= t && e.date <= addD(t, 7)).map(e => ({ fecha: e.date, hora: e.time || null, titulo: e.title, min: e.dur || null }))
  });
}
function mdInto(el, text) {
  const src = String(text || '');
  if (/^\s{2,}[-*]\s|^\|/m.test(src)) return mdRich(el, src);
  el.replaceChildren(); let ul = null;
  for (const raw of String(text || '').split('\n')) {
    const l = raw.trim(); let m; if (!l) { ul = null; continue; }
    if (m = l.match(/^#{1,4}\s+(.*)/)) { ul = null; el.append(inl(document.createElement('h3'), m[1])); }
    else if (m = l.match(/^(?:[-*•]|\d+[.)])\s+(.*)/)) { if (!ul) { ul = document.createElement('ul'); el.append(ul); } ul.append(inl(document.createElement('li'), m[1])); }
    else { ul = null; el.append(inl(document.createElement('p'), l)); }
  }
}
function inl(n, s) { s.split('**').forEach((p, i) => { if (!p) return; if (i % 2) { const b = document.createElement('strong'); b.textContent = p; n.append(b); } else n.append(p); }); return n; }
const needKey = () => { if (AI.hasKey) return false; toast('Añade tu clave de la API de Claude en Ajustes'); location.hash = '#ajustes'; return true; };
async function analyze() {
  if (ui.busy || needKey()) return; ui.busy = true; ui.aText = 'Pensando…'; render();
  try { ui.aText = await invoke('ai_analyze', { context: context() }); } catch (e) { ui.aText = String(e); }
  ui.busy = false; render();
}
async function send(text) {
  text = (text || '').trim(); if (!text || ui.busy || needKey()) return;
  ui.chat.push({ role: 'user', content: text }); const a = { role: 'assistant', content: '' }; ui.chat.push(a); ui.busy = true; drawChat();
  try { const r = await invoke('ai_chat', { text, context: context() }); a.content = r.text || a.content || '(sin respuesta)'; if (r.actions) a.note = `${r.actions} cambio${r.actions > 1 ? 's' : ''} guardado${r.actions > 1 ? 's' : ''} en tu calendario o temario`; }
  catch (e) { a.content = 'No he podido responder: ' + e; }
  ui.busy = false; drawChat();
}
function drawChat() {
  const el = $('#chatLog'); if (!el) return;
  if (!ui.chat.length) { el.innerHTML = '<p class="mut">Pregúntale lo que quieras: que te organice la semana, cómo repartir el temario, qué hacer si no rindes…</p>'; }
  else el.replaceChildren(...ui.chat.map(m => { const d = document.createElement('div'); d.className = 'msg ' + (m.role === 'user' ? 'u' : 'a'); if (m.role === 'user') d.textContent = m.content; else { if (m.content) mdInto(d, m.content); else d.textContent = 'Pensando…'; if (m.note) { const s = document.createElement('div'); s.className = 'act'; s.textContent = m.note; d.append(s); } } return d; }));
  el.scrollTop = el.scrollHeight; const b = $('#cSend'); if (b) b.disabled = ui.busy;
}
listen('ai', e => {
  const { channel, text } = e.payload || {};
  if (channel === 'analysis') { ui.aText = text; const o = $('#aOut'); if (o) mdInto(o, text); }
  if (channel === 'recall') { ui.rText = text; const o = $('#rOut'); if (o) mdInto(o, text); }
  if (channel === 'chat') { const a = ui.chat.at(-1); if (a && a.role === 'assistant') { a.content = text; drawChat(); } }
});
async function quiz(note) {
  if (needKey()) return;
  openForm({ title: 'Test: ' + note.title, html: '<div id="qz"><p class="mut">Generando preguntas a partir de tus apuntes…</p></div>', noFocus: 1 });
  try {
    const r = await invoke('ai_quiz', { title: note.title, body: String(note.body) });
    const qs = (Array.isArray(r) ? r : []).filter(x => x && Array.isArray(x.opciones) && x.opciones.length > 1);
    const box = $('#qz'); if (!box) return; if (!qs.length) { box.textContent = 'No se pudieron generar preguntas. Prueba con apuntes más largos.'; return; }
    let hit = 0, done = 0; const sc = document.createElement('p'); sc.className = 'tag';
    box.replaceChildren(...qs.map((x, qi) => {
      const w = document.createElement('div'); w.className = 'q'; const p = document.createElement('b'); p.textContent = `${qi + 1}. ${x.pregunta}`; w.append(p);
      const ex = document.createElement('p'); ex.className = 'mut small';
      x.opciones.forEach((o, oi) => { const b = document.createElement('button'); b.type = 'button'; b.className = 'o'; b.textContent = o; b.onclick = () => { if (w.dataset.a) return; w.dataset.a = 1; done++; const ok = oi === +x.correcta; if (ok) hit++; b.classList.add(ok ? 'ok' : 'ko'); $$('.o', w)[+x.correcta]?.classList.add('ok'); ex.textContent = x.explicacion || ''; sc.textContent = `${hit} de ${done} correctas`; }; w.append(b); });
      w.append(ex); return w;
    }), sc);
  } catch (e) { const b = $('#qz'); if (b) b.textContent = 'No se pudo generar el test: ' + e; }
}

/* ---------- temporizador ---------- */
let ac;
function beep() { try { if (!ac) return; [0, .35].forEach(t => { const o = ac.createOscillator(), g = ac.createGain(); o.frequency.value = 880; g.gain.setValueAtTime(.25, ac.currentTime + t); g.gain.exponentialRampToValueAtTime(.001, ac.currentTime + t + .3); o.connect(g).connect(ac.destination); o.start(ac.currentTime + t); o.stop(ac.currentTime + t + .3); }); } catch {} }
const leftS = () => P.running ? Math.max(0, Math.ceil((P.end - Date.now()) / 1000)) : P.left;
const mmss = s => `${pad(Math.floor(s / 60))}:${pad(s % 60)}`;
const brk = () => Math.round(P.len / 5);
function phase(log) {
  if (P.mode === 'work') { const el = P.len * 60 - leftS(), m = log ? P.len : Math.floor(el / 60); if (m >= 1) save('sessions', { date: today(), minutes: m, temaId: P.tema || '', kind: 'pomodoro', ts: Date.now() }); P.mode = 'break'; P.left = brk() * 60; if (log) toast(`¡Bloque hecho! Descansa ${brk()} minutos.`); }
  else { P.mode = 'work'; P.left = P.len * 60; if (log) toast('Descanso terminado. A por el siguiente bloque.'); }
  P.running = false; render();
}
setInterval(() => { if (!P.running) return; const l = leftS(), e = $('#pTime'); if (e) e.textContent = mmss(l); if (l <= 0) { beep(); phase(true); } }, 500);

/* ---------- vistas ---------- */
function bars(title, vals, days, goal, unit, note) {
  const mx = Math.max(goal || 0, ...vals, .1) * 1.12;
  return `<div class="chart glass"><div class="row between"><h3>${esc(title)}</h3><small class="mut">${esc(note || '')}</small></div><div class="bars">${goal ? `<div class="goal" style="bottom:${goal / mx * 100}%"></div>` : ''}${vals.map((v, i) => `<div class="c${goal && v >= goal ? ' hi' : ''}" title="${esc(fmt(days[i]))}: ${f1(v)} ${unit}"><i style="height:${v / mx * 100}%"></i></div>`).join('')}</div><div class="blab">${days.map(d => `<span>${parse(d).getDate()}</span>`).join('')}</div></div>`;
}
const evRow = (e, t) => e.jornadaId ? jorRow(e, t) : `<li><input type="checkbox" style="width:20px;min-height:20px" data-act="evdone" data-id="${esc(e.id)}" ${e.done ? 'checked' : ''} aria-label="Hecho"><div class="${e.done ? 'done' : ''}"><span class="chip k-${esc(e.kind)}" style="display:inline-block">${esc(KINDS[e.kind] || 'Otro')}</span> <b>${esc(e.title)}</b><br><small class="mut">${t ? t + ' · ' : ''}${esc(e.time || 'Sin hora')}${e.dur ? ' · ' + esc(e.dur) + ' min' : ''}${e.temaId ? ' · ' + esc(temaName(e.temaId)) : ''}</small></div><button class="btn sm" data-act="edev" data-id="${esc(e.id)}">Editar</button></li>`;
/* eventos del plan: se marcan solos al terminar la jornada */
const jorRow = (e, t) => `<li><span class="jchk-ro">${e.done ? '✓' : ''}</span><div><span class="chip k-${esc(e.kind)}" style="display:inline-block">Plan</span> <b>${esc(e.title)}</b><br><small class="mut">${t ? t + ' · ' : ''}${esc(e.time || 'Sin hora')}</small><details><summary class="small">Ver el trabajo</summary><p class="small" style="white-space:pre-line;margin:6px 0 0">${esc(e.notes)}</p></details></div>${e.done ? '' : `<button class="btn sm" data-act="jpost" data-id="${esc(e.jornadaId)}">Posponer un día</button>`}<button class="btn sm" data-act="edev" data-id="${esc(e.id)}">Editar</button></li>`;
const freeDays = () => S.profile.diasLibres || [];
/** Días de retraso reales: los días pospuestos no cuentan. */
const lateDays = f => Math.max(0, diffD(f, today()) - freeDays().filter(d => d > f && d <= today()).length);
const addFree = (d, n) => { const fr = new Set(freeDays()); while (n > 0) { d = addD(d, 1); if (!fr.has(d)) n--; } return d; };
/** Día en que la oposición estará lista: la última jornada, a una por día desde hoy y saltando los días pospuestos. */
const planEnd = () => { const fr = new Set(freeDays()), t = today(); let p = ''; for (const j of jorn()) { let d; if (j.estado === 'hecha') d = j.hechaEl || j.fecha; else if (j.estado === 'activa') d = t; else { d = j.fecha > t ? j.fecha : t; if (p && d <= p) d = addD(p, 1); while (fr.has(d)) d = addD(d, 1); } if (d > p) p = d; } return p; };
const KEYEV = /importante|m[eé]dic|hospital|dentista|operaci[oó]n|boda|bautizo|comuni[oó]n|entierro|funeral|examen|viaje|vuelo|juicio|notar[ií]a|mudanza|entrevista|guardia/i;
/** Importante: dura todo el día, dura 2 h o más, o lo dice su título. */
const important = e => !e.rechazado && !['birthday', 'workingLocation'].includes(e.tipo) && (!e.time || (+e.dur || 0) >= 120 || KEYEV.test(e.title));
const keepKey = (d, e) => `${d}|${e.title}`;
function conflicts() {
  const keep = S.profile.calKeep || [], others = [...S.gprimary, ...S.events.filter(e => !e.jornadaId && ['otro', 'descanso'].includes(e.kind) && !e.done)];
  return S.events.filter(e => e.jornadaId && !e.done && e.date >= today()).sort(byTime).map(j => ({ j, evs: others.filter(e => e.date <= j.date && (e.hasta || e.date) >= j.date && important(e) && !keep.includes(keepKey(j.date, e))) })).filter(x => x.evs.length);
}
const conflictCard = () => { const c = conflicts(); return c.length ? `<section class="card glass"><h2>Coincide con tu estudio</h2><ul class="list">${c.map(({ j, evs }) => `<li><div><b>${esc(fmt(j.date, { weekday: 'long', day: 'numeric', month: 'long' }))}</b>: ${evs.map(e => `«${esc(e.title)}»${e.time ? ' a las ' + esc(e.time) : ''}`).join(', ')}<br><small class="mut">Ese día toca: ${esc(j.title)}</small></div><button class="btn sm pri" data-act="jpost" data-id="${esc(j.jornadaId)}">Posponer un día</button><button class="btn sm" data-act="jkeep" data-id="${esc(j.date)}">Mantener</button></li>`).join('')}</ul></section>` : ''; };
function postponeForm(jid) {
  const j = S.jornadas.find(x => x.id === jid); if (!j) return;
  const end = addFree(planEnd(), 1), long = { day: 'numeric', month: 'long', year: 'numeric' };
  openForm({ title: `Posponer la jornada ${j.n}`, noFocus: true, saveLabel: 'Posponer un día',
    html: `<p>«${esc(j.titulo)}» pasa al día siguiente y las jornadas posteriores se mueven también un día. ${G.connected ? 'Se cambia solo en Google Calendar.' : ''}</p><p class="mut">Estarás listo un día más tarde: el ${esc(fmt(end, long))} en vez del ${esc(fmt(planEnd(), long))}. El tiempo de estudio no cambia.</p>`,
    save: async () => { try { const r = await invoke('jornada_postpone', { jid }); toast(`Jornada ${j.n} pospuesta al ${fmt(r.dia, { weekday: 'long', day: 'numeric', month: 'long' })}`); await reload(); } catch (e) { toast(String(e)); return false; } } });
}
const gRow = (e, t) => `<li><div><span class="chip k-google" style="display:inline-block">Google</span> ${esc(e.title)}<br><small class="mut">${t ? t + ' · ' : ''}${esc(e.time || 'Todo el día')}</small></div></li>`;
const V = {};
function mdRich(el, src) {
  el.replaceChildren(); const stack = []; let table = null;
  const lists = () => stack.length = 0;
  for (const raw of src.split('\n')) {
    const l = raw.trim(); let m;
    if (!l) { lists(); table = null; continue; }
    if (/^\|/.test(l)) {
      lists(); const cells = l.replace(/^\||\|$/g, '').split('|').map(c => c.trim());
      if (cells.every(c => /^:?-{2,}:?$/.test(c))) continue;
      if (!table) { table = document.createElement('table'); table.className = 'tbl md'; el.append(table); }
      const tr = document.createElement('tr'); cells.forEach(c => tr.append(inl(document.createElement(table.rows.length ? 'td' : 'th'), c))); table.append(tr); continue;
    }
    table = null;
    if (m = l.match(/^#{1,4}\s+(.*)/)) { lists(); el.append(inl(document.createElement('h3'), m[1])); continue; }
    if (m = raw.match(/^(\s*)(?:[-*•]|\d+[.)])\s+(.*)/)) {
      const lvl = Math.floor(m[1].replace(/\t/g, '  ').length / 2);
      while (stack.length > lvl + 1) stack.pop();
      while (stack.length < lvl + 1) { const ul = document.createElement('ul'); const host = stack.length ? (stack.at(-1).lastElementChild || stack.at(-1)) : el; host.append(ul); stack.push(ul); }
      stack.at(-1).append(inl(document.createElement('li'), m[2])); continue;
    }
    lists(); el.append(inl(document.createElement('p'), l));
  }
}

/* ---------- jornadas: plan de 6 meses y objetivos del día ---------- */
const ENG = { msg: '', st: null };
const jorn = () => [...S.jornadas].sort((a, b) => a.n - b.n);
const jActive = () => jorn().find(j => j.estado === 'activa');
const jCurrent = () => jorn().find(j => j.estado !== 'hecha');
function readiness() {
  let tot = 0, done = 0;
  for (const j of S.jornadas) for (const t of j.tareas || []) { tot += +t.min || 0; if (t.done) done += +t.min || 0; }
  return tot ? done / tot : 0;
}
const TICON = { estudio: '📖', test: '✅', repaso: '🔁', recall: '🧠', vuelta: '🔄', testtema: '✅', mixto: '🔀', fallos: '❌', simulacro: '⏱', flojos: '🎯' };
function taskRow(j, t) {
  const tm = t.temaId ? temaById(t.temaId) : null, act = j.estado === 'activa';
  const btns = [];
  if (tm?.pdfFile && ['estudio', 'vuelta', 'repaso'].includes(t.tipo)) btns.push(`<button class="btn sm" data-act="openfile" data-id="${esc(tm.pdfFile)}">PDF</button>`);
  for (const nid of t.notes || []) { const n = S.notes.find(x => x.id === nid); if (n) btns.push(`<button class="btn sm" data-act="viewnote" data-id="${esc(n.id)}">${esc(n.kind === 'esquema' ? 'Esquema' : n.kind === 'repaso' ? 'Hoja de repaso' : 'Resumen')}</button>`); }
  if (t.mapaFile && S.files.some(f => f.id === t.mapaFile)) btns.push(`<button class="btn sm" data-act="openfile" data-id="${esc(t.mapaFile)}">Mapa mental</button>`);
  else if (t.mapaNote && S.notes.some(n => n.id === t.mapaNote)) btns.push(`<button class="btn sm" data-act="viewnote" data-id="${esc(t.mapaNote)}">Mapa mental</button>`);
  if (t.audioFile && S.files.some(f => f.id === t.audioFile)) btns.push(`<button class="btn sm" data-act="openfile" data-id="${esc(t.audioFile)}">🎧 Clase</button>`);
  else if (t.audioArt) btns.push(`<span class="small mut" style="align-self:center" title="NotebookLM tarda unos minutos; se descarga solo">🎧 clase generándose…</span>`);
  if (t.videoFile && S.files.some(f => f.id === t.videoFile)) btns.push(`<button class="btn sm" data-act="openfile" data-id="${esc(t.videoFile)}">▶ Vídeo</button>`);
  else if (t.videoArt) btns.push(`<span class="small mut" style="align-self:center" title="NotebookLM tarda unos minutos; se descarga solo">🎬 vídeo generándose…</span>`);
  if (t.tipo === 'repaso' && tm) S.notes.filter(n => n.auto && n.temaId === tm.id && n.kind === 'esquema').length && btns.push(`<button class="btn sm" data-act="tnotes" data-id="${esc(tm.id)}">Esquemas</button>`);
  if (tm?.nlmUrl && ['estudio', 'vuelta', 'repaso'].includes(t.tipo)) btns.push(`<button class="btn sm" data-act="nbopen" data-id="${esc(tm.nlmUrl)}">NotebookLM</button>`);
  const runnable = { test: 1, testtema: 1, mixto: 1, fallos: 1, simulacro: 1, recall: 1 }[t.tipo];
  if (act && !t.done && runnable) btns.push(`<button class="btn sm pri" data-act="jrun" data-id="${esc(j.id + '|' + t.id)}">${t.tipo === 'recall' ? 'Escribir' : 'Empezar'}</button>`);
  const manual = !runnable || t.tipo === 'fallos';
  const box = act ? `<input type="checkbox" class="jchk" ${t.done ? 'checked' : ''} ${manual || t.done ? '' : 'disabled title="Se marca sola al terminar"'} data-chg="jtask" data-id="${esc(j.id + '|' + t.id)}" aria-label="Hecho">` : `<span class="jchk-ro">${t.done ? '✓' : ''}</span>`;
  return `<li class="jtask${t.done ? ' done' : ''}">${box}<div><b>${TICON[t.tipo] || '•'} ${esc(t.label)}</b><br><small class="mut">${t.min} min${t.doneBy === 'google' ? ' · marcada en el móvil' : ''}${t.auto ? ' · ' + esc(t.auto) : ''}</small>${btns.length ? `<div class="row" style="margin-top:6px">${btns.join('')}</div>` : ''}</div></li>`;
}
function jornadaBlock() {
  if (!S.jornadas.length) return '';
  const js = jorn(), r = readiness(), a = jActive(), c = jCurrent(), hechas = js.filter(j => j.estado === 'hecha').length;
  const ref = a || c, late = ref ? lateDays(ref.fecha) : 0;
  const endEst = planEnd();
  const bar = `<div class="card glass readiness"><div class="row between"><h2 style="margin:0">Oposición lista</h2><b class="rpct">${(r * 100).toFixed(1)} %</b></div>
    <div class="track big"><i style="width:${(r * 100).toFixed(2)}%"></i></div>
    <small class="mut">${hechas} de ${js.length} jornadas completadas · ${ref ? `fase: <b>${esc(ref.fase)}</b> · ` : ''}listo el ${esc(fmt(endEst, { day: 'numeric', month: 'long', year: 'numeric' }))}${late > 0 ? ` · <span class="late">${late} día${late === 1 ? '' : 's'} de retraso</span>` : ''}</small></div>`;
  let body;
  if (a) {
    const n = a.tareas.length, d = a.tareas.filter(t => t.done).length;
    body = `<div class="card glass"><div class="row between"><h2 style="margin:0">Objetivos de hoy · Jornada ${a.n}</h2><div class="row"><button class="btn sm" data-act="jpost" data-id="${esc(a.id)}">Posponer un día</button><span class="badge">${d}/${n}</span></div></div>
      <p class="mut small" style="margin:4px 0 10px">${esc(a.titulo)}${a.activadaEl && a.activadaEl < today() ? ` · abierta el ${esc(fmt(a.activadaEl))}: hasta que no la termines no se abre la siguiente` : ''}${G.connected && ENG.st?.tasks ? ' · también en Google Tasks' : ''}</p>
      ${(a.prepErrores || []).length ? `<p class="small late">Algo no se pudo preparar: ${esc(a.prepErrores.join(' · '))}</p>` : ''}
      <ul class="list jlist">${a.tareas.map(t => taskRow(a, t)).join('')}</ul></div>`;
  } else if (c) {
    const prev = js.filter(j => j.estado === 'hecha').at(-1);
    const prep = c.estado === 'preparando' || (c.estado === 'pendiente');
    const waitStart = c.fecha > addD(today(), 1);
    body = `<div class="card glass"><h2>${prev ? `¡Jornada ${prev.n} completada!` : 'Tu plan empieza ' + (c.fecha <= addD(today(), 1) ? 'mañana' : esc(fmt(c.fecha)))}</h2>
      <p>${prep ? `<span class="dot spin"></span> Preparando la jornada ${c.n} (${esc(c.titulo)}): <span id="engMsg">${esc(ENG.msg || c.prepMsg || 'en cola…')}</span>` : `La jornada ${c.n} (${esc(c.titulo)}) está lista y se abrirá ${waitStart ? 'el ' + esc(fmt(c.fecha)) : 'mañana'}.`}</p>
      ${(c.prepErrores || []).length ? `<p class="small late">Reintentando: ${esc(c.prepErrores.join(' · '))}</p>` : ''}
      <details><summary class="small">Ver lo que toca</summary><ul class="list jlist">${c.tareas.map(t => taskRow(c, t)).join('')}</ul></details></div>`;
  } else body = `<div class="card glass"><h2>Plan completado</h2><p>Has terminado las ${js.length} jornadas. ¡A por el examen!</p></div>`;
  return `<div class="jwrap">${bar}${body}</div>`;
}
async function jRun(key) {
  const [jid, tid] = key.split('|'), j = S.jornadas.find(x => x.id === jid), t = j?.tareas.find(x => x.id === tid); if (!t) return;
  const task = { jid, tid };
  if (t.tipo === 'recall') { ui.rTema = t.temaId; ui.rTask = task; ui.rDraft = ''; ui.rText = ''; location.hash = '#practicar'; setTimeout(() => $('#rIn')?.focus(), 300); return; }
  if (t.tipo === 'test') return startTest('jornada', { jid, n: t.n || 30, task });
  if (t.tipo === 'testtema') return startTest('tema', { temaId: t.temaId, n: t.n || 20, task });
  if (t.tipo === 'mixto') return startTest('mixto', { n: t.n || 20, task });
  if (t.tipo === 'fallos') return startTest('fallos', { n: 30, task });
  if (t.tipo === 'simulacro') return startTest('simulacro', { n: t.n || 100, mins: t.mins || 90, task });
}
async function jMark(task, done = true) {
  if (!task) return;
  try { await invoke('jornada_task', { jid: task.jid, tid: task.tid, done }); } catch (e) { toast(String(e)); }
}
function viewNote(id) {
  const n = S.notes.find(x => x.id === id); if (!n) return;
  const extra = [];
  if (n.driveLink) extra.push({ l: 'Abrir en Drive', fn: () => invoke('open_url', { url: n.driveLink }).catch(e => toast(String(e))) });
  extra.push({ l: 'Editar', fn: () => ACT.note(n.id) });
  openForm({ title: n.title || 'Apuntes', html: '<div class="ai notebody" id="nview"></div>', extra });
  mdInto($('#nview'), n.body);
}
V.plan = () => {
  const js = jorn(), st = ENG.st;
  const auto = `<div class="card glass"><h2>Automatización</h2><ul class="list">
    <li><div><b>IA local (Ollama · ${esc(st?.local?.model || '…')})</b><br><small class="mut">Crea las preguntas tipo test y decide el enfoque de cada resumen.</small></div><span class="${st?.local?.hasModel ? '' : 'late'}">${!st ? '…' : st.local.hasModel ? 'Lista' : st.local.installed ? (st.local.running ? 'Falta el modelo' : 'Parada') : 'No instalada'}</span></li>
    <li><div><b>NotebookLM</b><br><small class="mut">Hace los resúmenes, esquemas y hojas de repaso (un cuaderno por tema) y corrige el «recordar de memoria».</small></div><button class="btn sm" data-act="nlmcheck">${ENG.nlm == null ? 'Comprobar sesión' : ENG.nlm ? 'Sesión OK' : 'Sin sesión: abrir'}</button></li>
    <li><div><b>Google Tasks</b><br><small class="mut">Los objetivos del día en la lista «Oposición · Objetivos del día» (app Google Tasks o Calendar en el móvil). Lo que marques allí se marca aquí.</small></div>${!G.connected ? '<a class="btn sm" href="#ajustes">Conectar Google</a>' : st?.tasks ? '<span>Conectado</span>' : '<button class="btn sm pri" data-act="gconnect">Dar permiso</button>'}</li>
    <li><div><b>Arrancar con Windows</b><br><small class="mut">La app se abre minimizada al encender el PC y prepara sola la jornada.</small></div><button class="btn sm" data-act="autostart" data-id="${st?.autostart ? '0' : '1'}">${st?.autostart ? 'Activado' : 'Activar'}</button></li>
  </ul></div>${mobileCard()}`;
  if (!js.length) return `<div class="head"><div><h1>Plan</h1><p class="mut">Tu temario repartido en jornadas.</p></div></div>
    <div class="emptybig glass"><h2>Plan de 6 meses</h2><p>${S.temas.filter(t => t.textChars).length} temas con PDF. Se reparten en 182 jornadas: 1.ª vuelta con arrastre (temas jurídicos y técnicos alternos), 2.ª y 3.ª vuelta, y recta final de simulacros. Cada jornada solo se abre cuando terminas la anterior.</p>
    <div class="row" style="justify-content:center"><label class="fl" style="max-width:220px">Empieza el<input type="date" id="plStart" value="${addD(today(), 1)}"></label><label class="fl" style="max-width:160px">Meses<input type="number" id="plMonths" min="2" max="18" value="6"></label></div>
    <button class="btn hot" data-act="plancreate">Crear plan</button></div>${auto}`;
  const fases = [...new Set(js.map(j => j.fase))];
  return `<div class="head"><div><h1>Plan</h1><p class="mut">${js.length} jornadas · del ${esc(fmt(js[0].fecha))} al ${esc(fmt(js.at(-1).fecha))}</p></div><button class="btn" data-act="planredo">Rehacer plan</button></div>
  ${jornadaBlock().replace(/<div class="card glass">(?!<div class="row between"><h2 style="margin:0">Oposición)[\s\S]*$/, '</div>')}
  ${auto}
  ${fases.map(f => { const L = js.filter(j => j.fase === f), d = L.filter(j => j.estado === 'hecha').length; return `<details class="card glass" ${L.some(j => j.estado !== 'hecha') && !fases.slice(0, fases.indexOf(f)).some(g => js.some(j => j.fase === g && j.estado !== 'hecha')) ? 'open' : ''}><summary><b>${esc(f)}</b> <span class="mut">· ${L.length} jornadas · ${d} hechas</span></summary>
    <table class="tbl"><thead><tr><th>Nº</th><th>Fecha prevista</th><th>Jornada</th><th>Tareas</th><th>Estado</th></tr></thead><tbody>${L.map(j => `<tr class="${j.estado === 'activa' ? 'hl' : ''}"><td>${j.n}</td><td>${esc(fmt(j.fecha, { weekday: 'short', day: 'numeric', month: 'short' }))}</td><td>${esc(j.titulo)}</td><td>${j.tareas.filter(t => t.done).length}/${j.tareas.length}</td><td>${{ hecha: '✓ Hecha', activa: 'Hoy', lista: 'Lista', preparando: 'Preparando…', pendiente: '—' }[j.estado] || ''}</td></tr>`).join('')}</tbody></table></details>`; }).join('')}`;
};
/* ---------- webapp del iPhone (Tailscale) ---------- */
const MOB = { info: null, at: 0 };
async function mobInfo(refresh = false) {
  try { MOB.info = await invoke('mobile_info', { refresh }); MOB.at = Date.now(); if (cur === 'plan') render(); } catch (e) { }
}
function mobileCard() {
  const m = MOB.info; if (!m) { if (Date.now() - MOB.at > 5000) { MOB.at = Date.now(); mobInfo(); } return `<div class="card glass"><h2>Móvil (iPhone)</h2><p class="mut">Comprobando…</p></div>`; }
  const ts = m.ts || {};
  let body;
  if (!ts.installed) body = `<p>Tailscale no está instalado en este PC.</p>`;
  else if (ts.backend !== 'Running') body = `<p>Inicia sesión en Tailscale en este PC: icono de Tailscale en la bandeja del sistema (junto al reloj) → <b>Log in</b>. ${ts.backend ? `<small class="mut">(estado: ${esc(ts.backend)})</small>` : ''}</p>`;
  else if (!m.url) body = `<p>Tailscale está conectado${ts.dns ? ` (<b>${esc(ts.dns)}</b>)` : ''}, pero falta publicar la app en tu red privada.</p>${ts.enable_url ? `<p>Tailscale pide activar los certificados HTTPS de tu red (una sola vez): <button class="btn sm pri" data-act="openurl" data-id="${esc(ts.enable_url)}">Activar HTTPS en Tailscale</button></p>` : ''}${ts.error ? `<p class="small late">${esc(ts.error)}</p>` : ''}`;
  else body = `<div class="row" style="align-items:flex-start;gap:18px"><div class="qr" style="background:#fff;border-radius:12px;padding:6px;line-height:0">${m.qr}</div>
    <div style="flex:1;min-width:220px"><p style="margin-top:0">1. Instala <b>Tailscale</b> en el iPhone (App Store) e inicia sesión con la misma cuenta.<br>2. Escanea este código con la cámara del iPhone (se abre en Safari ya conectado).<br>3. En Safari: <b>Compartir → Añadir a pantalla de inicio</b>.</p>
    <p class="small mut">Dirección: <b>${esc(m.url)}</b><br>O ábrela y escribe el PIN: <b style="font-size:20px;letter-spacing:3px">${esc(m.pin)}</b> (caduca a las ${new Date(m.pinUntil).toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit' })})</p></div></div>`;
  return `<div class="card glass"><h2>Móvil (iPhone) <span class="mut small">· clase en podcast, objetivos, apuntes, mapas, vídeos y tests</span></h2>${body}
    <div class="row" style="margin-top:8px"><button class="btn sm" data-act="mobrefresh">Comprobar ahora</button>${m.url ? '<button class="btn sm" data-act="mobreset">Desconectar todos los móviles</button>' : ''}</div></div>`;
}
async function engStatus() { try { ENG.st = await invoke('engine_status'); if (cur === 'plan' || cur === 'hoy') render(); } catch (e) { } }
listen('engine', e => { ENG.msg = e.payload?.msg || ''; const m = $('#engMsg'); if (m) m.textContent = ENG.msg; });

V.hoy = () => {
  const p = S.profile, t = today(), tm = addD(t, 1), mm = mmap(), mins = mm[t] || 0, goal = goalH() * 60, fin = planEnd(), days = fin ? diffD(t, fin) : null, aplz = freeDays().length;
  let wk = 0; for (let d = monday(); d <= t; d = addD(d, 1)) wk += mm[d] || 0;
  const dom = S.temas.length ? Math.round(S.temas.filter(x => x.status === 'dominado').length / S.temas.length * 100) : 0;
  const d7 = [...Array(7)].map((_, i) => addD(t, i - 6));
  const dl = due(), ev = S.events.filter(e => e.date === t || e.date === tm).sort(byTime), gp = S.gprimary.filter(e => e.date === t || e.date === tm);
  const h = S.health.find(x => x.id === t), pomos = S.sessions.filter(s => s.date === t && s.kind === 'pomodoro').length;
  const last = [...S.coach].sort((a, b) => b.ts - a.ts)[0];
  let weeks = ''; if (days > 0 && days <= 730) { const tot = Math.ceil(days / 7); weeks = `<div class="weeks" aria-label="${tot} semanas por delante">${[...Array(Math.min(tot, 104))].map((_, i) => `<i class="${i === 0 ? 'n' : ''}"></i>`).join('')}</div><small class="mut">Cada cuadro es una semana hasta estar listo</small>`; }
  return `<section class="hero">
  <div class="count-card glass">${days != null ? `<div class="big">${Math.max(0, days)}</div><div class="cap">${!jCurrent() ? '¡Oposición lista!' : days === 1 ? 'día para estar listo' : days > 1 ? 'días para estar listo' : 'Hoy terminas el plan'}</div><p class="sub">${esc(p.opo || 'Mi oposición')} · listo el ${esc(fmt(fin, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' }))}${aplz ? `<br>${aplz} día${aplz === 1 ? '' : 's'} pospuesto${aplz === 1 ? '' : 's'} incluido${aplz === 1 ? '' : 's'}` : ''}</p>${weeks}`
    : `<div class="big">?</div><div class="cap">Crea tu plan de estudio</div><p class="sub">Reparte el temario en 6 meses y la app te dirá qué día estarás listo.</p><a class="btn hot" href="#plan">Crear plan</a>`}</div>
  <div class="pomo glass">
    <div class="row between"><h2>Temporizador</h2><div class="seg2" role="group" aria-label="Duración">${[25, 50].map(n => `<button data-act="plen" data-id="${n}" aria-pressed="${P.len === n}">${n}/${n / 5}</button>`).join('')}</div></div>
    <div id="pTime" class="ptime ${P.mode}">${mmss(leftS())}</div>
    <div class="mut">${P.mode === 'work' ? 'Bloque de estudio' : 'Descanso'} · ${pomos} bloque${pomos === 1 ? '' : 's'} hoy</div>
    <label class="fl">Estudiando<select id="pTema" data-chg="ptema">${optsHTML(temaOpts(), P.tema)}</select></label>
    <div class="row"><button class="btn ${P.running ? '' : 'pri'}" data-act="pgo">${P.running ? 'Pausar' : 'Empezar'}</button><button class="btn" data-act="preset">Reiniciar</button><button class="btn" data-act="pskip">${P.mode === 'work' ? 'Terminar bloque' : 'Saltar descanso'}</button></div>
    <button class="link" data-act="logmanual" style="justify-self:start">Apuntar estudio hecho sin temporizador</button>
  </div></section>
  ${conflictCard()}
  <section class="grid">
   ${planCard()}
   <div class="card glass"><h2>Hoy</h2><div class="kpi"><b>${hm(mins)}</b><span class="mut">de ${f1(goalH())} h de objetivo</span></div><div class="track"><i style="width:${Math.min(100, mins / goal * 100)}%"></i></div>
     <div class="trio"><div><b>${hm(wk)}</b><span>esta semana</span></div><div><b>${streak(mm)}</b><span>días de racha</span></div><div><b>${dom}%</b><span>temario dominado</span></div></div></div>
   ${bars('Últimos 7 días (horas)', d7.map(d => (mm[d] || 0) / 60), d7, goalH(), 'h', 'en azul: objetivo cumplido')}
   <div class="card glass"><h2>Repasos pendientes <a class="btn sm" href="#temario">Temario</a></h2>${dl.length ? `<ul class="list">${dl.slice(0, 6).map(x => `<li><div><b>T${esc(x.num)}</b> ${esc(x.title)}<br><small class="${x.nextReview < t ? 'late' : 'mut'}">${x.nextReview < t ? `atrasado ${diffD(x.nextReview, t)} d` : 'toca hoy'} · vuelta ${(x.vueltas || 0) + 1}</small></div><button class="btn sm pri" data-act="review" data-id="${esc(x.id)}">Repasar</button></li>`).join('')}</ul>${dl.length > 6 ? `<p class="mut small">y ${dl.length - 6} más</p>` : ''}`
     : `<p class="empty">${S.temas.length ? 'Nada pendiente hoy. Cada vez que repasas un tema, el siguiente repaso se programa solo.' : 'Añade tu temario y aquí verás qué toca repasar cada día.'}</p>${S.temas.length ? '' : '<button class="btn pri" data-act="bulktema">Pegar índice del temario</button>'}`}</div>
   <div class="card glass"><h2>Agenda <button class="btn sm" data-act="addev" data-id="${t}">Añadir</button></h2>${ev.length || gp.length ? `<ul class="list">${ev.map(e => evRow(e, e.date === t ? 'Hoy' : 'Mañana')).join('')}${gp.map(e => gRow(e, e.date === t ? 'Hoy' : 'Mañana')).join('')}</ul>` : '<p class="empty">Nada para hoy ni mañana.</p>'}</div>
   <div class="card glass"><h2>Cómo estás <button class="btn sm ${h ? '' : 'pri'}" data-act="health" data-id="${t}">${h ? 'Editar' : 'Registrar'}</button></h2>${h ? `<div class="trio"><div><b>${h.sleepH != null ? f1(h.sleepH) + ' h' : '—'}</b><span>dormido</span></div><div><b>${h.dietQ ? h.dietQ + '/5' : '—'}</b><span>comida</span></div><div><b>${h.energy ? h.energy + '/5' : '—'}</b><span>energía</span></div></div><p class="mut small" style="margin-top:10px">${h.water != null ? esc(f1(h.water)) + ' vasos de agua · ' : ''}${h.exercise ? esc(h.exercise) + ' min de ejercicio · ' : ''}ánimo ${esc(h.mood || '—')}/5</p>` : '<p class="empty">Apunta cómo has dormido y comido: el coach lo cruza con tus horas de estudio.</p>'}</div>
   <div class="card glass"><h2>Coach IA <a class="btn sm" href="#coach">Abrir</a></h2>${last ? `<p>${esc(String(last.text).replace(/[#*]/g, '').replace(/\s+/g, ' ').slice(0, 300))}…</p><small class="mut">Análisis del ${esc(fmt(last.date))}</small>` : '<p class="empty">Cuando lleves unos días registrando, pídele que analice tu ritmo.</p>'}<div style="margin-top:12px"><button class="btn hot" data-act="goanalyze">Analizar mi ritmo</button></div></div>
  </section>`;
};
V.calendario = () => {
  const { y, m, sel } = ui.cal, first = new Date(y, m, 1), off = (first.getDay() + 6) % 7, dim = new Date(y, m + 1, 0).getDate(), tot = Math.ceil((off + dim) / 7) * 7, t = today(), mm = mmap(), ex = planEnd();
  const byD = {}; S.events.forEach(e => (byD[e.date] = byD[e.date] || []).push(e)); Object.values(byD).forEach(a => a.sort(byTime));
  const gD = {}; S.gprimary.forEach(e => (gD[e.date] = gD[e.date] || []).push(e));
  const cells = [...Array(tot)].map((_, i) => {
    const d = ds(new Date(y, m, 1 - off + i)), es = byD[d] || [], gs = gD[d] || [], st = mm[d] || 0;
    const chips = [...es.map(e => `<span class="chip k-${esc(e.kind)}${e.done ? ' done' : ''}">${esc(e.time ? e.time + ' ' : '')}${esc(e.title)}</span>`), ...gs.map(e => `<span class="chip k-google">${esc(e.time ? e.time + ' ' : '')}${esc(e.title)}</span>`)];
    return `<button class="d${d.slice(5, 7) != pad(m + 1) ? ' out' : ''}${d === t ? ' tod' : ''}${d === sel ? ' sel' : ''}${d === ex ? ' exam' : ''}" data-act="cday" data-id="${d}"><span class="n">${parse(d).getDate()}</span>${d === ex ? '<span class="chip k-repaso"><b>LISTO</b></span>' : ''}${freeDays().includes(d) ? '<span class="chip k-descanso">Estudio pospuesto</span>' : ''}${chips.slice(0, 4).join('')}${chips.length > 4 ? `<small class="mut">+${chips.length - 4} más</small>` : ''}${st ? `<span class="st" style="width:${Math.min(100, st / (goalH() * 60) * 100)}%" title="${hm(st)} estudiados"></span>` : ''}</button>`;
  }).join('');
  const se = byD[sel] || [], gs = gD[sel] || [], ss = S.sessions.filter(s => s.date === sel), h = S.health.find(x => x.id === sel);
  const libre = freeDays().includes(sel);
  return `${conflictCard()}<section class="card glass"><div class="calh"><h2>${esc((s => s[0].toUpperCase() + s.slice(1))(first.toLocaleDateString('es-ES', { month: 'long', year: 'numeric' })))}</h2><div class="row"><button class="btn sm" data-act="cmon" data-id="-1" aria-label="Mes anterior">‹</button><button class="btn sm" data-act="cmon" data-id="0">Hoy</button><button class="btn sm" data-act="cmon" data-id="1" aria-label="Mes siguiente">›</button><button class="btn sm pri" data-act="addev" data-id="${sel}">Nuevo evento</button></div></div>
  <div class="cal">${['L', 'M', 'X', 'J', 'V', 'S', 'D'].map(x => `<div class="dn">${x}</div>`).join('')}${cells}</div>
  <p class="mut small" style="margin-top:10px">Azul estudio · rojo repaso · turquesa simulacro · gris academia · verde descanso · en cursiva, tu calendario personal de Google (solo lectura). La raya azul de cada día es lo que estudiaste frente a tu objetivo.</p></section>
  <section class="two">
   <div class="card glass"><h2>${esc(fmt(sel, { weekday: 'long', day: 'numeric', month: 'long' }))}<button class="btn sm pri" data-act="addev" data-id="${sel}">Añadir</button></h2>${libre ? `<p class="mut">Pospusiste el estudio de este día.${sel >= t ? ` <button class="btn sm" data-act="junfree" data-id="${sel}">Volver a estudiar este día</button>` : ''}</p>` : ''}${se.length || gs.length ? `<ul class="list">${se.map(e => evRow(e)).join('')}${gs.map(e => gRow(e)).join('')}</ul>` : '<p class="empty">Sin eventos este día.</p>'}</div>
   <div class="card glass"><h2>Estudio registrado · ${hm(mm[sel] || 0)}</h2>${ss.length ? `<ul class="list">${ss.map(s => `<li><div><b>${hm(s.minutes)}</b> ${esc(temaName(s.temaId) || 'Sin tema')}<br><small class="mut">${esc({ pomodoro: 'Temporizador', repaso: 'Repaso', manual: 'Manual' }[s.kind] || '')}</small></div><button class="btn sm" data-act="delses" data-id="${esc(s.id)}">Quitar</button></li>`).join('')}</ul>` : '<p class="empty">Nada registrado.</p>'}
   ${h ? `<p class="mut small" style="margin-top:10px">Sueño ${h.sleepH != null ? f1(h.sleepH) + ' h' : '—'} · comida ${esc(h.dietQ || '—')}/5 · energía ${esc(h.energy || '—')}/5</p>` : ''}</div></section>`;
};
V.temario = () => {
  const n = S.temas.length, c = {}; S.temas.forEach(x => c[x.status || 'pendiente'] = (c[x.status || 'pendiente'] || 0) + 1);
  const blocks = [...new Set(S.temas.map(x => x.block).filter(Boolean))].sort();
  return `<div class="head"><div><h1>Temario</h1><p class="mut">${n} temas · ${due().length} repasos pendientes · ${S.temas.reduce((a, x) => a + (+x.vueltas || 0), 0)} vueltas en total</p></div><div class="row"><button class="btn pri" data-act="addtema">Añadir tema</button><button class="btn" data-act="bulktema">Pegar índice</button><button class="btn" data-act="timport">Importar PDFs del temario</button></div></div>
  ${n ? `<div class="card glass"><div class="sbar">${Object.keys(STAT).map(k => c[k] ? `<i class="st-${k}" style="width:${c[k] / n * 100}%">${STAT[k]} ${c[k]}</i>` : '').join('')}</div>
  <div class="filters" style="margin-top:14px"><input id="tq" type="search" placeholder="Buscar tema" value="${esc(ui.tq)}"><select id="tf" data-chg="tf">${optsHTML([['', 'Todos los estados'], ...Object.entries(STAT), ['due', 'Repaso pendiente']], ui.tf)}</select><select id="tb" data-chg="tb">${optsHTML([['', 'Todos los bloques'], ...blocks.map(b => [b, b])], ui.tb)}</select></div></div>` : ''}
  <div id="tlist"></div>`;
};
function temasFiltered() { const q = ui.tq.toLowerCase(), t = today(); return temasSorted().filter(x => (!q || `${x.num} ${x.title} ${x.block || ''}`.toLowerCase().includes(q)) && (!ui.tb || x.block === ui.tb) && (!ui.tf || (ui.tf === 'due' ? x.nextReview && x.nextReview <= t : x.status === ui.tf))); }
function fillTemas() {
  const el = $('#tlist'); if (!el) return;
  if (!S.temas.length) { el.innerHTML = `<div class="emptybig glass"><h2>Empieza por tu temario</h2><p>Importa los PDF de tu temario (uno por tema) y la app creará los temas, guardará los PDF y podrá hacerte tests sobre su contenido real. También puedes pegar el índice a mano.</p><div class="row" style="justify-content:center"><button class="btn hot" data-act="timport">Importar PDFs del temario</button><button class="btn" data-act="bulktema">Pegar índice</button></div></div>`; return; }
  const rows = temasFiltered(), t = today(); if (!rows.length) { el.innerHTML = '<p class="empty">Ningún tema coincide.</p>'; return; }
  el.innerHTML = `<div class="card glass"><table class="tbl"><thead><tr><th>Nº</th><th>Tema</th><th>Estado</th><th>Vueltas</th><th>Próximo repaso</th><th></th></tr></thead><tbody>${rows.map(x => `<tr><td><b>${esc(x.num)}</b></td><td>${esc(x.title)}${x.block ? `<br><small class="mut">${esc(x.block)}</small>` : ''}</td><td><select data-chg="tstat" data-id="${esc(x.id)}" aria-label="Estado">${optsHTML(Object.entries(STAT), x.status || 'pendiente')}</select></td><td>${esc(x.vueltas || 0)}</td><td class="${x.nextReview && x.nextReview <= t ? 'late' : ''}">${x.nextReview ? esc(fmt(x.nextReview)) : '—'}</td><td><div class="row" style="justify-content:flex-end">${x.pdfFile ? `<button class="btn sm" data-act="openfile" data-id="${esc(x.pdfFile)}">PDF</button>` : ''}${x.textChars ? `<button class="btn sm" data-act="ttest" data-id="${esc(x.id)}">Test</button>` : ''}<button class="btn sm pri" data-act="review" data-id="${esc(x.id)}">Repasar</button><button class="btn sm" data-act="edtema" data-id="${esc(x.id)}">Editar</button></div></td></tr>`).join('')}</tbody></table></div>`;
}
V.notas = () => `<div class="head"><div><h1>Apuntes</h1><p class="mut">${S.notes.length} apuntes${G.connected ? ' · sincronizados con tu calendario «Oposiciones · Apuntes»' : ''}</p></div><button class="btn pri" data-act="note">Nuevos apuntes</button></div>
  ${S.notes.length ? `<div class="filters" style="grid-template-columns:minmax(0,2fr) minmax(0,1fr)"><input id="nq" type="search" placeholder="Buscar en apuntes" value="${esc(ui.nq)}"><select id="nf" data-chg="nf">${optsHTML([['', 'Todos los temas'], ...temaOpts().slice(1)], ui.nf)}</select></div>` : ''}<div id="nlist"></div>`;
function fillNotes() {
  const el = $('#nlist'); if (!el) return;
  if (!S.notes.length) { el.innerHTML = `<div class="emptybig glass"><h2>Tus apuntes, junto a cada tema</h2><p>Escribe resúmenes, esquemas o artículos clave y enlázalos a su tema. Con un clic, la IA te hace un test de 6 preguntas sobre ellos.${G.connected ? ' Cada apunte aparece también en tu Google Calendar.' : ''}</p><button class="btn hot" data-act="note">Escribir los primeros</button></div>`; return; }
  const q = ui.nq.toLowerCase(), rows = [...S.notes].filter(n => (!q || `${n.title} ${n.body}`.toLowerCase().includes(q)) && (!ui.nf || n.temaId === ui.nf)).sort((a, b) => (b.updated || 0) - (a.updated || 0));
  const st = n => !G.connected ? '' : [n.gId && !n._dirty ? 'En Google Calendar' : 'Pendiente de subir', G.drive ? (n.driveId && n._dUpdated === n.updated ? 'en Drive' : 'Drive pendiente') : ''].filter(Boolean).join(' · ');
  el.innerHTML = rows.length ? `<div class="cards">${rows.map(n => `<button class="note glass" data-act="note" data-id="${esc(n.id)}">${n.temaId ? `<span class="tag">${esc(temaName(n.temaId))}</span>` : ''}<h3>${esc(n.title || 'Sin título')}</h3><p>${esc(String(n.body || '').slice(0, 170))}${String(n.body || '').length > 170 ? '…' : ''}</p><small class="mut">${esc(fmt(n.date))}${st(n) ? ' · ' + st(n) : ''}</small></button>`).join('')}</div>` : '<p class="empty">Nada coincide.</p>';
}
const folders = () => [...new Set(['General', ...S.files.map(f => f.folder).filter(Boolean)])];
V.archivos = () => `<div class="head"><div><h1>Archivos</h1><p class="mut">Temas en PDF, leyes, esquemas, fotos de la pizarra… todo en un sitio. Se guardan copiados en este PC${G.drive ? ' y en tu Google Drive (carpeta «Cuaderno del opositor / Archivos»)' : ''}.</p></div><div class="row">${G.driveFolder ? '<button class="btn" data-act="url" data-id="' + esc(G.driveFolder) + '">Abrir en Drive</button>' : ''}<button class="btn" data-act="openfolder">Abrir carpeta</button></div></div>
  <section class="card glass"><div class="fg" style="margin-bottom:14px"><label class="fld"><span>Guardar en la carpeta</span><input id="fFolder" list="fFolderL" value="${esc(ui.folder)}"><datalist id="fFolderL">${folders().map(x => `<option value="${esc(x)}">`).join('')}</datalist></label><label class="fld"><span>Tema (opcional)</span><select id="fTema" data-chg="ftema">${optsHTML(temaOpts(), ui.ftema)}</select></label></div>
  <div class="drop" id="drop"><b>Arrastra archivos aquí</b><span class="mut small">o</span><button class="btn pri" data-act="pickfiles">Elegir archivos</button></div></section>
  ${S.files.length ? `<input id="fq" type="search" placeholder="Buscar archivos" value="${esc(ui.fq)}">` : ''}<div id="flist"></div>`;
function fillFiles() {
  const el = $('#flist'); if (!el) return; const q = ui.fq.toLowerCase();
  const rows = S.files.filter(f => !q || `${f.name} ${f.folder} ${temaName(f.temaId)}`.toLowerCase().includes(q)).sort((a, b) => String(a.name).localeCompare(b.name));
  const g = {}; rows.forEach(f => (g[f.folder || 'General'] = g[f.folder || 'General'] || []).push(f));
  const cls = e => /^(pdf)$/.test(e) ? 'pdf' : /^(png|jpe?g|gif|webp|heic|bmp|svg)$/.test(e) ? 'img' : /^(docx?|odt|rtf|pages)$/.test(e) ? 'doc' : /^(txt|md|csv)$/.test(e) ? 'txt' : '';
  const kb = b => b > 1048576 ? f1(b / 1048576) + ' MB' : Math.max(1, Math.round(b / 1024)) + ' KB';
  el.innerHTML = S.files.length ? (Object.keys(g).sort().map(k => `<div class="folder"><h2>${esc(k)}</h2><small class="mut">${g[k].length}</small></div><div class="files">${g[k].map(f => `<div class="file glass"><span class="ic ${cls(f.ext)}">${esc((f.ext || 'archivo').toUpperCase().slice(0, 5))}</span><b>${esc(f.name)}</b><small class="mut">${esc(kb(+f.size || 0))}${f.temaId ? ' · ' + esc(temaName(f.temaId)) : ''}</small><div class="row"><button class="btn sm pri" data-act="openfile" data-id="${esc(f.id)}">Abrir</button><button class="btn sm" data-act="edfile" data-id="${esc(f.id)}">Editar</button>${f.driveLink ? `<button class="btn sm" data-act="url" data-id="${esc(f.driveLink)}">Ver en Drive</button>` : ''}</div></div>`).join('')}</div>`).join('') || '<p class="empty">Nada coincide.</p>') : '<p class="empty">Aún no has guardado archivos.</p>';
}
async function importPaths(paths) {
  if (!paths?.length) return;
  try { const r = await invoke('import_paths', { paths, folder: ui.folder, tema: ui.ftema }); toast(`${r.length} archivo${r.length === 1 ? '' : 's'} guardado${r.length === 1 ? '' : 's'}`); }
  catch (e) { toast(String(e)); }
  reload();
}
V.salud = () => {
  const t = today(), d14 = [...Array(14)].map((_, i) => addD(t, i - 13)), H = Object.fromEntries(S.health.map(h => [h.id, h])), mm = mmap();
  const v = k => d14.map(d => H[d]?.[k]).filter(x => x != null && x !== '').map(Number);
  const good = [], bad = []; S.health.forEach(h => { if (h.sleepH == null) return; (h.sleepH >= sleepGoal() ? good : bad).push(mm[h.id] || 0); });
  const ins = good.length >= 2 && bad.length >= 2 ? `Los días que duermes ${f1(sleepGoal())} h o más estudias de media <b>${hm(avg(good))}</b>; cuando duermes menos, <b>${hm(avg(bad))}</b>.` : 'Cuando lleves unos días registrando sueño, aquí verás cuánto rindes según lo que duermes.';
  const rows = [...S.health].sort((a, b) => b.id.localeCompare(a.id)).slice(0, 30);
  return `<div class="head"><div><h1>Sueño y dieta</h1><p class="mut">Últimos 14 días</p></div><button class="btn hot" data-act="health" data-id="${t}">Registrar hoy</button></div>
  <div class="tiles">${[['hl', avg(v('sleepH')) != null ? f1(avg(v('sleepH'))) + ' h' : '—', `sueño medio (objetivo ${f1(sleepGoal())} h)`], ['', f1(avg(v('sleepQ'))), 'calidad del sueño /5'], ['', f1(avg(v('dietQ'))), 'comida /5'], ['', f1(avg(v('water'))), 'vasos de agua al día'], ['', f1(avg(v('energy'))), 'energía /5'], ['', f1(avg(v('stress'))), 'estrés /5']].map(([c, b, s]) => `<div class="tile glass ${c}"><b>${b}</b><span>${s}</span></div>`).join('')}</div>
  <div class="card glass"><p style="font-size:18px;margin:0">${ins}</p></div>
  <div class="two">${bars('Sueño (horas)', d14.map(d => +H[d]?.sleepH || 0), d14, sleepGoal(), 'h', 'en azul: objetivo cumplido')}${bars('Estudio (horas)', d14.map(d => (mm[d] || 0) / 60), d14, goalH(), 'h', 'en azul: objetivo cumplido')}</div>
  ${rows.length ? `<div class="card glass"><h2>Registro</h2><table class="tbl"><thead><tr><th>Día</th><th>Sueño</th><th>Calidad</th><th>Comidas</th><th>Agua</th><th>Ánimo · energía · estrés</th><th>Estudio</th><th></th></tr></thead><tbody>${rows.map(h => `<tr><td><b>${esc(fmt(h.id))}</b></td><td>${h.sleepH != null ? esc(f1(h.sleepH)) + ' h' : '—'}${h.bed ? `<br><small class="mut">${esc(h.bed)}–${esc(h.wake || '')}</small>` : ''}</td><td>${esc(h.sleepQ || '—')}</td><td><small>${esc([h.breakfast, h.lunch, h.dinner, h.snacks].filter(Boolean).join(' · ') || '—')}</small>${h.dietQ ? ` <b>${esc(h.dietQ)}/5</b>` : ''}</td><td>${esc(h.water ?? '—')}</td><td>${esc(h.mood || '—')} · ${esc(h.energy || '—')} · ${esc(h.stress || '—')}</td><td>${hm(mm[h.id] || 0)}</td><td><button class="btn sm" data-act="health" data-id="${esc(h.id)}">Editar</button></td></tr>`).join('')}</tbody></table></div>`
    : `<div class="emptybig glass"><h2>Tu cuerpo también se presenta al examen</h2><p>Apunta cada día cuánto has dormido, qué has comido, el agua y cómo te sientes. Tarda menos de un minuto y el coach IA lo cruza con tus horas de estudio.</p><button class="btn hot" data-act="health" data-id="${t}">Primer registro</button></div>`}`;
};
V.simulacros = () => {
  const L = [...S.sims].sort((a, b) => String(a.date).localeCompare(b.date)), sc = L.map(score), tg = +S.profile.target || 0, last = sc.at(-1), prev = sc.at(-2), mx = Math.max(10, ...sc);
  return `<div class="head"><div><h1>Simulacros</h1><p class="mut">Nota sobre 10 aplicando la penalización por fallos</p></div><button class="btn hot" data-act="addsim">Nuevo simulacro</button></div>
  ${L.length ? `<div class="tiles"><div class="tile glass hl"><b>${f1(last)}</b><span>última nota${prev != null ? ` (${last >= prev ? '+' : ''}${f1(last - prev)} vs anterior)` : ''}</span></div><div class="tile glass"><b>${f1(avg(sc))}</b><span>media de ${L.length}</span></div><div class="tile glass"><b>${f1(Math.max(...sc))}</b><span>mejor nota</span></div><div class="tile glass"><b>${f1(avg(L.map(s => (+s.blank || 0) / (+s.total || 1) * 100)))}%</b><span>preguntas en blanco</span></div></div>
  <div class="chart glass"><div class="row between"><h3>Evolución</h3><small class="mut">${tg ? `raya roja: tu nota objetivo (${f1(tg)})` : 'pon una nota objetivo en Ajustes'}</small></div><div class="bars" style="height:180px">${tg ? `<div class="goal" style="bottom:${tg / mx * 100}%"></div>` : ''}${sc.map((s, i) => `<div class="c${tg && s >= tg ? ' hi' : ''}" title="${esc(fmt(L[i].date))}: ${f1(s)}"><i style="height:${s / mx * 100}%"></i></div>`).join('')}</div><div class="blab">${sc.map(s => `<span>${f1(s)}</span>`).join('')}</div></div>
  <div class="card glass"><table class="tbl"><thead><tr><th>Fecha</th><th>Nombre</th><th>Aciertos</th><th>Fallos</th><th>Blancos</th><th>Nota</th><th></th></tr></thead><tbody>${L.slice().reverse().map(s => `<tr><td>${esc(fmt(s.date))}</td><td>${esc(s.title || '—')}${s.notes ? `<br><small class="mut">${esc(s.notes)}</small>` : ''}</td><td>${esc(s.ok)}</td><td>${esc(s.ko || 0)}</td><td>${esc(s.blank ?? '—')}</td><td><b>${f1(score(s))}</b></td><td><button class="btn sm" data-act="edsim" data-id="${esc(s.id)}">Editar</button></td></tr>`).join('')}</tbody></table></div>`
    : `<div class="emptybig glass"><h2>Mide tu nota como en el examen real</h2><p>Apunta aciertos, fallos y blancos de cada simulacro. La app aplica la penalización de tu convocatoria y te enseña si vas hacia tu nota de corte.</p><button class="btn hot" data-act="addsim">Apuntar el primero</button></div>`}`;
};
const SUG = ['Organízame la semana que viene', '¿Cómo voy con los repasos?', '¿Duermo lo suficiente para lo que estudio?', 'Estoy desmotivado, ¿qué hago?', 'Pon los repasos atrasados en el calendario'];
V.coach = () => {
  const past = [...S.coach].sort((a, b) => b.ts - a.ts);
  return `<div class="head"><div><h1>Coach IA</h1><p class="mut">Lee tu estudio, temario, sueño, comida, simulacros y agenda, y te dice qué ajustar.</p></div></div>
  ${AI.hasKey ? '' : `<div class="card glass"><p style="margin:0">Para usar el coach, añade tu clave de la API de Claude en <a href="#ajustes">Ajustes</a>.</p></div>`}
  <div class="two"><section class="card glass"><h2>Análisis de tu ritmo <button class="btn hot" data-act="analyze" ${ui.busy ? 'disabled' : ''}>${past.length ? 'Analizar de nuevo' : 'Analizar ahora'}</button></h2>
   <div id="aOut" class="ai"></div><p class="mut small">Usa tus datos de los últimos 14 días. Es orientativo y no sustituye a un profesional de la salud.</p>
   ${past.slice(ui.aText ? 0 : 1, 6).map(c => `<details><summary>Análisis del ${esc(fmt(c.date))}</summary><div class="ai" data-coach="${esc(c.id)}"></div></details>`).join('')}</section>
  <section class="card glass"><h2>Pregúntale ${ui.chat.length ? '<button class="btn sm" data-act="clearchat">Nueva conversación</button>' : ''}</h2><div id="chatLog" class="chat" aria-live="polite"></div>
   <div class="row" style="margin-bottom:10px">${SUG.map(s => `<button class="btn sm" data-act="sug" data-id="${esc(s)}">${esc(s)}</button>`).join('')}</div>
   <form id="chatF" class="chatf"><textarea id="cIn" rows="2" placeholder="Escribe tu pregunta… (Intro para enviar)"></textarea><button class="btn pri" id="cSend" type="submit">Enviar</button></form></section></div>`;
};
V.ajustes = () => {
  const p = S.profile;
  return `<div class="head"><div><h1>Ajustes</h1><p class="mut">Tu oposición, la conexión con Google Calendar y la IA.</p></div></div>
  <section class="card glass"><h2>Mi oposición</h2><div class="fg">
   <label class="fld wide"><span>Oposición</span><input id="s_opo" value="${esc(p.opo || '')}" placeholder="Ej. Auxiliar administrativo del Estado"></label>
   <label class="fld"><span>Horas de estudio al día</span><input id="s_goal" type="number" step="any" min="0" value="${esc(p.goalH ?? 5)}"></label>
   <label class="fld"><span>Horas de sueño objetivo</span><input id="s_sleep" type="number" step="any" min="0" value="${esc(p.sleepGoal ?? 8)}"></label>
   <label class="fld"><span>Nota objetivo en simulacros (sobre 10)</span><input id="s_target" type="number" step="any" min="0" value="${esc(p.target ?? '')}"></label>
   <label class="fld wide"><span>Penalización por fallos</span><select id="s_pen">${optsHTML(PENS, String(p.pen ?? 3))}</select></label>
  </div><div class="row" style="margin-top:14px"><button class="btn pri" data-act="saveprof">Guardar</button></div></section>
  <section class="card glass"><h2>Google Calendar <span class="badge">${G.connected ? 'Conectado' : 'Sin conectar'}</span></h2>
  ${G.connected ? `<p>Tus eventos se sincronizan con el calendario <b>Oposiciones</b> y tus apuntes con <b>Oposiciones · Apuntes</b>, en los dos sentidos: lo que cambies en Google aparece aquí y al revés. También ves, sin modificarlos, los eventos de tu calendario principal.</p>
    <p class="mut small">Última sincronización: ${G.lastSync ? esc(new Date(G.lastSync).toLocaleString('es-ES')) : 'nunca'}${G.pending ? ` · ${G.pending} cambios por subir` : ''}. Se sincroniza sola al abrir la app, cada 5 minutos y pocos segundos después de cada cambio.</p>
    ${G.lastError ? `<p class="late small">${esc(G.lastError)}</p>` : ''}
    ${G.drive ? `<p>Drive: todo se guarda en la carpeta <b>Cuaderno del opositor</b> de tu Drive (tus archivos, cada apunte como documento de Google Docs y una copia de seguridad de los datos). La app solo ve lo que ella crea.</p>` : `<p class="late small">Falta el permiso de Google Drive. Desconecta y vuelve a conectar para darlo (y activa la Google Drive API en tu proyecto).</p>`}
    <div class="row"><button class="btn pri" data-act="syncnow">Sincronizar ahora</button>${G.driveFolder ? `<button class="btn" data-act="url" data-id="${esc(G.driveFolder)}">Abrir carpeta en Drive</button>` : ''}<button class="btn danger" data-act="gdisc">Desconectar</button></div>`
  : `<p>Para conectar necesitas un ID de cliente de Google. Es gratis y solo se hace una vez:</p>
    <ol class="steps"><li>Entra en <button class="link" data-act="url" data-id="https://console.cloud.google.com/projectcreate">Google Cloud Console</button> y crea un proyecto (por ejemplo «Cuaderno»).</li>
    <li>Activa la <button class="link" data-act="url" data-id="https://console.cloud.google.com/apis/library/calendar-json.googleapis.com">Google Calendar API</button> y la <button class="link" data-act="url" data-id="https://console.cloud.google.com/apis/library/drive.googleapis.com">Google Drive API</button> en ese proyecto.</li>
    <li>En <button class="link" data-act="url" data-id="https://console.cloud.google.com/auth/overview">Google Auth Platform</button>, configura la pantalla de consentimiento (público «Externo»). Después, en <button class="link" data-act="url" data-id="https://console.cloud.google.com/auth/audience">Público</button>, añade tu Gmail en «Usuarios de prueba» (si no, Google dice que la app está en desarrollo y te bloquea) o pulsa «Publicar app» para que el permiso no caduque cada 7 días.</li>
    <li>En «Clientes», crea un cliente OAuth de tipo <b>Aplicación de escritorio</b>.</li>
    <li>Copia aquí el ID de cliente y el secreto, y pulsa Conectar.</li></ol>
    <div class="fg"><label class="fld wide"><span>ID de cliente</span><input id="g_id" value="${esc(G.clientId || '')}" placeholder="123…apps.googleusercontent.com"></label><label class="fld wide"><span>Secreto del cliente</span><input id="g_secret" type="password" autocomplete="off" placeholder="${G.hasSecret ? 'Guardado (escribe solo para cambiarlo)' : 'GOCSPX-…'}"></label></div>
    <div class="row" style="margin-top:14px"><button class="btn pri" data-act="gconnect" ${ui.gbusy ? 'disabled' : ''}>${ui.gbusy ? 'Esperando a que autorices en el navegador…' : 'Conectar con Google'}</button>${ui.gbusy ? '<button class="btn" data-act="copyauth">¿No se abrió? Copiar el enlace</button>' : ''}</div>
    <p class="mut small" style="margin-top:8px">Se abrirá tu navegador para dar permiso. La app solo puede crear y cambiar sus propios calendarios y sus propias carpetas de Drive; tu calendario personal solo lo lee. Si Google avisa de que «no ha verificado esta app», pulsa «Configuración avanzada» y «Ir a…»: es tu propia app.</p>`}
  </section>
  <section class="card glass"><h2>Coach IA (Claude) <span class="badge">${AI.hasKey ? 'Activado' : 'Sin clave'}</span></h2>
   <p>El coach usa la API de Claude con tu propia clave. Se paga aparte, en tu cuenta de la <button class="link" data-act="url" data-id="https://platform.claude.com/settings/keys">Claude Console</button>, que es distinta de tu suscripción a claude.ai.</p>
   ${AI.fromEnv ? '<p class="mut small">Ahora se usa la clave de la variable de entorno ANTHROPIC_API_KEY.</p>' : ''}
   <div class="fg"><label class="fld wide"><span>Clave de la API</span><input id="a_key" type="password" autocomplete="off" placeholder="${AI.hasKey ? 'Guardada (escribe solo para cambiarla)' : 'sk-ant-…'}"></label></div>
   <div class="row" style="margin-top:14px"><button class="btn pri" data-act="savekey">Guardar clave</button>${AI.hasKey && !AI.fromEnv ? '<button class="btn danger" data-act="delkey">Quitar clave</button>' : ''}</div>
   <p class="mut small" style="margin-top:8px">La clave y el permiso de Google se guardan en el Administrador de credenciales de Windows, no en archivos.</p></section>
  <section class="card glass"><h2>Tus datos</h2><p class="mut">Todo se guarda en este PC. Los archivos que añades se copian a la carpeta de la app.</p><div class="row"><button class="btn" data-act="openfolder">Abrir carpeta de archivos</button><button class="btn" data-act="backup">Copiar copia de seguridad</button></div></section>`;
};
V.notebooklm = () => {
  const L = [...S.notebooks].sort((a, b) => String(a.title).localeCompare(b.title));
  return `<div class="head"><div><h1>NotebookLM</h1><p class="mut">Tus cuadernos de NotebookLM, con tu cuenta y tu suscripción, dentro de la app.</p></div><div class="row"><button class="btn hot" data-act="nbopen">Abrir NotebookLM</button><button class="btn" data-act="url" data-id="https://notebook.google.com/">En el navegador</button></div></div>
  <div class="two"><section class="card glass"><h2>Mis cuadernos <button class="btn sm pri" data-act="addnb">Añadir</button></h2>
   ${L.length ? `<ul class="list">${L.map(n => `<li><div><b>${esc(n.title)}</b>${n.temaId ? `<br><small class="mut">${esc(temaName(n.temaId))}</small>` : ''}</div><div class="row"><button class="btn sm pri" data-act="nbopen" data-id="${esc(n.url)}">Abrir</button><button class="btn sm" data-act="ednb" data-id="${esc(n.id)}">Editar</button></div></li>`).join('')}</ul>`
     : '<p class="empty">Guarda aquí el enlace de cada cuaderno (por ejemplo, uno por bloque del temario) para abrirlo con un clic.</p>'}</section>
  <section class="card glass"><h2>Cómo usarlo con tus apuntes</h2><ol class="steps">
   <li>Pulsa <b>Abrir NotebookLM</b> e inicia sesión con tu cuenta de Google (solo la primera vez).</li>
   <li>${G.drive ? 'Tus apuntes ya están en Drive como documentos, en <b>Cuaderno del opositor / Apuntes</b>, uno por tema.' : 'Conecta Google en <a href="#ajustes">Ajustes</a> y tus apuntes se guardarán en Drive como documentos, uno por tema.'}</li>
   <li>En tu cuaderno, «Añadir fuente» → <b>Google Drive</b> y elige los documentos del tema. También los PDF de <b>Archivos</b>, que están en la misma carpeta.</li>
   <li>Cuando cambies un apunte aquí, el documento de Drive se actualiza; en NotebookLM pulsa «Sincronizar con Drive» en esa fuente.</li>
   <li>Copia el enlace del cuaderno (la barra de direcciones o «Compartir») y guárdalo en <b>Mis cuadernos</b>.</li></ol>
   ${G.driveFolder ? `<button class="btn" data-act="url" data-id="${esc(G.driveFolder)}">Abrir la carpeta en Drive</button>` : ''}
   <p class="mut small" style="margin-top:10px">Google no ofrece una API de NotebookLM para cuentas personales, así que la app lo abre en su propia ventana en vez de controlarlo por dentro. Si Google no te deja iniciar sesión en esa ventana, usa «En el navegador».</p></section></div>`;
};
function nbForm(id) {
  const n = S.notebooks.find(x => x.id === id) || {};
  openForm({ title: n.id ? 'Editar cuaderno' : 'Añadir cuaderno de NotebookLM', values: n, fields: [
    { k: 'title', l: 'Nombre', req: 1, wide: 1, ph: 'Ej. Bloque I · Constitución' }, { k: 'url', l: 'Enlace del cuaderno', req: 1, wide: 1, ph: 'https://notebook.google.com/notebook/…' }, { k: 'temaId', l: 'Tema (opcional)', t: 'select', o: temaOpts(), wide: 1 }],
    save: v => { if (!/^https:\/\/notebook(lm)?\.google\.com\//.test(v.url)) { toast('El enlace debe ser de NotebookLM (https://notebook.google.com/…)'); return false; } return save('notebooks', { ...n, ...v }); },
    del: n.id && (() => remove('notebooks', n.id)) });
}
/* ---------- método: plan por arrastre, tests y recuerdo ---------- */
// Opcional: bloque de cada tema por su número, para asignarlo al importar los PDF.
// Ej.: { 1: 'Derecho Constitucional', 2: 'Derecho Administrativo' }. También se puede poner a mano en cada tema.
const BLOCKS = {};
const BOX_DAYS = [1, 2, 4, 8, 16, 32];
const qDueList = () => S.preguntas.filter(q => (q.next || '') <= today());
function temaStats() {
  const m = {}; S.temas.forEach(t => m[t.id] = { id: t.id, num: t.num, title: t.title, bank: 0, ans: 0, ok: 0, mastered: 0, due: 0 });
  S.preguntas.forEach(q => { const x = m[q.temaId]; if (!x) return; x.bank++; x.ans += (q.ok || 0) + (q.ko || 0); x.ok += q.ok || 0; if ((q.box || 0) >= 4) x.mastered++; if ((q.next || '') <= today()) x.due++; });
  return Object.values(m).map(x => ({ ...x, acc: x.ans ? x.ok / x.ans : 0 }));
}
/** Plan por arrastre: temas nuevos repartidos para acabar la 1ª vuelta en el 40 % del tiempo,
 *  repasos espaciados, test mezclado diario y fase final de solo repaso y simulacros. */
function plan() {
  const t = today(), ex = planEnd(), days = isD(ex) ? diffD(t, ex) : null;
  const finalDays = days == null ? 0 : Math.min(30, Math.max(7, Math.round(days * 0.15)));
  const phase = days == null ? 'sin fecha' : days < 0 ? 'examen pasado' : days <= finalDays ? 'final' : 'arrastre';
  const pending = temasSorted().filter(x => (x.status || 'pendiente') === 'pendiente');
  const daysForNew = days == null ? 180 : Math.max(1, days - finalDays);
  const weeklyNew = pending.length ? Math.max(1, Math.ceil(pending.length / Math.max(1, daysForNew * 0.4 / 7))) : 0;
  const mon = monday(), newThisWeek = S.temas.filter(x => x.started && x.started >= mon).length;
  const left = Math.max(0, weeklyNew - newThisWeek), daysLeftWeek = 0;
  // Reparto en 6 días de estudio por semana; nunca más de lo que falta para la cuota semanal.
  const startedToday = S.temas.filter(x => x.started === t).length;
  const todayCount = phase === 'final' || phase === 'examen pasado' ? 0 : Math.max(0, Math.min(left, Math.ceil(weeklyNew / 6)) - startedToday);
  const todayNew = pending.slice(0, todayCount);
  // Estimación de vueltas: 1ª vuelta ≈ 1 min por 300 caracteres de PDF (un tema de 70 páginas ≈ 6 h); siguientes ≈ 1 min por 800.
  const ch = x => +x.textChars || 60000;
  const cap = daysForNew * goalH() * 60 * 0.8, first = pending.reduce((a, x) => a + ch(x) / 300, 0), later = S.temas.reduce((a, x) => a + ch(x) / 800, 0);
  const vueltas = S.temas.length && days != null ? Math.max(0, Math.round((1 + (cap - first) / Math.max(1, later)) * 10) / 10) : null;
  return { days, phase, finalDays, weeklyNew, newThisWeek, todayNew, reviews: due(), qDue: qDueList().length, vueltas, pending: pending.length };
}
function planCard() {
  if (!S.temas.length || S.jornadas.length) return '';
  const p = plan(), rv = p.reviews.slice(0, 4);
  const items = [];
  if (p.phase === 'final') items.push(`<li><div><b>Recta final</b> (${p.days} días): nada de temas nuevos. Repasos, tests mezclados y simulacros completos.</div></li>`);
  p.todayNew.forEach(x => items.push(`<li><div><span class="chip k-estudio" style="display:inline-block">Nuevo</span> <b>T${esc(x.num)}</b> ${esc(x.title)}<br><small class="mut">Léelo una vez y después ponte a prueba: test del tema o recordar de memoria</small></div>${x.pdfFile ? `<button class="btn sm" data-act="openfile" data-id="${esc(x.pdfFile)}">PDF</button>` : ''}</li>`));
  rv.forEach(x => items.push(`<li><div><span class="chip k-repaso" style="display:inline-block">Repaso</span> <b>T${esc(x.num)}</b> ${esc(x.title)}</div><button class="btn sm pri" data-act="review" data-id="${esc(x.id)}">Repasar</button></li>`));
  items.push(`<li><div><span class="chip k-simulacro" style="display:inline-block">Test</span> <b>Test mezclado de 20</b><br><small class="mut">${p.qDue} preguntas tocan hoy en tu banco · mezclar temas ayuda a no confundirlos</small></div><button class="btn sm pri" data-act="tstart" data-id="mixto">Empezar</button></li>`);
  const w = p.vueltas != null ? `<small class="${p.vueltas < 3 ? 'late' : 'mut'}">A tu ritmo (${f1(goalH())} h/día) da para unas <b>${f1(p.vueltas)}</b> vueltas${p.vueltas < 3 ? ': lo recomendable son 3 o más, sube horas o prioriza' : ''}.</small>` : '<small class="mut">Crea tu plan de estudio para calcular tu ritmo.</small>';
  return `<div class="card glass"><h2>Plan de hoy <a class="btn sm" href="#practicar">Practicar</a></h2><ul class="list">${items.join('')}</ul><p style="margin:10px 0 0">${p.phase === 'arrastre' ? `<small class="mut">Arrastre: ${p.weeklyNew} tema${p.weeklyNew === 1 ? '' : 's'} nuevo${p.weeklyNew === 1 ? '' : 's'} por semana (llevas ${p.newThisWeek}) · ${p.pending} sin empezar.</small><br>` : ''}${w}</p></div>`;
}

// Motor de tests
const shuffle = a => { a = [...a]; for (let i = a.length - 1; i > 0; i--) { const j = Math.floor(Math.random() * (i + 1)); [a[i], a[j]] = [a[j], a[i]]; } return a; };
function pick(pool, n) {
  const t = today(), dueQ = shuffle(pool.filter(q => (q.next || '') <= t)), rest = shuffle(pool.filter(q => (q.next || '') > t)).sort((a, b) => (a.box || 0) - (b.box || 0));
  return [...dueQ, ...rest].slice(0, n);
}
function interleave(qs) { // reparte para que no salgan seguidas del mismo tema
  const g = {}; qs.forEach(q => (g[q.temaId] = g[q.temaId] || []).push(q)); const L = shuffle(Object.values(g)), out = [];
  while (L.some(a => a.length)) L.forEach(a => a.length && out.push(a.shift()));
  return out;
}
async function genFor(temaId, n) {
  const r = await invoke('temario_questions', { temaId, n }); r.forEach(q => S.preguntas.push(q)); return r.length;
}
async function startTest(mode, opt = {}) {
  if (ui.busy) return;
  const t = today(); let qs = [], title = '';
  ui.busy = true; ui.tmsg = 'Preparando el test…'; location.hash = '#practicar'; render();
  try {
    if (mode === 'tema') {
      const tm = temaById(opt.temaId); if (!tm) throw 'Elige un tema';
      title = `Test T${tm.num} · ${tm.title}`; const n = opt.n || 10;
      let pool = S.preguntas.filter(q => q.temaId === tm.id), fresh = pool.filter(q => (q.next || '') <= t);
      while (fresh.length < n && tm.textChars) { ui.tmsg = 'La IA local está creando preguntas nuevas de este tema…'; render(); const k = await genFor(tm.id, Math.min(15, Math.max(8, n - fresh.length))); if (!k) break; pool = S.preguntas.filter(q => q.temaId === tm.id); fresh = pool.filter(q => (q.next || '') <= t); if (fresh.length < n && pool.length > 120) break; }
      if (!pool.length) throw tm.textChars ? 'La IA local no pudo crear preguntas. Mira el estado en Plan > Automatización.' : 'Este tema no tiene PDF importado.';
      qs = shuffle(pick(pool, n));
    } else if (mode === 'jornada') {
      title = 'Test del día'; const n = opt.n || 30;
      const mine = shuffle(S.preguntas.filter(q => q.jornadaId === opt.jid)), rest = pick(S.preguntas.filter(q => q.jornadaId !== opt.jid && (q.next || '') <= t), Math.max(0, n - mine.length));
      qs = interleave([...mine.slice(0, n), ...rest].slice(0, n));
      if (!qs.length) throw 'Aún no hay preguntas para hoy: la IA local las está preparando.';
    } else if (mode === 'mixto') {
      title = 'Test mezclado'; const n = opt.n || 20;
      const started = new Set(S.temas.filter(x => (x.status || 'pendiente') !== 'pendiente').map(x => x.id));
      let pool = S.preguntas.filter(q => started.has(q.temaId) || (q.next || '') <= t);
      if (pool.length < n) { // crea preguntas de los temas empezados que tienen menos
        const need = S.temas.filter(x => started.has(x.id) && x.textChars).map(x => [x, S.preguntas.filter(q => q.temaId === x.id).length]).sort((a, b) => a[1] - b[1]).slice(0, 2);
        for (const [x] of need) { ui.tmsg = `Creando preguntas de T${x.num}…`; render(); await genFor(x.id, 10); }
        pool = S.preguntas.filter(q => started.has(q.temaId) || (q.next || '') <= t);
      }
      if (!pool.length) throw S.temas.some(x => (x.status || 'pendiente') !== 'pendiente') ? 'Aún no hay preguntas. Añade tu clave de Claude en Ajustes o haz un test por tema.' : 'Empieza algún tema (márcalo como estudiado o repásalo) para hacer tests mezclados.';
      qs = interleave(pick(pool, n));
    } else if (mode === 'fallos') {
      title = 'Banco de fallos'; qs = interleave(shuffle(S.preguntas.filter(q => (q.ko || 0) > 0 && (q.box || 0) <= 2)).slice(0, opt.n || 20));
      if (!qs.length) throw 'No tienes fallos pendientes. ¡Bien!';
    } else if (mode === 'simulacro') {
      const n = opt.n || 50; title = `Simulacro de ${n} preguntas`;
      qs = interleave(shuffle(S.preguntas).slice(0, n));
      if (qs.length < Math.min(n, 10)) throw 'Necesitas más preguntas en el banco: haz primero tests por tema.';
    }
    ui.T = { task: opt.task, mode, title, qs: qs.map(q => q.id), i: 0, ans: [], start: Date.now(), exam: mode === 'simulacro', limit: mode === 'simulacro' ? (opt.mins || Math.round(qs.length * 0.9)) : 0, shown: false };
  } catch (e) { toast(String(e)); }
  ui.busy = false; ui.tmsg = ''; render();
}
const qById = id => S.preguntas.find(q => q.id === id);
function grade(q, ok) {
  const box = ok ? Math.min(5, (q.box || 0) + 1) : 0;
  return save('preguntas', { ...q, box, next: addD(today(), ok ? BOX_DAYS[box] : 1), ok: (q.ok || 0) + (ok ? 1 : 0), ko: (q.ko || 0) + (ok ? 0 : 1), last: today() });
}
async function answer(k) {
  const T = ui.T; if (!T || T.shown && !T.exam) return; const q = qById(T.qs[T.i]); if (!q) return;
  const ok = k === +q.correcta; T.ans[T.i] = k;
  if (T.exam) { next(); return; }
  T.shown = true; render(); await grade(q, ok);
}
function next() {
  const T = ui.T; if (!T) return; T.shown = false;
  if (T.i < T.qs.length - 1) { T.i++; render(); } else finish();
}
async function finish() {
  const T = ui.T; if (!T || T.done) return; T.done = true;
  if (T.exam) for (let i = 0; i < T.qs.length; i++) { const q = qById(T.qs[i]); if (q) await grade(q, T.ans[i] === +q.correcta); }
  const qs = T.qs.map(qById).filter(Boolean), ok = qs.filter((q, i) => T.ans[i] === +q.correcta).length, mins = Math.max(1, Math.round((Date.now() - T.start) / 60000));
  const per = {}; qs.forEach((q, i) => { const x = per[q.temaId] = per[q.temaId] || [0, 0]; x[1]++; if (T.ans[i] === +q.correcta) x[0]++; });
  await save('tests', { date: today(), mode: T.mode, n: qs.length, ok, mins, per, ts: Date.now() });
  await save('sessions', { date: today(), minutes: mins, temaId: Object.keys(per).length === 1 ? Object.keys(per)[0] : '', kind: 'test', ts: Date.now() });
  if (T.task) { await jMark(T.task, true); toast('Tarea completada'); }
  render();
}
function testView() {
  const T = ui.T, qs = T.qs.map(qById).filter(Boolean);
  if (T.done) {
    const ok = qs.filter((q, i) => T.ans[i] === +q.correcta).length, wrong = qs.map((q, i) => [q, i]).filter(([q, i]) => T.ans[i] !== +q.correcta);
    return `<div class="card glass"><h2>${esc(T.title)} <button class="btn sm" data-act="tclose">Cerrar</button></h2>
      <div class="kpi"><b>${ok}/${qs.length}</b><span class="mut">${Math.round(ok / Math.max(1, qs.length) * 100)} % de aciertos${T.exam ? ` · nota ${f1(ok / Math.max(1, qs.length) * 10)} sobre 10 (sin penalización)` : ''}</span></div>
      ${wrong.length ? `<h3 style="margin-top:16px">Repasa estos fallos (volverán a salir mañana)</h3>${wrong.map(([q, i]) => `<div class="q"><b>${esc(q.pregunta)}</b><p class="small">Tu respuesta: <span class="late">${T.ans[i] == null ? 'en blanco' : esc(q.opciones[T.ans[i]])}</span><br>Correcta: <b>${esc(q.opciones[q.correcta])}</b></p><p class="mut small">${esc(q.explicacion || '')}${q.cita ? ` · «${esc(q.cita)}»` : ''}</p></div>`).join('')}` : '<p>Sin fallos. Las preguntas acertadas tardarán más en volver a salir.</p>'}
      <div class="row" style="margin-top:12px">${wrong.length ? '<button class="btn pri" data-act="tstart" data-id="fallos">Repetir solo los fallos</button>' : ''}<button class="btn" data-act="tclose">Volver</button></div></div>`;
  }
  const q = qById(T.qs[T.i]); if (!q) return '';
  const tm = temaById(q.temaId), chosen = T.ans[T.i], left = T.limit ? Math.max(0, T.limit * 60 - Math.round((Date.now() - T.start) / 1000)) : null;
  return `<div class="card glass"><h2>${esc(T.title)} <span class="badge">${T.i + 1} / ${T.qs.length}</span>${left != null ? ` <span class="badge" id="tTimer">${mmss(left)}</span>` : ''}</h2>
    <div class="track" style="margin-bottom:16px"><i style="width:${T.i / T.qs.length * 100}%"></i></div>
    <small class="mut">${tm ? `T${esc(tm.num)} · ${esc(tm.title)}` : ''}</small>
    <p style="font-size:20px;font-weight:600;margin:6px 0 14px">${esc(q.pregunta)}</p>
    <div class="q">${q.opciones.map((o, k) => { const cls = T.shown ? (k === +q.correcta ? ' ok' : k === chosen ? ' ko' : '') : (T.exam && chosen === k ? ' ok' : ''); return `<button class="o${cls}" data-act="tans" data-id="${k}"><b>${'abc'[k]})</b> ${esc(o)}</button>`; }).join('')}</div>
    ${T.shown ? `<p class="small" style="margin-top:12px"><b>${chosen === +q.correcta ? '¡Correcto!' : 'Fallo.'}</b> ${esc(q.explicacion || '')}</p>${q.cita ? `<p class="mut small">Del temario: «${esc(q.cita)}»</p>` : ''}` : ''}
    <div class="row" style="margin-top:14px">${T.shown || T.exam ? `<button class="btn pri" data-act="tnext">${T.i < T.qs.length - 1 ? 'Siguiente' : 'Terminar'}</button>` : '<span class="mut small">Pulsa a, b o c (o 1, 2, 3). ' + penHint() + '</span>'}${T.exam ? '<button class="btn" data-act="tfinish">Entregar</button>' : ''}<button class="btn" data-act="tclose">Salir</button></div></div>`;
}
setInterval(() => { const T = ui.T; if (!T || !T.limit || T.done) return; const left = T.limit * 60 - Math.round((Date.now() - T.start) / 1000), e = $('#tTimer'); if (e) e.textContent = mmss(Math.max(0, left)); if (left <= 0) finish(); }, 1000);
document.addEventListener('keydown', e => {
  if (cur !== 'practicar' || !ui.T || ui.T.done || /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName) || dlg.open) return;
  const k = { a: 0, b: 1, c: 2, '1': 0, '2': 1, '3': 2 }[e.key.toLowerCase()];
  if (k != null && !ui.T.shown) { e.preventDefault(); answer(k); } else if (e.key === 'Enter' && (ui.T.shown || ui.T.exam)) { e.preventDefault(); next(); }
});
async function recallCheck() {
  const id = $('#rTema')?.value, txt = $('#rIn')?.value || '';
  if (!id) { toast('Elige un tema'); return; } if (ui.busy) return;
  ui.rTema = id; ui.rDraft = txt; ui.busy = true; ui.rText = 'Corrigiendo…'; render();
  ui.rText = 'NotebookLM está comparando lo que has escrito con el tema (tarda un minuto)…'; render();
  try {
    ui.rText = await invoke('temario_recall', { temaId: id, answer: txt });
    if (ui.rTask && S.jornadas.find(j => j.id === ui.rTask.jid)?.tareas.find(t => t.id === ui.rTask.tid)?.temaId === id) { await jMark(ui.rTask, true); ui.rTask = null; toast('Tarea completada'); }
  } catch (e) { ui.rText = String(e); }
  ui.busy = false; render();
}
V.practicar = () => {
  if (ui.T) return testView();
  const withText = temasSorted().filter(x => x.textChars), st = temaStats().filter(x => x.bank).sort((a, b) => a.acc - b.acc);
  const fallos = S.preguntas.filter(q => (q.ko || 0) > 0 && (q.box || 0) <= 2).length, qd = qDueList().length;
  const last7 = S.tests.filter(x => x.date >= addD(today(), -6)), n7 = last7.reduce((a, x) => a + x.n, 0), ok7 = last7.reduce((a, x) => a + x.ok, 0);
  const tOpts = optsHTML(withText.map(x => [x.id, `T${x.num} · ${x.title}`]), ui.tTema);
  return `<div class="head"><div><h1>Practicar</h1><p class="mut">Ponerte a prueba es lo que más rinde: mucho más que releer o subrayar.</p></div></div>
  ${ui.tmsg ? `<div class="card glass"><p style="margin:0"><span class="dot spin"></span> ${esc(ui.tmsg)}</p></div>` : ''}
  ${!withText.length ? `<div class="emptybig glass"><h2>Importa tu temario</h2><p>Con los PDF de cada tema, la IA crea preguntas tipo test de 3 opciones sobre su contenido real y corrige lo que recuerdes de memoria.</p><button class="btn hot" data-act="timport">Importar PDFs del temario</button></div>` : ''}
  <div class="tiles"><div class="tile glass hl"><b>${qd}</b><span>preguntas tocan hoy</span></div><div class="tile glass"><b>${S.preguntas.length}</b><span>preguntas en tu banco</span></div><div class="tile glass"><b>${fallos}</b><span>fallos por dominar</span></div><div class="tile glass"><b>${n7 ? Math.round(ok7 / n7 * 100) + ' %' : '—'}</b><span>aciertos en 7 días (${n7} preg.)</span></div></div>
  <div class="two">
   <section class="card glass"><h2>Tests</h2>
    <ul class="list">
     <li><div><b>Por tema</b><br><small class="mut">Después de estudiar un tema. Si faltan preguntas, la IA crea más de la siguiente parte del PDF.</small><div class="row" style="margin-top:8px"><select id="tTemaSel" style="max-width:340px">${tOpts}</select><select id="tTemaN" style="width:90px">${optsHTML([['10', '10'], ['20', '20']], '10')}</select></div></div><button class="btn sm pri" data-act="tstart" data-id="tema">Empezar</button></li>
     <li><div><b>Mezclado</b><br><small class="mut">Preguntas de todos los temas que ya has empezado, intercaladas. El de cada día.</small></div><button class="btn sm pri" data-act="tstart" data-id="mixto">20 preguntas</button></li>
     <li><div><b>Banco de fallos</b><br><small class="mut">Lo que fallaste vuelve hasta que lo aciertes varias veces en días distintos.</small></div><button class="btn sm pri" data-act="tstart" data-id="fallos" ${fallos ? '' : 'disabled'}>Repasar ${fallos}</button></li>
     <li><div><b>Simulacro</b><br><small class="mut">Como el examen: sin corrección hasta el final y con tiempo.</small><div class="row" style="margin-top:8px"><select id="tSimN" style="width:150px">${optsHTML([['50', '50 preguntas'], ['100', '100 preguntas']], '50')}</select><input id="tSimM" type="number" min="5" placeholder="min" style="width:90px" title="Minutos (vacío: 0,9 min por pregunta)"></div></div><button class="btn sm pri" data-act="tstart" data-id="simulacro">Empezar</button></li>
    </ul>
    <p class="mut small" style="margin-top:10px">${penHint(true)}</p></section>
   <section class="card glass"><h2>Recordar de memoria</h2>
    <p class="mut small">Sin mirar, escribe todo lo que recuerdes de un tema (esquema, cifras, clasificaciones). La IA lo compara con el PDF y te dice qué te falta. Es de lo que más fija lo estudiado.</p>
    <select id="rTema" style="margin-bottom:8px">${optsHTML(withText.map(x => [x.id, `T${x.num} · ${x.title}`]), ui.rTema)}</select>
    <textarea id="rIn" rows="8" placeholder="Escribe aquí lo que recuerdes del tema…">${esc(ui.rDraft || '')}</textarea>
    <div class="row" style="margin-top:8px"><button class="btn hot" data-act="recall" ${ui.busy ? 'disabled' : ''}>Corregir con IA</button></div>
    <div id="rOut" class="ai" style="margin-top:10px"></div></section>
  </div>
  ${st.length ? `<div class="card glass"><h2>Cómo vas por tema</h2><table class="tbl"><thead><tr><th>Tema</th><th>Preguntas</th><th>Acierto</th><th>Dominadas</th><th>Tocan hoy</th><th></th></tr></thead><tbody>${st.map(x => `<tr><td><b>T${esc(x.num)}</b> ${esc(x.title)}</td><td>${x.bank}</td><td class="${x.ans && x.acc < 0.6 ? 'late' : ''}">${x.ans ? Math.round(x.acc * 100) + ' %' : '—'}</td><td>${x.mastered}</td><td>${x.due}</td><td><button class="btn sm" data-act="ttest" data-id="${esc(x.id)}">Test</button></td></tr>`).join('')}</tbody></table></div>` : ''}
  <details class="card glass"><summary><b>Por qué este método</b></summary><ul class="small">
   <li><b>Ponerte a prueba</b> (tests y recordar de memoria) y <b>repartir los repasos</b> en días distintos son las dos técnicas con más respaldo (Dunlosky y col., 2013). Releer y subrayar rinden poco.</li>
   <li><b>Arrastre</b>: temas nuevos cada semana sin dejar de repasar los anteriores, para no terminar la vuelta habiendo olvidado el principio. Quien aprueba suele llegar con 3-5 vueltas.</li>
   <li><b>Mezclar temas</b> en los tests ayuda a distinguir lo que se parece (artículos, plazos, órganos).</li>
   <li><b>Recta final</b> (último 15 % del tiempo, entre 1 y 4 semanas): sin temas nuevos, solo repaso y simulacros.</li>
   <li><b>Dormir</b> fija lo estudiado; recortar sueño para estudiar más sale caro.</li></ul></details>`;
};
const _hoyBase = V.hoy;
V.hoy = () => jornadaBlock() + _hoyBase();
const AFTER = {
  temario: fillTemas, notas: fillNotes, archivos: fillFiles,
  practicar: () => { const o = $('#rOut'); if (o && ui.rText) mdInto(o, ui.rText); },
  coach: () => { const past = [...S.coach].sort((a, b) => b.ts - a.ts); const o = $('#aOut'); if (o) { const tx = ui.aText || past[0]?.text; if (tx) mdInto(o, tx); else o.innerHTML = '<p class="mut">Pulsa «Analizar ahora» y en unos segundos tendrás tu informe.</p>'; } $$('[data-coach]').forEach(el => mdInto(el, S.coach.find(c => c.id === el.dataset.coach)?.text)); drawChat(); }
};

/* ---------- render y navegación ---------- */
function render() {
  const a = document.activeElement;
  if (a && $('#view').contains(a) && /^(INPUT|TEXTAREA|SELECT)$/.test(a.tagName) && a.type !== 'checkbox') { dirty = true; if (cur === 'temario') fillTemas(); if (cur === 'notas') fillNotes(); if (cur === 'archivos') fillFiles(); return; }
  dirty = false; const m = $('#main'), y = m.scrollTop; $('#view').innerHTML = (V[cur] || V.hoy)(); AFTER[cur]?.(); m.scrollTop = y;
  $$('nav.side a').forEach(x => x.setAttribute('aria-current', x.hash === '#' + cur ? 'page' : 'false'));
  drawSync();
}
function route() { const h = location.hash.slice(1); cur = VIEWS_OK.includes(h) ? h : 'hoy'; dirty = false; $('#view').innerHTML = ''; render(); $('#main').scrollTop = 0; }
addEventListener('hashchange', route);
document.addEventListener('focusout', () => setTimeout(() => { if (dirty && !$('#view').contains(document.activeElement)) render(); }, 0));

/* ---------- acciones ---------- */
const ACT = {
  addev: id => evForm(null, id), edev: id => evForm(id),
  evdone: id => { const e = S.events.find(x => x.id === id); if (e) save('events', { ...e, done: !e.done }); },
  review, addtema: () => temaForm(), edtema: temaForm, bulktema: bulk, logmanual: logForm, health: healthForm,
  addsim: () => simForm(), edsim: simForm, note: id => openNote(id), edfile: fileForm,
  openfile: id => invoke('open_file', { id }).catch(e => toast(String(e))),
  openfolder: () => invoke('open_files_folder').catch(e => toast(String(e))),
  pickfiles: async () => { try { const r = await invoke('pick_files', { folder: ui.folder, tema: ui.ftema }); if (r.length) toast(`${r.length} archivo${r.length === 1 ? '' : 's'} guardado${r.length === 1 ? '' : 's'}`); } catch (e) { toast(String(e)); } reload(); },
  delses: id => remove('sessions', id),
  cday: id => { ui.cal.sel = id; const d = parse(id); if (d.getMonth() !== ui.cal.m) { ui.cal.y = d.getFullYear(); ui.cal.m = d.getMonth(); } render(); },
  cmon: id => { if (+id === 0) { const n = new Date(); ui.cal.y = n.getFullYear(); ui.cal.m = n.getMonth(); ui.cal.sel = today(); } else { const d = new Date(ui.cal.y, ui.cal.m + +id, 1); ui.cal.y = d.getFullYear(); ui.cal.m = d.getMonth(); } render(); },
  plen: id => { P.len = +id; P.mode = 'work'; P.left = P.len * 60; P.running = false; render(); },
  pgo: () => { try { ac = ac || new AudioContext(); ac.resume?.(); } catch {} if (P.running) { P.left = leftS(); P.running = false; } else { P.end = Date.now() + P.left * 1000; P.running = true; } render(); },
  preset: () => { P.running = false; P.left = (P.mode === 'work' ? P.len : brk()) * 60; render(); },
  pskip: () => phase(false),
  goanalyze: () => { location.hash = '#coach'; setTimeout(analyze, 50); }, analyze,
  sug: id => send(id),
  clearchat: async () => { if (ui.busy) return; await invoke('ai_reset_chat'); ui.chat = []; render(); },
  syncnow: syncNow,
  jrun: jRun, jpost: postponeForm,
  junfree: async d => { try { await invoke('jornada_unfree', { date: d }); toast('El plan vuelve a usar ese día'); await reload(); } catch (e) { toast(String(e)); } },
  jkeep: d => { const c = conflicts().find(x => x.j.date === d); if (c) saveProfile({ ...S.profile, calKeep: [...(S.profile.calKeep || []).filter(k => k.slice(0, 10) >= today()), ...c.evs.map(e => keepKey(d, e))] }); }, viewnote: viewNote, dclose: () => closeDlg(),
  tnotes: id => { ui.nq = ''; ui.nf = id; location.hash = '#notas'; },
  plancreate: async () => {
    const start = $('#plStart')?.value || addD(today(), 1), months = +($('#plMonths')?.value || 6);
    const days = Math.round(months * 30.4);
    try { const r = await invoke('plan_create', { start, days }); toast(`Plan creado: ${r.jornadas} jornadas hasta el ${fmt(r.fin)}`); await reload(); engStatus(); } catch (e) { toast(String(e)); }
  },
  planredo: () => openForm({ title: 'Rehacer el plan', values: { start: addD(today(), 1), months: 6 }, fields: [{ k: 'start', l: 'Empieza el', t: 'date' }, { k: 'months', l: 'Meses', t: 'number', min: 2 }],
    intro: 'Se borra el plan actual y su progreso (las preguntas, apuntes y tests se conservan).', saveLabel: 'Rehacer',
    save: async v => { try { const r = await invoke('plan_create', { start: v.start || addD(today(), 1), days: Math.round((+v.months || 6) * 30.4) }); toast(`Plan rehecho: ${r.jornadas} jornadas`); await reload(); } catch (e) { toast(String(e)); } } }),
  nlmcheck: async () => { if (ENG.nlm === false) { invoke('notebook_open', { url: null }); return; } toast('Comprobando NotebookLM…'); const r = await invoke('nlm_check'); ENG.nlm = !!r.ok; if (!r.ok) toast(r.error || 'Sin sesión'); render(); },
  openurl: id => invoke('open_url', { url: id }).catch(e => toast(String(e))),
  mobrefresh: async () => { toast('Comprobando Tailscale…'); await mobInfo(true); },
  mobreset: async () => { try { await invoke('mobile_reset'); toast('Móviles desconectados: vuelve a escanear el código en el iPhone'); await mobInfo(); } catch (e) { toast(String(e)); } },
  autostart: async id => { try { await invoke('autostart_set', { on: id === '1' }); engStatus(); } catch (e) { toast(String(e)); } },
  timport: async () => {
    if (ui.busy) return; ui.busy = true; toast('Elige la carpeta con los PDF del temario…');
    try {
      const r = await invoke('temario_import', { folder: null, blocks: BLOCKS });
      if (!r.cancelado) {
        const p = S.profile; if (!p.opciones) await saveProfile({ ...p, opciones: 3 });
        toast(`Temario importado: ${r.nuevos} temas nuevos, ${r.archivos} PDF guardados, ${r.textos} leídos${r.errores.length ? ' · ' + r.errores.length + ' con problemas' : ''}`);
      }
    } catch (e) { toast(String(e)); }
    ui.busy = false; reload();
  },
  ttest: id => { ui.tTema = id; startTest('tema', { temaId: id, n: 10 }); },
  tstart: id => {
    if (id === 'tema') { const v = $('#tTemaSel')?.value; ui.tTema = v; return startTest('tema', { temaId: v, n: +($('#tTemaN')?.value || 10) }); }
    if (id === 'simulacro') return startTest('simulacro', { n: +($('#tSimN')?.value || 50), mins: +($('#tSimM')?.value || 0) || undefined });
    startTest(id, {});
  },
  tans: id => answer(+id), tnext: () => next(), tfinish: () => finish(),
  tclose: () => { if (ui.T && !ui.T.done && ui.T.ans.filter(x => x != null).length && !ui.T.exam) finish().then(() => { ui.T = null; render(); }); else { ui.T = null; render(); } },
  recall: recallCheck,
  copyauth: async () => { const u = await invoke('google_auth_url'); if (!u) return; await navigator.clipboard.writeText(u); toast('Enlace copiado: pégalo en tu navegador'); },
  nbopen: id => invoke('notebook_open', { url: id || null }).catch(e => toast(String(e))),
  addnb: () => nbForm(), ednb: nbForm,
  url: id => invoke('open_url', { url: id }).catch(e => toast(String(e))),
  saveprof: () => saveProfile({ ...S.profile, opo: $('#s_opo').value.trim(), goalH: num($('#s_goal').value), sleepGoal: num($('#s_sleep').value), target: num($('#s_target').value), pen: $('#s_pen').value }),
  gconnect: async () => {
    const id = $('#g_id').value.trim(), sec = $('#g_secret').value.trim();
    if (!id) { toast('Pega el ID de cliente'); return; }
    if (!sec && !G.hasSecret) { toast('Pega el secreto del cliente'); return; }
    try { await invoke('google_set_client', { clientId: id, clientSecret: sec }); } catch (e) { toast(String(e)); return; }
    ui.gbusy = true; syncing = true; render();
    try { const r = await invoke('google_connect'); toast(`Google conectado: ${r.subidos} subidos, ${r.recibidos} recibidos`); } catch (e) { toast(String(e)); }
    ui.gbusy = false; syncing = false; await reload();
  },
  gdisc: async () => { await invoke('google_disconnect'); toast('Google desconectado. Tus datos siguen en este PC.'); await reload(); },
  savekey: async () => { const k = $('#a_key').value.trim(); if (!k) { toast('Pega la clave'); return; } try { await invoke('ai_set_key', { key: k }); $('#a_key').value = ''; toast('Clave guardada'); } catch (e) { toast(String(e)); } await refreshStatus(); render(); },
  delkey: async () => { await invoke('ai_set_key', { key: '' }); toast('Clave quitada'); await refreshStatus(); render(); },
  backup: async () => { try { await navigator.clipboard.writeText(await invoke('backup_json')); toast('Copia de seguridad copiada al portapapeles'); } catch (e) { toast('No se pudo copiar: ' + e); } }
};
document.addEventListener('click', e => {
  const b = e.target.closest('[data-act]'); if (!b || b.closest('dialog')) return;
  const f = ACT[b.dataset.act]; if (f) { if (b.tagName !== 'INPUT') e.preventDefault(); f(b.dataset.id, b); }
});
const view = $('#view');
view.addEventListener('change', e => {
  const t = e.target, k = t.dataset.chg;
  if (k === 'ptema') P.tema = t.value;
  if (k === 'jtask') { const [jid, tid] = t.dataset.id.split('|'); jMark({ jid, tid }, t.checked); return; }
  if (k === 'tstat') { const x = temaById(t.dataset.id); if (x) save('temas', { ...x, status: t.value, started: x.started || (t.value !== 'pendiente' ? today() : undefined) }); }
  if (k === 'tf') { ui.tf = t.value; fillTemas(); } if (k === 'tb') { ui.tb = t.value; fillTemas(); } if (k === 'nf') { ui.nf = t.value; fillNotes(); }
  if (k === 'ftema') ui.ftema = t.value;
  if (t.id === 'fFolder') ui.folder = t.value.trim() || 'General';
});
view.addEventListener('input', e => { const t = e.target; if (t.id === 'tq') { ui.tq = t.value; fillTemas(); } if (t.id === 'nq') { ui.nq = t.value; fillNotes(); } if (t.id === 'fq') { ui.fq = t.value; fillFiles(); } if (t.id === 'fFolder') ui.folder = t.value.trim() || 'General'; });
view.addEventListener('submit', e => { if (e.target.id !== 'chatF') return; e.preventDefault(); const i = $('#cIn'); if (!i.value.trim() || ui.busy) return; const v = i.value; i.value = ''; send(v); });
view.addEventListener('keydown', e => { if (e.target.id === 'cIn' && e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); $('#chatF').requestSubmit(); } });

/* arrastrar archivos desde el Explorador */
listen('tauri://drag-enter', () => $('#drop')?.classList.add('over'));
listen('tauri://drag-leave', () => $('#drop')?.classList.remove('over'));
listen('tauri://drag-drop', e => { $('#drop')?.classList.remove('over'); if (cur !== 'archivos') { toast('Para guardar archivos, suéltalos en la sección Archivos'); return; } importPaths(e.payload?.paths); });

/* ventana */
$('#wMin').onclick = () => W.minimize();
$('#wMax').onclick = () => W.toggleMaximize();
$('#wClose').onclick = () => W.close();

listen('data-changed', () => reload());
setInterval(refreshStatus, 30000);
engStatus(); setInterval(engStatus, 120000);
setInterval(() => { if (cur === 'plan') mobInfo(); }, 20000);
route(); reload();
}

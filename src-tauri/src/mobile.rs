//! Webapp para el iPhone: un servidor HTTP local (solo 127.0.0.1) que la app publica en tu red
//! privada de Tailscale con HTTPS (`tailscale serve`). Así el móvil llega desde cualquier sitio
//! y solo tus dispositivos de Tailscale pueden verlo. Además cada petición lleva un token que se
//! obtiene escaneando el QR o con el PIN que muestra la app de escritorio.
use crate::{engine, AppState};
use axum::{
    body::Body,
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::{Duration as CDur, Local, NaiveDate};
use rand::seq::SliceRandom;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tower::ServiceExt;

pub const PORT: u16 = 8787;
const TOKEN_KEY: &str = "mobile-token";
const BOX_DAYS: [i64; 6] = [1, 2, 4, 8, 16, 32];
const TS_EXE: &str = r"C:\Program Files\Tailscale\tailscale.exe";

// ---------- archivos de la webapp (van dentro del ejecutable) ----------
const INDEX: &str = include_str!("../mobile/index.html");
const APP_JS: &str = include_str!("../mobile/app.js");
const APP_CSS: &str = include_str!("../mobile/app.css");
const SW_JS: &str = include_str!("../mobile/sw.js");
const ICON_180: &[u8] = include_bytes!("../mobile/icon-180.png");
const ICON_192: &[u8] = include_bytes!("../mobile/icon-192.png");
const ICON_512: &[u8] = include_bytes!("../mobile/icon-512.png");

// ---------- token y PIN ----------
fn token() -> String {
    if let Some(t) = crate::google::secret_get(TOKEN_KEY).filter(|t| t.len() >= 32) {
        return t;
    }
    let t: String = (0..40).map(|_| *b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789".choose(&mut rand::thread_rng()).unwrap() as char).collect();
    let _ = crate::google::secret_set(TOKEN_KEY, &t);
    t
}

struct Pin {
    code: String,
    until: i64,
    tries: u32,
}
fn pin_slot() -> &'static Mutex<Option<Pin>> {
    static P: OnceLock<Mutex<Option<Pin>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(None))
}
/// PIN de 6 cifras para emparejar, válido 15 minutos.
fn current_pin() -> (String, i64) {
    let mut g = pin_slot().lock().unwrap();
    let now = crate::store::now_ms();
    if g.as_ref().map(|p| p.until < now + 60_000 || p.tries >= 8).unwrap_or(true) {
        *g = Some(Pin { code: format!("{:06}", rand::random::<u32>() % 1_000_000), until: now + 15 * 60_000, tries: 0 });
    }
    let p = g.as_ref().unwrap();
    (p.code.clone(), p.until)
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
fn query_k(q: Option<&str>) -> Option<String> {
    q?.split('&').find_map(|kv| kv.strip_prefix("k=")).map(|v| urlencoding::decode(v).map(|s| s.into_owned()).unwrap_or_default())
}
fn authed(h: &HeaderMap, q: Option<&str>) -> bool {
    let t = token();
    let given = h.get("x-token").and_then(|v| v.to_str().ok()).map(String::from).or_else(|| query_k(q));
    given.map(|g| ct_eq(&g, &t)).unwrap_or(false)
}
fn deny() -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({ "error": "Este móvil no está emparejado." }))).into_response()
}
fn bad(msg: impl Into<String>) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": msg.into() }))).into_response()
}

// ---------- utilidades de datos ----------
fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}
fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}
fn add_days(d: &str, n: i64) -> String {
    NaiveDate::parse_from_str(d, "%Y-%m-%d").map(|x| (x + CDur::days(n)).format("%Y-%m-%d").to_string()).unwrap_or_else(|_| d.to_string())
}
fn valid_date(d: &str) -> bool {
    NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()
}
fn list(app: &AppHandle, name: &str) -> Vec<Value> {
    let st = app.state::<AppState>();
    let s = st.store.lock().unwrap();
    s.data.lists.get(name).map(|a| a.iter().filter(|x| x["_deleted"] != json!(true)).cloned().collect()).unwrap_or_default()
}
fn tnum(t: &Value) -> String {
    format!("T{:02}", t["num"].as_i64().unwrap_or(0))
}
fn sorted_jornadas(app: &AppHandle) -> Vec<Value> {
    let mut v = list(app, "jornadas");
    v.sort_by_key(|x| x["n"].as_u64().unwrap_or(0));
    v
}

const RUNNABLE: &[&str] = &["test", "testtema", "mixto", "fallos", "simulacro", "recall"];

fn note_label(kind: &str) -> &'static str {
    match kind {
        "esquema" => "Esquema",
        "repaso" => "Hoja de repaso",
        "mapa" => "Mapa mental (texto)",
        _ => "Resumen",
    }
}

/// Recursos de una tarea: apuntes, mapa, vídeo, audio, PDF y la página del tema.
fn resources(t: &Value, tema: Option<&Value>, notes: &[Value], files: &[Value]) -> Vec<Value> {
    let mut r = vec![];
    let file = |id: &Value| id.as_str().and_then(|id| files.iter().find(|f| f["id"] == json!(id)));
    if let Some(f) = file(&t["audioFile"]) {
        r.push(json!({ "type": "audio", "id": f["id"], "label": "Clase (audio)" }));
    }
    for nid in t["notes"].as_array().cloned().unwrap_or_default() {
        if let Some(n) = notes.iter().find(|n| n["id"] == nid) {
            r.push(json!({ "type": "note", "id": n["id"], "label": note_label(&s(&n["kind"])) }));
        }
    }
    if let Some(f) = file(&t["mapaFile"]) {
        r.push(json!({ "type": "img", "id": f["id"], "label": "Mapa mental" }));
    } else if let Some(n) = t["mapaNote"].as_str().and_then(|id| notes.iter().find(|n| n["id"] == json!(id))) {
        r.push(json!({ "type": "note", "id": n["id"], "label": "Mapa mental" }));
    }
    if let Some(f) = file(&t["videoFile"]) {
        r.push(json!({ "type": "video", "id": f["id"], "label": "Vídeo" }));
    }
    let tipo = s(&t["tipo"]);
    if let Some(tm) = tema {
        if ["estudio", "vuelta", "repaso"].contains(&tipo.as_str()) {
            if let Some(f) = file(&tm["pdfFile"]) {
                r.push(json!({ "type": "pdf", "id": f["id"], "label": "PDF" }));
            }
        }
        r.push(json!({ "type": "tema", "id": tm["id"], "label": format!("Todo el {}", tnum(tm)) }));
    }
    r
}

fn jornada_json(j: &Value, temas: &[Value], notes: &[Value], files: &[Value]) -> Value {
    let tareas: Vec<Value> = j["tareas"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|t| {
            let tipo = s(&t["tipo"]);
            let tema = t["temaId"].as_str().and_then(|id| temas.iter().find(|x| x["id"] == json!(id)));
            let runnable = RUNNABLE.contains(&tipo.as_str());
            json!({
                "id": t["id"], "tipo": tipo, "label": t["label"], "min": t["min"], "done": t["done"] == json!(true),
                "doneBy": t["doneBy"], "auto": t["auto"], "temaId": t["temaId"], "tnum": tema.map(tnum),
                "runnable": runnable, "manual": !runnable || tipo == "fallos",
                "audioPending": !t["audioArt"].as_str().unwrap_or("").is_empty() && t["audioDone"] != json!(true),
                "res": resources(t, tema, notes, files)
            })
        })
        .collect();
    json!({ "id": j["id"], "n": j["n"], "fecha": j["fecha"], "fase": j["fase"], "titulo": j["titulo"], "estado": j["estado"],
            "activadaEl": j["activadaEl"], "hechaEl": j["hechaEl"], "prepMsg": j["prepMsg"], "tareas": tareas })
}

/// Lista de reproducción de la clase de una jornada: los audios de sus tareas de estudio y de
/// vuelta, y para los repasos y los temas flojos, el último audio que haya de cada tema.
fn playlist(j: &Value, temas: &[Value], files: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    let mut seen = std::collections::HashSet::new();
    let item = |f: &Value, kind: &str| {
        let tema = temas.iter().find(|t| t["id"] == f["temaId"]);
        json!({ "id": f["id"], "title": f["name"].as_str().unwrap_or("").rsplit_once('.').map(|x| x.0).unwrap_or(""), "kind": kind,
                "tnum": tema.map(tnum), "tema": tema.map(|t| s(&t["title"])), "size": f["size"], "ext": f["ext"] })
    };
    let latest_audio = |tema_id: &str| -> Option<&Value> {
        files.iter().filter(|f| f["kind"] == json!("audio") && f["temaId"] == json!(tema_id)).max_by_key(|f| f["updated"].as_i64().unwrap_or(0))
    };
    for t in j["tareas"].as_array().cloned().unwrap_or_default() {
        match t["tipo"].as_str().unwrap_or("") {
            "estudio" | "vuelta" => {
                if let Some(f) = t["audioFile"].as_str().and_then(|id| files.iter().find(|f| f["id"] == json!(id))) {
                    if seen.insert(s(&f["id"])) {
                        out.push(item(f, "clase"));
                    }
                }
            }
            "repaso" => {
                if let Some(f) = latest_audio(&s(&t["temaId"])) {
                    if seen.insert(s(&f["id"])) {
                        out.push(item(f, "repaso"));
                    }
                }
            }
            "flojos" => {
                for id in t["temas"].as_array().cloned().unwrap_or_default() {
                    if let Some(f) = latest_audio(&s(&id)) {
                        if seen.insert(s(&f["id"])) {
                            out.push(item(f, "repaso"));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn pending_audio(j: &Value) -> usize {
    j["tareas"].as_array().map(|a| a.iter().filter(|t| !t["audioArt"].as_str().unwrap_or("").is_empty() && t["audioDone"] != json!(true)).count()).unwrap_or(0)
}

// ---------- rutas ----------
async fn index(Query(q): Query<HashMap<String, String>>) -> Response {
    // Si la página se abre con el token (desde el QR), el manifiesto lo lleva en start_url para que
    // la app de la pantalla de inicio (que tiene su propio almacenamiento) también lo tenga.
    let m = match q.get("k").filter(|k| ct_eq(k, &token())) {
        Some(k) => format!("/manifest.webmanifest?k={}", urlencoding::encode(k)),
        None => "/manifest.webmanifest".into(),
    };
    let html = INDEX.replace("__MANIFEST__", &m);
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], html).into_response()
}
async fn manifest(Query(q): Query<HashMap<String, String>>) -> Response {
    let start = match q.get("k").filter(|k| ct_eq(k, &token())) {
        Some(k) => format!("/?k={}", urlencoding::encode(k)),
        None => "/".into(),
    };
    let m = json!({
        "name": "Cuaderno del opositor", "short_name": "Opositor", "id": "/", "start_url": start, "scope": "/",
        "display": "standalone", "orientation": "portrait", "background_color": "#0b1020", "theme_color": "#0b1020", "lang": "es",
        "icons": [
            { "src": "/icon-192.png", "sizes": "192x192", "type": "image/png" },
            { "src": "/icon-512.png", "sizes": "512x512", "type": "image/png" },
            { "src": "/icon-512.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable" }
        ]
    });
    ([(header::CONTENT_TYPE, "application/manifest+json"), (header::CACHE_CONTROL, "no-cache")], m.to_string()).into_response()
}
fn asset(ct: &'static str, body: &'static [u8]) -> Response {
    ([(header::CONTENT_TYPE, ct), (header::CACHE_CONTROL, "no-cache")], body).into_response()
}

#[derive(Deserialize)]
struct PairReq {
    pin: String,
}
async fn pair(Json(r): Json<PairReq>) -> Response {
    let mut g = pin_slot().lock().unwrap();
    let now = crate::store::now_ms();
    let Some(p) = g.as_mut() else { return bad("Abre «Móvil» en la app del ordenador para ver el PIN.") };
    if p.until < now || p.tries >= 8 {
        *g = None;
        return bad("El PIN ha caducado. Mira el nuevo en la app del ordenador.");
    }
    if !ct_eq(r.pin.trim(), &p.code) {
        p.tries += 1;
        return bad("PIN incorrecto.");
    }
    *g = None;
    Json(json!({ "token": token() })).into_response()
}

async fn hoy(State(app): State<AppHandle>, h: HeaderMap, req: Request) -> Response {
    if !authed(&h, req.uri().query()) {
        return deny();
    }
    let (temas, notes, files, preguntas) = (list(&app, "temas"), list(&app, "notes"), list(&app, "files"), list(&app, "preguntas"));
    let js = sorted_jornadas(&app);
    let t = today();
    let (mut tot, mut done) = (0.0, 0.0);
    for j in &js {
        for tk in j["tareas"].as_array().cloned().unwrap_or_default() {
            let m = tk["min"].as_f64().unwrap_or(0.0);
            tot += m;
            if tk["done"] == json!(true) {
                done += m;
            }
        }
    }
    let hechas = js.iter().filter(|j| j["estado"] == json!("hecha")).count();
    let active = js.iter().find(|j| j["estado"] == json!("activa"));
    let next = js.iter().find(|j| j["estado"] != json!("hecha") && j["estado"] != json!("activa"));
    // Clase: la de la jornada abierta; si no hay ninguna abierta, la de la siguiente (ya preparada).
    let clase_j = active.or(next);
    let clase = clase_j.map(|j| playlist(j, &temas, &files)).unwrap_or_default();
    let fin = crate::agenda::end(&app.state::<crate::AppState>().store.lock().unwrap(), chrono::Local::now().date_naive());
    let late = active.or(next).and_then(|j| NaiveDate::parse_from_str(&s(&j["fecha"]), "%Y-%m-%d").ok()).map(|f| {
        // Los días pospuestos no cuentan como retraso.
        let hoy = NaiveDate::parse_from_str(&t, "%Y-%m-%d").unwrap();
        let free = crate::agenda::free_days(&app.state::<crate::AppState>().store.lock().unwrap());
        (hoy - f).num_days() - free.iter().filter(|d| **d > f && **d <= hoy).count() as i64
    }).unwrap_or(0);
    Json(json!({
        "today": t,
        "readiness": { "pct": if tot > 0.0 { done / tot } else { 0.0 }, "hechas": hechas, "total": js.len(),
                       "fin": fin, "late": late.max(0) },
        "jornada": active.map(|j| jornada_json(j, &temas, &notes, &files)),
        "proxima": next.map(|j| jornada_json(j, &temas, &notes, &files)),
        "clase": { "jornada": clase_j.map(|j| json!({ "id": j["id"], "n": j["n"], "titulo": j["titulo"], "estado": j["estado"], "fecha": j["fecha"] })),
                   "items": clase, "pendientes": clase_j.map(pending_audio).unwrap_or(0) },
        "stats": { "due": preguntas.iter().filter(|q| s(&q["next"]) <= t).count(), "bank": preguntas.len(),
                   "fallos": preguntas.iter().filter(|q| q["ko"].as_u64().unwrap_or(0) > 0 && q["box"].as_u64().unwrap_or(0) <= 2).count() }
    }))
    .into_response()
}

async fn temas(State(app): State<AppHandle>, h: HeaderMap, req: Request) -> Response {
    if !authed(&h, req.uri().query()) {
        return deny();
    }
    let (notes, files, preguntas) = (list(&app, "notes"), list(&app, "files"), list(&app, "preguntas"));
    let mut v = list(&app, "temas");
    v.sort_by_key(|t| t["num"].as_i64().unwrap_or(0));
    let out: Vec<Value> = v
        .iter()
        .map(|t| {
            let id = &t["id"];
            let qs: Vec<&Value> = preguntas.iter().filter(|q| &q["temaId"] == id).collect();
            let (ok, ans) = qs.iter().fold((0u64, 0u64), |(o, a), q| {
                let k = q["ok"].as_u64().unwrap_or(0);
                (o + k, a + k + q["ko"].as_u64().unwrap_or(0))
            });
            json!({ "id": id, "num": t["num"], "tnum": tnum(t), "title": t["title"], "block": t["block"],
                    "notes": notes.iter().filter(|n| &n["temaId"] == id).count(),
                    "media": files.iter().filter(|f| &f["temaId"] == id && f["nlm"] == json!(true)).count(),
                    "bank": qs.len(), "acc": if ans > 0 { json!(ok as f64 / ans as f64) } else { Value::Null } })
        })
        .collect();
    Json(json!(out)).into_response()
}

async fn tema(State(app): State<AppHandle>, Path(id): Path<String>, h: HeaderMap, req: Request) -> Response {
    if !authed(&h, req.uri().query()) {
        return deny();
    }
    let Some(t) = list(&app, "temas").into_iter().find(|t| t["id"] == json!(id)) else { return bad("Tema no encontrado") };
    let mut notes: Vec<Value> = list(&app, "notes").into_iter().filter(|n| n["temaId"] == json!(id)).map(|n| json!({ "id": n["id"], "title": n["title"], "kind": n["kind"], "date": n["date"], "auto": n["auto"] })).collect();
    notes.sort_by(|a, b| s(&b["date"]).cmp(&s(&a["date"])).then(s(&a["title"]).cmp(&s(&b["title"]))));
    let files_all = list(&app, "files");
    let mut files: Vec<Value> = files_all
        .iter()
        .filter(|f| f["temaId"] == json!(id))
        .map(|f| {
            let ext = s(&f["ext"]).to_lowercase();
            let ty = match (f["kind"].as_str(), ext.as_str()) {
                (Some("audio"), _) | (_, "m4a" | "mp3" | "wav" | "aac" | "ogg") => "audio",
                (Some("video"), _) | (_, "mp4" | "mov" | "webm") => "video",
                (Some("mapa"), _) | (_, "png" | "jpg" | "jpeg" | "webp" | "gif") => "img",
                (_, "pdf") => "pdf",
                _ => "file",
            };
            json!({ "id": f["id"], "name": f["name"], "type": ty, "size": f["size"], "date": f["date"] })
        })
        .collect();
    files.sort_by(|a, b| s(&b["date"]).cmp(&s(&a["date"])).then(s(&a["name"]).cmp(&s(&b["name"]))));
    let preguntas = list(&app, "preguntas");
    let qs: Vec<&Value> = preguntas.iter().filter(|q| q["temaId"] == json!(id)).collect();
    let t0 = today();
    Json(json!({
        "id": t["id"], "num": t["num"], "tnum": tnum(&t), "title": t["title"], "block": t["block"],
        "notes": notes, "files": files,
        "bank": qs.len(), "due": qs.iter().filter(|q| s(&q["next"]) <= t0).count()
    }))
    .into_response()
}

async fn note(State(app): State<AppHandle>, Path(id): Path<String>, h: HeaderMap, req: Request) -> Response {
    if !authed(&h, req.uri().query()) {
        return deny();
    }
    match list(&app, "notes").into_iter().find(|n| n["id"] == json!(id)) {
        Some(n) => Json(json!({ "id": n["id"], "title": n["title"], "body": n["body"], "kind": n["kind"], "date": n["date"], "temaId": n["temaId"] })).into_response(),
        None => bad("Apunte no encontrado"),
    }
}

/// Sirve un archivo con soporte de rangos (imprescindible para audio y vídeo en iOS).
async fn file(State(app): State<AppHandle>, Path(id): Path<String>, req: Request) -> Response {
    if !authed(req.headers(), req.uri().query()) {
        return deny();
    }
    let Some(f) = list(&app, "files").into_iter().find(|f| f["id"] == json!(id)) else { return bad("Archivo no encontrado") };
    let rel = s(&f["path"]);
    if rel.is_empty() || rel.contains("..") || rel.contains('/') || rel.contains('\\') {
        return bad("Archivo no válido");
    }
    let path = app.state::<AppState>().files_dir.join(&rel);
    let ext = s(&f["ext"]).to_lowercase();
    let mime = match ext.as_str() {
        "m4a" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    };
    let svc = tower_http::services::ServeFile::new_with_mime(&path, &mime.parse().unwrap());
    match svc.oneshot(req).await {
        Ok(mut r) => {
            let hd = r.headers_mut();
            hd.insert(header::CACHE_CONTROL, "private, max-age=31536000, immutable".parse().unwrap());
            r.map(Body::new).into_response()
        }
        Err(e) => match e {},
    }
}

#[derive(Deserialize)]
struct TaskReq {
    jid: String,
    tid: String,
    done: bool,
}
async fn task(State(app): State<AppHandle>, h: HeaderMap, Json(r): Json<TaskReq>) -> Response {
    if !authed(&h, None) {
        return deny();
    }
    if let Err(e) = engine::set_task(&app, &r.jid, &r.tid, r.done, "movil") {
        return bad(e);
    }
    after_change(&app);
    Json(json!({ "ok": true })).into_response()
}

fn after_change(app: &AppHandle) {
    let a2 = app.clone();
    tauri::async_runtime::spawn(async move {
        engine::tick(&a2).await;
        let _ = crate::gtasks::sync(&a2).await;
    });
}

// ---------- tests ----------
fn qjson(q: &Value, temas: &[Value]) -> Value {
    let tema = temas.iter().find(|t| t["id"] == q["temaId"]);
    json!({ "id": q["id"], "pregunta": q["pregunta"], "opciones": q["opciones"], "correcta": q["correcta"], "explicacion": q["explicacion"],
            "cita": q["cita"], "temaId": q["temaId"], "tnum": tema.map(tnum), "tema": tema.map(|t| s(&t["title"])) })
}
fn shuffled(mut v: Vec<Value>) -> Vec<Value> {
    v.shuffle(&mut rand::thread_rng());
    v
}
/// Igual que en la app de escritorio: primero las que tocan hoy, luego las de caja más baja.
fn pick(pool: Vec<Value>, n: usize, t: &str) -> Vec<Value> {
    let (due, rest): (Vec<Value>, Vec<Value>) = pool.into_iter().partition(|q| s(&q["next"]).as_str() <= t);
    let mut rest = shuffled(rest);
    rest.sort_by_key(|q| q["box"].as_u64().unwrap_or(0));
    let mut out = shuffled(due);
    out.extend(rest);
    out.truncate(n);
    out
}
fn interleave(qs: Vec<Value>) -> Vec<Value> {
    let mut groups: Vec<(String, Vec<Value>)> = vec![];
    for q in qs {
        let k = s(&q["temaId"]);
        match groups.iter_mut().find(|g| g.0 == k) {
            Some(g) => g.1.push(q),
            None => groups.push((k, vec![q])),
        }
    }
    groups.shuffle(&mut rand::thread_rng());
    let mut out = vec![];
    while groups.iter().any(|g| !g.1.is_empty()) {
        for g in groups.iter_mut() {
            if !g.1.is_empty() {
                out.push(g.1.remove(0));
            }
        }
    }
    out
}

async fn test(State(app): State<AppHandle>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    if !authed(&h, None) {
        return deny();
    }
    let temas = list(&app, "temas");
    let all = list(&app, "preguntas");
    let t = today();
    let mut mode = q.get("mode").cloned().unwrap_or_else(|| "repaso".into());
    let mut n: usize = q.get("n").and_then(|x| x.parse().ok()).unwrap_or(20).clamp(1, 200);
    let mut task: Value = Value::Null;
    let mut tema_id = q.get("tema").cloned().unwrap_or_default();
    let mut jid = String::new();
    let mut mins: u64 = 0;
    // Si viene de una tarea de la jornada, la tarea manda (como en el escritorio).
    if let (Some(j), Some(tid)) = (q.get("jid"), q.get("tid")) {
        let js = sorted_jornadas(&app);
        let Some(jj) = js.iter().find(|x| &s(&x["id"]) == j) else { return bad("Jornada no encontrada") };
        let Some(tk) = jj["tareas"].as_array().and_then(|a| a.iter().find(|x| &s(&x["id"]) == tid)).cloned() else { return bad("Tarea no encontrada") };
        jid = j.clone();
        task = json!({ "jid": j, "tid": tid });
        match tk["tipo"].as_str().unwrap_or("") {
            "test" => { mode = "jornada".into(); n = tk["n"].as_u64().unwrap_or(30) as usize; }
            "testtema" => { mode = "tema".into(); n = tk["n"].as_u64().unwrap_or(20) as usize; tema_id = s(&tk["temaId"]); }
            "mixto" => { mode = "mixto".into(); n = tk["n"].as_u64().unwrap_or(20) as usize; }
            "fallos" => { mode = "fallos".into(); n = 30; }
            "simulacro" => { mode = "simulacro".into(); n = tk["n"].as_u64().unwrap_or(100) as usize; mins = tk["mins"].as_u64().unwrap_or(90); }
            _ => return bad("Esta tarea no es un test"),
        }
    }
    let (title, qs): (String, Vec<Value>) = match mode.as_str() {
        "jornada" => {
            let mine = shuffled(all.iter().filter(|x| s(&x["jornadaId"]) == jid).cloned().collect());
            let rest = pick(all.iter().filter(|x| s(&x["jornadaId"]) != jid && s(&x["next"]) <= t).cloned().collect(), n.saturating_sub(mine.len()), &t);
            let mut v: Vec<Value> = mine.into_iter().take(n).collect();
            v.extend(rest);
            v.truncate(n);
            ("Test del día".into(), interleave(v))
        }
        "tema" => {
            let Some(tm) = temas.iter().find(|x| s(&x["id"]) == tema_id) else { return bad("Elige un tema") };
            (format!("Test {} · {}", tnum(tm), s(&tm["title"])), shuffled(pick(all.iter().filter(|x| s(&x["temaId"]) == tema_id).cloned().collect(), n, &t)))
        }
        "mixto" => {
            let started: Vec<String> = temas.iter().filter(|x| x["status"].as_str().unwrap_or("pendiente") != "pendiente").map(|x| s(&x["id"])).collect();
            let pool = all.iter().filter(|x| started.contains(&s(&x["temaId"])) || s(&x["next"]) <= t).cloned().collect();
            ("Test mezclado".into(), interleave(pick(pool, n, &t)))
        }
        "fallos" => ("Banco de fallos".into(), interleave(shuffled(all.iter().filter(|x| x["ko"].as_u64().unwrap_or(0) > 0 && x["box"].as_u64().unwrap_or(0) <= 2).cloned().collect()).into_iter().take(n).collect())),
        "simulacro" => (format!("Simulacro de {n} preguntas"), interleave(shuffled(all.clone()).into_iter().take(n).collect())),
        _ => {
            mode = "repaso".into();
            ("Preguntas que tocan hoy".into(), interleave(pick(all.iter().filter(|x| s(&x["next"]) <= t).cloned().collect(), n, &t)))
        }
    };
    if qs.is_empty() {
        return bad(match mode.as_str() {
            "fallos" => "No tienes fallos pendientes. ¡Bien!",
            "jornada" => "Aún no hay preguntas para hoy: la IA local las está preparando.",
            _ => "No hay preguntas para este test todavía.",
        });
    }
    let exam = mode == "simulacro";
    let limit = if exam { if mins > 0 { mins } else { (qs.len() as f64 * 0.9).round() as u64 } } else { 0 };
    Json(json!({ "mode": mode, "title": title, "task": task, "exam": exam, "limit": limit,
                 "questions": qs.iter().map(|x| qjson(x, &temas)).collect::<Vec<_>>() }))
    .into_response()
}

#[derive(Deserialize)]
struct Answer {
    id: String,
    k: Option<i64>,
    date: Option<String>,
}
#[derive(Deserialize)]
struct Finish {
    mode: String,
    mins: Option<i64>,
    date: Option<String>,
    task: Option<Value>,
    ids: Vec<String>,
    ans: Vec<Option<i64>>,
}
#[derive(Deserialize)]
struct AnswersReq {
    #[serde(default)]
    answers: Vec<Answer>,
    finish: Option<Finish>,
}

/// Corrige respuestas (Leitner, igual que el escritorio) y, al terminar, guarda el test y marca la tarea.
async fn answers(State(app): State<AppHandle>, h: HeaderMap, Json(r): Json<AnswersReq>) -> Response {
    if !authed(&h, None) {
        return deny();
    }
    let st = app.state::<AppState>();
    let mut task_to_mark: Option<(String, String)> = None;
    {
        let mut store = st.store.lock().unwrap();
        for a in &r.answers {
            let d = a.date.clone().filter(|d| valid_date(d)).unwrap_or_else(today);
            let Some(q) = store.data.lists.get("preguntas").and_then(|l| l.iter().find(|q| q["id"] == json!(a.id))).cloned() else { continue };
            let ok = a.k.is_some() && a.k == q["correcta"].as_i64();
            let bx = if ok { (q["box"].as_i64().unwrap_or(0) + 1).min(5) } else { 0 };
            let mut nq = q.clone();
            nq["box"] = json!(bx);
            nq["next"] = json!(add_days(&d, if ok { BOX_DAYS[bx as usize] } else { 1 }));
            nq["ok"] = json!(q["ok"].as_i64().unwrap_or(0) + ok as i64);
            nq["ko"] = json!(q["ko"].as_i64().unwrap_or(0) + (!ok) as i64);
            nq["last"] = json!(d);
            let _ = store.upsert("preguntas", nq);
        }
        if let Some(f) = &r.finish {
            let d = f.date.clone().filter(|d| valid_date(d)).unwrap_or_else(today);
            let qs: Vec<Value> = f.ids.iter().filter_map(|id| store.data.lists.get("preguntas").and_then(|l| l.iter().find(|q| q["id"] == json!(id))).cloned()).collect();
            let mut per: serde_json::Map<String, Value> = Default::default();
            let mut ok_n = 0;
            for (i, id) in f.ids.iter().enumerate() {
                let Some(q) = qs.iter().find(|q| q["id"] == json!(id)) else { continue };
                let good = f.ans.get(i).copied().flatten().is_some_and(|k| Some(k) == q["correcta"].as_i64());
                ok_n += good as i64;
                let e = per.entry(s(&q["temaId"])).or_insert(json!([0, 0]));
                e[1] = json!(e[1].as_i64().unwrap_or(0) + 1);
                if good {
                    e[0] = json!(e[0].as_i64().unwrap_or(0) + 1);
                }
            }
            let mins = f.mins.unwrap_or(1).max(1);
            let single = if per.len() == 1 { per.keys().next().cloned().unwrap_or_default() } else { String::new() };
            let ts = crate::store::now_ms();
            let _ = store.upsert("tests", json!({ "date": d, "mode": f.mode, "n": qs.len(), "ok": ok_n, "mins": mins, "per": per, "ts": ts, "from": "movil" }));
            let _ = store.upsert("sessions", json!({ "date": d, "minutes": mins, "temaId": single, "kind": "test", "ts": ts }));
            if let Some(t) = &f.task {
                task_to_mark = Some((s(&t["jid"]), s(&t["tid"])));
            }
        }
        if let Err(e) = store.persist() {
            return bad(e);
        }
    }
    let _ = app.emit("data-changed", ());
    let mut marked = false;
    if let Some((jid, tid)) = task_to_mark {
        marked = engine::set_task(&app, &jid, &tid, true, "movil").is_ok();
        after_change(&app);
    }
    Json(json!({ "ok": true, "taskDone": marked })).into_response()
}

#[derive(Deserialize)]
struct RecallReq {
    #[serde(rename = "temaId")]
    tema_id: String,
    text: String,
    jid: Option<String>,
    tid: Option<String>,
}
async fn recall(State(app): State<AppHandle>, h: HeaderMap, Json(r): Json<RecallReq>) -> Response {
    if !authed(&h, None) {
        return deny();
    }
    match crate::temario_recall(app.clone(), r.tema_id.clone(), r.text).await {
        Ok(md) => {
            let mut marked = false;
            if let (Some(jid), Some(tid)) = (r.jid, r.tid) {
                let ok_task = sorted_jornadas(&app).iter().find(|j| s(&j["id"]) == jid).and_then(|j| j["tareas"].as_array().and_then(|a| a.iter().find(|t| s(&t["id"]) == tid).cloned())).map(|t| s(&t["temaId"]) == r.tema_id && t["tipo"] == json!("recall")).unwrap_or(false);
                if ok_task {
                    marked = engine::set_task(&app, &jid, &tid, true, "movil").is_ok();
                    after_change(&app);
                }
            }
            Json(json!({ "md": md, "taskDone": marked })).into_response()
        }
        Err(e) => bad(e),
    }
}

async fn ping(h: HeaderMap) -> Response {
    Json(json!({ "ok": true, "paired": authed(&h, None) })).into_response()
}

pub fn router(app: AppHandle) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/manifest.webmanifest", get(manifest))
        .route("/app.js", get(|| async { asset("text/javascript; charset=utf-8", APP_JS.as_bytes()) }))
        .route("/app.css", get(|| async { asset("text/css; charset=utf-8", APP_CSS.as_bytes()) }))
        .route("/sw.js", get(|| async { asset("text/javascript; charset=utf-8", SW_JS.as_bytes()) }))
        .route("/icon-180.png", get(|| async { asset("image/png", ICON_180) }))
        .route("/apple-touch-icon.png", get(|| async { asset("image/png", ICON_180) }))
        .route("/icon-192.png", get(|| async { asset("image/png", ICON_192) }))
        .route("/icon-512.png", get(|| async { asset("image/png", ICON_512) }))
        .route("/api/ping", get(ping))
        .route("/api/pair", post(pair))
        .route("/api/hoy", get(hoy))
        .route("/api/temas", get(temas))
        .route("/api/tema/{id}", get(tema))
        .route("/api/note/{id}", get(note))
        .route("/api/file/{id}", get(file))
        .route("/api/task", post(task))
        .route("/api/test", get(test))
        .route("/api/answers", post(answers))
        .route("/api/recall", post(recall))
        .layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024))
        .with_state(app)
}

// ---------- Tailscale ----------
#[derive(Clone, Default, serde::Serialize)]
pub struct TsState {
    pub installed: bool,
    pub backend: String,
    pub dns: String,
    pub https: bool,
    pub serving: bool,
    pub enable_url: String,
    pub error: String,
}
fn ts_state() -> &'static Mutex<TsState> {
    static S: OnceLock<Mutex<TsState>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(TsState::default()))
}

async fn ts(args: &[&str], secs: u64) -> Result<(bool, String), String> {
    let mut cmd = tokio::process::Command::new(TS_EXE);
    cmd.args(args).kill_on_drop(true).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    match tokio::time::timeout(Duration::from_secs(secs), child.wait_with_output()).await {
        Ok(Ok(o)) => Ok((o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("timeout".into()),
    }
}

fn find_url(text: &str) -> String {
    text.split_whitespace().find(|w| w.starts_with("https://login.tailscale.com/")).unwrap_or("").to_string()
}

/// Comprueba Tailscale y, si hay sesión, publica el servidor con `tailscale serve` (HTTPS, solo en tu red privada).
async fn ts_check() {
    let mut st = TsState { installed: std::path::Path::new(TS_EXE).exists(), ..Default::default() };
    if st.installed {
        match ts(&["status", "--json"], 15).await {
            Ok((_, out)) => {
                let v: Value = serde_json::from_str(out.trim_start_matches(|c| c != '{')).unwrap_or(Value::Null);
                st.backend = s(&v["BackendState"]);
                st.dns = s(&v["Self"]["DNSName"]).trim_end_matches('.').to_string();
                st.https = v["CertDomains"].as_array().map(|a| !a.is_empty()).unwrap_or(false);
            }
            Err(e) => st.error = format!("tailscale status: {e}"),
        }
        if st.backend == "Running" {
            let serving = |out: &str| out.contains(&format!("127.0.0.1:{PORT}")) || out.contains(&format!("localhost:{PORT}"));
            let cur = ts(&["serve", "status", "--json"], 15).await.map(|x| x.1).unwrap_or_default();
            st.serving = serving(&cur);
            if !st.serving {
                let target = format!("http://127.0.0.1:{PORT}");
                match ts(&["serve", "--bg", "--yes", &target], 25).await {
                    Ok((ok, out)) => {
                        st.enable_url = find_url(&out);
                        if !ok && st.enable_url.is_empty() {
                            st.error = out.trim().chars().take(300).collect();
                        }
                    }
                    Err(e) => st.error = format!("tailscale serve: {e}"),
                }
                let cur = ts(&["serve", "status", "--json"], 15).await.map(|x| x.1).unwrap_or_default();
                st.serving = serving(&cur);
                if st.serving {
                    st.enable_url.clear();
                    st.error.clear();
                }
            }
        }
    }
    *ts_state().lock().unwrap() = st;
}

/// Arranca el servidor y la vigilancia de Tailscale.
pub fn start(app: &AppHandle) {
    let a2 = app.clone();
    tauri::async_runtime::spawn(async move {
        match tokio::net::TcpListener::bind(("127.0.0.1", PORT)).await {
            Ok(l) => {
                if let Err(e) = axum::serve(l, router(a2)).await {
                    eprintln!("servidor móvil: {e}");
                }
            }
            Err(e) => {
                ts_state().lock().unwrap().error = format!("No se pudo abrir el puerto {PORT}: {e}");
            }
        }
    });
    tauri::async_runtime::spawn(async move {
        loop {
            ts_check().await;
            tokio::time::sleep(Duration::from_secs(120)).await;
        }
    });
}

// ---------- comandos para la app de escritorio ----------
#[tauri::command]
pub async fn mobile_info(refresh: Option<bool>) -> Value {
    if refresh.unwrap_or(false) {
        ts_check().await;
    }
    let st = ts_state().lock().unwrap().clone();
    let (pin, until) = current_pin();
    let url = if st.serving && !st.dns.is_empty() { format!("https://{}/", st.dns) } else { String::new() };
    let qr = if url.is_empty() {
        String::new()
    } else {
        let link = format!("{url}?k={}", token());
        qrcode::QrCode::new(link.as_bytes()).map(|c| c.render::<qrcode::render::svg::Color>().min_dimensions(220, 220).quiet_zone(true).build()).unwrap_or_default()
    };
    json!({ "url": url, "qr": qr, "pin": pin, "pinUntil": until, "port": PORT, "ts": st })
}

/// Desconecta todos los móviles emparejados (nuevo token).
#[tauri::command]
pub fn mobile_reset() -> Result<(), String> {
    crate::google::secret_del(TOKEN_KEY);
    let _ = token();
    *pin_slot().lock().unwrap() = None;
    Ok(())
}

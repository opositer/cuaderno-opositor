//! Google Calendar: conexión OAuth (app de escritorio, redirección a 127.0.0.1 + PKCE)
//! y sincronización en los dos sentidos de dos calendarios propios de la app:
//! "Oposiciones" (eventos) y "Oposiciones · Apuntes" (cada apunte es un evento de día completo).
//! Además lee, sin modificarlo, el calendario principal para mostrarlo en la app.

use crate::store::{e2s, new_id, now_ms};
use crate::AppState;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, Duration as CDuration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use reqwest::Method;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const API: &str = "https://www.googleapis.com/calendar/v3";
// Mínimos permisos: crear y gestionar SOLO los calendarios que crea la app,
// leer los eventos del resto (para verlos en el calendario de la app)
// y en Drive crear carpetas y archivos propios (drive.file: solo ve lo que crea la app).
const SCOPES: &str = "https://www.googleapis.com/auth/calendar.app.created https://www.googleapis.com/auth/calendar.events.readonly https://www.googleapis.com/auth/drive.file https://www.googleapis.com/auth/tasks";
pub const DRIVE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
const SERVICE: &str = "io.github.cuaderno-opositor";

// ---------- secretos en el Administrador de credenciales de Windows ----------
fn entry(name: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, name).ok()
}
pub fn secret_get(name: &str) -> Option<String> {
    entry(name)?.get_password().ok().filter(|s| !s.is_empty())
}
pub fn secret_set(name: &str, v: &str) -> Result<(), String> {
    entry(name).ok_or("No se pudo abrir el almacén de credenciales")?.set_password(v).map_err(e2s)
}
pub fn secret_del(name: &str) {
    if let Some(e) = entry(name) {
        let _ = e.delete_credential();
    }
}

fn rand_b64(n: usize) -> String {
    let bytes: Vec<u8> = (0..n).map(|_| rand::random::<u8>()).collect();
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn connected() -> bool {
    secret_get("google_refresh").is_some()
}

// ---------- OAuth ----------
pub async fn connect(app: &AppHandle) -> Result<(), String> {
    let st = app.state::<AppState>();
    let client_id = st.store.lock().unwrap().data.google.client_id.clone();
    let secret = secret_get("google_client_secret").unwrap_or_default();
    if client_id.is_empty() || secret.is_empty() {
        return Err("Primero pega el ID de cliente y el secreto de Google en Ajustes.".into());
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(e2s)?;
    let port = listener.local_addr().map_err(e2s)?.port();
    let redirect = format!("http://127.0.0.1:{port}");
    let verifier = rand_b64(48);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = rand_b64(16);
    let url = format!(
        "{AUTH_URL}?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}&access_type=offline&prompt=consent",
        urlencoding::encode(&client_id),
        urlencoding::encode(&redirect),
        urlencoding::encode(SCOPES)
    );
    *st.auth_url.lock().unwrap() = Some(url.clone());
    let _ = app.emit("google-auth-url", url.clone());
    // CUADERNO_NO_BROWSER=1: no abre el navegador (el enlace se copia desde Ajustes).
    if std::env::var("CUADERNO_NO_BROWSER").is_err() {
        if let Err(e) = open::that(&url) {
            eprintln!("No se pudo abrir el navegador: {e}");
        }
    }
    let code = tokio::time::timeout(Duration::from_secs(300), wait_code(&listener, &state)).await;
    *st.auth_url.lock().unwrap() = None;
    let code = code.map_err(|_| "Se agotó el tiempo para autorizar en el navegador (5 minutos).".to_string())??;
    let res: Value = st
        .http
        .post(TOKEN_URL)
        .form(&[
            ("code", code.as_str()),
            ("client_id", client_id.as_str()),
            ("client_secret", secret.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("grant_type", "authorization_code"),
            ("code_verifier", verifier.as_str()),
        ])
        .send()
        .await
        .map_err(e2s)?
        .json()
        .await
        .map_err(e2s)?;
    let refresh = res["refresh_token"]
        .as_str()
        .ok_or_else(|| format!("Google no devolvió un token: {}", res["error_description"].as_str().or(res["error"].as_str()).unwrap_or("respuesta inesperada")))?;
    secret_set("google_refresh", refresh)?;
    {
        // Google deja desmarcar permisos al aceptar: se guarda qué se concedió de verdad.
        let mut s = st.store.lock().unwrap();
        s.data.google.scopes = res["scope"].as_str().unwrap_or("").to_string();
        let _ = s.persist();
    }
    if let (Some(a), Some(exp)) = (res["access_token"].as_str(), res["expires_in"].as_u64()) {
        *st.gtoken.lock().await = Some((a.to_string(), Instant::now() + Duration::from_secs(exp.saturating_sub(60))));
    }
    Ok(())
}

async fn wait_code(listener: &tokio::net::TcpListener, state: &str) -> Result<String, String> {
    loop {
        let (mut sock, _) = listener.accept().await.map_err(e2s)?;
        let mut buf = vec![0u8; 16384];
        let n = sock.read(&mut buf).await.unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]).to_string();
        let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("");
        let q = path.split_once('?').map(|x| x.1).unwrap_or("");
        let p: HashMap<String, String> = q
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .map(|(k, v)| (k.to_string(), urlencoding::decode(&v.replace('+', " ")).map(|c| c.into_owned()).unwrap_or_default()))
            .collect();
        let ok = p.get("state").map(String::as_str) == Some(state) && p.contains_key("code");
        let msg = if ok {
            "Listo. Ya puedes cerrar esta pestaña y volver al Cuaderno del opositor."
        } else if p.contains_key("error") {
            "No se concedió el acceso. Vuelve a la app e inténtalo de nuevo."
        } else {
            ""
        };
        let body = format!("<!DOCTYPE html><meta charset=utf-8><title>Cuaderno del opositor</title><body style=\"font:20px system-ui;padding:48px\">{msg}</body>");
        let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
        let _ = sock.write_all(resp.as_bytes()).await;
        let _ = sock.shutdown().await;
        if ok {
            return Ok(p["code"].clone());
        }
        if let Some(e) = p.get("error") {
            return Err(format!("Google rechazó el acceso ({e})."));
        }
    }
}

pub async fn disconnect(app: &AppHandle) {
    let st = app.state::<AppState>();
    if let Some(r) = secret_get("google_refresh") {
        let _ = st.http.post(REVOKE_URL).form(&[("token", r.as_str())]).send().await;
    }
    secret_del("google_refresh");
    *st.gtoken.lock().await = None;
    let mut s = st.store.lock().unwrap();
    let g = &mut s.data.google;
    g.events_cal = None;
    g.notes_cal = None;
    g.tasks_list = None;
    g.sync_tokens.clear();
    g.last_sync = None;
    g.last_error = None;
    g.scopes.clear();
    // Las carpetas y documentos de Drive se conservan: si vuelves a conectar la misma cuenta, se reutilizan.
    // Lo local se conserva; se olvidan los vínculos con Google y lo pendiente de borrar.
    for l in ["events", "notes"] {
        if let Some(arr) = s.data.lists.get_mut(l) {
            arr.retain(|x| x["_deleted"] != json!(true));
            for it in arr.iter_mut() {
                if let Some(o) = it.as_object_mut() {
                    o.remove("gId");
                    o.remove("_gUpdated");
                    o.insert("_dirty".into(), json!(true));
                }
            }
        }
    }
    let _ = s.persist();
}

pub async fn token(app: &AppHandle) -> Result<String, String> {
    let st = app.state::<AppState>();
    let mut g = st.gtoken.lock().await;
    if let Some((t, exp)) = g.as_ref() {
        if Instant::now() < *exp {
            return Ok(t.clone());
        }
    }
    let refresh = secret_get("google_refresh").ok_or("Google no está conectado.")?;
    let client_id = st.store.lock().unwrap().data.google.client_id.clone();
    let secret = secret_get("google_client_secret").unwrap_or_default();
    let res: Value = st
        .http
        .post(TOKEN_URL)
        .form(&[("client_id", client_id.as_str()), ("client_secret", secret.as_str()), ("refresh_token", refresh.as_str()), ("grant_type", "refresh_token")])
        .send()
        .await
        .map_err(e2s)?
        .json()
        .await
        .map_err(e2s)?;
    if res["error"] == json!("invalid_grant") {
        secret_del("google_refresh");
        return Err("El permiso de Google ha caducado o se retiró. Vuelve a conectar en Ajustes.".into());
    }
    let t = res["access_token"].as_str().ok_or_else(|| format!("No se pudo renovar el acceso a Google: {}", res["error"]))?.to_string();
    let exp = res["expires_in"].as_u64().unwrap_or(3600);
    *g = Some((t.clone(), Instant::now() + Duration::from_secs(exp.saturating_sub(60))));
    Ok(t)
}

pub async fn api(app: &AppHandle, method: Method, url: &str, body: Option<&Value>) -> Result<(u16, Value), String> {
    let tok = token(app).await?;
    let st = app.state::<AppState>();
    let mut rb = st.http.request(method, url).bearer_auth(tok);
    if let Some(b) = body {
        rb = rb.json(b);
    }
    let r = rb.send().await.map_err(|e| format!("Sin conexión con Google: {e}"))?;
    let code = r.status().as_u16();
    let txt = r.text().await.unwrap_or_default();
    let v = if txt.is_empty() { Value::Null } else { serde_json::from_str(&txt).unwrap_or(Value::String(txt)) };
    Ok((code, v))
}

pub fn api_err(what: &str, code: u16, v: &Value) -> String {
    let m = v["error"]["message"].as_str().unwrap_or("");
    format!("{what} ({code}) {m}").trim().to_string()
}

async fn ensure_calendar(app: &AppHandle, which: &str, summary: &str) -> Result<String, String> {
    let st = app.state::<AppState>();
    let existing = {
        let s = st.store.lock().unwrap();
        if which == "events" { s.data.google.events_cal.clone() } else { s.data.google.notes_cal.clone() }
    };
    if let Some(id) = existing {
        let (code, _) = api(app, Method::GET, &format!("{API}/calendars/{}", urlencoding::encode(&id)), None).await?;
        if code < 300 {
            return Ok(id);
        }
        if code != 404 && code != 410 {
            return Err(api_err("No se pudo abrir el calendario", code, &Value::Null));
        }
    }
    let (code, v) = api(app, Method::POST, &format!("{API}/calendars"), Some(&json!({ "summary": summary, "description": "Creado por Cuaderno del opositor" }))).await?;
    if code >= 300 {
        return Err(api_err("No se pudo crear el calendario en Google", code, &v));
    }
    let id = v["id"].as_str().ok_or("Google no devolvió el calendario")?.to_string();
    let mut s = st.store.lock().unwrap();
    if which == "events" {
        s.data.google.events_cal = Some(id.clone());
    } else {
        s.data.google.notes_cal = Some(id.clone());
    }
    s.data.google.sync_tokens.remove(which);
    // Calendario nuevo: todo lo local se vuelve a subir.
    if let Some(arr) = s.data.lists.get_mut(which) {
        arr.retain(|x| x["_deleted"] != json!(true));
        for it in arr.iter_mut() {
            if let Some(o) = it.as_object_mut() {
                o.remove("gId");
                o.remove("_gUpdated");
                o.insert("_dirty".into(), json!(true));
            }
        }
    }
    let _ = s.persist();
    Ok(id)
}

// ---------- conversión entre la app y Google ----------
fn sv(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn local_dt(date: &str, time: &str) -> Option<DateTime<Local>> {
    let d = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let t = NaiveTime::parse_from_str(time, "%H:%M").ok()?;
    Local.from_local_datetime(&NaiveDateTime::new(d, t)).earliest()
}

fn next_day(date: &str) -> String {
    NaiveDate::parse_from_str(date, "%Y-%m-%d").map(|d| (d + CDuration::days(1)).format("%Y-%m-%d").to_string()).unwrap_or_else(|_| date.to_string())
}

fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

const COLORS: &[(&str, &str)] = &[("estudio", "9"), ("repaso", "11"), ("simulacro", "7"), ("academia", "8"), ("descanso", "10"), ("otro", "5")];

fn to_google(list: &str, it: &Value) -> Value {
    let mut date = sv(&it["date"]);
    if NaiveDate::parse_from_str(&date, "%Y-%m-%d").is_err() {
        date = today();
    }
    if list == "notes" {
        return json!({
            "summary": if sv(&it["title"]).is_empty() { "Apuntes".to_string() } else { sv(&it["title"]) },
            "description": sv(&it["body"]),
            "start": { "date": date }, "end": { "date": next_day(&date) },
            "transparency": "transparent",
            "extendedProperties": { "private": { "cuaderno": "1", "temaId": sv(&it["temaId"]) } }
        });
    }
    let kind = { let k = sv(&it["kind"]); if k.is_empty() { "otro".to_string() } else { k } };
    let color = COLORS.iter().find(|(k, _)| *k == kind).map(|x| x.1).unwrap_or("5");
    let dur = it["dur"].as_f64().filter(|d| *d > 0.0).unwrap_or(60.0) as i64;
    let (start, end) = match local_dt(&date, &sv(&it["time"])) {
        Some(st) => (json!({ "dateTime": st.to_rfc3339() }), json!({ "dateTime": (st + CDuration::minutes(dur)).to_rfc3339() })),
        None => (json!({ "date": date }), json!({ "date": next_day(&date) })),
    };
    json!({
        "summary": sv(&it["title"]),
        "description": sv(&it["notes"]),
        "start": start, "end": end,
        "colorId": color,
        "extendedProperties": { "private": {
            "cuaderno": "1", "kind": kind, "temaId": sv(&it["temaId"]),
            "jornadaId": sv(&it["jornadaId"]), "planDate": sv(&it["planDate"]),
            "done": if it["done"] == json!(true) { "1" } else { "0" },
            "dur": dur.to_string()
        } }
    })
}

/// Google a veces guarda la descripción como HTML: se pasa a texto plano.
fn strip_html(x: &str) -> String {
    if !x.contains('<') && !x.contains('&') {
        return x.to_string();
    }
    let x = x.replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n").replace("</p>", "\n").replace("</li>", "\n");
    let mut out = String::new();
    let mut tag = false;
    for c in x.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&").trim().to_string()
}

fn when(ev: &Value) -> (String, String, i64) {
    if let Some(dt) = ev["start"]["dateTime"].as_str().and_then(|x| DateTime::parse_from_rfc3339(x).ok()) {
        let st = dt.with_timezone(&Local);
        let dur = ev["end"]["dateTime"].as_str().and_then(|x| DateTime::parse_from_rfc3339(x).ok()).map(|e| (e.with_timezone(&Local) - st).num_minutes()).unwrap_or(60);
        return (st.format("%Y-%m-%d").to_string(), st.format("%H:%M").to_string(), dur);
    }
    (ev["start"]["date"].as_str().unwrap_or("").to_string(), String::new(), 0)
}

fn from_google(list: &str, ev: &Value) -> Value {
    let p = &ev["extendedProperties"]["private"];
    let (date, time, dur) = when(ev);
    let title = ev["summary"].as_str().unwrap_or("(sin título)").to_string();
    let desc = strip_html(ev["description"].as_str().unwrap_or(""));
    if list == "notes" {
        return json!({ "title": title, "body": desc, "date": date, "temaId": sv(&p["temaId"]) });
    }
    let kind = p["kind"].as_str().filter(|k| COLORS.iter().any(|c| c.0 == *k)).unwrap_or("otro");
    let mut out = json!({
        "title": title, "notes": desc, "date": date, "time": time,
        "dur": if time.is_empty() { Value::Null } else { json!(dur) },
        "kind": kind, "temaId": sv(&p["temaId"]), "done": p["done"] == json!("1")
    });
    // Vínculo con la jornada del plan (por si el evento se vuelve a leer de cero).
    for k in ["jornadaId", "planDate"] {
        if let Some(v) = p[k].as_str().filter(|v| !v.is_empty()) {
            out[k] = json!(v);
        }
    }
    out
}

/// Último día que ocupa un evento (los de varios días bloquean todos ellos).
fn last_day(ev: &Value) -> String {
    if let Some(d) = ev["end"]["date"].as_str().and_then(|x| NaiveDate::parse_from_str(x, "%Y-%m-%d").ok()) {
        return (d - CDuration::days(1)).format("%Y-%m-%d").to_string();
    }
    ev["end"]["dateTime"].as_str().and_then(|x| DateTime::parse_from_rfc3339(x).ok())
        .map(|d| (d.with_timezone(&Local) - CDuration::minutes(1)).format("%Y-%m-%d").to_string()).unwrap_or_default()
}

fn ms_of(rfc: &str) -> i64 {
    DateTime::parse_from_rfc3339(rfc).map(|d| d.timestamp_millis()).unwrap_or(0)
}

// ---------- sincronización ----------
#[derive(serde::Serialize, Default)]
pub struct Report {
    pub subidos: u32,
    pub recibidos: u32,
    pub errores: Vec<String>,
}

pub async fn sync(app: &AppHandle) -> Result<Report, String> {
    let st = app.state::<AppState>();
    let _guard = st.sync_lock.lock().await;
    let mut rep = Report::default();
    let res = sync_inner(app, &mut rep).await;
    {
        let mut s = st.store.lock().unwrap();
        s.data.google.last_error = match &res {
            Err(e) => Some(e.clone()),
            Ok(_) if !rep.errores.is_empty() => Some(rep.errores.join(" · ")),
            Ok(_) => None,
        };
        if res.is_ok() {
            s.data.google.last_sync = Some(Local::now().to_rfc3339());
        }
        let _ = s.persist();
    }
    let _ = app.emit("data-changed", ());
    res.map(|_| rep)
}

async fn sync_inner(app: &AppHandle, rep: &mut Report) -> Result<(), String> {
    let ev_cal = ensure_calendar(app, "events", "Oposiciones").await?;
    let nt_cal = ensure_calendar(app, "notes", "Oposiciones · Apuntes").await?;
    for (list, cal) in [("events", ev_cal), ("notes", nt_cal)] {
        if list == "events" {
            // Primero se lee Google: si allí se movió una jornada, el plan se ajusta antes de subir nada.
            pull(app, list, &cal, rep).await?;
            crate::agenda::update(app);
        }
        push(app, list, &cal, rep).await?;
        pull(app, list, &cal, rep).await?;
    }
    if let Err(e) = fetch_primary(app).await {
        rep.errores.push(e);
    }
    let has_drive = app.state::<AppState>().store.lock().unwrap().data.google.scopes.contains(DRIVE_SCOPE);
    if has_drive {
        if let Err(e) = crate::drive::sync(app, rep).await {
            rep.errores.push(e);
        }
    }
    if let Err(e) = crate::gtasks::sync(app).await {
        rep.errores.push(e);
    }
    Ok(())
}

async fn push(app: &AppHandle, list: &str, cal: &str, rep: &mut Report) -> Result<(), String> {
    let st = app.state::<AppState>();
    let dirty: Vec<Value> = {
        let s = st.store.lock().unwrap();
        s.data.lists.get(list).map(|a| a.iter().filter(|x| x["_dirty"] == json!(true) && x["auto"] != json!(true)).cloned().collect()).unwrap_or_default()
    };
    // Los resúmenes y esquemas automáticos van a Drive, no al calendario.
    if list == "notes" {
        let mut s = st.store.lock().unwrap();
        if let Some(a) = s.data.lists.get_mut("notes") {
            for x in a.iter_mut().filter(|x| x["auto"] == json!(true) && x["_dirty"] == json!(true)) {
                if x["_deleted"] != json!(true) || x["gId"].is_null() {
                    x["_dirty"] = json!(false);
                }
            }
            a.retain(|x| !(x["auto"] == json!(true) && x["_deleted"] == json!(true) && x["gId"].is_null()));
        }
    }
    let base = format!("{API}/calendars/{}/events", urlencoding::encode(cal));
    for it in dirty {
        let id = sv(&it["id"]);
        let gid = it["gId"].as_str().map(String::from);
        if it["_deleted"] == json!(true) {
            if let Some(g) = &gid {
                let (code, v) = api(app, Method::DELETE, &format!("{base}/{}", urlencoding::encode(g)), None).await?;
                if code >= 300 && code != 404 && code != 410 {
                    rep.errores.push(api_err("No se pudo borrar en Google", code, &v));
                    continue;
                }
            }
            let mut s = st.store.lock().unwrap();
            if let Some(arr) = s.data.lists.get_mut(list) {
                arr.retain(|x| !(x["id"] == json!(id) && x["_deleted"] == json!(true)));
            }
            rep.subidos += 1;
            continue;
        }
        let body = to_google(list, &it);
        let (mut code, mut v) = match &gid {
            Some(g) => api(app, Method::PUT, &format!("{base}/{}", urlencoding::encode(g)), Some(&body)).await?,
            None => api(app, Method::POST, &base, Some(&body)).await?,
        };
        if gid.is_some() && (code == 404 || code == 410) {
            (code, v) = api(app, Method::POST, &base, Some(&body)).await?;
        }
        if code >= 300 {
            rep.errores.push(api_err(&format!("No se pudo subir «{}»", sv(&it["title"])), code, &v));
            continue;
        }
        let mut s = st.store.lock().unwrap();
        if let Some(cur) = s.data.lists.get_mut(list).and_then(|a| a.iter_mut().find(|x| x["id"] == json!(id))) {
            cur["gId"] = v["id"].clone();
            cur["_gUpdated"] = v["updated"].clone();
            // Si se editó mientras subíamos, se queda pendiente para la próxima vez.
            if cur["updated"] == it["updated"] {
                cur["_dirty"] = json!(false);
            }
        }
        rep.subidos += 1;
    }
    Ok(())
}

async fn pull(app: &AppHandle, list: &str, cal: &str, rep: &mut Report) -> Result<(), String> {
    let st = app.state::<AppState>();
    let base = format!("{API}/calendars/{}/events", urlencoding::encode(cal));
    let mut sync_token = st.store.lock().unwrap().data.google.sync_tokens.get(list).cloned();
    let mut items: Vec<Value> = vec![];
    let mut page: Option<String> = None;
    let next_sync: Option<String>;
    let mut pages = 0;
    loop {
        let mut url = format!("{base}?maxResults=250&showDeleted=true&singleEvents=true");
        if let Some(t) = &sync_token {
            url += &format!("&syncToken={}", urlencoding::encode(t));
        }
        if let Some(p) = &page {
            url += &format!("&pageToken={}", urlencoding::encode(p));
        }
        let (code, v) = api(app, Method::GET, &url, None).await?;
        if code == 410 && sync_token.is_some() {
            // El token caducó: lectura completa.
            sync_token = None;
            page = None;
            items.clear();
            continue;
        }
        if code >= 300 {
            return Err(api_err("No se pudieron leer los eventos de Google", code, &v));
        }
        if let Some(a) = v["items"].as_array() {
            items.extend(a.iter().cloned());
        }
        pages += 1;
        match v["nextPageToken"].as_str() {
            Some(p) if pages < 40 => page = Some(p.to_string()),
            _ => {
                next_sync = v["nextSyncToken"].as_str().map(String::from);
                break;
            }
        }
    }
    let mut s = st.store.lock().unwrap();
    let arr = s.data.lists.entry(list.to_string()).or_default();
    for ev in items {
        let Some(gid) = ev["id"].as_str() else { continue };
        let idx = arr.iter().position(|x| x["gId"] == json!(gid));
        let r_ms = ms_of(ev["updated"].as_str().unwrap_or(""));
        if ev["status"] == json!("cancelled") {
            if let Some(i) = idx {
                let local_newer = arr[i]["_dirty"] == json!(true) && arr[i]["updated"].as_i64().unwrap_or(0) > r_ms;
                if !local_newer {
                    arr.remove(i);
                    rep.recibidos += 1;
                }
            }
            continue;
        }
        let fields = from_google(list, &ev);
        match idx {
            Some(i) => {
                let it = &mut arr[i];
                if it["_gUpdated"] == ev["updated"] {
                    continue;
                }
                if it["_dirty"] == json!(true) && it["updated"].as_i64().unwrap_or(0) >= r_ms {
                    continue; // gana el cambio local, se subirá en la próxima pasada
                }
                if let (Some(o), Some(f)) = (it.as_object_mut(), fields.as_object()) {
                    for (k, v) in f {
                        o.insert(k.clone(), v.clone());
                    }
                    o.insert("_gUpdated".into(), ev["updated"].clone());
                    o.insert("_dirty".into(), json!(false));
                    o.remove("_deleted");
                    o.insert("updated".into(), json!(r_ms.max(1)));
                }
                rep.recibidos += 1;
            }
            None => {
                let mut o = fields.as_object().cloned().unwrap_or_default();
                o.insert("id".into(), json!(new_id()));
                o.insert("gId".into(), json!(gid));
                o.insert("_gUpdated".into(), ev["updated"].clone());
                o.insert("_dirty".into(), json!(false));
                o.insert("updated".into(), json!(if r_ms > 0 { r_ms } else { now_ms() }));
                arr.push(Value::Object(o));
                rep.recibidos += 1;
            }
        }
    }
    if let Some(t) = next_sync {
        s.data.google.sync_tokens.insert(list.to_string(), t);
    }
    s.persist()
}

/// Eventos del calendario principal (solo lectura), de 1 mes atrás a 3 meses adelante.
async fn fetch_primary(app: &AppHandle) -> Result<(), String> {
    let from = (Local::now() - CDuration::days(31)).to_rfc3339();
    let to = (Local::now() + CDuration::days(92)).to_rfc3339();
    let url = format!(
        "{API}/calendars/primary/events?singleEvents=true&orderBy=startTime&maxResults=500&timeMin={}&timeMax={}",
        urlencoding::encode(&from),
        urlencoding::encode(&to)
    );
    let (code, v) = api(app, Method::GET, &url, None).await?;
    if code >= 300 {
        return Err(api_err("No se pudo leer tu calendario principal", code, &v));
    }
    let out: Vec<Value> = v["items"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|e| e["status"] != json!("cancelled"))
                .map(|e| {
                    let (date, time, dur) = when(e);
                    json!({ "date": date, "time": time, "dur": dur, "title": e["summary"].as_str().unwrap_or("(ocupado)"),
                        "hasta": last_day(e), "tipo": e["eventType"],
                        "rechazado": e["attendees"].as_array().map(|a| a.iter().any(|x| x["self"] == json!(true) && x["responseStatus"] == json!("declined"))).unwrap_or(false) })
                })
                .collect()
        })
        .unwrap_or_default();
    *app.state::<AppState>().gprimary.lock().unwrap() = out;
    Ok(())
}

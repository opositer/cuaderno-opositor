//! Objetivos del día en Google Tasks (lista «Oposición · Objetivos del día»), en los dos sentidos:
//! lo que marcas en el móvil se marca en la app y al revés.
use crate::{engine, google, AppState};
use chrono::Local;
use reqwest::Method;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

pub const SCOPE: &str = "https://www.googleapis.com/auth/tasks";
const API: &str = "https://tasks.googleapis.com/tasks/v1";
const LIST_TITLE: &str = "Oposición · Objetivos del día";

pub fn granted(app: &AppHandle) -> bool {
    google::connected() && app.state::<AppState>().store.lock().unwrap().data.google.scopes.contains(SCOPE)
}

fn marker(jid: &str, tid: &str) -> String {
    format!("[cuaderno:{jid}:{tid}]")
}

fn parse_marker(notes: &str) -> Option<(String, String)> {
    let i = notes.find("[cuaderno:")?;
    let rest = &notes[i + 10..];
    let end = rest.find(']')?;
    let mut it = rest[..end].splitn(2, ':');
    Some((it.next()?.to_string(), it.next()?.to_string()))
}

async fn ensure_list(app: &AppHandle) -> Result<String, String> {
    let saved = app.state::<AppState>().store.lock().unwrap().data.google.tasks_list.clone();
    if let Some(id) = saved {
        let (code, _) = google::api(app, Method::GET, &format!("{API}/users/@me/lists/{}", urlencoding::encode(&id)), None).await?;
        if code < 300 {
            return Ok(id);
        }
    }
    let (code, v) = google::api(app, Method::GET, &format!("{API}/users/@me/lists?maxResults=100"), None).await?;
    if code >= 300 {
        return Err(google::api_err("Google Tasks", code, &v));
    }
    let found = v["items"].as_array().and_then(|a| a.iter().find(|l| l["title"] == json!(LIST_TITLE))).and_then(|l| l["id"].as_str().map(String::from));
    let id = match found {
        Some(id) => id,
        None => {
            let (code, v) = google::api(app, Method::POST, &format!("{API}/users/@me/lists"), Some(&json!({ "title": LIST_TITLE }))).await?;
            if code >= 300 {
                return Err(google::api_err("No se pudo crear la lista en Google Tasks", code, &v));
            }
            v["id"].as_str().unwrap_or("").to_string()
        }
    };
    let st = app.state::<AppState>();
    let mut s = st.store.lock().unwrap();
    s.data.google.tasks_list = Some(id.clone());
    let _ = s.persist();
    Ok(id)
}

pub fn spawn_sync(app: &AppHandle) {
    let a2 = app.clone();
    tauri::async_runtime::spawn(async move { let _ = sync(&a2).await; });
}

pub async fn sync(app: &AppHandle) -> Result<(), String> {
    if !granted(app) {
        return Ok(());
    }
    let list = ensure_list(app).await?;
    let base = format!("{API}/lists/{}/tasks", urlencoding::encode(&list));
    let (code, v) = google::api(app, Method::GET, &format!("{base}?showCompleted=true&showHidden=true&maxResults=100"), None).await?;
    if code >= 300 {
        return Err(google::api_err("Google Tasks", code, &v));
    }
    let remote: Vec<Value> = v["items"].as_array().cloned().unwrap_or_default();
    let active = engine::active(app);
    let jid = active.as_ref().and_then(|j| j["id"].as_str()).unwrap_or("").to_string();
    // Borra las tareas de jornadas anteriores.
    for r in &remote {
        if let Some((rj, _)) = parse_marker(r["notes"].as_str().unwrap_or("")) {
            if rj != jid {
                let _ = google::api(app, Method::DELETE, &format!("{base}/{}", r["id"].as_str().unwrap_or("")), None).await;
            }
        }
    }
    let Some(j) = active else { return Ok(()) };
    let due = format!("{}T00:00:00.000Z", Local::now().format("%Y-%m-%d"));
    let mut changed = false;
    // Las tareas se crean en orden inverso para que en Google aparezcan en el mismo orden que en la app.
    let tasks: Vec<Value> = j["tareas"].as_array().cloned().unwrap_or_default();
    for t in tasks.iter().rev() {
        let tid = t["id"].as_str().unwrap_or("");
        let done = t["done"] == json!(true);
        let r = remote.iter().find(|r| parse_marker(r["notes"].as_str().unwrap_or("")).map(|(a, b)| a == jid && b == tid).unwrap_or(false));
        match r {
            None => {
                let body = json!({
                    "title": t["label"], "due": due,
                    "notes": format!("Jornada {} · {}\n{} min aprox.\n{}", j["n"], j["fase"].as_str().unwrap_or(""), t["min"], marker(&jid, tid)),
                    "status": if done { "completed" } else { "needsAction" }
                });
                let (code, v) = google::api(app, Method::POST, &base, Some(&body)).await?;
                if code >= 300 {
                    return Err(google::api_err("No se pudo crear la tarea en Google Tasks", code, &v));
                }
            }
            Some(r) => {
                let rdone = r["status"] == json!("completed");
                if rdone == done {
                    continue;
                }
                // ¿Qué cambio es más reciente: el de la app o el del móvil?
                let r_upd = chrono::DateTime::parse_from_rfc3339(r["updated"].as_str().unwrap_or("")).map(|d| d.timestamp_millis()).unwrap_or(0);
                let l_upd = t["changedAt"].as_i64().or_else(|| t["doneAt"].as_i64()).unwrap_or(0);
                if r_upd > l_upd {
                    let _ = engine::set_task(app, &jid, tid, rdone, "google");
                    changed = true;
                } else {
                    let rid = r["id"].as_str().unwrap_or("");
                    let body = if done { json!({ "status": "completed" }) } else { json!({ "status": "needsAction", "completed": null }) };
                    let _ = google::api(app, Method::PATCH, &format!("{base}/{rid}"), Some(&body)).await;
                }
            }
        }
    }
    if changed {
        let _ = app.emit("data-changed", ());
        engine::kick(app);
    }
    Ok(())
}

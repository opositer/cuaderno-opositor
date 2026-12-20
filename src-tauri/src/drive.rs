//! Google Drive: todo va a la carpeta «Cuaderno del opositor» de tu Drive.
//!   Archivos/<carpeta>/…      los archivos que guardas en la app
//!   Apuntes/<tema>/…          cada apunte como documento de Google Docs (listo para NotebookLM),
//!                             y los vídeos y mapas mentales que crea NotebookLM para ese tema
//!   Copias de seguridad/datos.json
//! Con el permiso drive.file la app solo ve y toca lo que ella misma ha creado.

use crate::google::{api, api_err, token, Report};
use crate::store::{e2s, now_ms};
use crate::AppState;
use reqwest::Method;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

const API: &str = "https://www.googleapis.com/drive/v3/files";
const UP: &str = "https://www.googleapis.com/upload/drive/v3/files";
const FOLDER: &str = "application/vnd.google-apps.folder";
const DOC: &str = "application/vnd.google-apps.document";
pub const ROOT_NAME: &str = "Cuaderno del opositor";
const MAX_BYTES: u64 = 500 * 1024 * 1024;

fn clean(s: &str) -> String {
    let s: String = s.replace(['/', '\\'], "-").trim().chars().take(100).collect();
    if s.is_empty() { "Sin título".into() } else { s }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn root_id(app: &AppHandle) -> Option<String> {
    app.state::<AppState>().store.lock().unwrap().data.google.drive_folders.get("").cloned()
}

/// Cambia campos de un elemento sin tocar «updated» ni marcarlo para el calendario.
fn set_fields(app: &AppHandle, list: &str, id: &str, f: &[(&str, Value)]) {
    let st = app.state::<AppState>();
    let mut s = st.store.lock().unwrap();
    if let Some(it) = s.data.lists.get_mut(list).and_then(|a| a.iter_mut().find(|x| x["id"] == json!(id))) {
        for (k, v) in f {
            it[*k] = v.clone();
        }
    }
    let _ = s.persist();
}

async fn child(app: &AppHandle, key: &str, name: &str, parent: &str) -> Result<String, String> {
    if let Some(id) = app.state::<AppState>().store.lock().unwrap().data.google.drive_folders.get(key).cloned() {
        return Ok(id);
    }
    let body = json!({ "name": name, "mimeType": FOLDER, "parents": [parent] });
    let (c, v) = api(app, Method::POST, &format!("{API}?fields=id"), Some(&body)).await?;
    let id = v["id"].as_str().filter(|_| c < 300).ok_or_else(|| api_err("No se pudo crear la carpeta en Drive", c, &v))?.to_string();
    let st = app.state::<AppState>();
    let mut s = st.store.lock().unwrap();
    s.data.google.drive_folders.insert(key.to_string(), id.clone());
    let _ = s.persist();
    Ok(id)
}

/// Carpeta dentro de «Cuaderno del opositor», p. ej. "Apuntes/Tema 3 - La Corona".
async fn folder(app: &AppHandle, path: &str) -> Result<String, String> {
    let mut parent = child(app, "", ROOT_NAME, "root").await?;
    let mut key = String::new();
    for seg in path.split('/').filter(|s| !s.trim().is_empty()).map(clean) {
        key = if key.is_empty() { seg.clone() } else { format!("{key}/{seg}") };
        parent = child(app, &key, &seg, &parent).await?;
    }
    Ok(parent)
}

/// Si la carpeta raíz se borró en Drive, se olvida todo y se vuelve a subir.
async fn check_root(app: &AppHandle) -> Result<(), String> {
    let Some(id) = root_id(app) else { return Ok(()) };
    let (c, v) = api(app, Method::GET, &format!("{API}/{id}?fields=id,trashed"), None).await?;
    if c == 404 || v["trashed"] == json!(true) {
        let st = app.state::<AppState>();
        let mut s = st.store.lock().unwrap();
        s.data.google.drive_folders.clear();
        s.data.google.backup_id = None;
        s.data.google.backup_hash = None;
        for l in ["files", "notes"] {
            if let Some(a) = s.data.lists.get_mut(l) {
                for it in a.iter_mut() {
                    if let Some(o) = it.as_object_mut() {
                        for k in ["driveId", "driveLink", "_dUpdated", "_dFolder", "_dName"] {
                            o.remove(k);
                        }
                    }
                }
            }
        }
        let _ = s.persist();
    } else if c >= 300 {
        return Err(api_err("No se pudo leer tu carpeta de Drive", c, &v));
    }
    Ok(())
}

/// Subida «reanudable» (sirve para cualquier tamaño). Devuelve (código, respuesta).
async fn upload(app: &AppHandle, existing: Option<&str>, meta: &Value, mime: &str, bytes: Vec<u8>) -> Result<(u16, Value), String> {
    let tok = token(app).await?;
    let st = app.state::<AppState>();
    let (m, url) = match existing {
        Some(id) => (Method::PATCH, format!("{UP}/{id}?uploadType=resumable&fields=id,webViewLink")),
        None => (Method::POST, format!("{UP}?uploadType=resumable&fields=id,webViewLink")),
    };
    let r = st.http.request(m, &url).bearer_auth(&tok).header("X-Upload-Content-Type", mime).json(meta).send().await.map_err(|e| format!("Sin conexión con Drive: {e}"))?;
    let c = r.status().as_u16();
    if c >= 300 {
        let v: Value = r.json().await.unwrap_or(Value::Null);
        return Ok((c, v));
    }
    let loc = r.headers().get("location").and_then(|h| h.to_str().ok()).ok_or("Drive no devolvió dónde subir el archivo")?.to_string();
    let r = st.http.put(&loc).header("Content-Type", mime).body(bytes).send().await.map_err(|e| format!("Se cortó la subida a Drive: {e}"))?;
    let c = r.status().as_u16();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    Ok((c, v))
}

/// Crea o actualiza; si el archivo ya no existe en Drive, lo crea de nuevo.
async fn put(app: &AppHandle, existing: Option<&str>, name: &str, parent: &str, mime: &str, as_mime: Option<&str>, bytes: Vec<u8>, what: &str) -> Result<Value, String> {
    if let Some(id) = existing {
        let (c, v) = upload(app, Some(id), &json!({ "name": name }), mime, bytes.clone()).await?;
        if c < 300 {
            return Ok(v);
        }
        if c != 404 {
            return Err(api_err(what, c, &v));
        }
    }
    let mut meta = json!({ "name": name, "parents": [parent] });
    if let Some(t) = as_mime {
        meta["mimeType"] = json!(t);
    }
    let (c, v) = upload(app, None, &meta, mime, bytes).await?;
    if c < 300 { Ok(v) } else { Err(api_err(what, c, &v)) }
}

async fn move_to(app: &AppHandle, id: &str, new_parent: &str) -> Result<(), String> {
    let (c, v) = api(app, Method::GET, &format!("{API}/{id}?fields=parents"), None).await?;
    if c >= 300 {
        return Err(api_err("No se pudo mover en Drive", c, &v));
    }
    let old: Vec<&str> = v["parents"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    let url = format!("{API}/{id}?addParents={new_parent}&removeParents={}&fields=id", old.join(","));
    let (c, v) = api(app, Method::PATCH, &url, Some(&json!({}))).await?;
    if c >= 300 { Err(api_err("No se pudo mover en Drive", c, &v)) } else { Ok(()) }
}

fn tema_folder(temas: &[Value], id: &str) -> String {
    temas
        .iter()
        .find(|t| t["id"] == json!(id) && !id.is_empty())
        .map(|t| {
            let n = t["num"].as_i64().map(|n| n.to_string()).or_else(|| t["num"].as_str().map(String::from)).unwrap_or_default();
            format!("Tema {n} - {}", t["title"].as_str().unwrap_or(""))
        })
        .unwrap_or_else(|| "Sin tema".into())
}

fn note_html(n: &Value, tema: &str) -> String {
    let title = esc(n["title"].as_str().unwrap_or("Sin título"));
    let mut h = format!("<html><head><meta charset=\"utf-8\"></head><body><h1>{title}</h1><p><i>{} · {}</i></p>", esc(tema), esc(n["date"].as_str().unwrap_or("")));
    for line in n["body"].as_str().unwrap_or("").lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if let Some(r) = l.strip_prefix("## ").or_else(|| l.strip_prefix("# ")) {
            h += &format!("<h2>{}</h2>", esc(r));
        } else if let Some(r) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).or_else(|| l.strip_prefix("• ")) {
            h += &format!("<ul><li>{}</li></ul>", esc(r));
        } else {
            h += &format!("<p>{}</p>", esc(l));
        }
    }
    h + "</body></html>"
}

pub async fn sync(app: &AppHandle, rep: &mut Report) -> Result<(), String> {
    check_root(app).await?;
    folder(app, "").await?;
    let st = app.state::<AppState>();

    // 1) Papelera: lo que borraste en la app (se puede recuperar 30 días desde la papelera de Drive).
    let trash = st.store.lock().unwrap().data.google.drive_trash.clone();
    for id in trash {
        let (c, v) = api(app, Method::PATCH, &format!("{API}/{id}?fields=id"), Some(&json!({ "trashed": true }))).await?;
        if c < 300 || c == 404 || c == 403 {
            let mut s = st.store.lock().unwrap();
            s.data.google.drive_trash.retain(|x| x != &id);
            let _ = s.persist();
        } else {
            rep.errores.push(api_err("No se pudo mandar a la papelera de Drive", c, &v));
        }
    }

    let (files, notes, temas) = {
        let s = st.store.lock().unwrap();
        let get = |l: &str| -> Vec<Value> { s.data.lists.get(l).map(|a| a.iter().filter(|x| x["_deleted"] != json!(true)).cloned().collect()).unwrap_or_default() };
        (get("files"), get("notes"), get("temas"))
    };

    // 2) Archivos.
    for f in files {
        let id = f["id"].as_str().unwrap_or("").to_string();
        let name = clean(f["name"].as_str().unwrap_or("archivo"));
        // Vídeos y mapas mentales de NotebookLM: a la carpeta del tema, junto a sus apuntes.
        let (fold, path) = if f["nlm"] == json!(true) {
            let t = clean(&tema_folder(&temas, f["temaId"].as_str().unwrap_or("")));
            (format!("@{t}"), format!("Apuntes/{t}"))
        } else {
            let fold = clean(f["folder"].as_str().unwrap_or("General"));
            (fold.clone(), format!("Archivos/{fold}"))
        };
        let res: Result<(), String> = async {
            match f["driveId"].as_str() {
                None => {
                    let local = st.files_dir.join(f["path"].as_str().unwrap_or(""));
                    let len = std::fs::metadata(&local).map_err(|e| format!("{name}: {e}"))?.len();
                    if len > MAX_BYTES {
                        return Err(format!("{name} pesa más de 500 MB y no se sube a Drive"));
                    }
                    let bytes = std::fs::read(&local).map_err(e2s)?;
                    let parent = folder(app, &path).await?;
                    let v = put(app, None, &name, &parent, "application/octet-stream", None, bytes, &format!("No se pudo subir {name} a Drive")).await?;
                    set_fields(app, "files", &id, &[("driveId", v["id"].clone()), ("driveLink", v["webViewLink"].clone()), ("_dFolder", json!(fold)), ("_dName", json!(name))]);
                    rep.subidos += 1;
                }
                Some(did) => {
                    if f["_dName"].as_str() != Some(name.as_str()) {
                        let (c, v) = api(app, Method::PATCH, &format!("{API}/{did}?fields=id"), Some(&json!({ "name": name }))).await?;
                        if c >= 300 {
                            return Err(api_err("No se pudo renombrar en Drive", c, &v));
                        }
                        set_fields(app, "files", &id, &[("_dName", json!(name))]);
                    }
                    if f["_dFolder"].as_str() != Some(fold.as_str()) {
                        let parent = folder(app, &path).await?;
                        move_to(app, did, &parent).await?;
                        set_fields(app, "files", &id, &[("_dFolder", json!(fold))]);
                    }
                }
            }
            Ok(())
        }
        .await;
        if let Err(e) = res {
            rep.errores.push(e);
        }
    }

    // 3) Apuntes como documentos de Google Docs, en una carpeta por tema.
    for n in notes {
        let id = n["id"].as_str().unwrap_or("").to_string();
        let updated = n["updated"].as_i64().unwrap_or(0);
        let tema = tema_folder(&temas, n["temaId"].as_str().unwrap_or(""));
        let fold = clean(&tema);
        let did = n["driveId"].as_str().map(String::from);
        if did.is_some() && n["_dUpdated"].as_i64() == Some(updated) && n["_dFolder"].as_str() == Some(fold.as_str()) {
            continue;
        }
        let name = clean(n["title"].as_str().unwrap_or("Sin título"));
        let res: Result<(), String> = async {
            let parent = folder(app, &format!("Apuntes/{fold}")).await?;
            let v = put(app, did.as_deref(), &name, &parent, "text/html", Some(DOC), note_html(&n, &tema).into_bytes(), &format!("No se pudo guardar «{name}» en Drive")).await?;
            let new_id = v["id"].as_str().unwrap_or("").to_string();
            if did.as_deref() == Some(new_id.as_str()) && n["_dFolder"].as_str() != Some(fold.as_str()) {
                move_to(app, &new_id, &parent).await?;
            }
            set_fields(app, "notes", &id, &[("driveId", json!(new_id)), ("driveLink", v["webViewLink"].clone()), ("_dUpdated", json!(updated)), ("_dFolder", json!(fold))]);
            rep.subidos += 1;
            Ok(())
        }
        .await;
        if let Err(e) = res {
            rep.errores.push(e);
        }
    }

    // 4) Copia de seguridad de los datos (como mucho una vez por hora, y solo si cambió algo).
    let (json_txt, hash, last, bid) = {
        let s = st.store.lock().unwrap();
        let txt = serde_json::to_string_pretty(&s.snapshot()).unwrap_or_default();
        let hash = format!("{:x}", Sha256::digest(txt.as_bytes()));
        (txt, hash, s.data.google.backup_at, s.data.google.backup_id.clone())
    };
    let changed = st.store.lock().unwrap().data.google.backup_hash.as_deref() != Some(hash.as_str());
    if changed && now_ms() - last > 3_600_000 {
        let parent = folder(app, "Copias de seguridad").await?;
        match put(app, bid.as_deref(), "datos.json", &parent, "application/json", None, json_txt.into_bytes(), "No se pudo guardar la copia en Drive").await {
            Ok(v) => {
                let mut s = st.store.lock().unwrap();
                s.data.google.backup_id = v["id"].as_str().map(String::from);
                s.data.google.backup_hash = Some(hash);
                s.data.google.backup_at = now_ms();
                let _ = s.persist();
            }
            Err(e) => rep.errores.push(e),
        }
    }
    Ok(())
}

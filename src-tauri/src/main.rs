#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agenda;
mod ai;
mod drive;
mod engine;
mod google;
mod gtasks;
mod local;
mod mobile;
mod nlm;
mod store;
mod temario;

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use store::{e2s, now_ms, Store};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

pub struct AppState {
    pub store: Mutex<Store>,
    pub files_dir: PathBuf,
    pub http: reqwest::Client,
    pub sync_lock: tokio::sync::Mutex<()>,
    pub gtoken: tokio::sync::Mutex<Option<(String, std::time::Instant)>>,
    pub gprimary: Mutex<Vec<Value>>,
    pub chat: tokio::sync::Mutex<Vec<Value>>,
    pub dirty_tick: Mutex<i64>,
    pub auth_url: Mutex<Option<String>>,
}

// ---------- datos ----------
#[tauri::command]
fn load_all(st: State<AppState>) -> Value {
    st.store.lock().unwrap().snapshot()
}

#[tauri::command]
fn save_item(app: AppHandle, st: State<AppState>, list: String, item: Value) -> Result<Value, String> {
    let out = {
        let mut s = st.store.lock().unwrap();
        let out = s.upsert(&list, item)?;
        s.persist()?;
        out
    };
    // Cambiar de día el evento de una jornada la pospone; el estudio apuntado va a su registro.
    if list == "events" || list == "sessions" {
        agenda::touch(&app);
    }
    if store::SYNCED.contains(&list.as_str()) || list == "files" {
        schedule_sync(&app);
    }
    Ok(out)
}

#[tauri::command]
fn delete_item(app: AppHandle, st: State<AppState>, list: String, id: String) -> Result<(), String> {
    let removed = {
        let mut s = st.store.lock().unwrap();
        let r = s.remove(&list, &id)?;
        // Si estaba en Drive, va a la papelera de Drive en la próxima sincronización.
        if let Some(d) = r.as_ref().and_then(|x| x["driveId"].as_str()) {
            s.data.google.drive_trash.push(d.to_string());
        }
        s.persist()?;
        r
    };
    if list == "files" {
        if let Some(p) = removed.as_ref().and_then(|r| r["path"].as_str()) {
            let _ = std::fs::remove_file(st.files_dir.join(p));
        }
    }
    if store::SYNCED.contains(&list.as_str()) || list == "files" {
        schedule_sync(&app);
    }
    Ok(())
}

#[tauri::command]
fn save_profile(st: State<AppState>, profile: Value) -> Result<(), String> {
    let mut s = st.store.lock().unwrap();
    s.data.profile = if profile.is_object() { profile } else { json!({}) };
    s.persist()
}

#[tauri::command]
fn backup_json(st: State<AppState>) -> String {
    serde_json::to_string_pretty(&st.store.lock().unwrap().snapshot()).unwrap_or_default()
}

// ---------- archivos ----------
fn import_one(st: &AppState, src: &Path, folder: &str, tema: &str) -> Result<Value, String> {
    let meta = std::fs::metadata(src).map_err(e2s)?;
    if !meta.is_file() {
        return Err(format!("{} no es un archivo", src.display()));
    }
    let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "archivo".into());
    let stored = format!("{}-{}", store::new_id(), name.replace(['/', '\\', ':'], "_"));
    std::fs::create_dir_all(&st.files_dir).map_err(e2s)?;
    std::fs::copy(src, st.files_dir.join(&stored)).map_err(|e| format!("No se pudo copiar {name}: {e}"))?;
    let ext = Path::new(&name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let item = json!({
        "name": name, "path": stored, "size": meta.len(), "ext": ext,
        "folder": if folder.trim().is_empty() { "General" } else { folder.trim() },
        "temaId": tema, "date": chrono::Local::now().format("%Y-%m-%d").to_string()
    });
    let mut s = st.store.lock().unwrap();
    let out = s.upsert("files", item)?;
    s.persist()?;
    Ok(out)
}

#[tauri::command]
fn import_paths(app: AppHandle, st: State<AppState>, paths: Vec<String>, folder: String, tema: String) -> Result<Vec<Value>, String> {
    let mut out = vec![];
    let mut errs = vec![];
    for p in paths {
        match import_one(&st, Path::new(&p), &folder, &tema) {
            Ok(v) => out.push(v),
            Err(e) => errs.push(e),
        }
    }
    if out.is_empty() && !errs.is_empty() {
        return Err(errs.join(" · "));
    }
    schedule_sync(&app);
    Ok(out)
}

#[tauri::command]
async fn pick_files(app: AppHandle, folder: String, tema: String) -> Result<Vec<Value>, String> {
    let picked = app.dialog().file().set_title("Elige archivos para guardar").blocking_pick_files();
    let Some(files) = picked else { return Ok(vec![]) };
    let st = app.state::<AppState>();
    let mut out = vec![];
    for f in files {
        if let Ok(p) = f.into_path() {
            out.push(import_one(&st, &p, &folder, &tema)?);
        }
    }
    schedule_sync(&app);
    Ok(out)
}

#[tauri::command]
fn open_file(st: State<AppState>, id: String) -> Result<(), String> {
    let path = {
        let s = st.store.lock().unwrap();
        s.data.lists.get("files").and_then(|a| a.iter().find(|x| x["id"] == json!(id))).and_then(|x| x["path"].as_str().map(String::from))
    }
    .ok_or("Archivo no encontrado")?;
    open::that(st.files_dir.join(path)).map_err(|e| format!("No se pudo abrir: {e}"))
}

#[tauri::command]
fn open_files_folder(st: State<AppState>) -> Result<(), String> {
    std::fs::create_dir_all(&st.files_dir).map_err(e2s)?;
    open::that(&st.files_dir).map_err(e2s)
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Solo se abren enlaces https".into());
    }
    open::that(url).map_err(e2s)
}

// ---------- Google ----------
#[tauri::command]
fn google_status(st: State<AppState>) -> Value {
    let s = st.store.lock().unwrap();
    let g = &s.data.google;
    let pending: usize = ["events", "notes"]
        .iter()
        .map(|l| s.data.lists.get(*l).map(|a| a.iter().filter(|x| x["_dirty"] == json!(true)).count()).unwrap_or(0))
        .sum();
    json!({
        "connected": google::connected(),
        "clientId": g.client_id,
        "hasSecret": google::secret_get("google_client_secret").is_some(),
        "lastSync": g.last_sync,
        "lastError": g.last_error,
        "pending": pending,
        "drive": g.scopes.contains(google::DRIVE_SCOPE),
        "driveFolder": g.drive_folders.get("").map(|id| format!("https://drive.google.com/drive/folders/{id}"))
    })
}

#[tauri::command]
fn google_set_client(st: State<AppState>, client_id: String, client_secret: String) -> Result<(), String> {
    {
        let mut s = st.store.lock().unwrap();
        s.data.google.client_id = client_id.trim().to_string();
        s.persist()?;
    }
    if !client_secret.trim().is_empty() {
        google::secret_set("google_client_secret", client_secret.trim())?;
    }
    Ok(())
}

#[tauri::command]
async fn google_connect(app: AppHandle) -> Result<google::Report, String> {
    google::connect(&app).await?;
    google::sync(&app).await
}

#[tauri::command]
async fn google_disconnect(app: AppHandle) -> Result<(), String> {
    google::disconnect(&app).await;
    let _ = app.emit("data-changed", ());
    Ok(())
}

#[tauri::command]
async fn google_sync(app: AppHandle) -> Result<google::Report, String> {
    if !google::connected() {
        return Err("Google no está conectado.".into());
    }
    google::sync(&app).await
}

/// El enlace de permiso de Google mientras se espera la autorización (para copiarlo a mano).
#[tauri::command]
fn google_auth_url(st: State<AppState>) -> Option<String> {
    st.auth_url.lock().unwrap().clone()
}

#[tauri::command]
fn google_primary(st: State<AppState>) -> Vec<Value> {
    st.gprimary.lock().unwrap().clone()
}

/// Tras un cambio en eventos o apuntes, sincroniza a los 4 s (agrupa ráfagas de cambios).
pub(crate) fn schedule_sync(app: &AppHandle) {
    if !google::connected() {
        return;
    }
    let tick = now_ms();
    *app.state::<AppState>().dirty_tick.lock().unwrap() = tick;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(4)).await;
        if *app.state::<AppState>().dirty_tick.lock().unwrap() != tick {
            return;
        }
        let _ = google::sync(&app).await;
    });
}

// ---------- NotebookLM ----------
/// Abre NotebookLM en una ventana propia de la app (inicias sesión una vez con tu cuenta de Google
/// y la sesión se recuerda). Solo se permiten direcciones de notebooklm.google.com.
#[tauri::command]
async fn notebook_open(app: AppHandle, url: Option<String>) -> Result<(), String> {
    let u = url.filter(|u| !u.trim().is_empty()).unwrap_or_else(|| "https://notebook.google.com/".into());
    let parsed: tauri::Url = u.trim().parse().map_err(|_| "Enlace no válido".to_string())?;
    if parsed.scheme() != "https" || !matches!(parsed.host_str(), Some("notebooklm.google.com" | "notebook.google.com")) {
        return Err("Solo se pueden abrir enlaces de NotebookLM (notebook.google.com)".into());
    }
    if let Some(w) = app.get_webview_window("notebooklm") {
        w.navigate(parsed).map_err(e2s)?;
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    tauri::WebviewWindowBuilder::new(&app, "notebooklm", tauri::WebviewUrl::External(parsed))
        .title("NotebookLM · Cuaderno del opositor")
        .inner_size(1240.0, 860.0)
        .min_inner_size(720.0, 520.0)
        .build()
        .map_err(e2s)?;
    Ok(())
}

// ---------- Temario en PDF ----------
#[tauri::command]
async fn temario_import(app: AppHandle, folder: Option<String>, blocks: Value) -> Result<Value, String> {
    let folder = match folder.filter(|f| !f.trim().is_empty()) {
        Some(f) => PathBuf::from(f),
        None => {
            let picked = app.dialog().file().set_title("Elige la carpeta con los PDF del temario").blocking_pick_folder();
            match picked.and_then(|f| f.into_path().ok()) {
                Some(p) => p,
                None => return Ok(json!({ "cancelado": true })),
            }
        }
    };
    let a2 = app.clone();
    let out = tauri::async_runtime::spawn_blocking(move || temario::import(&a2, &folder, &blocks)).await.map_err(e2s)??;
    schedule_sync(&app);
    let _ = app.emit("data-changed", ());
    Ok(out)
}

/// Genera preguntas de la siguiente sección del tema (va rotando para cubrirlo entero) y las guarda en el banco.
#[tauri::command]
async fn temario_questions(app: AppHandle, tema_id: String, n: u32) -> Result<Vec<Value>, String> {
    let text = temario::text(&app, &tema_id)?;
    let parts = temario::chunks(&text);
    if parts.is_empty() {
        return Err("El texto de este tema está vacío.".into());
    }
    let st = app.state::<AppState>();
    let (title, cursor, avoid) = {
        let s = st.store.lock().unwrap();
        let t = s.data.lists.get("temas").and_then(|a| a.iter().find(|x| x["id"] == json!(tema_id)).cloned()).ok_or("Tema no encontrado")?;
        let cursor = t["qCursor"].as_u64().unwrap_or(0) as usize % parts.len();
        let avoid: Vec<String> = s.data.lists.get("preguntas").map(|a| a.iter().filter(|q| q["temaId"] == json!(tema_id) && q["chunk"].as_u64() == Some(cursor as u64)).filter_map(|q| q["pregunta"].as_str().map(String::from)).take(60).collect()).unwrap_or_default();
        (format!("{} {}", t["num"], t["title"].as_str().unwrap_or("")), cursor, avoid)
    };
    // Con la IA local (Ollama); si no está disponible y hay clave de Claude, con Claude.
    let qs = match local::questions(&app, &title, &parts[cursor], n.clamp(3, 15), &avoid).await {
        Ok(q) if !q.is_empty() => q,
        Ok(_) if ai::api_key().is_none() => return Err("La IA local no generó preguntas válidas. Prueba otra vez.".into()),
        Err(e) if ai::api_key().is_none() => return Err(e),
        _ => ai::gen_questions(&app, &title, &parts[cursor], n.clamp(3, 15), &avoid).await?,
    };
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut saved = vec![];
    {
        let mut s = st.store.lock().unwrap();
        for q in qs {
            let mut q = q;
            q["temaId"] = json!(tema_id);
            q["chunk"] = json!(cursor);
            q["box"] = json!(0);
            q["next"] = json!(today);
            q["ok"] = json!(0);
            q["ko"] = json!(0);
            q["created"] = json!(now_ms());
            saved.push(s.upsert("preguntas", q)?);
        }
        if let Some(t) = s.data.lists.get_mut("temas").and_then(|a| a.iter_mut().find(|x| x["id"] == json!(tema_id))) {
            t["qCursor"] = json!((cursor + 1) % parts.len());
        }
        s.persist()?;
    }
    Ok(saved)
}

#[tauri::command]
async fn temario_recall(app: AppHandle, tema_id: String, answer: String) -> Result<String, String> {
    if answer.trim().len() < 40 {
        return Err("Escribe un poco más de lo que recuerdes (al menos un par de frases).".into());
    }
    let text = temario::text(&app, &tema_id)?;
    let (title, nb) = {
        let st = app.state::<AppState>();
        let s = st.store.lock().unwrap();
        s.data.lists.get("temas").and_then(|a| a.iter().find(|x| x["id"] == json!(tema_id)).map(|t| (format!("{} {}", t["num"], t["title"].as_str().unwrap_or("")), t["nlmUrl"].as_str().unwrap_or("").to_string()))).unwrap_or_default()
    };
    // Lo corrige NotebookLM con el tema completo como fuente; si no hay cuaderno y hay clave de Claude, Claude.
    if !nb.is_empty() || ai::api_key().is_none() {
        if nb.is_empty() {
            return Err("Este tema aún no tiene cuaderno en NotebookLM: se crea automáticamente el día que lo estudies.".into());
        }
        let prompt = format!(
            "Esto es lo que he escrito DE MEMORIA sobre el tema «{title}», sin mirar:\n<<<\n{answer}\n>>>\n\
             Compáralo con la fuente. Usa exactamente estos apartados con título: «Cobertura» (porcentaje aproximado de lo importante que he recordado y una frase), \
             «Lo que tienes bien», «Errores» (lo que he dicho mal, con el dato correcto), «Lo que te falta y suele caer» (cifras, plazos, clasificaciones, artículos) y «Para la próxima vez» (2-3 consejos). \
             Viñetas cortas, máximo 450 palabras. Usa solo la fuente. No ofrezcas buscar en la web ni termines con preguntas."
        );
        return nlm::ask(&app, &nb, &prompt).await;
    }
    ai::recall(&app, &title, &text, &answer).await
}

// ---------- Plan y motor diario ----------
#[tauri::command]
async fn plan_create(app: AppHandle, start: String, days: Option<usize>) -> Result<Value, String> {
    let a2 = app.clone();
    let r = tauri::async_runtime::spawn_blocking(move || engine::create_plan(&a2, &start, days.unwrap_or(182))).await.map_err(e2s)??;
    let _ = autostart(true);
    let a3 = app.clone();
    tauri::async_runtime::spawn(async move { engine::tick(&a3).await });
    Ok(r)
}

#[tauri::command]
async fn jornada_task(app: AppHandle, jid: String, tid: String, done: bool) -> Result<(), String> {
    engine::set_task(&app, &jid, &tid, done, "app")?;
    let a2 = app.clone();
    tauri::async_runtime::spawn(async move {
        engine::tick(&a2).await;
        let _ = gtasks::sync(&a2).await;
    });
    Ok(())
}

#[tauri::command]
async fn engine_kick(app: AppHandle) {
    let a2 = app.clone();
    tauri::async_runtime::spawn(async move { engine::tick(&a2).await });
}

#[tauri::command]
async fn engine_status(app: AppHandle) -> Value {
    json!({ "local": local::status(&app).await, "tasks": gtasks::granted(&app), "autostart": autostart_on() })
}

#[tauri::command]
async fn nlm_check(app: AppHandle) -> Value {
    nlm::status(&app).await
}

#[tauri::command]
async fn tasks_sync(app: AppHandle) -> Result<(), String> {
    gtasks::sync(&app).await
}

// Arranque con Windows (HKCU\...\Run), para que el motor prepare las jornadas sin que tengas que abrir la app.
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "CuadernoDelOpositor";
fn reg(args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut c = std::process::Command::new("reg");
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.output()
}
fn autostart_on() -> bool {
    reg(&["query", RUN_KEY, "/v", RUN_NAME]).map(|o| o.status.success()).unwrap_or(false)
}
fn autostart(on: bool) -> Result<(), String> {
    if on {
        let exe = std::env::current_exe().map_err(e2s)?;
        let val = format!("\"{}\" --autostart", exe.display());
        reg(&["add", RUN_KEY, "/v", RUN_NAME, "/t", "REG_SZ", "/d", &val, "/f"]).map_err(e2s)?;
    } else {
        let _ = reg(&["delete", RUN_KEY, "/v", RUN_NAME, "/f"]);
    }
    Ok(())
}
#[tauri::command]
fn autostart_set(on: bool) -> Result<bool, String> {
    autostart(on)?;
    Ok(autostart_on())
}

// ---------- IA ----------
#[tauri::command]
fn ai_status() -> Value {
    json!({ "hasKey": ai::api_key().is_some(), "fromEnv": std::env::var("ANTHROPIC_API_KEY").map(|k| !k.is_empty()).unwrap_or(false) })
}

#[tauri::command]
fn ai_set_key(key: String) -> Result<(), String> {
    ai::set_key(&key)
}

#[tauri::command]
async fn ai_analyze(app: AppHandle, context: String) -> Result<String, String> {
    let out = ai::analyze(&app, &context).await?;
    let st = app.state::<AppState>();
    {
        let mut s = st.store.lock().unwrap();
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        s.upsert("coach", json!({ "ts": now_ms(), "date": today, "text": out }))?;
        // Se guardan los 10 últimos análisis.
        if let Some(arr) = s.data.lists.get_mut("coach") {
            arr.sort_by_key(|x| -x["ts"].as_i64().unwrap_or(0));
            arr.truncate(10);
        }
        s.persist()?;
    }
    let _ = app.emit("data-changed", ());
    Ok(out)
}

#[tauri::command]
async fn ai_chat(app: AppHandle, text: String, context: String) -> Result<Value, String> {
    ai::chat(&app, &text, &context).await
}

#[tauri::command]
async fn ai_reset_chat(app: AppHandle) {
    ai::reset_chat(&app).await
}

#[tauri::command]
async fn ai_quiz(app: AppHandle, title: String, body: String) -> Result<Value, String> {
    ai::quiz(&app, &title, &body).await
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let dir = app.path().app_data_dir().expect("carpeta de datos");
            let state = AppState {
                store: Mutex::new(Store::load(&dir)),
                files_dir: dir.join("archivos"),
                http: reqwest::Client::builder().timeout(Duration::from_secs(600)).build().expect("cliente http"),
                sync_lock: tokio::sync::Mutex::new(()),
                gtoken: tokio::sync::Mutex::new(None),
                gprimary: Mutex::new(vec![]),
                chat: tokio::sync::Mutex::new(vec![]),
                dirty_tick: Mutex::new(0),
                auth_url: Mutex::new(None),
            };
            app.manage(state);
            // Arrancada con Windows: empieza minimizada.
            if std::env::args().any(|a| a == "--autostart") {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.minimize();
                }
            }
            engine::start(app.handle());
            mobile::start(app.handle());
            // Sincronización al abrir y cada 5 minutos.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    if google::connected() {
                        let _ = google::sync(&handle).await;
                    }
                    tokio::time::sleep(Duration::from_secs(300)).await;
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            load_all, save_item, delete_item, save_profile, backup_json,
            import_paths, pick_files, open_file, open_files_folder, open_url,
            google_status, google_set_client, google_connect, google_disconnect, google_sync, google_primary, google_auth_url, notebook_open, temario_import, temario_questions, temario_recall,
            plan_create, jornada_task, agenda::jornada_postpone, agenda::jornada_unfree, engine_kick, engine_status, nlm_check, tasks_sync, autostart_set, nlm::nlm_report, mobile::mobile_info, mobile::mobile_reset,
            ai_status, ai_set_key, ai_analyze, ai_chat, ai_reset_chat, ai_quiz
        ])
        .run(tauri::generate_context!())
        .expect("error al iniciar la app");
}

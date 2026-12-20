//! Plan de estudio por jornadas y motor diario automático.
//!
//! - Una jornada no se abre hasta que la anterior está completa, y nunca el mismo día en que
//!   se completó la anterior (como mucho, una jornada por día).
//! - En cuanto una jornada se completa, el motor prepara la siguiente: resúmenes y esquemas con
//!   NotebookLM (el enfoque lo decide la IA local) y preguntas tipo test con la IA local.
use crate::{local, nlm, temario, AppState};
use chrono::{Duration as CDur, Local, NaiveDate};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager};

static RUNNING: AtomicBool = AtomicBool::new(false);
static MEDIA_RUNNING: AtomicBool = AtomicBool::new(false);
const VIDEO_TRIES: u64 = 3;
const VIDEO_MAX_MIN: i64 = 120;
const PREP_ATTEMPTS: u64 = 3;

fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}
fn add_days(d: &str, n: i64) -> String {
    NaiveDate::parse_from_str(d, "%Y-%m-%d").map(|x| (x + CDur::days(n)).format("%Y-%m-%d").to_string()).unwrap_or_else(|_| d.to_string())
}
fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}
fn tid(prefix: &str, n: usize, k: usize) -> String {
    format!("{prefix}{n}-{k}")
}
fn is_legal(t: &Value) -> bool {
    let b = s(&t["block"]).to_lowercase();
    if b.is_empty() {
        // Sin bloque asignado se decide por el título.
        let title = s(&t["title"]).to_lowercase();
        return ["constituci", "derecho", "administrativ", "administración", "función pública", "funcionari", "régimen", "municip", "provincia", "gobierno", "estatuto", "organización territorial", "ley "].iter().any(|k| title.contains(k));
    }
    b.contains("derecho") || b.contains("régimen") || b.contains("regimen") || b.contains("función") || b.contains("funcion")
}
fn tnum(t: &Value) -> String {
    format!("T{:02}", t["num"].as_i64().unwrap_or(0))
}

/// Reparte `items` (con peso) en `days` grupos consecutivos de peso parecido.
fn split_weighted(weights: &[f64], days: usize) -> Vec<Vec<usize>> {
    let total: f64 = weights.iter().sum();
    let mut out = vec![vec![]; days.max(1)];
    let mut acc = 0.0;
    for (i, w) in weights.iter().enumerate() {
        let mid = acc + w / 2.0;
        let d = ((mid / total.max(1.0)) * days as f64).floor() as usize;
        out[d.min(days - 1)].push(i);
        acc += w;
    }
    out
}

/// Intercala los temas jurídicos y técnicos en proporción a su tamaño.
fn interleave(temas: &[Value]) -> Vec<Value> {
    let (mut a, mut b): (Vec<Value>, Vec<Value>) = temas.iter().cloned().partition(is_legal);
    a.reverse();
    b.reverse();
    let (ta, tb) = (a.len().max(1) as f64, b.len().max(1) as f64);
    let (mut na, mut nb) = (0.0, 0.0);
    let mut out = vec![];
    while !a.is_empty() || !b.is_empty() {
        if !a.is_empty() && (b.is_empty() || na / ta <= nb / tb) {
            out.push(a.pop().unwrap());
            na += 1.0;
        } else {
            out.push(b.pop().unwrap());
            nb += 1.0;
        }
    }
    out
}

fn task(id: String, tipo: &str, label: String, min: i64, extra: Value) -> Value {
    let mut t = json!({ "id": id, "tipo": tipo, "label": label, "min": min.max(5), "done": false });
    if let (Some(o), Some(e)) = (t.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            o.insert(k.clone(), v.clone());
        }
    }
    t
}

/// Crea el plan completo (borra el anterior). `days` jornadas desde `start`.
pub fn create_plan(app: &AppHandle, start: &str, days: usize) -> Result<Value, String> {
    let st = app.state::<AppState>();
    let mut temas: Vec<Value> = st.store.lock().unwrap().data.lists.get("temas").cloned().unwrap_or_default();
    temas.retain(|t| t["textChars"].as_u64().unwrap_or(0) > 0);
    if temas.is_empty() {
        return Err("Primero importa los PDF del temario.".into());
    }
    temas.sort_by_key(|t| t["num"].as_i64().unwrap_or(0));
    // Número real de partes de cada tema (las mismas que verá el motor).
    let mut parts: Vec<usize> = vec![];
    for t in &temas {
        let n = temario::text(app, &s(&t["id"])).map(|x| temario::chunks(&x).len()).unwrap_or(0).max(1);
        parts.push(n);
    }
    let chars = |t: &Value| t["textChars"].as_f64().unwrap_or(60000.0);

    let d1 = (days as f64 * 0.55).round() as usize; // 1ª vuelta
    let d2 = (days as f64 * 0.25).round() as usize; // 2ª vuelta
    let d4 = (days as f64 * 0.08).round().max(7.0) as usize; // recta final
    let d3 = days - d1 - d2 - d4; // 3ª vuelta
    let mut j: Vec<Value> = vec![];
    let push = |fase: &str, tipo: &str, titulo: String, tareas: Vec<Value>, j: &mut Vec<Value>| {
        let n = j.len() + 1;
        j.push(json!({ "id": format!("j{n:03}"), "n": n, "fecha": add_days(start, (n - 1) as i64), "fase": fase, "tipo": tipo,
            "titulo": titulo, "estado": "pendiente", "tareas": tareas }));
    };
    let weekly = |k: usize| (k + 1) % 7 == 0; // cada 7.ª jornada de una fase: repaso semanal

    // ---- 1ª vuelta: estudio de partes con arrastre ----
    let study_days: Vec<usize> = (0..d1).filter(|k| !weekly(*k)).collect();
    let mut units: [Vec<(usize, usize)>; 2] = [vec![], vec![]]; // (tema, parte) jurídico / técnico
    for (i, t) in temas.iter().enumerate() {
        for p in 0..parts[i] {
            units[if is_legal(t) { 0 } else { 1 }].push((i, p));
        }
    }
    let mut per_day: Vec<Vec<(usize, usize)>> = vec![vec![]; study_days.len()];
    for u in &units {
        let w: Vec<f64> = u.iter().map(|_| 1.0).collect();
        for (d, idx) in split_weighted(&w, study_days.len()).into_iter().enumerate() {
            per_day[d].extend(idx.into_iter().map(|k| u[k]));
        }
    }
    let mut finished_at: Vec<Option<usize>> = vec![None; temas.len()]; // jornada (índice de fase) en que se termina cada tema
    let mut extra: Vec<Vec<Value>> = vec![vec![]; d1]; // repasos y recuerdos programados
    for (d, &k) in study_days.iter().enumerate() {
        for &(ti, p) in &per_day[d] {
            if p + 1 == parts[ti] {
                finished_at[ti] = Some(k);
            }
        }
    }
    for (ti, f) in finished_at.iter().enumerate() {
        let Some(f) = f else { continue };
        let t = &temas[ti];
        let id = s(&t["id"]);
        let next_day = |from: usize| (from..d1).find(|k| !weekly(*k));
        if let Some(k) = next_day(f + 1) {
            extra[k].push(task(String::new(), "recall", format!("Recordar de memoria: {} {}", tnum(t), s(&t["title"])), 25, json!({ "temaId": id })));
        }
        for gap in [3usize, 8, 21] {
            if let Some(k) = next_day(f + gap) {
                extra[k].push(task(String::new(), "repaso", format!("Repaso espaciado: {} {} (resúmenes y esquemas)", tnum(t), s(&t["title"])), 20, json!({ "temaId": id })));
            }
        }
    }
    let mut sd = 0;
    for k in 0..d1 {
        let mut tareas = vec![];
        let titulo;
        if weekly(k) {
            titulo = "Repaso semanal".to_string();
            tareas.push(task(String::new(), "repaso", "Repaso semanal: relee los esquemas de la semana".into(), 45, json!({})));
            tareas.push(task(String::new(), "mixto", "Test semanal mezclado (40 preguntas)".into(), 40, json!({ "n": 40 })));
            tareas.push(task(String::new(), "fallos", "Banco de fallos".into(), 20, json!({})));
        } else {
            // Agrupa las partes del día por tema.
            let mut groups: Vec<(usize, Vec<usize>)> = vec![];
            for &(ti, p) in &per_day[sd] {
                match groups.iter_mut().find(|g| g.0 == ti) {
                    Some(g) => g.1.push(p),
                    None => groups.push((ti, vec![p])),
                }
            }
            sd += 1;
            let mut names = vec![];
            for (ti, ps) in groups {
                let t = &temas[ti];
                let (a, b) = (ps[0], *ps.last().unwrap());
                let parte = if a == b { format!("parte {}/{}", a + 1, parts[ti]) } else { format!("partes {}-{}/{}", a + 1, b + 1, parts[ti]) };
                let min = (chars(t) / parts[ti] as f64 * ps.len() as f64 / 300.0).round() as i64;
                tareas.push(task(String::new(), "estudio", format!("Estudiar {} {} · {parte}", tnum(t), s(&t["title"])), min, json!({ "temaId": s(&t["id"]), "desde": a, "hasta": b })));
                names.push(tnum(t));
            }
            titulo = format!("Estudio: {}", names.join(" y "));
            tareas.push(task(String::new(), "test", "Test del día".into(), 30, json!({})));
        }
        tareas.extend(extra[k].drain(..));
        push("1ª vuelta", if weekly(k) { "repaso" } else { "estudio" }, titulo, tareas, &mut j);
    }

    // ---- 2ª y 3ª vuelta: un tema completo por bloque, intercalados ----
    let order = interleave(&temas);
    for (fase, dn, div, nq, mix) in [("2ª vuelta", d2, 900.0, 20u32, 20u32), ("3ª vuelta", d3, 1500.0, 15, 30)] {
        let work: Vec<usize> = (0..dn).filter(|k| !weekly(*k)).collect();
        let w: Vec<f64> = order.iter().map(chars).collect();
        let groups = split_weighted(&w, work.len());
        let mut wi = 0;
        for k in 0..dn {
            let mut tareas = vec![];
            let titulo;
            if weekly(k) {
                titulo = "Repaso semanal".to_string();
                tareas.push(task(String::new(), "mixto", "Test semanal mezclado (50 preguntas)".into(), 50, json!({ "n": 50 })));
                tareas.push(task(String::new(), "fallos", "Banco de fallos".into(), 25, json!({})));
            } else {
                let mut names = vec![];
                for &oi in &groups[wi] {
                    let t = &order[oi];
                    let id = s(&t["id"]);
                    tareas.push(task(String::new(), "vuelta", format!("{fase}: {} {} — relee resúmenes y esquemas", tnum(t), s(&t["title"])), (chars(t) / div).round() as i64, json!({ "temaId": id })));
                    if fase == "2ª vuelta" {
                        tareas.push(task(String::new(), "recall", format!("Recordar de memoria: {} {}", tnum(t), s(&t["title"])), 25, json!({ "temaId": id })));
                    }
                    tareas.push(task(String::new(), "testtema", format!("Test de {} ({nq} preguntas)", tnum(t)), nq as i64, json!({ "temaId": id, "n": nq })));
                    names.push(tnum(t));
                }
                wi += 1;
                titulo = format!("{fase}: {}", names.join(", "));
                tareas.push(task(String::new(), "mixto", format!("Test mezclado ({mix} preguntas)"), mix as i64, json!({ "n": mix })));
            }
            push(fase, if weekly(k) { "repaso" } else { "vuelta" }, titulo, tareas, &mut j);
        }
    }

    // ---- Recta final: simulacros y fallos ----
    for k in 0..d4 {
        let last = k + 1 == d4;
        let tareas = if last {
            vec![
                task(String::new(), "repaso", "Repaso ligero de esquemas (sin agotarte)".into(), 60, json!({})),
                task(String::new(), "mixto", "Último test mezclado (30 preguntas)".into(), 30, json!({ "n": 30 })),
            ]
        } else if k % 2 == 0 {
            vec![
                task(String::new(), "simulacro", "Simulacro completo (100 preguntas, 90 min)".into(), 100, json!({ "n": 100, "mins": 90 })),
                task(String::new(), "fallos", "Repasa los fallos del simulacro".into(), 30, json!({})),
            ]
        } else {
            vec![
                task(String::new(), "flojos", "Repaso de tus 3 temas más flojos".into(), 90, json!({})),
                task(String::new(), "fallos", "Banco de fallos".into(), 30, json!({})),
                task(String::new(), "mixto", "Test mezclado (40 preguntas)".into(), 40, json!({ "n": 40 })),
            ]
        };
        push("Recta final", "final", if last { "Último día: repaso ligero".into() } else if k % 2 == 0 { "Simulacro".into() } else { "Fallos y temas flojos".into() }, tareas, &mut j);
    }

    // Ids estables de tareas.
    for jo in j.iter_mut() {
        let n = jo["n"].as_u64().unwrap_or(0) as usize;
        if let Some(ts) = jo["tareas"].as_array_mut() {
            for (k, t) in ts.iter_mut().enumerate() {
                t["id"] = json!(tid("t", n, k + 1));
            }
        }
    }
    let total = j.len();
    {
        let mut s = st.store.lock().unwrap();
        crate::agenda::reset(&mut s)?;
        let list = s.list_mut("jornadas")?;
        list.clear();
        list.extend(j);
        s.data.profile["planStart"] = json!(start);
        s.data.profile["planDays"] = json!(total);
        s.persist()?;
    }
    let _ = app.emit("data-changed", ());
    Ok(json!({ "jornadas": total, "fin": add_days(start, total as i64 - 1), "fases": { "v1": d1, "v2": d2, "v3": d3, "final": d4 } }))
}

// ---------- utilidades de almacenamiento ----------
fn jornadas(app: &AppHandle) -> Vec<Value> {
    let st = app.state::<AppState>();
    let s = st.store.lock().unwrap();
    let mut v = s.data.lists.get("jornadas").cloned().unwrap_or_default();
    v.sort_by_key(|x| x["n"].as_u64().unwrap_or(0));
    v
}

fn with_jornada<R>(app: &AppHandle, jid: &str, f: impl FnOnce(&mut Value) -> R) -> Option<R> {
    let st = app.state::<AppState>();
    let mut s = st.store.lock().unwrap();
    let r = s.data.lists.get_mut("jornadas").and_then(|a| a.iter_mut().find(|x| x["id"] == json!(jid))).map(|j| {
        let r = f(j);
        j["updated"] = json!(crate::store::now_ms());
        r
    });
    let _ = s.persist();
    r
}

fn with_task(app: &AppHandle, jid: &str, task_id: &str, f: impl FnOnce(&mut Value)) {
    with_jornada(app, jid, |j| {
        if let Some(t) = j["tareas"].as_array_mut().and_then(|a| a.iter_mut().find(|t| t["id"] == json!(task_id))) {
            f(t);
        }
    });
}

fn log(app: &AppHandle, jid: &str, msg: &str) {
    with_jornada(app, jid, |j| {
        j["prepMsg"] = json!(msg);
    });
    let _ = app.emit("engine", json!({ "jornada": jid, "msg": msg }));
}

fn tema(app: &AppHandle, id: &str) -> Option<Value> {
    let st = app.state::<AppState>();
    let s = st.store.lock().unwrap();
    s.data.lists.get("temas").and_then(|a| a.iter().find(|t| t["id"] == json!(id)).cloned())
}

fn save(app: &AppHandle, list: &str, item: Value) -> Result<Value, String> {
    let st = app.state::<AppState>();
    let mut s = st.store.lock().unwrap();
    let r = s.upsert(list, item)?;
    s.persist()?;
    Ok(r)
}

fn questions_of(app: &AppHandle, f: impl Fn(&Value) -> bool) -> Vec<Value> {
    let st = app.state::<AppState>();
    let s = st.store.lock().unwrap();
    s.data.lists.get("preguntas").map(|a| a.iter().filter(|q| f(q)).cloned().collect()).unwrap_or_default()
}

// ---------- NotebookLM por tema ----------
async fn notebook_for(app: &AppHandle, t: &Value) -> Result<String, String> {
    let id = s(&t["id"]);
    let set = |k: &str, v: Value| {
        let st = app.state::<AppState>();
        let mut st2 = st.store.lock().unwrap();
        if let Some(x) = st2.data.lists.get_mut("temas").and_then(|a| a.iter_mut().find(|x| x["id"] == json!(id))) {
            x[k] = v;
        }
        let _ = st2.persist();
    };
    let cur = tema(app, &id).unwrap_or_else(|| t.clone());
    let url = match cur["nlmUrl"].as_str().filter(|u| !u.is_empty()) {
        Some(u) => u.to_string(),
        None => {
            let u = nlm::new_notebook(app).await?;
            set("nlmUrl", json!(u));
            set("nlmSource", json!(false));
            u
        }
    };
    // nlmSource ausente = cuaderno antiguo que ya tiene la fuente.
    if cur["nlmSource"] == json!(false) || cur["nlmUrl"].as_str().map(|u| u.is_empty()).unwrap_or(true) {
        let text = temario::text(app, &id)?;
        let head = format!("TEMA {}. {}\n\n", t["num"], s(&t["title"]));
        nlm::add_source(app, &url, &format!("{} · {}", tnum(t), s(&t["title"])), &(head + &text)).await?;
        set("nlmSource", json!(true));
    }
    Ok(url)
}

fn quote(text: &str, from_end: bool) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let n = words.len().min(14);
    let w = if from_end { &words[words.len() - n..] } else { &words[..n] };
    w.join(" ")
}

const NLM_RULES: &str = "Usa solo la fuente de este cuaderno. Escribe en español. No ofrezcas buscar en la web ni termines con preguntas. Sin introducción: empieza directamente con el contenido.";

fn resumen_prompt(opo: &str, tema: &str, section: &str, ap: &Value) -> String {
    format!(
        "Haz un RESUMEN DE ESTUDIO de la parte del tema «{tema}» que empieza en «{a}» y termina en «{b}». Es para un opositor{opo} que se examina con un test de 3 opciones. \
         Tipo de contenido: {tipo}. Céntrate en: {enf}. Estructúralo con títulos cortos y viñetas; resalta en negrita cifras, plazos, artículos, órganos y definiciones literales que puedan caer. \
         Termina con un apartado «Datos que caen en el test» con 5-10 viñetas. Máximo 700 palabras. {NLM_RULES}",
        a = quote(section, false), b = quote(section, true), tipo = s(&ap["tipo"]), enf = s(&ap["enfoque"])
    )
}

fn esquema_prompt(tema: &str, section: &str, ap: &Value) -> String {
    let formato = match ap["formato_esquema"].as_str() {
        Some("tabla") => "una o varias TABLAS comparativas (tipos, cifras, características) seguidas de un breve árbol de conceptos",
        Some("pasos") => "una SECUENCIA numerada de pasos o fases, con lo que se hace y lo que se comprueba en cada uno",
        _ => "un ÁRBOL jerárquico de viñetas anidadas (máximo 3 niveles), con palabras clave, no frases largas",
    };
    format!(
        "Haz un ESQUEMA para memorizar la parte del tema «{tema}» que empieza en «{a}» y termina en «{b}». Formato: {formato}. \
         Incluye todas las clasificaciones, cifras, plazos y artículos de esa parte. {NLM_RULES}",
        a = quote(section, false), b = quote(section, true)
    )
}

fn vuelta_prompt(opo: &str, tema: &str) -> String {
    format!(
        "Prepara una HOJA DE REPASO de todo el tema «{tema}» para la vuelta de repaso de un opositor{opo}, con test de 3 opciones: \
         1) esquema general del tema en viñetas anidadas; 2) tabla con todas las cifras, plazos, porcentajes y artículos que aparecen; \
         3) los 10 puntos que más se preguntan y las confusiones típicas (qué se suele confundir con qué). {NLM_RULES}"
    )
}


// ---------- vídeos y mapas mentales de NotebookLM ----------
fn task_now(app: &AppHandle, jid: &str, task_id: &str) -> Option<Value> {
    jornadas(app).into_iter().find(|j| j["id"] == json!(jid)).and_then(|j| j["tareas"].as_array().and_then(|a| a.iter().find(|t| t["id"] == json!(task_id)).cloned()))
}

/// Datos de la parte del tema que toca en una tarea de estudio: (tema, nombre, texto, etiqueta de partes).
fn study_part(app: &AppHandle, t: &Value) -> Result<(Value, String, String, String), String> {
    let tm = tema(app, &s(&t["temaId"])).ok_or("Tema no encontrado")?;
    let name = format!("{} {}", tnum(&tm), s(&tm["title"]));
    let parts = temario::chunks(&temario::text(app, &s(&tm["id"]))?);
    if parts.is_empty() {
        return Err("El tema no tiene texto".into());
    }
    let (a, b) = (t["desde"].as_u64().unwrap_or(0) as usize, t["hasta"].as_u64().unwrap_or(0) as usize);
    let b = b.min(parts.len() - 1);
    let a = a.min(b);
    let section = parts[a..=b].join("\n\n");
    let parte = if a == b { format!("Parte {}/{}", a + 1, parts.len()) } else { format!("Partes {}-{}/{}", a + 1, b + 1, parts.len()) };
    Ok((tm, name, section, parte))
}

fn focus(t: &Value) -> (String, String) {
    (s(&t["enfoque"]["titulo"]), s(&t["enfoque"]["enfoque"]))
}

fn mapa_topic(name: &str, section: &str, t: &Value) -> String {
    let (tit, enf) = focus(t);
    format!(
        "Mapa conceptual para estudiar SOLO la parte del tema «{name}» que empieza en «{a}» y termina en «{b}»{tit}. {enf}Incluye clasificaciones, órganos, cifras, fechas, plazos y artículos de esa parte. En español.",
        a = quote(section, false), b = quote(section, true),
        tit = if tit.is_empty() { String::new() } else { format!(" ({tit})") },
        enf = if enf.is_empty() { String::new() } else { format!("Céntrate en: {enf}. ") }
    )
}

fn video_topic(opo: &str, name: &str, section: &str, t: &Value) -> String {
    let (tit, enf) = focus(t);
    format!(
        "Explica a un opositor{opo}, con examen tipo test de 3 opciones, SOLO la parte del tema «{name}» que empieza en «{a}» y termina en «{b}»{tit}. {enf}Resalta las cifras, fechas, plazos, artículos y definiciones que pueden caer en el test y las confusiones típicas. En español.",
        a = quote(section, false), b = quote(section, true),
        tit = if tit.is_empty() { String::new() } else { format!(" ({tit})") },
        enf = if enf.is_empty() { String::new() } else { format!("Céntrate en: {enf}. ") }
    )
}

fn tree_md(n: &Value, depth: usize, out: &mut String) {
    let name = s(&n["name"]);
    match depth {
        0 => out.push_str(&format!("## {name}\n\n")),
        1 => out.push_str(&format!("- **{name}**\n")),
        _ => out.push_str(&format!("{}- {name}\n", "  ".repeat(depth - 1))),
    }
    for c in n["children"].as_array().cloned().unwrap_or_default() {
        tree_md(&c, depth + 1, out);
    }
}

/// Guarda un archivo descargado de NotebookLM en «Archivos» de la app; la sincronización lo sube
/// a la carpeta de Drive del tema (Apuntes/Tema N - …).
fn save_media(app: &AppHandle, src: &std::path::Path, name: &str, tm: &Value, jid: &str, kind: &str) -> Result<Value, String> {
    let st = app.state::<AppState>();
    let ext = src.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = format!("{}.{ext}", name.replace('/', " de ").replace(['\\', ':', '*', '?', '"', '<', '>', '|'], "-").chars().take(120).collect::<String>().trim());
    let stored = format!("{}-{}", crate::store::new_id(), name);
    std::fs::create_dir_all(&st.files_dir).map_err(|e| e.to_string())?;
    if std::fs::rename(src, st.files_dir.join(&stored)).is_err() {
        std::fs::copy(src, st.files_dir.join(&stored)).map_err(|e| format!("No se pudo guardar {name}: {e}"))?;
        let _ = std::fs::remove_file(src);
    }
    let size = std::fs::metadata(st.files_dir.join(&stored)).map(|m| m.len()).unwrap_or(0);
    save(app, "files", json!({
        "name": name, "path": stored, "size": size, "ext": ext,
        "folder": format!("NotebookLM · {}", tnum(tm)), "temaId": s(&tm["id"]),
        "date": today(), "nlm": true, "kind": kind, "jornadaId": jid
    }))
}

fn audio_topic(opo: &str, name: &str, section: &str, t: &Value) -> String {
    let (tit, enf) = focus(t);
    format!(
        "Clase en formato podcast para un opositor{opo}, con examen tipo test de 3 opciones: explica SOLO la parte del tema «{name}» que empieza en «{a}» y termina en «{b}»{tit}. {enf}Explícalo con claridad y ejemplos, destaca las cifras, fechas, plazos, artículos y definiciones que pueden caer en el test y las confusiones típicas, y termina repasando los datos clave. En español.",
        a = quote(section, false), b = quote(section, true),
        tit = if tit.is_empty() { String::new() } else { format!(" ({tit})") },
        enf = if enf.is_empty() { String::new() } else { format!("Céntrate en: {enf}. ") }
    )
}

fn audio_vuelta_topic(opo: &str, name: &str, fase: &str) -> String {
    format!(
        "Clase de repaso en formato podcast de todo el tema «{name}» para la {fase} de un opositor{opo}, con examen tipo test de 3 opciones: repasa la estructura del tema, todas las cifras, plazos y artículos importantes, los puntos que más se preguntan y las confusiones típicas, y termina con un resumen de los datos clave. En español."
    )
}

/// Encarga o recoge un resumen de audio o de vídeo de NotebookLM para una tarea.
async fn overview(app: &AppHandle, jid: &str, task_id: &str, tm: &Value, kind: nlm::Overview, topic: &str, base: &str) -> Result<(), String> {
    let (p, what) = match kind {
        nlm::Overview::Audio => ("audio", "la clase en audio"),
        nlm::Overview::Video => ("video", "el vídeo"),
    };
    let (k_art, k_at, k_done, k_file, k_tries) = (format!("{p}Art"), format!("{p}At"), format!("{p}Done"), format!("{p}File"), format!("{p}Tries"));
    let Some(t) = task_now(app, jid, task_id) else { return Ok(()) };
    if t[&k_done] == json!(true) || t[&k_tries].as_u64().unwrap_or(0) >= VIDEO_TRIES {
        return Ok(());
    }
    let url = notebook_for(app, tm).await?;
    let fail = |e: String| {
        with_task(app, jid, task_id, |x| { x[&k_art] = Value::Null; x[&k_tries] = json!(x[&k_tries].as_u64().unwrap_or(0) + 1); x["mediaErr"] = json!(e); });
    };
    if let Some(art) = t[&k_art].as_str().filter(|a| !a.is_empty()) {
        match nlm::fetch_overview(app, &url, art).await? {
            nlm::ArtState::Ready(title, path) => {
                log(app, jid, &format!("NotebookLM: guardando {what} de {base}"));
                let label = match kind {
                    nlm::Overview::Audio => format!("{base} · Clase (audio) — {title}"),
                    nlm::Overview::Video => format!("{base} · Vídeo — {title}"),
                };
                let f = save_media(app, &path, &label, tm, jid, p)?;
                with_task(app, jid, task_id, |x| { x[&k_done] = json!(true); x[&k_file] = f["id"].clone(); x["mediaErr"] = Value::Null; });
                crate::schedule_sync(app);
            }
            nlm::ArtState::Generating => {
                if crate::store::now_ms() - t[&k_at].as_i64().unwrap_or(0) > VIDEO_MAX_MIN * 60_000 {
                    fail(format!("{what} llevaba demasiado tiempo generándose"));
                }
            }
            nlm::ArtState::Missing => fail(format!("NotebookLM no terminó {what}")),
        }
    } else {
        log(app, jid, &format!("NotebookLM: encargando {what} de {base}"));
        match nlm::start_overview(app, &url, kind, topic).await {
            Ok(art) => with_task(app, jid, task_id, |x| { x[&k_art] = json!(art); x[&k_at] = json!(crate::store::now_ms()); }),
            Err(e) => {
                fail(e.clone());
                return Err(e);
            }
        }
    }
    Ok(())
}

/// Material de NotebookLM de una tarea: en las de estudio, mapa mental (se espera), clase en
/// audio y vídeo (se encargan y se recogen en pasadas posteriores); en las de vuelta, la clase
/// de repaso del tema completo en audio.
async fn media_task(app: &AppHandle, jid: &str, task_id: &str) -> Result<(), String> {
    let Some(j) = jornadas(app).into_iter().find(|j| j["id"] == json!(jid)) else { return Ok(()) };
    let Some(t) = task_now(app, jid, task_id) else { return Ok(()) };
    match t["tipo"].as_str().unwrap_or("") {
        "estudio" => {}
        "vuelta" => {
            let tm = tema(app, &s(&t["temaId"])).ok_or("Tema no encontrado")?;
            let fase = s(&j["fase"]);
            let name = format!("{} {}", tnum(&tm), s(&tm["title"]));
            let base = format!("{} · Repaso ({fase})", tnum(&tm));
            return overview(app, jid, task_id, &tm, nlm::Overview::Audio, &audio_vuelta_topic(&local::opo(app), &name, &fase), &base).await;
        }
        _ => return Ok(()),
    }
    let (tm, name, section, parte) = study_part(app, &t)?;
    let base = format!("{} · {parte}", tnum(&tm));
    let mut first_err: Option<String> = None;
    // 1) Mapa mental (imagen + apunte con el esquema en texto).
    if t["mapaDone"] != json!(true) && t["mapaTries"].as_u64().unwrap_or(0) < VIDEO_TRIES {
        log(app, jid, &format!("NotebookLM: mapa mental de {base}"));
        let url = notebook_for(app, &tm).await?;
        match nlm::mind_map(app, &url, &mapa_topic(&name, &section, &t)).await {
            Ok((title, tree, png)) => {
                let label = format!("{base} · Mapa mental — {title}");
                let file = match png {
                    Some(p) => Some(save_media(app, &p, &label, &tm, jid, "mapa")?["id"].clone()),
                    None => None,
                };
                let mut md = String::new();
                if !tree.is_null() {
                    tree_md(&tree, 0, &mut md);
                }
                let note = if md.is_empty() { Value::Null } else {
                    save(app, "notes", json!({ "title": label, "body": md, "temaId": s(&tm["id"]), "date": today(), "auto": true, "kind": "mapa", "jornadaId": jid }))?["id"].clone()
                };
                with_task(app, jid, task_id, |x| { x["mapaDone"] = json!(true); x["mapaFile"] = file.unwrap_or(Value::Null); x["mapaNote"] = note; });
                crate::schedule_sync(app);
            }
            Err(e) => {
                with_task(app, jid, task_id, |x| { x["mapaTries"] = json!(x["mapaTries"].as_u64().unwrap_or(0) + 1); x["mediaErr"] = json!(e.clone()); });
                first_err = Some(e);
            }
        }
    }
    // 2) Clase en audio (primero: es lo que se escucha por la mañana) y vídeo.
    let t = task_now(app, jid, task_id).unwrap_or(t);
    for (kind, topic) in [(nlm::Overview::Audio, audio_topic(&local::opo(app), &name, &section, &t)), (nlm::Overview::Video, video_topic(&local::opo(app), &name, &section, &t))] {
        if let Err(e) = overview(app, jid, task_id, &tm, kind, &topic, &base).await {
            first_err.get_or_insert(e);
        }
    }
    first_err.map_or(Ok(()), Err)
}

/// Pasada de vídeos/mapas por las jornadas ya preparadas (la de hoy y la siguiente).
pub async fn media_pass(app: &AppHandle) {
    if MEDIA_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let _guard = scopeguard(|| MEDIA_RUNNING.store(false, Ordering::SeqCst));
    let js: Vec<Value> = jornadas(app).into_iter().filter(|j| matches!(j["estado"].as_str(), Some("lista") | Some("activa") | Some("hecha"))).collect();
    // Las hechas solo si les falta recoger un audio o vídeo ya encargado.
    for j in js.iter().rev().take(4) {
        let jid = s(&j["id"]);
        for t in j["tareas"].as_array().cloned().unwrap_or_default() {
            let pending = |k: &str| !t[k].as_str().unwrap_or("").is_empty();
            if !matches!(t["tipo"].as_str(), Some("estudio") | Some("vuelta")) || (j["estado"] == json!("hecha") && !pending("videoArt") && !pending("audioArt")) {
                continue;
            }
            if let Err(e) = media_task(app, &jid, &s(&t["id"])).await {
                eprintln!("media {jid}: {e}");
            }
            let _ = app.emit("data-changed", ());
        }
        with_jornada(app, &jid, |x| { x["prepMsg"] = json!(""); });
    }
}

// ---------- preparación de una jornada ----------
async fn gen_questions(app: &AppHandle, jid: &str, t: &Value, chunk_idx: usize, section: &str, n: u32, fecha: &str) -> Result<usize, String> {
    let id = s(&t["id"]);
    let avoid: Vec<String> = questions_of(app, |q| q["temaId"] == json!(id) && q["chunk"].as_u64() == Some(chunk_idx as u64)).iter().filter_map(|q| q["pregunta"].as_str().map(String::from)).collect();
    let qs = local::questions(app, &format!("{} {}", tnum(t), s(&t["title"])), section, n, &avoid).await?;
    let k = qs.len();
    for mut q in qs {
        q["temaId"] = json!(id);
        q["chunk"] = json!(chunk_idx);
        q["jornadaId"] = json!(jid);
        q["box"] = json!(0);
        q["next"] = json!(fecha);
        q["ok"] = json!(0);
        q["ko"] = json!(0);
        q["created"] = json!(crate::store::now_ms());
        save(app, "preguntas", q)?;
    }
    Ok(k)
}

async fn prep_task(app: &AppHandle, j: &Value, t: &Value) -> Result<(), String> {
    let jid = s(&j["id"]);
    let task_id = s(&t["id"]);
    let fecha = s(&j["fecha"]);
    match t["tipo"].as_str().unwrap_or("") {
        "estudio" => {
            let tm = tema(app, &s(&t["temaId"])).ok_or("Tema no encontrado")?;
            let name = format!("{} {}", tnum(&tm), s(&tm["title"]));
            let parts = temario::chunks(&temario::text(app, &s(&tm["id"]))?);
            let (a, b) = (t["desde"].as_u64().unwrap_or(0) as usize, t["hasta"].as_u64().unwrap_or(0) as usize);
            let b = b.min(parts.len().saturating_sub(1));
            let section = parts[a.min(b)..=b].join("\n\n");
            // 1) Preguntas con la IA local (8 por parte), si aún no hay.
            if t["qDone"] != json!(true) {
                let mut total = 0;
                for (k, p) in parts.iter().enumerate().take(b + 1).skip(a) {
                    log(app, &jid, &format!("IA local: preguntas de {} (parte {}/{})", tnum(&tm), k + 1, parts.len()));
                    total += gen_questions(app, &jid, &tm, k, p, 8, &fecha).await?;
                }
                with_task(app, &jid, &task_id, |x| { x["qDone"] = json!(true); x["preguntas"] = json!(total); });
            }
            // 2) Resumen y esquema con NotebookLM, con el enfoque que decide la IA local.
            if t["nlmDone"] != json!(true) {
                log(app, &jid, &format!("IA local: decidiendo cómo estudiar {}", tnum(&tm)));
                let ap = local::approach(app, &name, &section).await;
                log(app, &jid, &format!("NotebookLM: cuaderno de {}", tnum(&tm)));
                let url = notebook_for(app, &tm).await?;
                let titulo = s(&ap["titulo"]);
                let parte = if a == b { format!("Parte {}/{}", a + 1, parts.len()) } else { format!("Partes {}-{}/{}", a + 1, b + 1, parts.len()) };
                let mut notes = vec![];
                for (kind, prompt) in [("Resumen", resumen_prompt(&local::opo(app), &name, &section, &ap)), ("Esquema", esquema_prompt(&name, &section, &ap))] {
                    log(app, &jid, &format!("NotebookLM: {} de {} ({parte})", kind.to_lowercase(), tnum(&tm)));
                    let md = nlm::ask(app, &url, &prompt).await?;
                    let n = save(app, "notes", json!({
                        "title": format!("{} · {parte} · {kind}{}", tnum(&tm), if titulo.is_empty() { String::new() } else { format!(" — {titulo}") }),
                        "body": md, "temaId": s(&tm["id"]), "date": fecha, "auto": true, "kind": kind.to_lowercase(), "jornadaId": jid
                    }))?;
                    notes.push(n["id"].clone());
                }
                with_task(app, &jid, &task_id, |x| {
                    x["nlmDone"] = json!(true);
                    x["notes"] = json!(notes);
                    x["enfoque"] = ap.clone();
                    if !titulo.is_empty() { x["label"] = json!(format!("{} · {}", s(&x["label"]), titulo)); }
                });
            }
        }
        "vuelta" => {
            if t["nlmDone"] == json!(true) || j["fase"] != json!("2ª vuelta") {
                return Ok(());
            }
            let tm = tema(app, &s(&t["temaId"])).ok_or("Tema no encontrado")?;
            let name = format!("{} {}", tnum(&tm), s(&tm["title"]));
            log(app, &jid, &format!("NotebookLM: hoja de repaso de {}", tnum(&tm)));
            let url = notebook_for(app, &tm).await?;
            let md = nlm::ask(app, &url, &vuelta_prompt(&local::opo(app), &name)).await?;
            let n = save(app, "notes", json!({ "title": format!("{} · Hoja de repaso (2ª vuelta)", tnum(&tm)), "body": md, "temaId": s(&tm["id"]), "date": fecha, "auto": true, "kind": "repaso", "jornadaId": jid }))?;
            with_task(app, &jid, &task_id, |x| { x["nlmDone"] = json!(true); x["notes"] = json!([n["id"].clone()]); });
        }
        "testtema" => {
            let tm = tema(app, &s(&t["temaId"])).ok_or("Tema no encontrado")?;
            let id = s(&tm["id"]);
            let need = t["n"].as_u64().unwrap_or(20) as usize;
            let parts = temario::chunks(&temario::text(app, &id)?);
            // Preguntas que no se han visto en los últimos días: si faltan, se crean de las partes con menos preguntas.
            for _ in 0..3 {
                let have = questions_of(app, |q| q["temaId"] == json!(id) && s(&q["last"]) < add_days(&fecha, -6)).len();
                if have >= need || parts.is_empty() {
                    break;
                }
                let counts: Vec<usize> = (0..parts.len()).map(|k| questions_of(app, |q| q["temaId"] == json!(id) && q["chunk"].as_u64() == Some(k as u64)).len()).collect();
                let k = (0..parts.len()).min_by_key(|k| counts[*k]).unwrap_or(0);
                log(app, &jid, &format!("IA local: más preguntas de {} (parte {}/{})", tnum(&tm), k + 1, parts.len()));
                gen_questions(app, &jid, &tm, k, &parts[k], 8, &fecha).await?;
            }
        }
        "flojos" => {
            // Elige los 3 temas con peor porcentaje de aciertos en el banco.
            let qs = questions_of(app, |_| true);
            let mut acc: std::collections::HashMap<String, (f64, f64)> = Default::default();
            for q in &qs {
                let e = acc.entry(s(&q["temaId"])).or_default();
                e.0 += q["ok"].as_f64().unwrap_or(0.0);
                e.1 += q["ok"].as_f64().unwrap_or(0.0) + q["ko"].as_f64().unwrap_or(0.0);
            }
            let mut v: Vec<(String, f64)> = acc.into_iter().filter(|(_, (_, n))| *n >= 5.0).map(|(k, (o, n))| (k, o / n)).collect();
            v.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            let names: Vec<String> = v.iter().take(3).filter_map(|(id, _)| tema(app, id).map(|t| tnum(&t))).collect();
            let ids: Vec<String> = v.iter().take(3).map(|x| x.0.clone()).collect();
            if !names.is_empty() {
                with_task(app, &jid, &task_id, |x| { x["label"] = json!(format!("Repaso de tus temas más flojos: {}", names.join(", "))); x["temas"] = json!(ids); });
            }
        }
        _ => {}
    }
    Ok(())
}

async fn prepare(app: &AppHandle, j: &Value) {
    let jid = s(&j["id"]);
    with_jornada(app, &jid, |x| { x["estado"] = json!("preparando"); });
    let _ = app.emit("data-changed", ());
    let mut errors = vec![];
    for t in j["tareas"].as_array().cloned().unwrap_or_default() {
        if let Err(e) = prep_task(app, j, &t).await {
            errors.push(format!("{}: {e}", s(&t["label"])));
        }
        let _ = app.emit("data-changed", ());
    }
    // Mapas mentales y vídeos: si fallan no bloquean la jornada (se reintentan en segundo plano).
    for t in j["tareas"].as_array().cloned().unwrap_or_default() {
        if let Err(e) = media_task(app, &jid, &s(&t["id"])).await {
            eprintln!("media {jid}: {e}");
        }
        let _ = app.emit("data-changed", ());
    }
    // El test del día: preguntas nuevas de hoy + las que tocan repasar (hasta 40).
    let fecha = s(&j["fecha"]);
    let nuevas = questions_of(app, |q| q["jornadaId"] == json!(jid)).len();
    let due = questions_of(app, |q| q["jornadaId"] != json!(jid) && s(&q["next"]) <= fecha).len();
    let n = (nuevas + due.min(40usize.saturating_sub(nuevas))).max(10.min(nuevas + due));
    let attempts = j["prepAttempts"].as_u64().unwrap_or(0) + 1;
    with_jornada(app, &jid, |x| {
        if let Some(ts) = x["tareas"].as_array_mut() {
            for t in ts.iter_mut().filter(|t| t["tipo"] == json!("test")) {
                t["n"] = json!(n);
                t["label"] = json!(format!("Test del día ({n} preguntas: {nuevas} nuevas y repaso)"));
                t["min"] = json!(n.max(10));
            }
        }
        x["prepAttempts"] = json!(attempts);
        x["prepErrores"] = json!(errors);
        x["prepAt"] = json!(crate::store::now_ms());
        x["prepMsg"] = json!("");
        // Con errores se reintenta más tarde; tras varios intentos se abre igualmente (se puede estudiar con el PDF).
        x["estado"] = json!(if errors.is_empty() || attempts >= PREP_ATTEMPTS { "lista" } else { "pendiente" });
    });
    let _ = app.emit("data-changed", ());
}

// ---------- ciclo ----------
fn all_done(j: &Value) -> bool {
    j["tareas"].as_array().map(|a| a.iter().all(|t| t["done"] == json!(true))).unwrap_or(false)
}

/// Un paso del motor. Se llama al abrir la app, cada pocos minutos y al marcar tareas.
pub async fn tick(app: &AppHandle) {
    crate::agenda::touch(app);
    advance(app).await;
    crate::agenda::touch(app);
}

async fn advance(app: &AppHandle) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let _guard = scopeguard(|| RUNNING.store(false, Ordering::SeqCst));
    for _ in 0..3 {
        let js = jornadas(app);
        let Some(cur) = js.iter().find(|j| j["estado"] != json!("hecha")).cloned() else { return };
        let prev = js.iter().rev().find(|j| j["n"].as_u64() < cur["n"].as_u64() && j["estado"] == json!("hecha"));
        let jid = s(&cur["id"]);
        let start = { app.state::<AppState>().store.lock().unwrap().data.profile["planStart"].as_str().unwrap_or("").to_string() };
        match cur["estado"].as_str().unwrap_or("pendiente") {
            "pendiente" | "preparando" => {
                // Tras un fallo, espera 20 minutos antes de reintentar.
                let last = cur["prepAt"].as_i64().unwrap_or(0);
                if cur["prepAttempts"].as_u64().unwrap_or(0) > 0 && crate::store::now_ms() - last < 20 * 60 * 1000 {
                    return;
                }
                prepare(app, &cur).await;
                continue;
            }
            "lista" => {
                let t = today();
                let ok_date = t >= start && !crate::agenda::today_is_free(app) && prev.map(|p| s(&p["hechaEl"]) < t).unwrap_or(true);
                if !ok_date {
                    return;
                }
                let no_fallos = questions_of(app, |q| q["ko"].as_u64().unwrap_or(0) > 0 && q["box"].as_u64().unwrap_or(0) <= 2).is_empty();
                with_jornada(app, &jid, |x| {
                    x["estado"] = json!("activa");
                    x["activadaEl"] = json!(t);
                    if let Some(ts) = x["tareas"].as_array_mut() {
                        for tk in ts.iter_mut().filter(|tk| tk["tipo"] == json!("fallos") && no_fallos) {
                            tk["done"] = json!(true);
                            tk["auto"] = json!("Sin fallos pendientes");
                        }
                    }
                });
                let _ = app.emit("data-changed", ());
                crate::gtasks::spawn_sync(app);
                return;
            }
            "activa" => {
                if all_done(&cur) {
                    with_jornada(app, &jid, |x| { x["estado"] = json!("hecha"); x["hechaEl"] = json!(today()); });
                    let _ = app.emit("data-changed", ());
                    continue; // prepara ya la siguiente
                }
                return;
            }
            _ => return,
        }
    }
}

struct Guard<F: FnMut()>(F);
impl<F: FnMut()> Drop for Guard<F> {
    fn drop(&mut self) {
        (self.0)()
    }
}
fn scopeguard<F: FnMut()>(f: F) -> Guard<F> {
    Guard(f)
}

/// Marca o desmarca una tarea de la jornada activa.
pub fn set_task(app: &AppHandle, jid: &str, task_id: &str, done: bool, by: &str) -> Result<(), String> {
    let ok = with_jornada(app, jid, |j| {
        if j["estado"] != json!("activa") {
            return false;
        }
        if let Some(t) = j["tareas"].as_array_mut().and_then(|a| a.iter_mut().find(|t| t["id"] == json!(task_id))) {
            t["done"] = json!(done);
            t["doneAt"] = if done { json!(crate::store::now_ms()) } else { Value::Null };
            t["changedAt"] = json!(crate::store::now_ms());
            t["doneBy"] = json!(by);
        }
        true
    })
    .unwrap_or(false);
    if !ok {
        return Err("Solo se pueden marcar tareas de la jornada de hoy.".into());
    }
    crate::agenda::touch(app);
    let _ = app.emit("data-changed", ());
    Ok(())
}

pub fn active(app: &AppHandle) -> Option<Value> {
    jornadas(app).into_iter().find(|j| j["estado"] == json!("activa"))
}

/// Lanza un paso del motor en segundo plano.
pub fn kick(app: &AppHandle) {
    let a2 = app.clone();
    tauri::async_runtime::spawn(async move { tick(&a2).await });
}

/// Bucle en segundo plano.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        let mut k = 0u64;
        loop {
            tick(&app).await;
            if k % 3 == 0 {
                media_pass(&app).await;
            }
            k += 1;
            tokio::time::sleep(std::time::Duration::from_secs(120)).await;
        }
    });
}

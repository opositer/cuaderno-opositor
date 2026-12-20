//! El plan de jornadas en el calendario.
//!
//! - Cada jornada de la semana (y de los próximos 7 días) es un evento del calendario
//!   «Oposiciones»; la sincronización normal lo lleva a Google Calendar. Al completarla, el evento
//!   queda como registro de lo trabajado.
//! - Posponer = marcar un día como libre (`profile.diasLibres`): esa jornada y las siguientes
//!   pasan al siguiente día disponible. No cuenta como retraso y se puede deshacer.
//! - Mover el evento de una jornada (en la app o en Google Calendar) hace lo mismo.
use crate::store::{e2s, Store};
use crate::AppState;
use chrono::{Datelike, Duration, Local, NaiveDate};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use tauri::{AppHandle, Emitter, Manager};

/// Un arrastre de más días en el calendario se toma por un error y se deshace.
const MAX_MOVE: i64 = 14;

type Days = BTreeSet<NaiveDate>;

fn parse(d: &Value) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(d.as_str()?, "%Y-%m-%d").ok()
}
fn iso(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}
fn next_free(mut d: NaiveDate, free: &Days) -> NaiveDate {
    while free.contains(&d) {
        d += Duration::days(1);
    }
    d
}
fn is_done(j: &Value) -> bool {
    j["estado"] == json!("hecha") || j["tareas"].as_array().map(|a| !a.is_empty() && a.iter().all(|t| t["done"] == json!(true))).unwrap_or(false)
}

pub fn free_days(store: &Store) -> Days {
    store.data.profile["diasLibres"].as_array().map(|a| a.iter().filter_map(parse).collect()).unwrap_or_default()
}

fn sorted(store: &Store) -> Vec<Value> {
    let mut v = store.data.lists.get("jornadas").cloned().unwrap_or_default();
    v.sort_by_key(|j| j["n"].as_u64().unwrap_or(0));
    v
}

/// Día real de cada jornada: las hechas, cuando se hicieron; el resto, una por día desde hoy.
fn schedule(store: &Store, today: NaiveDate) -> BTreeMap<String, NaiveDate> {
    let free = free_days(store);
    let mut out = BTreeMap::new();
    let mut prev: Option<NaiveDate> = None;
    for j in sorted(store) {
        let day = if j["estado"] == json!("hecha") {
            parse(&j["hechaEl"]).or_else(|| parse(&j["fecha"])).unwrap_or(today)
        } else if j["estado"] == json!("activa") {
            today
        } else {
            let mut d = parse(&j["fecha"]).unwrap_or(today).max(today);
            if let Some(p) = prev {
                d = d.max(p + Duration::days(1));
            }
            next_free(d, &free)
        };
        prev = Some(prev.map_or(day, |p| p.max(day)));
        out.insert(j["id"].as_str().unwrap_or("").to_string(), day);
    }
    out
}

/// Día en que la oposición estará lista: el de la última jornada. No hay fecha límite: cada día
/// pospuesto (o de retraso) la mueve.
pub fn end(store: &Store, today: NaiveDate) -> Option<String> {
    schedule(store, today).values().max().map(|d| iso(*d))
}

/// Guarda los días libres y recalcula la fecha prevista de lo que queda de plan.
fn set_free(store: &mut Store, free: &Days) {
    store.data.profile["diasLibres"] = json!(free.iter().map(|d| iso(*d)).collect::<Vec<_>>());
    let js = sorted(store);
    let Some(mut d) = parse(&store.data.profile["planStart"]).or_else(|| js.first().and_then(|j| parse(&j["fecha"]))) else { return };
    let mut dates = BTreeMap::new();
    for j in &js {
        d = next_free(d, free);
        dates.insert(j["id"].as_str().unwrap_or("").to_string(), iso(d));
        d += Duration::days(1);
    }
    for j in store.data.lists.get_mut("jornadas").into_iter().flatten() {
        if j["estado"] == json!("hecha") {
            continue;
        }
        if let Some(f) = j["id"].as_str().and_then(|id| dates.get(id)) {
            j["fecha"] = json!(f);
        }
    }
}

/// Lleva una jornada del día `from` al día `to` marcando (o quitando) días libres.
fn shift(store: &mut Store, from: NaiveDate, to: NaiveDate, today: NaiveDate) {
    let mut free = free_days(store);
    let (a, b, add) = if to > from { (from, to, true) } else { (to, from, false) };
    let mut d = a;
    while d < b {
        if add {
            free.insert(d);
        } else {
            free.remove(&d);
        }
        d += Duration::days(1);
    }
    set_free(store, &free);
    // La jornada que ya estaba abierta se cierra hasta su nuevo día; lo que tenga marcado se conserva.
    if free.contains(&today) {
        for j in store.data.lists.get_mut("jornadas").into_iter().flatten() {
            if j["estado"] == json!("activa") && !is_done(j) {
                j["estado"] = json!("lista");
            }
        }
    }
}

/// Pospone un día la jornada. Devuelve su nuevo día y el nuevo final del plan.
fn postpone(store: &mut Store, jid: &str, today: NaiveDate) -> Result<Value, String> {
    let j = sorted(store).into_iter().find(|j| j["id"] == json!(jid)).ok_or("Jornada no encontrada")?;
    if is_done(&j) {
        return Err("Esa jornada ya está hecha.".into());
    }
    let day = schedule(store, today)[jid];
    shift(store, day, day + Duration::days(1), today);
    let days = schedule(store, today);
    Ok(json!({ "dia": iso(days[jid]), "fin": end(store, today) }))
}

fn describe(j: &Value, done: bool, minutes: f64) -> (String, String) {
    let titulo = j["titulo"].as_str().unwrap_or("");
    let title = format!("{}Jornada {} · {titulo}", if done { "✓ " } else { "" }, j["n"]);
    let mut text = format!("{}\n", j["fase"].as_str().unwrap_or(""));
    let mut total = 0;
    for t in j["tareas"].as_array().into_iter().flatten() {
        let min = t["min"].as_i64().unwrap_or(0);
        total += min;
        text += &format!("{} {} ({min} min)\n", if t["done"] == json!(true) { "☑" } else { "☐" }, t["label"].as_str().unwrap_or(""));
    }
    text += &format!("Previsto: {} h {:02} min", total / 60, total % 60);
    if done {
        let m = minutes.round() as i64;
        text += &format!("\nEstudio registrado ese día: {} h {:02} min", m / 60, m % 60);
    } else {
        text += "\n\n¿No puedes ese día? Mueve este evento al día siguiente y el plan se ajusta solo.";
    }
    (title, text)
}

fn events_of_plan(store: &Store) -> Vec<Value> {
    store.data.lists.get("events").into_iter().flatten()
        .filter(|e| e["_deleted"] != json!(true) && e["jornadaId"].as_str().map(|x| !x.is_empty()).unwrap_or(false))
        .cloned().collect()
}

/// Pone al día los eventos del plan. Devuelve si cambió algo.
fn refresh(store: &mut Store, today: NaiveDate) -> Result<bool, String> {
    let mut changed = false;

    // 1) Eventos movidos a mano (aquí o en Google): mueven la jornada.
    for e in events_of_plan(store) {
        let jid = e["jornadaId"].as_str().unwrap_or("");
        let (Some(put), Some(now)) = (parse(&e["planDate"]), parse(&e["date"])) else { continue };
        let Some(j) = sorted(store).into_iter().find(|j| j["id"] == json!(jid)) else { continue };
        if put == now || is_done(&j) {
            continue;
        }
        let day = schedule(store, today)[jid];
        let target = now.max(today);
        if target != day && (target - day).num_days().abs() <= MAX_MOVE {
            shift(store, day, target, today);
            changed = true;
        }
    }

    // 2) Un evento por jornada, desde el lunes hasta el domingo (y siempre 7 días por delante).
    let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
    let until = (monday + Duration::days(6)).max(today + Duration::days(6));
    let days = schedule(store, today);
    let mut existing: BTreeMap<String, Value> = BTreeMap::new();
    for e in events_of_plan(store) {
        existing.entry(e["jornadaId"].as_str().unwrap_or("").to_string()).or_insert(e);
    }
    for j in sorted(store) {
        let jid = j["id"].as_str().unwrap_or("").to_string();
        let (day, done) = (days[&jid], is_done(&j));
        let old = existing.get(&jid);
        if day < monday || (day > until && old.is_none()) {
            continue;
        }
        let date = iso(day);
        let minutes: f64 = store.data.lists.get("sessions").into_iter().flatten().filter(|s| s["date"] == json!(date)).filter_map(|s| s["minutes"].as_f64()).sum();
        let (title, notes) = describe(&j, done, minutes);
        let stamp = format!("{title}\n{notes}");
        let mut e = old.cloned().unwrap_or_else(|| json!({ "time": "", "dur": null, "temaId": "" }));
        if e["date"] == json!(date) && e["planDate"] == json!(date) && e["planText"] == json!(stamp) && e["done"] == json!(done) {
            continue;
        }
        // Si el texto del plan no ha cambiado, se respeta lo que se haya escrito a mano en el evento.
        if e["planText"] != json!(stamp) {
            e["title"] = json!(title);
            e["notes"] = json!(notes);
            e["planText"] = json!(stamp);
        }
        e["kind"] = json!(match j["tipo"].as_str() { Some("repaso" | "vuelta") => "repaso", Some("final") => "simulacro", _ => "estudio" });
        e["date"] = json!(date);
        e["planDate"] = json!(date);
        e["jornadaId"] = json!(jid);
        e["done"] = json!(done);
        store.upsert("events", e)?;
        changed = true;
    }
    Ok(changed)
}

/// Al rehacer el plan: lo hecho queda como registro y lo pendiente se quita del calendario.
pub fn reset(store: &mut Store) -> Result<(), String> {
    for mut e in events_of_plan(store) {
        if e["done"] == json!(true) {
            e["jornadaId"] = json!("");
            store.upsert("events", e)?;
        } else {
            store.remove("events", e["id"].as_str().unwrap_or(""))?;
        }
    }
    store.data.profile["diasLibres"] = json!([]);
    Ok(())
}

pub fn today_is_free(app: &AppHandle) -> bool {
    free_days(&app.state::<AppState>().store.lock().unwrap()).contains(&Local::now().date_naive())
}

/// Actualiza el calendario sin programar una sincronización (la usa la propia sincronización).
pub fn update(app: &AppHandle) -> bool {
    let st = app.state::<AppState>();
    let mut s = st.store.lock().unwrap();
    match refresh(&mut s, Local::now().date_naive()) {
        Ok(true) => {
            let _ = s.persist();
            true
        }
        Ok(false) => false,
        Err(e) => {
            eprintln!("agenda: {e}");
            false
        }
    }
}

/// Actualiza el calendario y, si algo cambió, avisa a la interfaz y lo sube a Google.
pub fn touch(app: &AppHandle) {
    if update(app) {
        let _ = app.emit("data-changed", ());
        crate::schedule_sync(app);
    }
}

fn after_move(app: &AppHandle) {
    update(app);
    let _ = app.emit("data-changed", ());
    crate::schedule_sync(app);
    crate::engine::kick(app);
}

#[tauri::command]
pub fn jornada_postpone(app: AppHandle, jid: String) -> Result<Value, String> {
    let r = {
        let st = app.state::<AppState>();
        let mut s = st.store.lock().unwrap();
        let r = postpone(&mut s, &jid, Local::now().date_naive())?;
        s.persist()?;
        r
    };
    after_move(&app);
    Ok(r)
}

/// Deshace un día libre: el plan vuelve a usarlo.
#[tauri::command]
pub fn jornada_unfree(app: AppHandle, date: String) -> Result<(), String> {
    let d = NaiveDate::parse_from_str(&date, "%Y-%m-%d").map_err(e2s)?;
    {
        let st = app.state::<AppState>();
        let mut s = st.store.lock().unwrap();
        let mut free = free_days(&s);
        free.remove(&d);
        set_free(&mut s, &free);
        s.persist()?;
    }
    after_move(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Data;

    fn d(x: &str) -> NaiveDate {
        NaiveDate::parse_from_str(x, "%Y-%m-%d").unwrap()
    }
    /// Plan de 20 jornadas desde el domingo 22/12/2024; la 1.ª hecha.
    fn plan() -> Store {
        let mut s = Store { path: "no-se-escribe.json".into(), data: Data::default() };
        s.data.profile = json!({ "planStart": "2024-12-22" });
        let js = (1..=20i64).map(|n| json!({ "id": format!("j{n:03}"), "n": n, "fecha": iso(d("2024-12-22") + Duration::days(n - 1)),
            "fase": "1ª vuelta", "tipo": "estudio", "titulo": "Estudio", "estado": if n == 1 { "hecha" } else { "pendiente" },
            "hechaEl": if n == 1 { json!("2024-12-22") } else { Value::Null },
            "tareas": [{ "id": "a", "label": "Estudiar", "min": 60, "done": n == 1 }, { "id": "b", "label": "Test", "min": 30, "done": n == 1 }] })).collect();
        s.data.lists.insert("jornadas".into(), js);
        s
    }
    fn ev(s: &Store, jid: &str) -> Value {
        let v: Vec<Value> = events_of_plan(s).into_iter().filter(|e| e["jornadaId"] == json!(jid)).collect();
        assert_eq!(v.len(), 1, "un solo evento de {jid}");
        v[0].clone()
    }
    fn set(s: &mut Store, jid: &str, k: &str, v: Value) {
        s.data.lists.get_mut("jornadas").unwrap().iter_mut().find(|j| j["id"] == json!(jid)).unwrap()[k] = v;
    }
    fn drag(s: &mut Store, jid: &str, to: &str) {
        s.data.lists.get_mut("events").unwrap().iter_mut().find(|e| e["jornadaId"] == json!(jid)).unwrap()["date"] = json!(to);
    }

    #[test]
    fn registra_la_semana_una_sola_vez() {
        let mut s = plan();
        assert!(refresh(&mut s, d("2024-12-22")).unwrap());
        assert_eq!(events_of_plan(&s).len(), 7);
        assert_eq!(ev(&s, "j001")["done"], json!(true));
        assert!(ev(&s, "j001")["title"].as_str().unwrap().starts_with("✓"));
        assert_eq!(ev(&s, "j007")["date"], json!("2024-12-28"));
        assert!(!refresh(&mut s, d("2024-12-22")).unwrap(), "sin cambios no se toca nada");
    }

    #[test]
    fn posponer_desplaza_y_se_deshace() {
        let mut s = plan();
        refresh(&mut s, d("2024-12-23")).unwrap();
        let r = postpone(&mut s, "j005", d("2024-12-23")).unwrap();
        assert_eq!(r["dia"], json!("2024-12-27"));
        assert_eq!(r["fin"], json!("2025-01-11"));
        refresh(&mut s, d("2024-12-23")).unwrap();
        assert_eq!(ev(&s, "j004")["date"], json!("2024-12-25"));
        assert_eq!(ev(&s, "j005")["date"], json!("2024-12-27"));
        assert_eq!(ev(&s, "j006")["date"], json!("2024-12-28"));
        set_free(&mut s, &Days::new());
        refresh(&mut s, d("2024-12-23")).unwrap();
        assert_eq!(ev(&s, "j005")["date"], json!("2024-12-26"));
        assert_eq!(end(&s, d("2024-12-23")), Some("2025-01-10".into()));
        assert!(postpone(&mut s, "j001", d("2024-12-23")).is_err());
    }

    #[test]
    fn posponer_hoy_cierra_la_jornada_y_conserva_lo_marcado() {
        let mut s = plan();
        set(&mut s, "j002", "estado", json!("activa"));
        s.data.lists.get_mut("jornadas").unwrap()[1]["tareas"][0]["done"] = json!(true);
        let r = postpone(&mut s, "j002", d("2024-12-23")).unwrap();
        assert_eq!(r["dia"], json!("2024-12-24"));
        let j = &sorted(&s)[1];
        assert_eq!(j["estado"], json!("lista"));
        assert_eq!(j["tareas"][0]["done"], json!(true));
    }

    #[test]
    fn mover_el_evento_en_google_mueve_el_plan() {
        let mut s = plan();
        refresh(&mut s, d("2024-12-23")).unwrap();
        drag(&mut s, "j003", "2024-12-25");
        assert!(refresh(&mut s, d("2024-12-23")).unwrap());
        assert_eq!(ev(&s, "j003")["date"], json!("2024-12-25"));
        assert_eq!(ev(&s, "j004")["date"], json!("2024-12-26"));
        assert_eq!(free_days(&s), Days::from([d("2024-12-24")]));
        // De vuelta a su sitio: se deshace.
        drag(&mut s, "j003", "2024-12-24");
        refresh(&mut s, d("2024-12-23")).unwrap();
        assert_eq!(ev(&s, "j004")["date"], json!("2024-12-25"));
        assert!(free_days(&s).is_empty());
        // Un arrastre absurdo se ignora y el evento vuelve a su día.
        drag(&mut s, "j003", "2025-06-03");
        refresh(&mut s, d("2024-12-23")).unwrap();
        assert_eq!(ev(&s, "j003")["date"], json!("2024-12-24"));
    }

    #[test]
    fn con_retraso_se_arrastra_y_respeta_hora_y_notas() {
        let mut s = plan();
        refresh(&mut s, d("2024-12-23")).unwrap();
        {
            let e = s.data.lists.get_mut("events").unwrap().iter_mut().find(|e| e["jornadaId"] == json!("j002")).unwrap();
            e["time"] = json!("09:00");
            e["notes"] = json!("mis notas");
        }
        refresh(&mut s, d("2024-12-25")).unwrap();
        let e = ev(&s, "j002");
        assert_eq!((&e["date"], &e["time"], &e["notes"]), (&json!("2024-12-25"), &json!("09:00"), &json!("mis notas")));
        assert_eq!(ev(&s, "j003")["date"], json!("2024-12-26"));
    }

    #[test]
    fn rehacer_el_plan_conserva_lo_hecho() {
        let mut s = plan();
        refresh(&mut s, d("2024-12-22")).unwrap();
        reset(&mut s).unwrap();
        assert!(events_of_plan(&s).is_empty());
        assert_eq!(s.data.lists["events"].len(), 1);
    }
}

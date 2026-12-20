//! Almacén local: un único archivo JSON en la carpeta de datos de la app.
//! Las listas "events" y "notes" llevan marcas internas (_dirty, _deleted, gId)
//! para la sincronización con Google Calendar.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const LISTS: &[&str] = &["temas", "events", "sessions", "notes", "files", "health", "sims", "coach", "notebooks", "preguntas", "tests", "jornadas"];
pub const SYNCED: &[&str] = &["events", "notes"];

pub fn e2s<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn new_id() -> String {
    format!("{:x}{:06x}", now_ms(), rand::random::<u32>() & 0xff_ffff)
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct GoogleState {
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub events_cal: Option<String>,
    #[serde(default)]
    pub notes_cal: Option<String>,
    #[serde(default)]
    pub sync_tokens: BTreeMap<String, String>,
    #[serde(default)]
    pub last_sync: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    /// Permisos concedidos de verdad en la última conexión.
    #[serde(default)]
    pub scopes: String,
    /// Drive: ruta de carpeta ("" = carpeta raíz de la app) -> id.
    #[serde(default)]
    pub drive_folders: BTreeMap<String, String>,
    #[serde(default)]
    pub backup_id: Option<String>,
    #[serde(default)]
    pub backup_hash: Option<String>,
    #[serde(default)]
    pub backup_at: i64,
    /// Archivos de Drive que hay que mandar a la papelera (se borraron en la app).
    #[serde(default)]
    pub drive_trash: Vec<String>,
    /// Lista de Google Tasks con los objetivos del día.
    #[serde(default)]
    pub tasks_list: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Data {
    #[serde(default)]
    pub profile: Value,
    #[serde(default)]
    pub lists: BTreeMap<String, Vec<Value>>,
    #[serde(default)]
    pub google: GoogleState,
}

pub struct Store {
    pub path: PathBuf,
    pub data: Data,
}

impl Store {
    pub fn load(dir: &Path) -> Store {
        let _ = fs::create_dir_all(dir);
        let path = dir.join("datos.json");
        let data = match fs::read_to_string(&path) {
            Ok(s) => match serde_json::from_str::<Data>(&s) {
                Ok(d) => d,
                Err(_) => {
                    // Nunca sobrescribimos un archivo que no se puede leer: se aparta.
                    let backup = dir.join(format!("datos.ilegible-{}.json", now_ms()));
                    let _ = fs::copy(&path, backup);
                    Data::default()
                }
            },
            Err(_) => Data::default(),
        };
        let mut s = Store { path, data };
        for l in LISTS {
            s.data.lists.entry(l.to_string()).or_default();
        }
        if !s.data.profile.is_object() {
            s.data.profile = json!({});
        }
        s
    }

    pub fn persist(&self) -> Result<(), String> {
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&self.data).map_err(e2s)?).map_err(e2s)?;
        fs::rename(&tmp, &self.path).map_err(e2s)
    }

    /// Lo que ve la interfaz: sin elementos borrados pendientes de sincronizar.
    pub fn snapshot(&self) -> Value {
        let mut out = serde_json::Map::new();
        out.insert("profile".into(), self.data.profile.clone());
        for (k, v) in &self.data.lists {
            let items: Vec<Value> = v.iter().filter(|x| x["_deleted"] != json!(true)).cloned().collect();
            out.insert(k.clone(), Value::Array(items));
        }
        Value::Object(out)
    }

    pub fn list_mut(&mut self, list: &str) -> Result<&mut Vec<Value>, String> {
        if !LISTS.contains(&list) {
            return Err(format!("Lista desconocida: {list}"));
        }
        Ok(self.data.lists.entry(list.to_string()).or_default())
    }

    pub fn upsert(&mut self, list: &str, item: Value) -> Result<Value, String> {
        let mut item = match item {
            Value::Object(m) => m,
            _ => return Err("El elemento debe ser un objeto".into()),
        };
        let id = item.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(new_id);
        item.insert("id".into(), json!(id));
        item.insert("updated".into(), json!(now_ms()));
        let synced = SYNCED.contains(&list);
        if synced {
            item.insert("_dirty".into(), json!(true));
            item.remove("_deleted");
        }
        let arr = self.list_mut(list)?;
        if let Some(old) = arr.iter_mut().find(|x| x["id"] == json!(id)) {
            // Conserva los campos de sincronización que la interfaz no envía.
            for k in ["gId", "_gUpdated", "path", "driveId", "_dUpdated", "_dFolder", "_dName"] {
                if !item.contains_key(k) {
                    if let Some(v) = old.get(k) {
                        item.insert(k.into(), v.clone());
                    }
                }
            }
            *old = Value::Object(item.clone());
        } else {
            arr.push(Value::Object(item.clone()));
        }
        Ok(Value::Object(item))
    }

    /// Devuelve el elemento quitado (para borrar su archivo, si lo tiene).
    pub fn remove(&mut self, list: &str, id: &str) -> Result<Option<Value>, String> {
        let synced = SYNCED.contains(&list);
        let arr = self.list_mut(list)?;
        let Some(pos) = arr.iter().position(|x| x["id"] == json!(id)) else { return Ok(None) };
        if synced && arr[pos].get("gId").and_then(|v| v.as_str()).is_some() {
            let it = &mut arr[pos];
            it["_deleted"] = json!(true);
            it["_dirty"] = json!(true);
            it["updated"] = json!(now_ms());
            return Ok(Some(it.clone()));
        }
        Ok(Some(arr.remove(pos)))
    }
}

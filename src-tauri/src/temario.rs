//! Temario en PDF: importa los PDF (un tema por archivo), guarda su texto para la IA
//! y lo trocea en secciones para generar preguntas tipo test que cubran todo el tema.

use crate::store::e2s;
use crate::AppState;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

pub fn dir(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().files_dir.parent().map(|p| p.join("temario")).unwrap_or_else(|| PathBuf::from("temario"))
}

/// "T07 - Título del tema.pdf" -> (7, "Título del tema")
fn parse_name(file: &str) -> (Option<u32>, String) {
    let stem = file.strip_suffix(".pdf").or_else(|| file.strip_suffix(".PDF")).unwrap_or(file);
    let s = stem.trim_start_matches(['T', 't']).trim_start_matches("ema").trim_start();
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return (None, stem.trim().to_string());
    }
    let rest = s[digits.len()..].trim_start_matches([' ', '-', '.', '_', '–', ':']).trim();
    (digits.parse().ok(), if rest.is_empty() { stem.to_string() } else { rest.to_string() })
}

fn extract(path: &Path) -> Result<String, String> {
    let p = path.to_path_buf();
    let r = std::panic::catch_unwind(move || pdf_extract::extract_text(&p));
    match r {
        Ok(Ok(t)) => Ok(t),
        Ok(Err(e)) => Err(e2s(e)),
        Err(_) => Err("el PDF tiene un formato que no se pudo leer".into()),
    }
}

/// Limpia el texto: quita líneas de índice ("1.2. Derechos fundamentales 47") y espacios repetidos.
fn tidy(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    for line in t.lines() {
        let l = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() {
            if !out.ends_with("\n\n") {
                out.push('\n');
            }
            continue;
        }
        out.push_str(&l);
        out.push('\n');
    }
    out
}

/// Secciones de ~14 000 caracteres cortadas por párrafos. Se salta el índice inicial cuando lo hay.
pub fn chunks(text: &str) -> Vec<String> {
    const SIZE: usize = 14_000;
    let mut v = vec![];
    let mut cur = String::new();
    for para in text.split("\n\n") {
        if cur.len() + para.len() > SIZE && cur.len() > SIZE / 3 {
            v.push(std::mem::take(&mut cur));
        }
        cur.push_str(para);
        cur.push_str("\n\n");
    }
    if cur.trim().len() > 200 {
        v.push(cur);
    }
    // El primer trozo suele ser portada + índice: si casi todas sus líneas acaban en número de página, fuera.
    if v.len() > 2 {
        let first = &v[0];
        let lines: Vec<&str> = first.lines().filter(|l| !l.trim().is_empty()).collect();
        let toc = lines.iter().filter(|l| l.trim_end().rsplit(' ').next().map(|w| w.chars().all(|c| c.is_ascii_digit())).unwrap_or(false)).count();
        if !lines.is_empty() && toc * 2 > lines.len() {
            v.remove(0);
        }
    }
    v
}

pub fn text(app: &AppHandle, tema_id: &str) -> Result<String, String> {
    let safe: String = tema_id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    std::fs::read_to_string(dir(app).join(format!("{safe}.txt"))).map_err(|_| "Este tema no tiene PDF importado. Importa el temario en la sección Temario.".to_string())
}

/// Importa todos los PDF de una carpeta: crea (o reutiliza por número) el tema,
/// guarda el PDF en Archivos (carpeta «Temario», enlazado al tema) y su texto para la IA.
pub fn import(app: &AppHandle, folder: &Path, blocks: &Value) -> Result<Value, String> {
    let st = app.state::<AppState>();
    let mut pdfs: Vec<PathBuf> = std::fs::read_dir(folder)
        .map_err(|e| format!("No se pudo abrir la carpeta: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e.eq_ignore_ascii_case("pdf")).unwrap_or(false))
        .collect();
    pdfs.sort();
    if pdfs.is_empty() {
        return Err("No hay ningún PDF en esa carpeta.".into());
    }
    std::fs::create_dir_all(dir(app)).map_err(e2s)?;
    let (mut nuevos, mut archivos, mut textos, mut errores) = (0, 0, 0, vec![]);
    let mut auto = {
        let s = st.store.lock().unwrap();
        s.data.lists.get("temas").map(|a| a.iter().filter_map(|t| t["num"].as_u64()).max().unwrap_or(0)).unwrap_or(0) as u32
    };
    for p in pdfs {
        let fname = p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        let (num, title) = parse_name(&fname);
        let num = num.unwrap_or_else(|| {
            auto += 1;
            auto
        });
        let block = blocks.get(num.to_string()).and_then(|b| b.as_str()).unwrap_or("").to_string();
        // 1) Tema
        let tema = {
            let mut s = st.store.lock().unwrap();
            let existing = s.data.lists.get("temas").and_then(|a| a.iter().find(|t| t["num"].as_u64() == Some(num as u64)).cloned());
            let t = match existing {
                Some(mut t) => {
                    if t["block"].as_str().unwrap_or("").is_empty() && !block.is_empty() {
                        t["block"] = json!(block);
                    }
                    t
                }
                None => {
                    nuevos += 1;
                    json!({ "num": num, "title": title, "block": block, "status": "pendiente", "vueltas": 0 })
                }
            };
            let t = s.upsert("temas", t)?;
            s.persist()?;
            t
        };
        let tid = tema["id"].as_str().unwrap_or("").to_string();
        // 2) PDF en Archivos (si no estaba ya)
        let mut file_id: Option<String> = {
            let s = st.store.lock().unwrap();
            s.data.lists.get("files").and_then(|a| a.iter().find(|f| f["name"].as_str() == Some(fname.as_str()) && f["_deleted"] != json!(true))).and_then(|f| f["id"].as_str().map(String::from))
        };
        if file_id.is_none() {
            match crate::import_one(&st, &p, "Temario", &tid) {
                Ok(f) => {
                    archivos += 1;
                    file_id = f["id"].as_str().map(String::from);
                }
                Err(e) => errores.push(format!("{fname}: {e}")),
            }
        }
        // 3) Texto para la IA
        match extract(&p) {
            Ok(t) => {
                let t = tidy(&t);
                let n_chunks = chunks(&t).len();
                std::fs::write(dir(app).join(format!("{tid}.txt")), &t).map_err(e2s)?;
                textos += 1;
                let mut s = st.store.lock().unwrap();
                if let Some(x) = s.data.lists.get_mut("temas").and_then(|a| a.iter_mut().find(|x| x["id"] == json!(tid))) {
                    x["textChars"] = json!(t.len());
                    x["chunks"] = json!(n_chunks);
                    x["pdfName"] = json!(fname);
                    if let Some(fid) = &file_id {
                        x["pdfFile"] = json!(fid);
                    }
                }
                s.persist()?;
            }
            Err(e) => errores.push(format!("{fname}: no se pudo leer el texto ({e})")),
        }
    }
    Ok(json!({ "nuevos": nuevos, "archivos": archivos, "textos": textos, "errores": errores }))
}

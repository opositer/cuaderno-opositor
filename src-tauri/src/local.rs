//! IA local con Ollama (http://127.0.0.1:11434). Genera las preguntas tipo test del día
//! y decide el enfoque de los resúmenes y esquemas que se piden a NotebookLM.
use crate::AppState;
use serde_json::{json, Value};
use std::time::Duration;
use tauri::{AppHandle, Manager};

const BASE: &str = "http://127.0.0.1:11434";
pub const DEFAULT_MODEL: &str = "qwen3.5:9b";

/// Oposición escrita en Ajustes, como « (Nombre)» para añadirla a las instrucciones de la IA.
pub fn opo(app: &AppHandle) -> String {
    let st = app.state::<AppState>();
    let s = st.store.lock().unwrap();
    s.data.profile["opo"].as_str().map(str::trim).filter(|o| !o.is_empty()).map(|o| format!(" ({o})")).unwrap_or_default()
}

pub fn model(app: &AppHandle) -> String {
    let st = app.state::<AppState>();
    let s = st.store.lock().unwrap();
    s.data.profile["localModel"].as_str().filter(|m| !m.trim().is_empty()).unwrap_or(DEFAULT_MODEL).to_string()
}

fn ollama_exe() -> Option<std::path::PathBuf> {
    let p = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").ok()?).join("Programs").join("Ollama").join("ollama.exe");
    p.exists().then_some(p)
}

async fn alive(app: &AppHandle) -> bool {
    let st = app.state::<AppState>();
    st.http.get(format!("{BASE}/api/version")).timeout(Duration::from_secs(3)).send().await.map(|r| r.status().is_success()).unwrap_or(false)
}

/// Comprueba que Ollama responde y, si no, lo arranca en segundo plano.
pub async fn ensure(app: &AppHandle) -> Result<(), String> {
    if alive(app).await {
        return Ok(());
    }
    let exe = ollama_exe().ok_or("Ollama no está instalado.")?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("serve");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.spawn().map_err(|e| format!("No se pudo arrancar Ollama: {e}"))?;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if alive(app).await {
            return Ok(());
        }
    }
    Err("Ollama no responde.".into())
}

pub async fn status(app: &AppHandle) -> Value {
    let installed = ollama_exe().is_some();
    let running = alive(app).await;
    let m = model(app);
    let mut has_model = false;
    if running {
        let st = app.state::<AppState>();
        if let Ok(r) = st.http.get(format!("{BASE}/api/tags")).timeout(Duration::from_secs(5)).send().await {
            if let Ok(v) = r.json::<Value>().await {
                has_model = v["models"].as_array().map(|a| a.iter().any(|x| x["name"].as_str() == Some(m.as_str()))).unwrap_or(false);
            }
        }
    }
    json!({ "installed": installed, "running": running, "model": m, "hasModel": has_model })
}

/// Llamada con salida JSON forzada por esquema.
async fn chat_json(app: &AppHandle, prompt: &str, schema: &Value, ctx: u32) -> Result<Value, String> {
    ensure(app).await?;
    let body = json!({
        "model": model(app),
        "messages": [{ "role": "user", "content": prompt }],
        "format": schema, "stream": false, "think": false, "keep_alive": "10m",
        "options": { "num_ctx": ctx, "temperature": 0.4 }
    });
    let st = app.state::<AppState>();
    let r = st.http.post(format!("{BASE}/api/chat")).json(&body).timeout(Duration::from_secs(900)).send().await.map_err(|e| format!("IA local: {e}"))?;
    let code = r.status();
    let v: Value = r.json().await.map_err(|e| format!("IA local: {e}"))?;
    if !code.is_success() {
        return Err(format!("IA local ({code}): {}", v["error"].as_str().unwrap_or("")));
    }
    let txt = v["message"]["content"].as_str().unwrap_or("");
    serde_json::from_str(txt).map_err(|_| "La IA local devolvió un JSON no válido".to_string())
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// ¿La cita aparece (casi) literal en el texto? Descarta preguntas inventadas.
fn cited(text_norm: &str, cita: &str) -> bool {
    let c = norm(cita);
    if c.len() < 12 {
        return false;
    }
    if text_norm.contains(&c) {
        return true;
    }
    // Admite pequeñas diferencias: basta con que aparezcan trozos de 25 caracteres.
    let chars: Vec<char> = c.chars().collect();
    let win = 25.min(chars.len());
    let mut hits = 0;
    let mut total = 0;
    let mut i = 0;
    while i + win <= chars.len() {
        total += 1;
        let piece: String = chars[i..i + win].iter().collect();
        if text_norm.contains(&piece) {
            hits += 1;
        }
        i += win;
    }
    total > 0 && hits * 2 >= total
}

/// Preguntas tipo examen (3 opciones, una correcta) de una sección del temario.
pub async fn questions(app: &AppHandle, tema: &str, section: &str, n: u32, avoid: &[String]) -> Result<Vec<Value>, String> {
    let schema = json!({"type":"object","properties":{"preguntas":{"type":"array","items":{"type":"object","properties":{
        "pregunta":{"type":"string"},"cita":{"type":"string"},"correcta":{"type":"string"},
        "incorrecta1":{"type":"string"},"incorrecta2":{"type":"string"},"explicacion":{"type":"string"}},
        "required":["pregunta","cita","correcta","incorrecta1","incorrecta2","explicacion"]}}},"required":["preguntas"]});
    let avoid_txt = if avoid.is_empty() { String::new() } else { format!("\nNo repitas estas preguntas que ya existen:\n- {}\n", avoid.iter().take(25).cloned().collect::<Vec<_>>().join("\n- ")) };
    let opo = opo(app);
    let prompt = format!(
        "Eres un preparador de oposiciones{opo}. Con el TEXTO de abajo (una parte del tema «{tema}») crea {n} preguntas tipo test en español, como las del examen oficial.\n\
         Reglas: 3 opciones y solo una correcta; distractores plausibles (cifras, plazos, artículos, órganos o conceptos cercanos que se confundan), nunca absurdos ni del tipo «todas las anteriores»; \
         pregunta lo que suele caer (definiciones, clasificaciones, cifras, plazos, artículos, órganos competentes, valores técnicos, procedimientos); nada que no esté en el texto; ignora índices y portadas; reparte las preguntas por todo el texto.\n\
         Para cada pregunta: primero 'cita' (frase copiada literalmente del texto que contiene la respuesta), luego 'correcta' (la respuesta correcta según la cita), 'incorrecta1' e 'incorrecta2' (falsas pero plausibles, de longitud parecida a la correcta) y 'explicacion' (una frase).\n{avoid_txt}\nTEXTO:\n{section}"
    );
    let v = chat_json(app, &prompt, &schema, 8192).await?;
    let tn = norm(section);
    let mut out = vec![];
    for q in v["preguntas"].as_array().cloned().unwrap_or_default() {
        let g = |k: &str| q[k].as_str().unwrap_or("").trim().to_string();
        let (p, ok, x1, x2) = (g("pregunta"), g("correcta"), g("incorrecta1"), g("incorrecta2"));
        if p.len() < 10 || ok.is_empty() || x1.is_empty() || x2.is_empty() {
            continue;
        }
        let (a, b, c) = (norm(&ok), norm(&x1), norm(&x2));
        if a == b || a == c || b == c || !cited(&tn, &g("cita")) {
            continue;
        }
        let mut ops = vec![ok, x1, x2];
        let mut correcta = 0usize;
        for i in (1..3).rev() {
            let j = rand::random::<usize>() % (i + 1);
            ops.swap(i, j);
            if correcta == i { correcta = j } else if correcta == j { correcta = i }
        }
        out.push(json!({ "pregunta": p, "opciones": ops, "correcta": correcta, "explicacion": g("explicacion"), "cita": g("cita"), "origen": "local" }));
    }
    Ok(out)
}

/// El «director»: decide cómo conviene resumir y esquematizar esta parte del temario.
pub async fn approach(app: &AppHandle, tema: &str, section: &str) -> Value {
    let schema = json!({"type":"object","properties":{
        "tipo":{"type":"string","enum":["legal","tecnico","procedimiento","mixto"]},
        "titulo":{"type":"string"},
        "enfoque":{"type":"string"},
        "formato_esquema":{"type":"string","enum":["jerarquico","tabla","pasos"]}},
        "required":["tipo","titulo","enfoque","formato_esquema"]});
    let sample: String = section.chars().take(5000).collect();
    let opo = opo(app);
    let prompt = format!(
        "Eres el jefe de estudios de un opositor{opo}, con examen tipo test de 3 opciones. Lee el principio de esta parte del tema «{tema}» y decide cómo conviene estudiarla.\n\
         'tipo': legal (artículos, órganos, plazos), tecnico (conceptos, valores, clasificaciones), procedimiento (pasos, protocolos) o mixto.\n\
         'titulo': título corto de esta parte (máx. 8 palabras).\n\
         'enfoque': en una frase, qué datos concretos hay que fijar para el test (p. ej. «plazos y órganos competentes», «valores técnicos y clasificaciones»).\n\
         'formato_esquema': jerarquico (árbol de conceptos), tabla (comparar tipos/cifras) o pasos (secuencia).\n\nTEXTO:\n{sample}"
    );
    chat_json(app, &prompt, &schema, 4096).await.unwrap_or_else(|_| json!({ "tipo": "mixto", "titulo": "", "enfoque": "definiciones, clasificaciones, cifras y plazos", "formato_esquema": "jerarquico" }))
}

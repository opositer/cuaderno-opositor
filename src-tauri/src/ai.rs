//! Coach IA con la API de Claude (HTTP directo: no hay SDK oficial para Rust).
//! Respuestas en streaming (SSE) que se envían a la interfaz como eventos "ai".
//! El chat tiene herramientas para crear eventos y reprogramar repasos en el almacén local.

use crate::google::{secret_get, secret_set};
use crate::store::e2s;
use crate::AppState;
use chrono::NaiveDate;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use tauri::{AppHandle, Emitter, Manager};

const URL: &str = "https://api.anthropic.com/v1/messages";
const MODEL: &str = "claude-opus-5-5";
const KINDS: &[&str] = &["estudio", "repaso", "simulacro", "academia", "descanso", "otro"];

/// Método de estudio con respaldo científico (Dunlosky 2013, metaanálisis de práctica de recuerdo,
/// espaciado e intercalado) y lo propio de las oposiciones (vueltas/arrastre).
const METHOD: &str = "Método que sigue el opositor y que debes reforzar: 1) Ponerse a prueba (tests, recordar de memoria) rinde mucho más que releer o subrayar. 2) Repasos espaciados: cada tema varias veces en días distintos; nunca terminar una vuelta sin repasar lo anterior (sistema de arrastre: temas nuevos + repaso de los ya vistos). 3) Mezclar temas en los tests (intercalado), sobre todo los que se confunden entre sí. 4) Apuntar a 3-5 vueltas al temario antes del examen; las últimas semanas, solo repaso y simulacros. 5) Dormir bien: el sueño fija lo estudiado; no recortar sueño para estudiar más. Examen: usa el formato y la penalización del campo «examen» de sus datos, si constan; aconseja contestar todas las preguntas solo si ahí consta que no hay penalización.";

const RULES: &str = "No inventes datos: si faltan registros, dilo y sugiere qué apuntar. No des diagnósticos médicos; si ves señales serias de agotamiento, ansiedad o problemas con la comida o el sueño, recomienda hablarlo con un profesional.";

pub fn api_key() -> Option<String> {
    std::env::var("ANTHROPIC_API_KEY").ok().filter(|s| !s.is_empty()).or_else(|| secret_get("anthropic_api_key"))
}

pub fn set_key(k: &str) -> Result<(), String> {
    let k = k.trim();
    if k.is_empty() {
        crate::google::secret_del("anthropic_api_key");
        return Ok(());
    }
    secret_set("anthropic_api_key", k)
}

fn emit(app: &AppHandle, channel: &str, text: &str, done: bool) {
    let _ = app.emit("ai", json!({ "channel": channel, "text": text, "done": done }));
}

/// Una petición en streaming. Reconstruye los bloques de contenido tal cual llegan
/// (texto, thinking con su firma, tool_use, o cualquier otro) para poder devolverlos sin cambios.
async fn stream_once(app: &AppHandle, body: &Value, mut on_text: impl FnMut(&str)) -> Result<(Vec<Value>, String, Vec<usize>), String> {
    let key = api_key().ok_or("Falta la clave de la API de Claude. Añádela en Ajustes.")?;
    let http = app.state::<AppState>().http.clone();
    let resp = http
        .post(URL)
        .header("x-api-key", key)
        .header("anthropic-version", "2026-10-21")
        .header("anthropic-beta", "server-side-fallback-2026-07-01")
        .json(body)
        .send()
        .await
        .map_err(|e| format!("Sin conexión con Claude: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        let msg = v["error"]["message"].as_str().unwrap_or("error desconocido");
        return Err(match status.as_u16() {
            401 => "La clave de la API de Claude no es válida.".into(),
            429 => "Demasiadas consultas seguidas. Prueba en unos minutos.".into(),
            529 | 503 => "Claude está saturado ahora mismo. Prueba en un rato.".into(),
            c => format!("Error de la API de Claude ({c}): {msg}"),
        });
    }
    let mut blocks: Vec<Value> = vec![];
    let mut partial: HashMap<usize, String> = HashMap::new();
    let mut invalid: Vec<usize> = vec![];
    let mut stop = String::new();
    let mut buf: Vec<u8> = vec![];
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        buf.extend_from_slice(&chunk.map_err(e2s)?);
        // Un evento SSE termina en una línea en blanco; se trocea por bytes para no partir caracteres UTF-8.
        while let Some(pos) = find(&buf, b"\n\n") {
            let raw: Vec<u8> = buf.drain(..pos + 2).collect();
            let text = String::from_utf8_lossy(&raw).replace('\r', "");
            for line in text.lines() {
                let Some(data) = line.strip_prefix("data:") else { continue };
                let Ok(ev) = serde_json::from_str::<Value>(data.trim()) else { continue };
                let i = ev["index"].as_u64().unwrap_or(0) as usize;
                match ev["type"].as_str().unwrap_or("") {
                    "content_block_start" => {
                        while blocks.len() <= i {
                            blocks.push(Value::Null);
                        }
                        blocks[i] = ev["content_block"].clone();
                        if blocks[i]["type"] == json!("tool_use") {
                            partial.insert(i, String::new());
                        }
                    }
                    "content_block_delta" => {
                        let d = &ev["delta"];
                        let Some(b) = blocks.get_mut(i) else { continue };
                        match d["type"].as_str().unwrap_or("") {
                            "text_delta" => {
                                let t = d["text"].as_str().unwrap_or("");
                                let cur = b["text"].as_str().unwrap_or("").to_string() + t;
                                b["text"] = json!(cur);
                                on_text(t);
                            }
                            "thinking_delta" => {
                                let cur = b["thinking"].as_str().unwrap_or("").to_string() + d["thinking"].as_str().unwrap_or("");
                                b["thinking"] = json!(cur);
                            }
                            "signature_delta" => {
                                let cur = b["signature"].as_str().unwrap_or("").to_string() + d["signature"].as_str().unwrap_or("");
                                b["signature"] = json!(cur);
                            }
                            "input_json_delta" => {
                                partial.entry(i).or_default().push_str(d["partial_json"].as_str().unwrap_or(""));
                            }
                            _ => {}
                        }
                    }
                    "content_block_stop" => {
                        if let Some(p) = partial.remove(&i) {
                            let parsed = if p.trim().is_empty() { Ok(json!({})) } else { serde_json::from_str::<Value>(&p) };
                            match parsed {
                                Ok(v) if v.is_object() => blocks[i]["input"] = v,
                                _ => {
                                    blocks[i]["input"] = json!({});
                                    invalid.push(i);
                                }
                            }
                        }
                    }
                    "message_delta" => {
                        if let Some(r) = ev["delta"]["stop_reason"].as_str() {
                            stop = r.to_string();
                        }
                    }
                    "error" => {
                        return Err(format!("Claude interrumpió la respuesta: {}", ev["error"]["message"].as_str().unwrap_or("error")));
                    }
                    _ => {}
                }
            }
        }
    }
    blocks.retain(|b| !b.is_null());
    Ok((blocks, stop, invalid))
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn tools() -> Value {
    json!([
        {
            "name": "crear_evento",
            "description": "Añade un evento al calendario del opositor (se sincroniza con su Google Calendar). Úsalo para bloques de estudio, repasos, simulacros, academia o descansos.",
            "eager_input_streaming": true,
            "input_schema": {
                "type": "object",
                "properties": {
                    "fecha": { "type": "string", "description": "YYYY-MM-DD" },
                    "hora": { "type": "string", "description": "HH:MM en hora local (opcional)" },
                    "titulo": { "type": "string" },
                    "tipo": { "type": "string", "enum": KINDS },
                    "duracionMin": { "type": "number" },
                    "numeroTema": { "type": "number", "description": "Número del tema del temario, si aplica" }
                },
                "required": ["fecha", "titulo", "tipo"]
            }
        },
        {
            "name": "programar_repaso",
            "description": "Cambia la fecha del próximo repaso de un tema del temario, por su número.",
            "eager_input_streaming": true,
            "input_schema": {
                "type": "object",
                "properties": {
                    "numeroTema": { "type": "number" },
                    "fecha": { "type": "string", "description": "YYYY-MM-DD" }
                },
                "required": ["numeroTema", "fecha"]
            }
        }
    ])
}

fn tema_by_num(app: &AppHandle, n: &Value) -> Option<Value> {
    let n = n.as_f64()?;
    let st = app.state::<AppState>();
    let s = st.store.lock().unwrap();
    s.data.lists.get("temas")?.iter().find(|t| t["num"].as_f64().or_else(|| t["num"].as_str().and_then(|x| x.parse().ok())) == Some(n)).cloned()
}

fn valid_date(x: &Value) -> Result<String, String> {
    let d = x.as_str().unwrap_or("");
    NaiveDate::parse_from_str(d, "%Y-%m-%d").map(|_| d.to_string()).map_err(|_| "Fecha no válida: usa YYYY-MM-DD".to_string())
}

fn run_tool(app: &AppHandle, name: &str, input: &Value) -> Result<String, String> {
    let st = app.state::<AppState>();
    match name {
        "crear_evento" => {
            let fecha = valid_date(&input["fecha"])?;
            let titulo = input["titulo"].as_str().map(str::trim).filter(|t| !t.is_empty()).ok_or("Falta el título")?;
            let tipo = input["tipo"].as_str().filter(|t| KINDS.contains(t)).unwrap_or("otro");
            let hora = input["hora"].as_str().filter(|h| chrono::NaiveTime::parse_from_str(h, "%H:%M").is_ok()).unwrap_or("");
            let tema = tema_by_num(app, &input["numeroTema"]);
            let item = json!({
                "date": fecha, "time": hora, "title": titulo.chars().take(200).collect::<String>(), "kind": tipo,
                "dur": input["duracionMin"].as_f64().filter(|d| *d > 0.0), "temaId": tema.map(|t| t["id"].clone()).unwrap_or(json!("")),
                "notes": "Añadido por el coach IA", "done": false
            });
            let mut s = st.store.lock().unwrap();
            s.upsert("events", item)?;
            s.persist()?;
            Ok(json!({ "ok": true }).to_string())
        }
        "programar_repaso" => {
            let fecha = valid_date(&input["fecha"])?;
            let mut t = tema_by_num(app, &input["numeroTema"]).ok_or("No existe ese número de tema")?;
            t["nextReview"] = json!(fecha);
            let mut s = st.store.lock().unwrap();
            s.upsert("temas", t)?;
            s.persist()?;
            Ok(json!({ "ok": true }).to_string())
        }
        _ => Err(format!("Herramienta desconocida: {name}")),
    }
}

/// Bucle de conversación: llama, ejecuta herramientas si las pide y vuelve a llamar.
/// Devuelve el texto y cuántos cambios hizo. `messages` crece solo por el final.
async fn converse(app: &AppHandle, channel: &str, system: &str, messages: &mut Vec<Value>, with_tools: bool, effort: &str) -> Result<(String, u32), String> {
    let mut shown = String::new();
    let mut actions = 0u32;
    for _ in 0..8 {
        let mut body = json!({
            "model": MODEL,
            "max_tokens": 64000,
            "stream": true,
            "system": system,
            "messages": messages,
            "output_config": { "effort": effort },
            "fallbacks": "default"
        });
        if with_tools {
            body["tools"] = tools();
        }
        if !shown.is_empty() {
            shown.push_str("\n\n");
        }
        let prefix = shown.clone();
        let mut turn = String::new();
        let (blocks, stop, invalid) = stream_once(app, &body, |t| {
            turn.push_str(t);
            emit(app, channel, &(prefix.clone() + &turn), false);
        })
        .await?;
        shown = prefix + &turn;
        if stop == "refusal" {
            shown.push_str("\n\n(Claude no ha podido responder a esto.)");
            break;
        }
        messages.push(json!({ "role": "assistant", "content": blocks }));
        if stop != "tool_use" {
            if stop == "max_tokens" {
                shown.push_str("\n\n(Respuesta cortada por longitud.)");
            }
            break;
        }
        let mut results = vec![];
        for (i, b) in blocks.iter().enumerate() {
            if b["type"] != json!("tool_use") {
                continue;
            }
            let id = b["id"].clone();
            let r = if invalid.contains(&i) {
                Err("INVALID_JSON: los argumentos llegaron incompletos; vuelve a llamar a la herramienta".to_string())
            } else {
                run_tool(app, b["name"].as_str().unwrap_or(""), &b["input"])
            };
            match r {
                Ok(out) => {
                    actions += 1;
                    results.push(json!({ "type": "tool_result", "tool_use_id": id, "content": out }));
                }
                Err(e) => results.push(json!({ "type": "tool_result", "tool_use_id": id, "content": e, "is_error": true })),
            }
        }
        if actions > 0 {
            let _ = app.emit("data-changed", ());
        }
        messages.push(json!({ "role": "user", "content": results }));
    }
    emit(app, channel, &shown, true);
    Ok((shown, actions))
}

pub async fn analyze(app: &AppHandle, context: &str) -> Result<String, String> {
    let system = format!("Eres un preparador de oposiciones con mucha experiencia y un coach de hábitos de estudio. Escribe en español, tuteando, tono directo y cercano. {METHOD} {RULES}");
    let prompt = format!(
        "Analiza mis datos (JSON abajo). Usa exactamente estos encabezados Markdown (##): \"Cómo vas\", \"Lo que dicen tus datos\" (relaciones entre sueño, dieta, ánimo, energía y horas de estudio, con cifras concretas), \"Temario, tests y repasos\" (vueltas, aciertos por tema en los tests, temas flojos, si estudias más releyendo que poniéndote a prueba), \"Plan para mañana\" (bloques concretos con horas y temas por número), \"Un ajuste para esta semana\". Viñetas cortas, máximo 350 palabras.\n\nDATOS:\n{context}"
    );
    let mut msgs = vec![json!({ "role": "user", "content": prompt })];
    Ok(converse(app, "analysis", &system, &mut msgs, false, "high").await?.0)
}

const CHAT_SYSTEM: &str = concat!("Eres el coach de estudio integrado en la app de escritorio \"Cuaderno del opositor\". Ayudas a preparar oposiciones: planificación, técnicas de estudio, repasos espaciados, simulacros, motivación, sueño y alimentación para rendir. Responde en español, breve y práctico, tuteando, con viñetas cuando ayuden. Cada mensaje del opositor llega con sus DATOS ACTUALES en JSON: úsalos. Tienes herramientas para crear eventos en su calendario (que se sincroniza con Google Calendar) y para reprogramar repasos: úsalas cuando te pida organizar algo y luego resume lo que has añadido. No inventes datos: si faltan registros, dilo y sugiere qué apuntar. No des diagnósticos médicos; si ves señales serias de agotamiento, ansiedad o problemas con la comida o el sueño, recomienda hablarlo con un profesional. ", "Método que sigue el opositor y que debes reforzar: 1) Ponerse a prueba (tests, recordar de memoria) rinde mucho más que releer o subrayar. 2) Repasos espaciados y sistema de arrastre (temas nuevos + repaso de los ya vistos). 3) Mezclar temas en los tests. 4) Apuntar a 3-5 vueltas; las últimas semanas, solo repaso y simulacros. 5) Dormir bien. Examen: usa el formato y la penalización del campo «examen» de sus datos, si constan; aconseja contestar todas las preguntas solo si ahí consta que no hay penalización.");

pub async fn chat(app: &AppHandle, text: &str, context: &str) -> Result<Value, String> {
    let st = app.state::<AppState>();
    // Historial completo (con los bloques tal cual) guardado en Rust: solo se añade por el final.
    let mut hist = st.chat.lock().await;
    let mut msgs = hist.clone();
    msgs.push(json!({ "role": "user", "content": format!("DATOS ACTUALES:\n{context}\n\n---\nMensaje del opositor: {text}") }));
    let (out, actions) = converse(app, "chat", CHAT_SYSTEM, &mut msgs, true, "medium").await?;
    *hist = msgs;
    Ok(json!({ "text": out, "actions": actions }))
}

pub async fn reset_chat(app: &AppHandle) {
    app.state::<AppState>().chat.lock().await.clear();
}

pub async fn quiz(app: &AppHandle, title: &str, body: &str) -> Result<Value, String> {
    let system = "Eres preparador de oposiciones y redactas preguntas tipo test como las de examen. Respondes solo con JSON válido.";
    let apuntes: String = body.chars().take(30000).collect();
    let prompt = format!(
        "A partir de estos apuntes, crea 6 preguntas tipo test en español, con 3 opciones y una sola correcta (como en su examen). Cíñete al contenido; no inventes datos que no estén. Devuelve SOLO un array JSON: [{{\"pregunta\":\"…\",\"opciones\":[\"…\",\"…\",\"…\"],\"correcta\":0,\"explicacion\":\"…\"}}]\n\nTÍTULO: {title}\nAPUNTES:\n{apuntes}"
    );
    let mut msgs = vec![json!({ "role": "user", "content": prompt })];
    let (text, _) = converse(app, "quiz", system, &mut msgs, false, "medium").await?;
    let (a, b) = (text.find('['), text.rfind(']'));
    match (a, b) {
        (Some(a), Some(b)) if b > a => serde_json::from_str(&text[a..=b]).map_err(|_| "La respuesta no era un test válido. Prueba otra vez.".to_string()),
        _ => Err("La respuesta no era un test válido. Prueba otra vez.".into()),
    }
}

fn json_array(text: &str) -> Option<Vec<Value>> {
    let (a, b) = (text.find('[')?, text.rfind(']')?);
    if b <= a {
        return None;
    }
    serde_json::from_str::<Vec<Value>>(&text[a..=b]).ok()
}

/// Preguntas tipo examen (3 opciones, una correcta) sobre una sección del tema.
/// La sección va en un bloque con caché, por si se piden más preguntas de la misma.
pub async fn gen_questions(app: &AppHandle, tema: &str, section: &str, n: u32, avoid: &[String]) -> Result<Vec<Value>, String> {
    let system = format!("Eres un preparador de oposiciones{} con mucha experiencia y redactas preguntas tipo test idénticas en estilo a las del examen oficial. Respondes solo con JSON válido.", crate::local::opo(app));
    let avoid_txt = if avoid.is_empty() { String::new() } else { format!("\n\nNO repitas estas preguntas que ya tiene (ni con otras palabras):\n- {}", avoid.join("\n- ")) };
    let instr = format!(
        "Con el texto de arriba (una sección del tema «{tema}»), crea {n} preguntas tipo test en español.\n\
         Reglas:\n\
         - 3 opciones, solo una correcta, como en el examen. Distractores plausibles (cifras, plazos, órganos, artículos o conceptos cercanos que se confundan), nunca absurdos.\n\
         - Pregunta lo que suele caer: definiciones, clasificaciones, cifras, plazos, artículos, órganos competentes, procedimientos, valores técnicos.\n\
         - Cíñete al texto: nada que no esté en él. Ignora índices, portadas y bibliografía.\n\
         - Reparte las preguntas por toda la sección, no solo el principio.\n\
         - \"cita\": frase literal del texto (máx. 30 palabras) que demuestra la respuesta.\n\
         - \"explicacion\": por qué es la correcta, en una o dos frases.{avoid_txt}\n\n\
         Devuelve SOLO un array JSON: [{{\"pregunta\":\"…\",\"opciones\":[\"…\",\"…\",\"…\"],\"correcta\":0,\"explicacion\":\"…\",\"cita\":\"…\"}}]"
    );
    let mut msgs = vec![json!({ "role": "user", "content": [
        { "type": "text", "text": format!("TEXTO DEL TEMA «{tema}» (sección):\n\n{section}"), "cache_control": { "type": "ephemeral" } },
        { "type": "text", "text": instr }
    ]})];
    let (text, _) = converse(app, "questions", &system, &mut msgs, false, "medium").await?;
    let arr = json_array(&text).ok_or("La IA no devolvió preguntas válidas. Prueba otra vez.")?;
    let mut out = vec![];
    for q in arr {
        let ops: Vec<String> = q["opciones"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).collect()).unwrap_or_default();
        let ok = q["correcta"].as_u64().map(|c| c as usize);
        let preg = q["pregunta"].as_str().unwrap_or("").trim().to_string();
        let (Some(ok), false, 3) = (ok, preg.is_empty(), ops.len()) else { continue };
        if ok >= 3 || ops.iter().any(|o| o.is_empty()) {
            continue;
        }
        // Baraja las opciones: los modelos tienden a poner la correcta siempre en el mismo sitio.
        let mut idx: Vec<usize> = vec![0, 1, 2];
        for i in (1..3).rev() {
            let j = rand::random::<usize>() % (i + 1);
            idx.swap(i, j);
        }
        let opciones: Vec<&String> = idx.iter().map(|&i| &ops[i]).collect();
        let correcta = idx.iter().position(|&i| i == ok).unwrap_or(0);
        out.push(json!({ "pregunta": preg, "opciones": opciones, "correcta": correcta, "explicacion": q["explicacion"], "cita": q["cita"] }));
    }
    if out.is_empty() {
        return Err("La IA no devolvió preguntas válidas. Prueba otra vez.".into());
    }
    Ok(out)
}

/// «Recordar de memoria»: compara lo que el opositor recuerda con el texto real del tema.
pub async fn recall(app: &AppHandle, tema: &str, full: &str, answer: &str) -> Result<String, String> {
    let opo = crate::local::opo(app);
    let system = format!("Eres un preparador de oposiciones{opo}. Corriges ejercicios de recuerdo libre: el opositor escribe de memoria todo lo que sabe de un tema y tú lo comparas con el temario oficial. Español, tuteando, directo y motivador. {METHOD}");
    let doc: String = full.chars().take(400_000).collect();
    let instr = format!(
        "Esto es lo que he recordado de memoria del tema «{tema}», sin mirar:\n\n<<<\n{answer}\n>>>\n\n\
         Compáralo con el texto del tema de arriba. Usa exactamente estos encabezados (##): \
         \"Cobertura\" (una línea: porcentaje aproximado de lo importante que he recordado y una frase), \
         \"Lo que tienes bien\", \"Errores\" (datos que he dicho mal, con el dato correcto; si no hay, dilo), \
         \"Lo que te falta y suele caer\" (lo más preguntable que no he mencionado: cifras, plazos, clasificaciones, artículos), \
         \"Para la próxima vez\" (2-3 consejos concretos). Viñetas cortas, máximo 450 palabras."
    );
    let mut msgs = vec![json!({ "role": "user", "content": [
        { "type": "text", "text": format!("TEXTO DEL TEMA «{tema}»:\n\n{doc}"), "cache_control": { "type": "ephemeral" } },
        { "type": "text", "text": instr }
    ]})];
    Ok(converse(app, "recall", &system, &mut msgs, false, "medium").await?.0)
}

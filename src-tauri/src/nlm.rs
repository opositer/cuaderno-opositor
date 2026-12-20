//! Automatización de NotebookLM (notebook.google.com) en una ventana oculta de la app que usa
//! tu sesión de Google. Los scripts que se inyectan devuelven su resultado con el comando
//! `nlm_report`, el único que esa ventana tiene permitido (capabilities/nlm.json).
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;

const LABEL: &str = "nlm-bot";
const HOME: &str = "https://notebook.google.com/";

type Waiters = Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>;
fn waiters() -> &'static Waiters {
    static W: OnceLock<Waiters> = OnceLock::new();
    W.get_or_init(|| Mutex::new(HashMap::new()))
}
fn busy() -> &'static tokio::sync::Mutex<()> {
    static B: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    B.get_or_init(|| tokio::sync::Mutex::new(()))
}

#[tauri::command]
pub fn nlm_report(id: String, ok: bool, data: Value) {
    if let Some(tx) = waiters().lock().unwrap().remove(&id) {
        let _ = tx.send(if ok { Ok(data) } else { Err(data.as_str().map(String::from).unwrap_or_else(|| data.to_string())) });
    }
}

// ---------- descargas (vídeos e imágenes de mapas mentales) ----------
type DlWaiter = Mutex<Option<oneshot::Sender<Result<PathBuf, String>>>>;
fn dl_waiter() -> &'static DlWaiter {
    static W: OnceLock<DlWaiter> = OnceLock::new();
    W.get_or_init(|| Mutex::new(None))
}
/// Carpeta temporal donde caen las descargas de la ventana de NotebookLM.
pub fn dl_dir(app: &AppHandle) -> PathBuf {
    app.state::<crate::AppState>().files_dir.parent().map(|p| p.join("nlm-descargas")).unwrap_or_else(|| PathBuf::from("nlm-descargas"))
}
/// Prepara la espera de la próxima descarga (hay que llamarlo antes de pulsar «Descargar»).
fn expect_download() -> oneshot::Receiver<Result<PathBuf, String>> {
    let (tx, rx) = oneshot::channel();
    *dl_waiter().lock().unwrap() = Some(tx);
    rx
}
async fn wait_download(rx: oneshot::Receiver<Result<PathBuf, String>>, secs: u64) -> Result<PathBuf, String> {
    match tokio::time::timeout(Duration::from_secs(secs), rx).await {
        Ok(Ok(r)) => r,
        _ => {
            dl_waiter().lock().unwrap().take();
            Err("La descarga desde NotebookLM no terminó a tiempo".into())
        }
    }
}

/// Script que se inyecta en todos los marcos: el visor del mapa mental vive en un iframe de otro
/// dominio (usercontent.goog) y solo se le puede hablar con postMessage.
const FRAME_JS: &str = r#"(function(){if(window.top===window)return;
window.addEventListener('message',async function(e){const m=e.data;if(!m||m.__cuaderno!=='mm')return;
 const items=document.querySelectorAll('[role=treeitem]');if(!items.length)return;
 window.__cuadSeen=window.__cuadSeen||{};if(window.__cuadSeen[m.id])return;window.__cuadSeen[m.id]=1;
 const reply=o=>{try{window.top.postMessage(Object.assign({__cuaderno:'mmr',id:m.id},o),'*')}catch(_){}};
 try{const w=ms=>new Promise(r=>setTimeout(r,ms));let d=items[0].__data__;while(d&&d.parent)d=d.parent;
  const strip=n=>({name:n.name,children:(n.children||[]).map(strip)});const tree=d&&d.data?strip(d.data):null;
  const q=re=>[...document.querySelectorAll('button,[role=button]')].find(b=>re.test(b.getAttribute('aria-label')||''));
  const ex=q(/todos los nodos|all nodes|expand/i);if(ex&&!window.__cuadExp){window.__cuadExp=1;ex.click();await w(2500);}
  let dl=false;if(m.download){const b=q(/download|descargar/i);if(b){b.click();dl=true;}}
  reply({tree,dl});}catch(err){reply({error:String(err)})}});})();"#;

fn window(app: &AppHandle) -> Result<tauri::WebviewWindow, String> {
    if let Some(w) = app.get_webview_window(LABEL) {
        return Ok(w);
    }
    let dir = dl_dir(app);
    tauri::WebviewWindowBuilder::new(app, LABEL, tauri::WebviewUrl::External(HOME.parse().unwrap()))
        .title("NotebookLM (automático) · Cuaderno del opositor")
        .inner_size(1280.0, 900.0)
        .visible(false)
        .skip_taskbar(true)
        .initialization_script_for_all_frames(FRAME_JS)
        .on_download(move |_wv, ev| {
            match ev {
                tauri::webview::DownloadEvent::Requested { destination, .. } => {
                    let _ = std::fs::create_dir_all(&dir);
                    let name = destination.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "descarga".into());
                    *destination = dir.join(format!("{}-{}", rand::random::<u32>(), name));
                }
                tauri::webview::DownloadEvent::Finished { path, success, .. } => {
                    if let Some(tx) = dl_waiter().lock().unwrap().take() {
                        let _ = tx.send(match (success, path) {
                            (true, Some(p)) => Ok(p),
                            _ => Err("La descarga desde NotebookLM falló".into()),
                        });
                    }
                }
                _ => {}
            }
            true
        })
        .build()
        .map_err(|e| e.to_string())
        .inspect(allow_downloads)
}

/// La ventana está oculta: el aviso «Descargar varios archivos» nadie lo vería, así que se acepta solo.
fn allow_downloads(win: &tauri::WebviewWindow) {
    let _ = win.with_webview(|wv| unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use webview2_com::PermissionRequestedEventHandler;
        let Ok(core) = wv.controller().CoreWebView2() else { return };
        let handler = PermissionRequestedEventHandler::create(Box::new(|_, args| {
            if let Some(a) = args {
                let mut k = COREWEBVIEW2_PERMISSION_KIND::default();
                a.PermissionKind(&mut k)?;
                if k == COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS {
                    a.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
                }
            }
            Ok(())
        }));
        let mut token = 0i64;
        let _ = core.add_PermissionRequested(&handler, &mut token);
    });
}

const HELPERS: &str = r#"
const w=ms=>new Promise(r=>setTimeout(r,ms));
const lab=b=>(b.getAttribute('aria-label')||b.innerText||b.placeholder||'').trim();
const vis=e=>!!(e&&(e.offsetWidth||e.offsetHeight||e.getClientRects().length));
const until=async(f,ms=30000,what='')=>{const t=Date.now();while(Date.now()-t<ms){let v;try{v=f()}catch(e){}if(v)return v;await w(400)}throw new Error('NotebookLM no respondió a tiempo ('+what+')')};
const btn=(re,root=document)=>[...root.querySelectorAll('button')].filter(vis).find(b=>re.test(lab(b)));
const setVal=(el,v)=>{el.focus();const p=Object.getPrototypeOf(el);const d=Object.getOwnPropertyDescriptor(p,'value');d.set.call(el,v);el.dispatchEvent(new Event('input',{bubbles:true}));el.dispatchEvent(new Event('change',{bubbles:true}));};
const signedOut=()=>/accounts\.google\.com/.test(location.host);
const toMd=m=>{const root=m.querySelector('element-list-renderer')||m;
 const txt=el=>{let s='';el.childNodes.forEach(n=>{if(n.nodeType===3){s+=n.textContent;return}if(n.nodeType!==1)return;const T=n.tagName;if(T==='UL'||T==='OL'||T==='BUTTON'||T==='MAT-ICON'||n.classList.contains('citation-marker'))return;const t=txt(n);s+=(T==='B'||T==='STRONG')&&t.trim()?'**'+t.trim()+'**'+(/\s$/.test(t)?' ':''):t;});return s.replace(/[ \t\n]+/g,' ');};
 const out=[];root.querySelectorAll('.paragraph, hr, table').forEach(p=>{if(p.closest('thinking-chain-view'))return;
  if(p.tagName==='HR'){out.push('');return}
  if(p.tagName==='TABLE'){const rows=[...p.rows].map(r=>'| '+[...r.cells].map(c=>c.innerText.replace(/\s+/g,' ').trim()).join(' | ')+' |');if(rows.length){out.push('',rows[0],'|'+' --- |'.repeat(p.rows[0].cells.length),...rows.slice(1),'')}return}
  if(p.closest('table'))return;
  let d=0,e=p;while((e=e.parentElement)&&e!==root)if(e.tagName==='UL'||e.tagName==='OL')d++;
  const h=(p.className.match(/heading(\d)/)||[])[1];const t=txt(p).trim();if(!t)return;
  if(h)out.push('\n'+'#'.repeat(Math.max(2,Math.min(4,+h-1)))+' '+t.replace(/\*\*/g,''));else if(d)out.push('  '.repeat(d-1)+'- '+t);else out.push('\n'+t);});
 return out.join('\n').replace(/\n{3,}/g,'\n\n').trim();};
const studio=async()=>{[...document.querySelectorAll('button')].filter(b=>vis(b)&&/^Cerrar cuadro de diálogo|^Close dialog/i.test(lab(b))).forEach(b=>b.click());
 for(let i=0;i<4&&!document.querySelector('.create-artifact-buttons-container');i++){const sh=btn(/^(Mostrar panel de Studio|Show studio)/i);if(sh)sh.click();else{const s=[...document.querySelectorAll('a,button,span')].find(x=>vis(x)&&(x.innerText||'').trim()==='Studio');s&&s.click();}await w(1500);}
 await until(()=>document.querySelector('.create-artifact-buttons-container'),20000,'panel Studio');};
const arts=()=>[...document.querySelectorAll('artifact-library-item')].map(x=>{const d=x.querySelector('[data-artifact-type]');const l=x.querySelector('[aria-labelledby^="artifact-labels-"]');
 return {el:x,type:d?d.dataset.artifactType:'',gen:!!d&&d.dataset.generating==='true',id:l?l.getAttribute('aria-labelledby').replace('artifact-labels-',''):'',title:(x.querySelector('.artifact-title')?.innerText||'').trim()}});
const genBtn=ta=>{let d=ta;for(let i=0;i<25&&d&&!/Generar ahora|Generate/i.test(d.innerText);i++)d=d.parentElement;return d};
"#;

/// Ejecuta `body` (cuerpo de una función async que devuelve un valor JSON) en la ventana de NotebookLM.
async fn eval(app: &AppHandle, body: &str, timeout: Duration) -> Result<Value, String> {
    let win = window(app)?;
    let id = format!("n{}", rand::random::<u64>());
    let (tx, rx) = oneshot::channel();
    waiters().lock().unwrap().insert(id.clone(), tx);
    let js = format!(
        "(async()=>{{const __id={id:?};const __r=(ok,data)=>window.__TAURI_INTERNALS__.invoke('nlm_report',{{id:__id,ok,data}});\
         try{{{HELPERS}\nconst __v=await (async()=>{{{body}\n}})();__r(true,__v===undefined?null:__v)}}catch(e){{__r(false,String(e&&e.message||e))}}}})()"
    );
    win.eval(&js).map_err(|e| e.to_string())?;
    match tokio::time::timeout(timeout, rx).await {
        Ok(Ok(r)) => r,
        _ => {
            waiters().lock().unwrap().remove(&id);
            Err("NotebookLM no respondió a tiempo".into())
        }
    }
}

/// Navega y espera a que la página cargue (comprueba la sesión de Google).
async fn goto(app: &AppHandle, url: &str) -> Result<(), String> {
    let win = window(app)?;
    let target: tauri::Url = url.parse().map_err(|_| "Enlace de NotebookLM no válido")?;
    let same = win.url().map(|u| u.as_str().trim_end_matches('/') == url.trim_end_matches('/')).unwrap_or(false);
    if !same {
        win.navigate(target).map_err(|e| e.to_string())?;
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    for _ in 0..30 {
        let r = eval(app, "return {href:location.href,ready:document.readyState,out:signedOut()}", Duration::from_secs(5)).await;
        if let Ok(v) = r {
            if v["out"] == json!(true) {
                return Err("NotebookLM: la sesión de Google no está iniciada. Ábrelo desde la app e inicia sesión.".into());
            }
            if v["ready"] == json!("complete") && v["href"].as_str().map(|h| h.contains("notebook")).unwrap_or(false) {
                tokio::time::sleep(Duration::from_secs(2)).await;
                return Ok(());
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err("NotebookLM no cargó.".into())
}

/// Crea un cuaderno vacío y devuelve su dirección.
pub async fn new_notebook(app: &AppHandle) -> Result<String, String> {
    let _g = busy().lock().await;
    goto(app, HOME).await?;
    let body = r#"(await until(()=>btn(/^(Nuevo cuaderno|Crear nuevo|New notebook|Create new)/i),30000,'botón Nuevo cuaderno')).click();
        await until(()=>/\/notebook\/[0-9a-f-]{20,}/.test(location.pathname),30000,'crear cuaderno');
        await w(1500);
        return location.origin+location.pathname;"#;
    let v = eval(app, body, Duration::from_secs(90)).await?;
    v.as_str().map(String::from).ok_or_else(|| "NotebookLM no devolvió el cuaderno".into())
}

/// Añade el texto del tema como fuente («Texto copiado») y pone el título al cuaderno.
pub async fn add_source(app: &AppHandle, url: &str, title: &str, source: &str) -> Result<(), String> {
    let _g = busy().lock().await;
    goto(app, url).await?;
    let body = format!(
        r#"const title={title}, src={src};
        const srcDlg=()=>[...document.querySelectorAll('[role=dialog]')].find(d=>/(Texto copiado|Copied text|Texto pegado|Pasted text)/i.test(d.innerText));
        if(!srcDlg()){{ (await until(()=>btn(/^(Añadir fuente|Añadir fuentes|Add source)/i),20000,'Añadir fuente')).click(); }}
        let dlg=await until(srcDlg,20000,'diálogo de fuentes');
        const pasteTa=()=>[...document.querySelectorAll('[role=dialog] textarea')].find(t=>/(Texto pegado|Pasted text|Pega)/i.test(lab(t)));
        if(!pasteTa()) (await until(()=>btn(/(Texto copiado|Copied text)/i,dlg),20000,'Texto copiado')).click();
        const ta=await until(pasteTa,20000,'cuadro Texto pegado');
        setVal(ta,src);await w(1000);
        const ins=await until(()=>{{const d=srcDlg();const b=d&&btn(/^(Insertar|Insert)$/i,d);return b&&!b.disabled&&b}},20000,'Insertar');
        ins.click();
        await until(()=>!pasteTa(),90000,'subir fuente');
        await until(()=>document.querySelectorAll('.source-title,[class*=source-title]').length>0,90000,'fuente procesada');
        await w(3000);
        const ti=[...document.querySelectorAll('input')].find(i=>vis(i)&&!/search|buscar/i.test(i.type+lab(i)));
        if(ti){{ti.focus();setVal(ti,title);ti.dispatchEvent(new KeyboardEvent('keydown',{{key:'Enter',code:'Enter',bubbles:true}}));ti.blur();await w(1500);}}
        return true;"#,
        title = serde_json::to_string(title).unwrap(),
        src = serde_json::to_string(source).unwrap()
    );
    eval(app, &body, Duration::from_secs(300)).await.map(|_| ())
}

/// Hace una pregunta en el chat del cuaderno y devuelve la respuesta en Markdown.
pub async fn ask(app: &AppHandle, notebook_url: &str, prompt: &str) -> Result<String, String> {
    let _g = busy().lock().await;
    goto(app, notebook_url).await?;
    let body = format!(
        r#"const q={q};
        document.querySelector('[role=dialog] button[aria-label=Cerrar],[role=dialog] button[aria-label=Close]')?.click();
        const ta=await until(()=>[...document.querySelectorAll('textarea')].filter(vis).find(t=>/^(Cuadro de consulta|Query box)$/i.test(lab(t)))||[...document.querySelectorAll('textarea')].filter(vis).find(t=>!t.closest('[role=dialog]')&&!/Descubre|Discover/i.test(lab(t))&&/consulta|query|Escribe|Start typing/i.test(lab(t))),40000,'cuadro del chat');
        const before=document.querySelectorAll('.to-user-container').length;
        setVal(ta,q);await w(600);
        // El botón Enviar del chat es el más cercano al cuadro de consulta.
        const send=await until(()=>{{let e=ta.parentElement,b=null;for(let k=0;k<8&&e&&!b;k++,e=e.parentElement)b=[...e.querySelectorAll('button')].find(x=>vis(x)&&/^(Enviar|Submit|Send)$/i.test(lab(x)));return b&&!b.disabled&&b}},20000,'botón Enviar');
        send.click();
        await until(()=>document.querySelectorAll('.to-user-container').length>before,90000,'respuesta');
        let last='',same=0;
        for(let i=0;i<240;i++){{await w(2000);const m=[...document.querySelectorAll('.to-user-container')].at(-1);const md=m?toMd(m):'';
          const busy=(m&&m.querySelector('.thinking-chain--active,[class*=loading],[class*=typing]'))||[...document.querySelectorAll('button')].some(b=>vis(b)&&/^(Detener|Stop)/i.test(lab(b)));
          if(md.length>80&&md===last&&!busy){{if(++same>=3)break}}else same=0;last=md;}}
        return last||('VACIO:'+([...document.querySelectorAll('.to-user-container')].at(-1)?.innerText||'').slice(0,300));"#,
        q = serde_json::to_string(prompt).unwrap()
    );
    let v = eval(app, &body, Duration::from_secs(600)).await?;
    let md = v.as_str().unwrap_or("").trim().to_string();
    if md.len() < 40 || md.starts_with("VACIO:") {
        return Err(format!("NotebookLM devolvió una respuesta vacía {}", md.trim_start_matches("VACIO:").chars().take(160).collect::<String>()));
    }
    Ok(md)
}

/// Crea un mapa mental en Studio centrado en `topic`, lo descarga como imagen y devuelve
/// (título, árbol {name, children}, imagen PNG).
pub async fn mind_map(app: &AppHandle, notebook_url: &str, topic: &str) -> Result<(String, Value, Option<PathBuf>), String> {
    let _g = busy().lock().await;
    goto(app, notebook_url).await?;
    let body = format!(
        r#"const topic={t};
        await studio();
        const before=new Set(arts().map(a=>a.id));
        (await until(()=>document.querySelector('[aria-label="Mapa mental"] .option-icon,[aria-label="Mind map"] .option-icon'),20000,'botón Mapa mental')).click();
        const ta=await until(()=>[...document.querySelectorAll('textarea')].filter(vis).find(t=>/debería ser el tema|should the topic/i.test(lab(t))),20000,'diálogo del mapa mental');
        setVal(ta,topic);await w(800);
        const d=genBtn(ta);
        (await until(()=>{{const b=[...d.querySelectorAll('button')].find(b=>vis(b)&&/^(Generar ahora|Generate)$/i.test(lab(b)));return b&&!b.disabled&&b}},10000,'Generar ahora')).click();
        const a=await until(()=>arts().find(a=>!before.has(a.id)&&a.id&&a.type==='mindmap_app'&&!a.gen),300000,'mapa mental generado');
        a.el.querySelector('[data-testid=artifact-open-button]').click();
        await until(()=>[...document.querySelectorAll('iframe')].find(f=>/notebooklm-apps|usercontent\.goog/.test(f.src)),30000,'visor del mapa');
        const post=(win,msg)=>{{try{{win.postMessage(msg,'*')}}catch(_){{}}try{{for(let i=0;i<win.length;i++)post(win[i],msg)}}catch(_){{}}}};
        const res=await new Promise((ok,ko)=>{{const mid='m'+Math.random();let k=0;
          const h=e=>{{if(e.data&&e.data.__cuaderno==='mmr'&&e.data.id===mid){{window.removeEventListener('message',h);clearInterval(t);ok(e.data)}}}};
          window.addEventListener('message',h);
          const t=setInterval(()=>{{if(++k>30){{clearInterval(t);window.removeEventListener('message',h);ko(new Error('el visor del mapa mental no respondió'));return}}
            const f=[...document.querySelectorAll('iframe')].find(f=>/notebooklm-apps|usercontent\.goog/.test(f.src));if(f)post(f.contentWindow,{{__cuaderno:'mm',id:mid,download:true}});}},2000);}});
        if(res.error)throw new Error('mapa mental: '+res.error);
        await w(4000);
        await studio();
        return {{id:a.id,title:a.title,tree:res.tree,dl:res.dl}};"#,
        t = serde_json::to_string(topic).unwrap()
    );
    let rx = expect_download();
    let v = match eval(app, &body, Duration::from_secs(420)).await {
        Ok(v) => v,
        Err(e) => {
            dl_waiter().lock().unwrap().take();
            return Err(e);
        }
    };
    let png = if v["dl"] == json!(true) { wait_download(rx, 120).await.ok() } else { dl_waiter().lock().unwrap().take(); None };
    if v["tree"].is_null() && png.is_none() {
        return Err("NotebookLM no devolvió el mapa mental".into());
    }
    Ok((v["title"].as_str().unwrap_or("Mapa mental").to_string(), v["tree"].clone(), png))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Overview {
    Audio,
    Video,
}

/// Encarga en Studio un «Resumen de audio» (formato «Información detallada», el podcast de dos
/// presentadores) o un «Resumen de vídeo» (formato «Vídeo explicativo») centrado en `topic`.
/// No espera a que termine (tarda varios minutos): devuelve el id del elemento de Studio.
pub async fn start_overview(app: &AppHandle, notebook_url: &str, kind: Overview, topic: &str) -> Result<String, String> {
    let _g = busy().lock().await;
    goto(app, notebook_url).await?;
    let (tile, ta_re, radio, ty, what) = match kind {
        Overview::Audio => (r#"[aria-label="Resumen de audio"] .option-icon,[aria-label="Audio Overview"] .option-icon"#, "centrarse los presentadores|hosts focus|focus on", 0, "1", "audio"),
        Overview::Video => (r#"[aria-label="Resumen de vídeo"] .option-icon,[aria-label="Video Overview"] .option-icon"#, "centrarse el vídeo|video focus|focus on", 1, "3", "vídeo"),
    };
    let body = format!(
        r#"const topic={t};
        await studio();
        const before=new Set(arts().map(a=>a.id));
        (await until(()=>document.querySelector({tile}),20000,'botón Resumen de {what}')).click();
        const ta=await until(()=>[...document.querySelectorAll('textarea')].filter(vis).find(t=>new RegExp({re},'i').test(lab(t))),20000,'diálogo del {what}');
        const d=genBtn(ta);
        const r=d.querySelectorAll('input[type=radio]');if(r[{radio}]&&!r[{radio}].checked){{r[{radio}].click();await w(500)}}
        const ch=d.querySelector('button.custom-topic-header');if(ch&&ch.getAttribute('aria-pressed')!=='true'){{ch.click();await w(500)}}
        setVal(ta,topic);await w(800);
        (await until(()=>{{const b=[...d.querySelectorAll('button')].find(b=>vis(b)&&/^(Generar ahora|Generate)$/i.test(lab(b)));return b&&!b.disabled&&b}},10000,'Generar ahora')).click();
        const a=await until(()=>arts().find(a=>!before.has(a.id)&&a.id&&a.type==={ty:?}),90000,'{what} en cola (¿límite de uso de NotebookLM?)');
        return a.id;"#,
        t = serde_json::to_string(topic).unwrap(),
        tile = serde_json::to_string(tile).unwrap(),
        re = serde_json::to_string(ta_re).unwrap(),
    );
    let v = eval(app, &body, Duration::from_secs(180)).await?;
    v.as_str().filter(|s| !s.is_empty()).map(String::from).ok_or_else(|| format!("NotebookLM no puso el {what} en cola"))
}

pub enum ArtState {
    Generating,
    Missing,
    Ready(String, PathBuf),
}

/// Mira si el audio o vídeo `art` de Studio ya está hecho y, si lo está, lo descarga.
pub async fn fetch_overview(app: &AppHandle, notebook_url: &str, art: &str) -> Result<ArtState, String> {
    let _g = busy().lock().await;
    goto(app, notebook_url).await?;
    let body = format!(
        r#"const ART={a};
        await studio();await w(1500);
        const a=arts().find(x=>x.id===ART);
        if(!a)return {{state:'missing'}};
        if(a.gen)return {{state:'gen'}};
        if(/no se ha podido|error|failed/i.test(a.el.innerText))return {{state:'missing'}};
        const mb=[...a.el.querySelectorAll('button')].find(b=>/more_vert/.test(b.innerText)||/Más|More/i.test(b.getAttribute('aria-label')||''));
        // «Descargar» abre la URL del vídeo con window.open (que esta ventana ignora): se captura y se navega a ella.
        let u='';const ow=window.open;window.open=function(x){{u=String(x||'');return null}};
        try{{mb.click();
          const it=await until(()=>[...document.querySelectorAll('.cdk-overlay-container [role=menuitem],.cdk-overlay-container button')].filter(vis).find(m=>/Descargar|Download/i.test(m.innerText)),10000,'opción Descargar');
          it.click();await until(()=>u,15000,'enlace de descarga');}}finally{{window.open=ow}}
        location.href=u;
        return {{state:'dl',title:a.title}};"#,
        a = serde_json::to_string(art).unwrap()
    );
    let rx = expect_download();
    let v = match eval(app, &body, Duration::from_secs(90)).await {
        Ok(v) => v,
        Err(e) => {
            dl_waiter().lock().unwrap().take();
            return Err(e);
        }
    };
    match v["state"].as_str() {
        Some("dl") => {
            let p = wait_download(rx, 1200).await?;
            Ok(ArtState::Ready(v["title"].as_str().unwrap_or("NotebookLM").to_string(), p))
        }
        other => {
            dl_waiter().lock().unwrap().take();
            Ok(if other == Some("gen") { ArtState::Generating } else { ArtState::Missing })
        }
    }
}

/// ¿Hay sesión en NotebookLM?
pub async fn status(app: &AppHandle) -> Value {
    let _g = busy().lock().await;
    match goto(app, HOME).await {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

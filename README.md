# Cuaderno del opositor

App de escritorio para Windows que organiza la preparación de una oposición: reparte el temario en jornadas, genera tests a partir de tus PDF, programa los repasos y se sincroniza con Google. Está hecha en Rust con Tauri 2.

La app viene **vacía**: no incluye temario, preguntas, cuentas ni claves. Cada persona pone los suyos.

## Qué hace

- **Plan y Hoy**: reparte el temario en jornadas (unos 6 meses por defecto), con tres vueltas, repasos espaciados y recta final de simulacros. La jornada siguiente no se abre hasta completar la actual.
- **Temario**: importa un PDF por tema y extrae su texto.
- **Practicar**: tests de 3 opciones, banco de fallos con repetición espaciada, simulacros cronometrados y «recordar de memoria».
- **Calendario, Apuntes y Archivos**: con sincronización opcional con Google Calendar, Tasks y Drive.
- **Sueño y dieta, Simulacros y Coach IA**: registro diario, notas y análisis de tu ritmo.
- **Móvil (iPhone)**: webapp privada para estudiar desde el teléfono a través de Tailscale.

## Puesta a punto

Solo los pasos 1 a 3 son imprescindibles. Los demás activan funciones concretas y se pueden hacer más tarde.

| Servicio | Para qué sirve | ¿Obligatorio? |
|---|---|---|
| Ollama | Generar preguntas tipo test en tu PC | Recomendado |
| NotebookLM | Resúmenes, esquemas, mapas mentales, audios y vídeos | Opcional |
| Google Cloud (OAuth) | Sincronizar Calendar, Tasks y Drive | Opcional |
| Clave de la API de Claude | Coach IA y alternativa a Ollama para crear preguntas | Opcional, de pago |
| Tailscale | Usar la webapp del iPhone | Opcional |

### 1. Instala las herramientas

Necesitas Windows 11 y:

1. **Microsoft C++ Build Tools**, con la carga de trabajo «Desarrollo para el escritorio con C++»: <https://visualstudio.microsoft.com/visual-cpp-build-tools/>
2. **Rust**, con la cadena MSVC que se instala por defecto: <https://rustup.rs>
3. **WebView2**. Windows 11 ya lo trae.

No hace falta Node.js.

### 2. Compila y abre la app

Desde la carpeta del proyecto:

```
cd src-tauri
cargo run --release
```

La primera compilación tarda varios minutos. El ejecutable queda en `src-tauri\target\release\cuaderno-opositor.exe`.

Si prefieres un instalador:

```
cargo install tauri-cli --version "^2" --locked
cd src-tauri
cargo tauri build
```

Queda en `src-tauri\target\release\bundle\nsis\`.

### 3. Configura tu oposición y el temario

1. En **Ajustes → Mi oposición**, escribe el nombre de tu oposición, tus horas de estudio y la penalización por fallos, y pulsa **Guardar**. La IA usa ese nombre al redactar preguntas y resúmenes.
2. Pon los PDF del temario en una carpeta, uno por tema, con nombres como `T07 - Título del tema.pdf`. El número ordena los temas. Los PDF deben tener texto seleccionable: la app no hace OCR.
3. En **Temario**, importa los PDF y elige esa carpeta.
4. Opcional: edita cada tema para asignarle un **bloque**. El plan alterna los temas jurídicos con los demás; si un tema no tiene bloque, decide por el título.
5. Antes de crear el plan, conviene dejar listos los pasos 4 y 5, porque la app empieza a preparar la primera jornada enseguida.
6. En **Plan**, elige la fecha de inicio y los meses, y pulsa **Crear plan**.

> Al crear el plan, la app activa el arranque con Windows para preparar las jornadas. Puedes quitarlo en **Plan → Automatización**.

### 4. IA local (Ollama)

1. Instala Ollama con su instalador normal: <https://ollama.com/download>
2. Descarga el modelo que usa la app por defecto:

```
ollama pull qwen3.5:9b
```

En **Plan → Automatización** debe aparecer «Lista». Para usar otro modelo, cambia `DEFAULT_MODEL` en `src-tauri/src/local.rs` y vuelve a compilar.

### 5. NotebookLM

En **Plan → Automatización**, pulsa **Comprobar sesión**. Si no hay sesión, pulsa **Sin sesión: abrir** e inicia sesión con tu cuenta de Google en la ventana de la app.

NotebookLM no ofrece una API para cuentas personales, así que la app maneja su página web en una ventana oculta. Puede dejar de funcionar si Google cambia la página, y se aplican los límites de uso de tu cuenta.

### 6. Google Calendar, Tasks y Drive

Necesitas tu propio cliente OAuth. Es gratis y se hace una sola vez:

1. Crea un proyecto en <https://console.cloud.google.com/projectcreate>.
2. Activa en él estas tres API: **Google Calendar API**, **Google Drive API** y **Google Tasks API**.
3. En **Google Auth Platform**, configura la pantalla de consentimiento con público «Externo».
4. En **Público**, añade tu cuenta en «Usuarios de prueba». En modo de prueba el permiso caduca cada 7 días; si pulsas «Publicar app», no caduca.
5. En **Clientes**, crea un cliente OAuth de tipo **Aplicación de escritorio**.
6. En la app, ve a **Ajustes → Google Calendar**, pega el ID de cliente y el secreto, y pulsa **Conectar con Google**.

Si Google avisa de que no ha verificado la app, entra en «Configuración avanzada» y continúa: es tu propio proyecto.

Permisos que pide:

| Permiso | Uso |
|---|---|
| `calendar.app.created` | Crear y modificar solo los calendarios de la app |
| `calendar.events.readonly` | Mostrar los eventos de tu calendario principal, sin cambiarlos |
| `drive.file` | Guardar archivos en Drive y ver solo los que crea la app |
| `tasks` | Mantener la lista «Oposición · Objetivos del día» |

### 7. Coach IA (Claude)

Crea una clave en <https://platform.claude.com/settings/keys> y pégala en **Ajustes → Coach IA**, o define la variable de entorno `ANTHROPIC_API_KEY`. El uso de la API se paga aparte de la suscripción a claude.ai.

### 8. iPhone

Sigue [INSTRUCCIONES-IPHONE.md](INSTRUCCIONES-IPHONE.md).

## Dónde se guardan tus datos

Nada de esto está dentro de la carpeta del proyecto:

- **Datos, PDF y textos**: `%APPDATA%\io.github.cuaderno-opositor\`
- **Sesión de NotebookLM**: `%LOCALAPPDATA%\io.github.cuaderno-opositor\`
- **Claves y permisos**: Administrador de credenciales de Windows, servicio `io.github.cuaderno-opositor`

Si conectas Google, también se guarda en tu Drive una copia de tus archivos, tus apuntes y `datos.json`. El coach envía a la API de Claude los datos de estudio y salud que necesita para responder.

Para empezar de cero, cierra la app, borra esas dos carpetas y elimina las credenciales.

## Si algo falla

- **Error `link.exe not found` al compilar**: faltan las C++ Build Tools del paso 1.
- **Google responde 403 `access_denied`**: añade tu cuenta como usuario de prueba o publica la app (paso 6).
- **Faltan las tareas o Drive**: comprueba que las tres API están activadas; después desconecta y vuelve a conectar Google en Ajustes.
- **«Falta el modelo»**: ejecuta `ollama pull qwen3.5:9b`.
- **«No se pudo abrir el puerto 8787»**: otro programa, u otra copia de la app, ya lo está usando.

## Desarrollo

```
ui/                  interfaz de escritorio (HTML, CSS y JavaScript, sin dependencias)
src-tauri/
  mobile/            webapp del iPhone
  capabilities/      permisos de cada ventana
  src/main.rs        comandos, archivos y sincronización automática
  src/store.rs       almacén local en JSON
  src/engine.rs      plan por jornadas y motor automático
  src/agenda.rs      jornadas en el calendario y días pospuestos
  src/temario.rs     importación de PDF
  src/local.rs       IA local con Ollama
  src/nlm.rs         automatización de NotebookLM
  src/ai.rs          API de Claude
  src/google.rs      OAuth y Google Calendar
  src/gtasks.rs      Google Tasks
  src/drive.rs       Google Drive
  src/mobile.rs      servidor de la webapp
```

Para pasar los tests:

```
cd src-tauri
cargo test
```

Si publicas tu propia versión, cambia `identifier` en `tauri.conf.json` y `SERVICE` en `google.rs` para que no comparta datos con esta.

El temario de academias y editoriales suele tener derechos de autor: no lo subas al repositorio. El `.gitignore` ya excluye los nombres habituales de datos y credenciales.

## Licencia

[MIT](LICENSE).

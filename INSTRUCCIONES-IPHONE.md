# Conectar el iPhone (una sola vez)

El servidor de la webapp ya viene dentro de la app. En el PC solo tienes que instalar Tailscale: <https://tailscale.com/download/windows> (en la ruta por defecto, `C:\Program Files\Tailscale`).

## 1. En el PC: inicia sesión en Tailscale
1. Busca el icono de **Tailscale** en la bandeja del sistema (abajo a la derecha, junto al reloj; puede estar en la flecha «^»). Si no está, abre «Tailscale» desde el menú Inicio.
2. Clic en el icono → **Log in…** → elige cómo iniciar sesión. Crea la cuenta gratuita si te lo pide.
3. Abre la app **Cuaderno del opositor** → pestaña **Plan** → tarjeta **Móvil (iPhone)** → **Comprobar ahora**.
   - Si aparece el botón **«Activar HTTPS en Tailscale»**, púlsalo y en la web que se abre pulsa **Enable** (activa los certificados HTTPS de tu red; es una sola vez). Vuelve a pulsar **Comprobar ahora**.
   - Cuando esté listo verás un **código QR**, la dirección (`https://<tu-pc>.<algo>.ts.net/`) y un **PIN**.

## 2. En el iPhone
1. Instala **Tailscale** desde la App Store e inicia sesión con **la misma cuenta**. Acepta la configuración de VPN que te pide iOS y deja Tailscale **activado**.
2. Abre la **Cámara** y apunta al código QR de la tarjeta «Móvil». Toca el enlace: se abre Safari ya conectado.
   (Alternativa: abre en Safari la dirección que aparece y escribe el PIN de 6 cifras.)
3. En Safari pulsa **Compartir** (cuadrado con flecha) → **Añadir a pantalla de inicio** → **Añadir**.
4. Abre **Opositor** desde la pantalla de inicio. Listo.

## Uso diario
- **Clase**: el podcast del día (resumen de audio de NotebookLM de lo que toca estudiar). Se descarga solo cuando abres la app con conexión, así que por la mañana suena aunque el PC esté apagado o no tengas cobertura. Sigue sonando con la pantalla bloqueada (controles en la pantalla de bloqueo), con velocidad 0,75×–2× y recuerda por dónde ibas.
  Consejo: abre la app un momento la noche anterior para que se descargue la clase del día siguiente.
- **Hoy**: objetivos de la jornada (se marcan también en el PC y en Google Tasks), con resumen, esquema, mapa mental, vídeo, audio y PDF de cada tarea.
- **Temas**: todo lo creado de cada tema: clases en audio, vídeos, mapas mentales, apuntes y PDF.
- **Test**: test del día, preguntas que tocan, fallos, mezclado, simulacro y por tema. Si se corta la conexión, las respuestas se guardan y se envían al volver.

## Si algo falla
- «Sin conexión con el ordenador»: comprueba que el PC está encendido con la app abierta (puede arrancar sola con Windows: Plan → Automatización) y que Tailscale está activado en el iPhone. La clase ya descargada funciona igual.
- «Este móvil no está emparejado»: vuelve a escanear el QR (o pulsa «Desconectar todos los móviles» en el PC si perdiste el iPhone, y empareja de nuevo).
- Seguridad: la webapp solo es accesible desde tus dispositivos de Tailscale (no está publicada en Internet) y además exige el token del QR/PIN.

# The shell's text in Spanish: one neutral Spanish, "tú" throughout. locales/en/shell.ftl explains
# where each message shows; every message, variable and branch there is here too.
# System names follow macOS's Latin American Spanish and Windows' own. "Ajustes" is Kumochi's.

# Shell

status-connecting = Iniciando…
status-reconnecting = Reconectando…
status-failed = No se puede conectar con el proceso en segundo plano de Kumochi.
status-output-unavailable = No se pudo confirmar que la voz se detuvo. Reinicia la app para reconectar.
status-store-full = No hay espacio en { $store }. Borra entradas y luego elige Reintentar.
status-busy = Tu historial está abierto en otra sesión o programa. Ciérralo y luego elige Reintentar.
credential-store-windows = el Administrador de credenciales
credential-store-macos = tu llavero
credential-store-other = tu almacén de claves
tray-menu-windows = el menú del área de notificación
tray-menu-macos = el menú de { $app } en la barra de menús
tray-menu-other = el menú de { $app } en la bandeja
action-retry = Reintentar
row-action = { $row }, { $action }
notice-pair = { $notice } { $detail }
action-stop = Detener
action-clear = Limpiar
action-quit = Salir
action-open-app = Abrir { $app }
action-quit-app = Salir de { $app }
quit-question = ¿Salir de { $app }?
quit-working = Kumo sigue trabajando en una tarea. Si sales, se detiene. La próxima vez puedes pedirle a Kumo que la continúe.
quit-suppress = No volver a mostrar
quit-cancel = Cancelar
quit-save-failed = No se pudo guardar la preferencia. Aun así, puedes salir.
update-question = ¿Reiniciar { $app } para actualizar?
update-working = Kumo sigue trabajando en una tarea. Si reinicias, se detiene. Cuando vuelva, puedes pedirle a Kumo que la continúe.
update-unsent = Si tienes un mensaje sin enviar, no se conservará.
update-later = Más tarde
update-restart = Reiniciar

date-label =
    { $day } { $month ->
        [1] ene
        [2] feb
        [3] mar
        [4] abr
        [5] may
        [6] jun
        [7] jul
        [8] ago
        [9] sep
        [10] oct
        [11] nov
       *[12] dic
    } { $year }
decimal-mark = ,

# Dock

dock-position = Posición del dock
dock-tooltip = { $app } · { $state }
position-top-left = Arriba a la izquierda
position-top-center = Arriba al centro
position-top-right = Arriba a la derecha
position-middle-left = Centro a la izquierda
position-center = Centro
position-middle-right = Centro a la derecha
position-bottom-left = Abajo a la izquierda
position-bottom-center = Abajo al centro
position-bottom-right = Abajo a la derecha
dock-error = Revisa los ajustes
dock-brain-error = Necesita atención
kumo-ready = Listo
kumo-listening = Escuchando
kumo-speaking = Hablando
kumo-thinking = Pensando
kumo-working = Trabajando
kumo-done = Hecho
kumo-needs-you = Te necesita
kumo-failed = Algo falló
kumo-no-speech = No se detectó voz
kumo-offline = Sin conexión
kumo-quiet = En silencio
peek-voice-off = Voz desactivada
peek-voice-configured = Voz activada
peek-voice-not-installed = Voz no instalada
peek-voice-unavailable = Voz no disponible
peek-hint = Mantén { $keys } para hablar, toca dos veces para escribir
peek-hint-hold = Mantén { $keys } para hablar
peek-hint-write = Toca { $keys } dos veces para escribir
keycap-ctrl = Ctrl
keycap-right-ctrl = Ctrl der.
keycap-alt = Alt
keycap-shift = Mayús
keycap-right-shift = Mayús der.
keycap-win = Win
keycap-right-win = Win der.
keycap-control = Control
keycap-right-control = Control der.
keycap-option = Opción
keycap-command = Comando
keycap-right-command = Comando der.
keycap-join = +
keycap-function = F{ $number }
peek-shortcut-failed = { $app } no puede detectar tu atajo.
peek-shortcut-not-granted = { $app } necesita Monitorización de entrada.
peek-check-shortcut = Revisa los ajustes del atajo.
peek-check-connections = Revisa tus conexiones.
peek-keyboard-open = Toca el atajo dos veces o elige Abrir { $app } en { $tray }.
peek-menu-open = Elige Abrir { $app } en { $tray }.
peek-keyboard-retry = Elige Reintentar en { $tray }.
peek-keyboard-escape = Elige Detener o Limpiar en { $tray }.
peek-speaking-escape = Hablando · Esc para detener
peek-store-full = No hay espacio en { $store }.
peek-busy = Tu historial está abierto en otra sesión o programa.
peek-failed-folder = Revisa los permisos de tu carpeta de datos.
peek-failed-folder-rights = Revisa los permisos de { $folder }
peek-failed-folder-link = { $app } no puede usar una carpeta vinculada: { $folder }
peek-failed-store-retired = Conserva la carpeta del historial y muévela a otro lugar.
peek-failed-erase-owed = Termina de eliminar los datos con una versión compatible.
peek-reply-failed = La respuesta falló.
peek-reply-empty = No llegó ninguna respuesta.
peek-reply-more = Haz clic para ver el resto en Chat
peek-chatgpt-signed-out = Se cerró la sesión de ChatGPT.
peek-chatgpt-limit = Por ahora se agotó tu plan de ChatGPT.
peek-anthropic-key-rejected = Anthropic rechazó mi clave.
peek-anthropic-retention = Este modelo necesita activada la retención de datos de 30 días.
peek-claude-signed-out = Se cerró la sesión de Claude Code.
peek-model-unavailable = El modelo de esta conversación no está disponible.
peek-connection-needed = Necesito un modelo conectado para responder.
peek-local-answering = Responde { $model }, en este equipo.
peek-task-running = La tarea sigue en curso
peek-hold-stops = Preguntar ahora detiene { $task } · Esc cancela
peek-hold-stops-unnamed = Preguntar ahora detiene la tarea en curso · Esc cancela
peek-example-task = Tarea de ejemplo
peek-example-model = Modelo de ejemplo
peek-pair = { $lead } · { $detail }
carry-perch-on = Suelta sobre { $app }
carry-perch-untitled = Suelta sobre esta app

# Turns

dismiss-notice = Descartar
chat-greeting-howto = Escribe abajo o mantén { $keys } para hablar
chat-greeting-typing = Escribe un mensaje abajo.
chat-loading = Cargando mensajes…
chat-loading-older = Cargando mensajes anteriores…
chat-loading-newer = Cargando mensajes más recientes…
chat-page-failed = No se pudieron cargar los mensajes.
chat-older-failed = No se pudieron cargar los mensajes anteriores.
chat-newer-failed = No se pudieron cargar los mensajes más recientes.
chat-try-again = Reintentar
chat-try-again-without-image = Reintentar sin imágenes
chat-ask-again = Volver a preguntar
chat-ask-again-without-image = Volver a preguntar sin imágenes
chat-sending = Enviando…
chat-asked-again-below = Se volvió a preguntar abajo
chat-try-again-written-for-local = Escribiste esto para el modelo de este equipo. Presiona Reintentar para enviarlo a { $model }.
chat-ask-again-written-for-local = Escribiste esto para el modelo de este equipo. Presiona Volver a preguntar para enviarlo a { $model }.
chat-try-again-fell-back = Pasé este mensaje al modelo de este equipo. Presiona Reintentar para enviarlo a { $model }.
chat-ask-again-fell-back = Pasé este mensaje al modelo de este equipo. Presiona Volver a preguntar para enviarlo a { $model }.
chat-repeat-busy = No se pudo volver a enviar. Inténtalo de nuevo en un momento.
chat-repeat-superseded = Un mensaje más reciente se envió antes.
chat-repeat-refused = Este mensaje no se puede volver a enviar.
chat-repeat-model-unavailable = El modelo de esta conversación no está disponible. Elige otro en Ajustes.
chat-unavailable = El historial de la conversación no está disponible.
chat-latest = Lo último ↓
chat-answering-latest = { $assistant } está respondiendo ↓
chat-conversation = Conversación con { $assistant }
chat-ai-notice = Kumo es una IA y puede equivocarse.
chat-today = Hoy
chat-yesterday = Ayer
chat-message = { $speaker }: { $body }
chat-not-sent = No enviado
chat-not-delivered = No entregado
chat-unknown-delivery = Algo salió mal. Es posible que { $assistant } ya haya empezado con esto.
chat-broke-off = La respuesta se cortó.
chat-stopped = Detenido
chat-issue = Incidencia guardada
chat-screen = Nota sobre compartir pantalla
chat-copy = Copiar
chat-copy-code = Copiar código
chat-diagram = Diagrama
chat-show-code = Mostrar código
chat-show-picture = Mostrar imagen
chat-expand = Ampliar
chat-collapse = Cerrar
chat-video-play = Reproducir video
chat-video-missing = Ese archivo no está ahí.
chat-video-not-a-file = Kumochi no puede abrir eso. La ruta es una carpeta o pasa por un vínculo.
chat-video-cant-play = Kumochi no puede abrir ese archivo. Puede estar dañado o quizá no tengas una app para abrirlo.
chat-copied = Copiado
chat-copy-failed = No se pudo copiar
chat-copied-mark = ✓
chat-copy-mine = Copiar tu mensaje
chat-copy-assistant = Copiar el mensaje de { $assistant }
chat-cause-chatgpt-signed-out = Se cerró mi sesión de ChatGPT.
chat-cause-chatgpt-unreachable = No pude conectar con ChatGPT.
chat-cause-anthropic-unreachable = No pude conectar con Anthropic.
chat-cause-claude-signed-out = Se cerró mi sesión de Claude Code.
chat-cause-live-budget-spent = Se me acabaron las solicitudes al modelo para esta ejecución.
chat-open-connections = Abrir Conexiones
chat-no-model-title = Necesito un modelo para pensar
chat-no-model-body = Conecta un plan o una clave, o configura un modelo en este equipo desde { settings-title } → { settings-models }.
chat-plan-used-up-title = Por ahora se agotó tu plan de ChatGPT
chat-plan-used-up-body = Espera a que se restablezca o elige un modelo de otra conexión.
chat-pick-another-model = Elegir otro modelo
chat-open-link = Abrir enlace
chat-copy-link = Copiar enlace
chat-load-preview = Cargar vista previa
chat-loading-preview = Cargando vista previa…
chat-preview-unavailable = Vista previa no disponible
chat-link-refused = Desde aquí solo se abren enlaces web y de correo.
chat-open-failed = No se pudo abrir el enlace.
chat-picture = Imagen
chat-picture-described = Imagen: { $description }

work-steps = { $count ->
    [one] 1 paso de dibujo
   *[other] { $count } pasos de dibujo
}
work-steps-unfinished = { $count ->
    [one] 1 paso de dibujo, sin terminar
   *[other] { $count } pasos de dibujo, sin terminar
}
work-calls = { $count ->
    [one] 1 uso de herramienta
   *[other] { $count } usos de herramientas
}
work-errors = { $count ->
    [one] 1 terminó con un error
   *[other] { $count } terminaron con un error
}
work-stopped = { $count ->
    [one] 1 se detuvo
   *[other] { $count } se detuvieron
}
work-notes = { $count ->
    [one] 1 nota
   *[other] { $count } notas
}
work-separator = {" · "}
work-draw = Dibujando
work-draft-issue = Redactando una incidencia
work-search-history = Buscando en tus chats
work-read-history = Leyendo tus chats
work-list-tasks = Revisando tus tareas
work-other = Trabajando
work-call = { $tool }: { $outcome }
work-running = en curso
work-done = hecho
work-error = terminó con un error
work-call-stopped = se detuvo
turn-busy = Todavía estoy respondiendo mensajes anteriores. Inténtalo de nuevo en un momento.
turn-not-sent = No se envió. Inténtalo de nuevo.
turn-not-sent-pictured = { turn-not-sent } { picture-not-kept }
turn-unsent-kept = No se envió. Tu mensaje se conserva.
turn-delivery-unknown = Entrega incierta; revisa el historial.
turn-unsent-restore = Restaurar
turn-unsent-held = Restaura el mensaje sin enviar antes de enviar otro.
turn-already-sent = Ya se envió. Cámbialo para enviarlo de nuevo.
turn-written-for-local = Escribiste esto para el modelo de este equipo. Vuelve a presionar Enviar para enviarlo a { $model }.
another-task-working = Hay otra tarea en curso. Espera a que termine o detenla primero.
turn-offline = No se envió: el proceso en segundo plano no está conectado.
turn-too-long = Ese mensaje es demasiado largo para enviarlo.
typed-screen-failed = No se pudo incluir tu pantalla. No se envió nada.
typed-screen-working = Detén la tarea primero para incluir tu pantalla.
typed-screen-model = Tu pantalla no se puede enviar a este modelo en este momento.
typed-screen-not-ready = Tu pantalla aún no está lista para incluirse.
typed-screen-setting = Tu pantalla no se puede incluir hasta que se guarde el ajuste de pantalla.
typed-screen-window = Tu pantalla no se puede incluir mientras Chat esté abierto como ventana.
typed-screen-image = Quita la imagen primero para incluir tu pantalla.
typed-screen-images = Quita las imágenes primero para incluir tu pantalla.
typed-screen-recording = Tu pantalla no se puede incluir hasta que permitas Grabación de pantalla en Ajustes.
typed-screen-keys = Tu pantalla no se puede incluir hasta que permitas Monitorización de entrada en Ajustes.
typed-screen-reopen = Tu pantalla no se puede incluir hasta que salgas de { $app } y vuelvas a abrirla.
typed-screen-other = Tu pantalla se agregó o se quitó mientras enviabas. Revísalo y vuelve a enviar. No se envió nada.
typed-screen-removed = Tu pantalla se quitó de este mensaje. Para enviarla, vuelve a incluirla.
typed-screen-include = Incluir tu pantalla
typed-screen-include-refused = Incluir tu pantalla. macOS no permitió la última captura de pantalla.
typed-screen-chip = Tu pantalla
typed-screen-remove = No incluir tu pantalla
typed-screen-ready = Cuando envíes este mensaje, se enviará con él una captura de tu pantalla a { $model }.
typed-screen-ready-unsure = Cuando envíes este mensaje, se enviará con él una captura de tu pantalla.
attach-not-ready = Lo que adjuntaste aún no está listo para enviarse. No se envió nada.
attach-picking = Termina de elegir una imagen primero. No se envió nada.
attach-choose = Elige una imagen o continúa sin lo que falta. No se envió nada.
attach-other = Lo que adjuntaste cambió mientras enviabas. Revísalo y vuelve a enviar. No se envió nada.
attach-in-task = Lo que adjuntaste espera en esta tarea. Abre la tarea para enviarlo o quitarlo.
attach-working = Detén la tarea primero para enviar lo que adjuntaste.
attach-too-large = Esa imagen supera los 25 MB. Elige una más pequeña.
attach-not-an-image = Ese archivo no es una imagen que pueda usar. Elige un PNG, JPEG, GIF o WebP.
attach-too-many-pixels = Esa imagen tiene demasiados píxeles. Elige una de menos de 16 megapíxeles y 8192 píxeles por lado.
attach-damaged = No se pudo leer esa imagen. Puede estar dañada. Elige otra.
attach-missing = Ese archivo ya no está ahí. Elige otro.
attach-not-here = Ese archivo no está guardado en este equipo. Descárgalo o cópialo aquí primero.
attach-in-use = Otra app está usando ese archivo. Ciérralo ahí e inténtalo de nuevo.
attach-denied = No tienes permiso para abrir ese archivo.
attach-busy = Todavía se está leyendo otra imagen. Inténtalo de nuevo en un momento.
attach-failed = No se pudo adjuntar la imagen. Inténtalo de nuevo o elige otra.
attach-removed-changed = Se quitó la imagen: cambió un modelo o una cuenta. Vuelve a elegirla para enviarla.
attach-removed-reconnected = Se quitó la imagen: se desconectó el proceso en segundo plano. Vuelve a elegirla para enviarla.
attach-removed-came-back = La imagen ya no está adjunta. Vuelve a elegirla para enviarla.
attach-several-removed-changed = Se quitaron las imágenes: cambió un modelo o una cuenta. Vuelve a elegirlas para enviarlas.
attach-several-removed-reconnected = Se quitaron las imágenes: se desconectó el proceso en segundo plano. Vuelve a elegirlas para enviarlas.
attach-several-removed-came-back = Las imágenes ya no están adjuntas. Vuelve a elegirlas para enviarlas.
attach-file-why = { $file }: { $why }
attach-others-kept = El resto sigue adjunto.
attach-open = Adjuntar una imagen…
attach-another = Adjuntar otra imagen…
attach-off-offline = Adjuntar una imagen, no disponible mientras el proceso en segundo plano no esté conectado
attach-off-model-unknown = Adjuntar una imagen, no disponible hasta que se sepa el modelo de este chat
attach-off-no-model = Adjuntar una imagen, no disponible hasta que este chat tenga un modelo
attach-off-text-only = Adjuntar una imagen, no disponible porque no se pueden enviar imágenes a { $model }
attach-off-preparing = Adjuntar una imagen, no disponible mientras se prepara una imagen
attach-off-capturing = Adjuntar una imagen, no disponible mientras se toma una captura de pantalla
attach-off-picking = Adjuntar una imagen, no disponible mientras hay una ventana de archivos abierta
attach-off-screen = Adjuntar una imagen, no disponible mientras este mensaje incluya tu pantalla
attach-off-full = Adjuntar una imagen, no disponible porque un mensaje puede tener hasta { $count } imágenes
attach-cut = Un mensaje puede tener hasta { $max } imágenes. De las que elegiste, solo se agregaron las primeras { $count }.
attach-window-title = Elige una imagen
attach-window-title-several = Elige imágenes
attach-window-types = Imágenes
attach-preparing = Preparando la imagen…
attach-remove = Quitar { $file }
attach-stop = Dejar de preparar { $file }
attach-choose-again = Elegir una imagen…
attach-continue = Continuar sin ella
attach-continue-several = Continuar sin ellas
attach-hint = Escribe un mensaje para enviar
attach-images = Imágenes adjuntas
attach-ready = Imagen adjunta: { $file }. Se envía a { $model } con tu próximo mensaje escrito.
attach-ready-unsure = Imagen adjunta: { $file }. Se envía con tu próximo mensaje escrito.
attach-ready-several = Imagen { $at } de { $count } adjunta: { $file }. Se envía a { $model } con tu próximo mensaje escrito.
attach-ready-several-unsure = Imagen { $at } de { $count } adjunta: { $file }. Se envía con tu próximo mensaje escrito.
message-send = Enviar
message-send-asking = Enviar, no disponible hasta que respondas la pregunta de arriba
message-send-picking = Enviar, no disponible mientras eliges una imagen
message-send-preparing = Enviar, no disponible hasta que la imagen esté lista
message-send-choose = Enviar, no disponible hasta que elijas una imagen o continúes sin lo que falta
message-send-model-unknown = Enviar, no disponible hasta que se sepa el modelo de este chat
message-send-no-words = Enviar, no disponible hasta que escribas un mensaje
message-send-offline = Enviar, no disponible mientras el proceso en segundo plano no esté conectado
message-stop = Detener
message-offline = Sin conexión con el proceso en segundo plano. Tu mensaje se queda aquí.
message-hint = Escríbele a Kumo
message-hint-task = Escribe en { $task }
message-hint-new = Empieza una tarea
kumo-state-task = { $state } · { $task }
message-talk-keys = Mantén { $keys } para hablar
task-replace-ask = { $task } está en curso. Si envías esto, se detiene.
task-replace-ask-unnamed = Hay una tarea en curso. Si envías esto, se detiene.
task-replace-not-now = Ahora no
task-replace-confirm = Enviar y detenerla
task-carry-on = Continuar
task-carry-on-words = Continúa.
task-stopped = Se detuvo antes de terminar.
task-stopped-for-chat = Se detuvo cuando preguntaste en el chat.
task-stopped-for-task = Se detuvo cuando enviaste un mensaje a { $task }.
chat-task-stopped = { $task } se detuvo para que yo pudiera responder.
chat-task-stopped-unnamed = Una tarea se detuvo para que yo pudiera responder.
chat-task-stopped-waiting = Te espera en Tareas.
chat-task-stopped-carry-on = Continuar { $task }

# Tasks

threads-title = Tareas
action-new-thread = Nueva tarea
threads-search = Buscar tareas
thread-cut = Este mensaje se acortó.
thread-older = Mensajes anteriores
thread-user = Tú
thread-assistant = { $assistant }
thread-no-visual = Hice un dibujo aquí.
thread-drawing-shown = Dibujo en pantalla
thread-drawing-show = { $count ->
    [0] Mostrar dibujo
   *[other] Mostrar dibujo { $count }
}
thread-drawing-asking = Obteniendo el dibujo…
thread-drawing-cancel = Cancelar
thread-drawing-hide = Ocultar dibujo
thread-drawing-unavailable = No se pudo mostrar ese dibujo.
thread-issue-title = Incidencia: { $title }

issue-loading = Cargando la incidencia guardada
issue-unavailable = La incidencia guardada no está disponible
issue-details-loading = Cargando los detalles guardados…
issue-details-unavailable = Los detalles guardados no están disponibles en esta vista.
issue-read-only = Los detalles guardados no cambian. Para crearla hace falta tu confirmación explícita.
issue-consent-title = ¿Crear esta incidencia en GitHub?
issue-consent-open = Revisar para crear…
issue-dismiss = Descartar
issue-check-again = Volver a comprobar
issue-replacement = Este destino o aprobación guardados no se pueden usar. Descarta este borrador y pide uno nuevo después de conectar la cuenta y el repositorio que quieres. Este borrador no se redirigirá a otro destino.
issue-list-repositories = Abre GitHub en Ajustes y selecciona Actualizar para comprobar este repositorio.
issue-connect-github = Conecta GitHub en Ajustes para continuar con esta incidencia.
issue-sign-in-github = Vuelve a iniciar sesión en GitHub desde Ajustes para continuar con esta incidencia.
issue-pending = Esperando el resultado de esta acción…
issue-queue-failed = La acción no se puso en cola. Inténtalo de nuevo cuando haya conexión.
issue-action-unavailable = No se pudo completar esta acción. Revisa los detalles guardados antes de intentarlo de nuevo.
issue-review-pending = Guardando una revisión nueva…
issue-review-not-saved = No se pudo guardar la revisión. No se envió nada a GitHub. Restablece el almacenamiento y luego vuelve a revisar de forma explícita.
issue-review-capacity = Hay otras revisiones abiertas o terminando. Termina o cancela una y vuelve a revisar.
issue-attempt-not-saved = No se pudo guardar el resultado confirmado. Es posible que GitHub haya recibido esta incidencia. No la crees de nuevo.
issue-refusal =
    { $reason ->
        [approval] La aprobación cambió. Revisa los detalles guardados actuales antes de intentarlo de nuevo.
        [content] Los detalles guardados cambiaron. Revísalos antes de intentarlo de nuevo.
        [connection] GitHub no está conectado. Vuelve a conectarlo antes de intentarlo de nuevo.
        [account] Este borrador pertenece a otra cuenta. Descártalo y pide uno nuevo; no se redirigirá a otro destino.
        [repository] El repositorio de este borrador no está disponible. Descártalo y pide uno nuevo; no se redirigirá a otro destino.
        [busy] Esta acción no está disponible en este momento. Inténtalo de nuevo cuando termine el trabajo actual.
        [thread] La conversación de este borrador ya no está disponible.
       *[unresolved] Un borrador anterior igual tiene un resultado incierto. Resuélvelo antes de crear uno que lo reemplace.
    }
issue-consent-consequence = Al confirmar, pides crear exactamente esta incidencia guardada con la cuenta y el repositorio de GitHub vinculados. GitHub interpretará las menciones, los enlaces y el Markdown de este texto. Que la decisión esté en cola no significa que la incidencia se haya creado.
issue-consent-cancel = Cancelar
issue-consent-confirm = Crear incidencia
issue-duplicate = Es posible que haya más de una incidencia en GitHub.
issue-repository-unbound = Sin seleccionar
issue-account-unbound = Sin vincular
issue-details =
    Repositorio: { $repo }
    Cuenta vinculada: { $account }

    { $body }
issue-status-draft = Borrador
issue-status-sending = Preparando o enviando
issue-status-filed =
    Incidencia #{ $number } creada
    { $confirmation ->
        [user] Confirmada por ti.
       *[remote] Confirmada por GitHub.
    }
    { $url }
issue-status-failed =
    No se creó. Este intento no creó ninguna incidencia.
    { $reason ->
        [connection] GitHub no estaba conectado.
        [permission] La cuenta no tenía permiso.
        [repository] No se encontró el repositorio.
        [content] GitHub rechazó el contenido de la incidencia.
        [rate] GitHub pidió esperar antes de otro intento.
        [network] La conexión falló antes de enviar.
        [preflight] La comprobación previa al envío no pudo completarse de forma segura.
        [interrupted] El intento se interrumpió antes de enviar.
       *[rejected] GitHub rechazó el intento.
    }
issue-status-unknown =
    Resultado desconocido. Es posible que ya haya una incidencia en GitHub.
    { $lookup ->
        [none] No se vio ninguna incidencia que coincida; aun así, puede existir.
        [several] Coincidió más de una incidencia.
        [failed] La búsqueda falló o quedó incompleta.
        [unplaced] No está confirmado que la posible coincidencia, #{ $number }, sea esta incidencia.
            { $url }
       *[pending] Aún no hay ninguna búsqueda completa.
    }
issue-status-discarded =
    { $risk ->
        [possible] Descartada. Es posible que ya haya una incidencia en GitHub.
       *[none] Descartada
    }
threads-offline = Vuelve a conectarte para cargar las tareas.
threads-search-too-long = Esa búsqueda es demasiado larga para enviarla.
threads-failed = No se pudieron cargar las tareas. Cierra este panel y vuelve a abrirlo para reintentar.
tasks-loading = Cargando tareas…
tasks-more = Más tareas
tasks-previous = Tareas anteriores
tasks-page-failed = No se pudo cargar esa página.
tasks-none = Aún no hay tareas
tasks-none-line = Empieza una para lo que quieras tener aparte de nuestro chat.
tasks-no-match = Nada coincide con “{ $words }”.
tasks-narrow = Hay demasiadas coincidencias. Agrega palabras para acotar la búsqueda.
tasks-need-you = { $count ->
    [one] Tareas, 1 te necesita
   *[other] Tareas, { $count } te necesitan
}
tasks-group-needs-you = Esperándote
tasks-group-working = En curso
tasks-group-done = Hecho
tasks-group-earlier = Antes
tasks-group-sleeping = En reposo
tasks-one-at-a-time = Solo trabaja una tarea a la vez.
tasks-thinking = Pensando
tasks-answering = Respondiendo
tasks-show-sleeping = Mostrar en reposo · { $count }
tasks-hide-sleeping = Ocultar
tasks-hide-sleeping-all = Ocultar en reposo
tasks-search = Buscar
tasks-reply = Responder a { $task }
tasks-card = { $task }, estado: { $state }
tasks-card-line = { $task }, estado: { $state }, { $line }
tasks-all = Todas las tareas
tasks-next = Siguiente: { $task } ›
tasks-delete = Eliminar…
tasks-linked = Vinculada con { $app }
tasks-unlink = Desvincular
tasks-open-task = Abrir la tarea
tasks-open = Abrir
tasks-overview = Resumen
tasks-tile = { $state }: { $count }
tasks-new-ask = ¿De qué se trata?
tasks-new-line = Le pondré nombre a partir de tu primer mensaje.
tasks-ago-now = Ahora
tasks-ago-minutes = { $count } min
tasks-ago-hours = { $count } h
tasks-ago-days = { $count ->
    [one] Ayer
   *[other] { $count } días
}
tasks-ago-weeks = { $count ->
    [one] 1 semana
   *[other] { $count } semanas
}
thread-delete = Eliminar
thread-delete-title = ¿Eliminar esta tarea?
thread-delete-body = Esto quita la tarea y sus dibujos de Kumochi. Pueden quedar copias antiguas en este equipo hasta que se pueda hacer la limpieza. No puede quitar las incidencias que ya creaste en GitHub ni lo que tu proveedor de modelos conserva según sus propias condiciones.
thread-delete-cancel = Cancelar
thread-deleting = Eliminando…
thread-delete-failed = No se pudo eliminar la tarea. Sigue aquí; inténtalo de nuevo.
thread-delete-again = Reintentar
thread-deletes-full = Espera a que terminen las otras eliminaciones.
thread-delete-kumo = { $assistant } conserva una nota de que se eliminó una tarea. Todo lo que ya está en la conversación de { $assistant } se queda, incluidos los nombres que usó.
thread-delete-confirmation = { thread-delete-body } { thread-delete-kumo }
thread-deleted = Eliminaste una tarea.
action-rename-task = Cambiar nombre
action-save-rename = Guardar
action-cancel-rename = Cancelar
rename-empty = Escribe un nombre.
rename-task-too-long = Usa 80 caracteres o menos.
rename-name-too-long = Usa 24 caracteres o menos.
rename-one-line = Usa una sola línea, sin caracteres de control.

# The panel's header

panel-chat = Chat
panel-sections = Secciones
open-as-window = Abrir como ventana
back-to-dock = Volver al dock

# Settings

settings-title = Ajustes
settings-general = General
settings-connections = Conexiones
settings-models = Modelos
settings-models-chat = Chat
settings-models-chat-help = Kumo y las tareas nuevas
settings-models-note = Kumo usa el modelo de Chat, y cada tarea nueva empieza con él.
settings-local = En este equipo
settings-local-note = Descarga un modelo con Ollama o elige uno de un servidor en este equipo.
settings-local-address = Dirección del servidor
settings-local-address-hint = Solo en este equipo, como 127.0.0.1:11434
settings-local-address-wrong = Escribe una dirección de este equipo, como 127.0.0.1:11434.
settings-local-find = Buscar modelos
settings-local-finding = Buscando modelos…
ollama-looking = Buscando Ollama…
ollama-unknown = No se pudo confirmar que Ollama esté en esta dirección.
ollama-install = Abre Ollama. Si no lo tienes, instálalo primero.
ollama-get = Obtener Ollama
ollama-update = Actualiza Ollama e inténtalo de nuevo.
ollama-update-for-downloads = Actualiza Ollama para descargar modelos aquí.
ollama-stores = Ollama descarga y guarda estos modelos.
ollama-light = Unos 1,5 GB. El uso comercial tiene límites.
ollama-license = Licencia de LFM
ollama-balanced = Unos 8 GB.
ollama-unavailable = { $app } aún no puede descargar este.
ollama-untried = { $app } no ha probado esta versión.
ollama-download = Descargar
ollama-downloaded = Descargado
ollama-use = Usar en Chat
ollama-keep-open = Puedes cerrar Ajustes. Deja { $app } abierta.
ollama-busy = Una descarga a la vez.
ollama-starting = Iniciando la descarga…
ollama-progress = Descargando · { $words } %
ollama-checking = Comprobando el modelo…
ollama-cancel = Cancelar
ollama-cancelling = Cancelando…
ollama-cancelled = Cancelada
ollama-disk = Ollama se quedó sin espacio en disco. Libera espacio e inténtalo de nuevo.
ollama-stopped = Ollama dejó de responder. Ábrelo e inténtalo de nuevo.
ollama-offline = Revisa tu conexión a internet.
ollama-interrupted = La descarga se detuvo a medias.
ollama-failed = No se pudo iniciar la descarga.
ollama-lost = { $app } perdió la conexión. Vuelve a buscar para ver si terminó la descarga.
settings-local-pick = Elige un modelo para terminar.
settings-local-no-models = Ese servidor no muestra ningún modelo. Agrégale uno e inténtalo de nuevo.
settings-local-checking = Comprobando…
settings-local-ready = Listo
settings-local-gone = Tu servidor ya no muestra este modelo. Agrégalo ahí o elige otro.
settings-local-check = Volver a comprobar
settings-local-remove = Quitar
settings-local-remote = Se ejecuta en los servidores de Ollama, no en este equipo.
settings-local-text-only = Solo lee texto.
settings-local-unavailable = { $model }, no disponible
settings-local-more = Tu servidor tiene más modelos de los que aparecen aquí.
settings-local-fits = Modelos que caben en la memoria de este equipo
settings-local-memory-unknown = { $app } no pudo comprobar la memoria de este equipo, así que sugiere el modelo más ligero.
settings-local-best = { $model } · Recomendado
settings-local-lighter = { $model } · Más ligero
settings-local-light = LFM3-VL 2B
settings-local-light-used = Usó unos 2,7 GB de memoria en nuestra prueba.
settings-local-balanced = Gemma 4 12B
settings-local-balanced-used = Usó unos 8,3 GB de memoria gráfica en nuestra prueba.
settings-local-strong = Inkling 2 Mini
settings-local-strong-used = Usó unos 13,8 GB de memoria gráfica en nuestra prueba.
settings-local-untried-card = En teoría cabe, pero { $app } no lo ha probado en una tarjeta gráfica de este tamaño.
settings-local-untried-mac = En teoría cabe, pero { $app } no lo ha probado en Mac.
settings-local-not-listed = No está en tu servidor de modelos. Agrégalo ahí para usarlo aquí.
settings-local-too-big = Es más grande que la memoria de este equipo, así que no se puede elegir aquí.
settings-local-too-big-saved = Es más grande que la memoria de este equipo. Puede ir lento o no cargar.
settings-local-untested = { $app } no ha probado por completo el chat, las imágenes, la función de señalar ni los dibujos con estos modelos.
settings-local-also = Otros modelos
settings-local-switching = Si cambias, el modelo nuevo no puede leer lo que le dijiste al anterior, y las tareas que empezaste con el anterior lo necesitan de vuelta, o bien otro modelo.
settings-local-use = Para responder con este modelo, elígelo junto a Chat, arriba. { $app } también lo usa cuando no puede conectar con tu modelo habitual o se agota tu plan.
settings-local-pictures = Permitir que este modelo vea capturas de pantalla
settings-local-pictures-help = Las capturas de pantalla se envían a este servidor. Si cambias la dirección o el modelo, tendrás que volver a permitirlas.
settings-local-pictures-text-only = Este modelo solo lee texto.
settings-local-pictures-unknown = Tu servidor no ha confirmado que este modelo pueda leer capturas de pantalla.
settings-local-trust = { $app } no puede comprobar qué programa responde en esta dirección ni si pasa tus palabras a otro equipo o servicio.
connection-chatgpt-plan = Plan de ChatGPT
connection-claude-plan = Con Claude Code
connection-empty = Sin conectar
connection-checking = Comprobando…
connection-connected = Conectado
connection-failed = Falló
connection-check = Comprobar conexión
connection-disconnect = Desconectar
connection-disconnect-title = ¿Desconectar esta conexión?
connection-disconnect-help = Esta conexión dejará de estar disponible aquí.
connection-needs-you = Ajustes, una conexión te necesita
connection-copy-failed = No se pudo copiar el código. Inténtalo de nuevo.
github-waiting = Las conexiones con GitHub no están disponibles. Esperando al proceso en segundo plano.
github-signed-out = Sesión cerrada
github-removing = Quitando el inicio de sesión guardado…
github-removal-failed = Sesión cerrada. No se pudo quitar el inicio de sesión guardado. Reintenta quitarlo antes de volver a conectar.
github-not-durable = Sesión cerrada. No se pudo guardar el cambio. Reintenta antes de reiniciar, o el inicio de sesión guardado puede volver.
github-requesting = Conectando con GitHub…
github-awaiting = Escribe este código en GitHub
github-connected = Conectado
github-not-installed = Instala la GitHub App en tus repositorios, luego cierra sesión y vuelve a conectar.
github-needs-sign-in = Vuelve a iniciar sesión para usar esta cuenta de GitHub.
github-not-verified = Inicio de sesión guardado, sin verificar
github-check-again = Volver a comprobar
github-connect = Conectar
github-sign-in-again = Volver a iniciar sesión
github-refresh = Actualizar
github-sign-out = Cerrar sesión
github-timeout = Se agotó el tiempo para iniciar sesión en GitHub. Vuelve a conectar cuando quieras.
github-failure = No se pudo completar la operación de GitHub. Inténtalo de nuevo.
github-offline = No se pudo conectar con GitHub. Revisa tu conexión o inténtalo más tarde.
github-credentials = No se pudo acceder al inicio de sesión de GitHub guardado. Inténtalo de nuevo.
github-refused = GitHub rechazó esa operación. Revisa la conexión e inténtalo de nuevo.
github-unavailable = Los controles de conexión con GitHub no están disponibles en esta versión.
github-provider = GitHub
github-configuration = No se puede conectar hasta que esta versión tenga un ID de cliente registrado de GitHub App. Aquí no se puede escribir ningún token ni secreto de cliente.
github-saving-default = Guardando el repositorio predeterminado…
github-default-retained = No se pudo guardar el repositorio predeterminado. El anterior no cambió. Inténtalo de nuevo.
github-default-repository = Repositorio predeterminado
github-choose-repository = Elige un repositorio
github-empty-repositories = No hay repositorios disponibles. Actualiza para comprobar el acceso de la GitHub App a tus repositorios.
github-unlisted-repositories = Aún no se han consultado los repositorios. Selecciona Actualizar para comprobarlo.
github-truncated-repositories = Esta lista está incompleta. Actualiza antes de elegir un repositorio predeterminado.
github-verification = Abrir la verificación de GitHub
github-copy-code = Copiar código
github-code-expired = Este código ya no está disponible. Cancela y vuelve a conectar para obtener uno nuevo.
github-canceling = Cancelando el inicio de sesión en GitHub…
github-refreshing = Actualizando repositorios…
settings-voice = Voz
speak-answers-aloud = Decir las respuestas en voz alta
speak-answers-help = Si está desactivado, las respuestas se muestran como texto
talk-back-busy = Termina o detén el trabajo actual e inténtalo de nuevo.
settings-privacy = Privacidad
settings-about = Acerca de
about-version = Versión { $version }
about-help = Ayuda (en inglés)
about-source = Código fuente
about-licenses = Licencias y avisos
about-license = Kumochi
about-notices = Avisos de terceros
about-parakeet = Entrada de voz Parakeet
about-phonon = Voz de Phonon y Juniper
about-supertonic = Voz de Supertonic
about-lfm3-audio = Voz de LFM3-Audio
about-open-failed = No se pudo abrir. Inténtalo de nuevo.
about-update-switch = Actualizar automáticamente
about-update-switch-help = { $app } busca una versión más reciente una vez al día y la descarga. No se envía nada sobre ti.
about-update-check = Buscar actualizaciones
about-update-retry = Reintentar
about-update-today = Al día · comprobado hoy, { $when }
about-update-yesterday = Al día · comprobado ayer, { $when }
about-update-on = Al día · comprobado el { $when }
about-update-off = Las actualizaciones están desactivadas. { $app } no las busca ni las descarga.
about-update-get = Obtener la última versión ↗
update-repair = La última actualización no terminó. Vuelve a ejecutar el instalador de Kumochi para repararla. Tus chats y ajustes se conservan. Elige Aceptar para abrir la página de descarga.
about-update-failed = No se pudieron buscar actualizaciones
about-update-failed-help = No tienes conexión, o la búsqueda de actualizaciones no recibió respuesta.
about-update-downloading = Descargando { $version } · { $percent } %
about-update-ready = { $app } { $version } está lista
about-update-ready-help = Se instala la próxima vez que se inicie { $app }.
about-update-ready-off-help = Las actualizaciones están desactivadas, así que solo se instala cuando tú lo elijas.
about-update-restart = Reiniciar para actualizar
about-update-install-failed = { $app } no pudo instalar { $version }. Sigues en { $current } y no se cambió nada tuyo.
about-update-install-again = Lo intentará de nuevo la próxima vez que se inicie { $app }.
about-update-install-waits = Esperará a la próxima versión.
about-update-cut = La descarga no terminó. { $app } lo intentará de nuevo mañana.
about-update-refused = La actualización no pasó la comprobación. No se instaló { $version }. Sigues en { $current }.
about-update-no-space = No hay espacio suficiente en este disco para actualizar. Libera espacio; { $app } lo intentará de nuevo la próxima vez que se inicie.
about-update-no-place = { $app } no puede actualizarse desde esta carpeta. Muévela a tu carpeta Aplicaciones y vuelve a abrirla, u obtén la última versión abajo.
stopped-unexpectedly = { $app } se cerró inesperadamente.
report-problem = Informar de un problema
report-help = Abre un borrador de correo con tu versión de { $app } y los datos del sistema. Tú decides si lo envías.
report-copy-address = Copiar dirección
report-copy-details = Copiar detalles
report-mail-failed = No se pudo abrir tu app de correo. Copia la dirección y los detalles.
report-attach = Puedes adjuntar por tu cuenta un registro o un informe de fallo. Léelo primero.
report-subject = Informe de un problema con { $app }
report-details =
    ¿Qué pasó?

    ¿Qué esperabas que pasara?

    { $app } { $build }
    { $system ->
        [windows] Windows
        [macos] macOS
       *[other] { $system }
    } { $version } ({ $architecture })
model-search = Buscar modelos
model-choose = Elegir modelo
model-pick-another = Elegir otro
model-use-default = Usar el predeterminado
model-checking = Comprobando el modelo de este chat
model-thinking = Pensando
model-local = En este equipo
model-changed = Ahora con { $model }
model-effort = { $model } · { $effort }
model-changed-default = Ahora con el modelo predeterminado
model-changed-local = Ahora con un modelo de este equipo
chat-older-left-out = Tus mensajes más antiguos ya no caben, así que Kumo responde sin ellos. Se quedan aquí.
chat-local-slow = El modelo de este equipo aún no ha empezado a responder. Puede tardar varios minutos.
chat-turns-left-out = Este modelo no puede ver tus mensajes anteriores con el modelo de este equipo. Se quedan aquí.
chat-fell-back = { $why } Pasé este mensaje a { $model }, en este equipo.
chat-fell-back-no-screen = { $why } Pasé este mensaje a { $model }, en este equipo, sin tu captura de pantalla.
fell-back-sign-in-unusable = No pude usar mi inicio de sesión de ChatGPT.
fell-back-no-anthropic-key = No tengo una clave de Anthropic que pueda usar.
fell-back-plan-unavailable = No puedo usar este plan de ChatGPT en este momento.
fell-back-unreachable = No pude conectar con { $provider }.
fell-back-outage = { $provider } no aceptó este mensaje.
fell-back-not-working = { $provider } no funciona en este momento.
fell-back-unavailable = { $provider } no estaba disponible.
effort-low = Bajo
effort-medium = Medio
effort-high = Alto
effort-xhigh = Muy alto
effort-max = Máximo
effort-provider-default = El del proveedor
privacy-stays = Todo se queda aquí
privacy-stays-help = { $app } guarda tu chat, tus tareas y tus dibujos en este equipo. Las capturas de pantalla no se guardan con ellos.
privacy-leaves = Lo que sale
privacy-leaves-help = Lo que envías va a los servicios que conectaste. Las vistas previas de enlaces y las descargas que pides se conectan con los sitios de donde vienen. { $app } envía una captura de pantalla únicamente al modelo que estás usando.
privacy-local-screenshots = Las capturas de pantalla que compartes con { $model } van a { $address }, en este equipo. El servidor puede conservarlas o pasarlas a otros.
privacy-tracking = Sin rastreo
privacy-tracking-help = { $app } no envía datos de análisis ni telemetría sobre ti.
privacy-files = Tus archivos
privacy-files-help = Mira todo lo que { $app } ha guardado.
privacy-open-folder = Abrir carpeta
privacy-folder-failed = No se pudo abrir la carpeta. Inténtalo de nuevo.
voice-spoken-playback-unavailable = Las respuestas habladas necesitan una salida de audio disponible.
voice-spoken-playback-failed = No se pudo reproducir esta respuesta en voz alta.
voice-spoken-replies-install = Instalar respuestas habladas
voice-spoken-replies-retry = Reintentar la instalación de respuestas habladas
voice-spoken-replies-unknown = Estado de las respuestas habladas no disponible
voice-spoken-replies-verifying = Verificando las respuestas habladas…
voice-spoken-replies-downloading = Descargando las respuestas habladas…
voice-spoken-replies-loading = Cargando o deteniendo las respuestas habladas…
voice-spoken-replies-restart-required = Las respuestas habladas no están disponibles. Reinicia la app.
voice-spoken-replies-restart-to-hear = Las respuestas habladas están instaladas. Reinicia Kumochi para oír las respuestas.
voice-spoken-replies-installed-failed = Modelo instalado · respuestas habladas no disponibles
voice-spoken-replies-not-installed-failed = Sin instalar · respuestas habladas no disponibles
voice-use = Usar la voz
voice-use-help = Si está desactivado, solo hay texto. Las descargas se quedan.
voice-input-unsupported = La entrada de voz no está disponible en esta versión.
voice-replies-unsupported = Las respuestas habladas no están disponibles en esta versión.
voice-microphone-unsupported = El acceso al micrófono no está disponible en esta versión.
voice-saved-only = Tus ajustes de voz guardados no cambian.
voice-hearing-you = Escucharte
voice-talking-back = Hablarte
voice-remove-model = Quitar modelo
voice-install = Instalar
voice-remove = Quitar
voice-download-offline = Conéctate a internet para descargar este modelo.
voice-microphone = Micrófono
voice-microphone-help = Con cuál te escucha Kumo
voice-microphone-default = Predeterminado del sistema
voice-microphone-unknown = No se pudo comprobar el acceso al micrófono.
voice-microphone-unasked = Kumochi aún no ha pedido acceso al micrófono. Puedes permitirlo en Ajustes → Privacidad.
voice-microphone-unavailable = No hay ningún micrófono disponible
voice-microphone-blocked = El acceso al micrófono está bloqueado.
voice-microphone-selected-unavailable = No está conectado, así que Kumo usa el predeterminado.
voice-microphone-action-failed = No se pudo completar la acción del micrófono.
voice-microphone-open-windows-settings = Abrir la configuración del micrófono de Windows
voice-microphone-open-system-settings = Abrir Configuración del Sistema
voice-kumo = La voz de Kumo
voice-juniper = Juniper
voice-supertonic = Supertonic
voice-language = Idioma de la voz
voice-language-help = Elige el idioma de tus respuestas. Esto cambia la voz, no las palabras.
voice-language-missing = Las respuestas se quedan como texto hasta que instales la voz de este idioma.
voice-language-english = English
voice-language-spanish = Español
voice-language-french = Français
voice-language-brazilian-portuguese = Português (Brasil)
voice-other-languages = Hablarte en otros idiomas
voice-other-languages-spoken = Español, francés y portugués
voice-supertonic-name = Supertonic 3 (int8)
voice-graphics-card = Voz con tarjeta gráfica
voice-graphics-card-does = Una voz más natural
voice-graphics-card-name = LFM3-Audio 2B (Q4_K_M)
voice-runtime-package = Microsoft Visual C++ Redistributable (x64)
voice-graphics-card-waiting = Modelo instalado · esperando memoria gráfica
voice-graphics-card-failed = Modelo instalado · sin usarse
voice-graphics-card-unfit = No puede funcionar en esta tarjeta gráfica
voice-graphics-card-restart = La voz con tarjeta gráfica no está disponible. Reinicia la app.
voice-lfm3-audio = LFM3-Audio
voice-play = Reproducir
voice-stop-preview = Detener
voice-preview-failed = No se pudo reproducir la muestra de voz.
voice-free-memory = Liberar memoria en inactividad
voice-free-memory-help = Mantenla cargada para respuestas más rápidas
voice-local-note = La voz funciona en este equipo. Solo tus palabras van al modelo, como texto.
voice-idle-kept = Mantener cargada
voice-idle-15m = Después de 15 minutos
voice-idle-1h = Después de una hora
voice-status-unknown = Estado de la entrada de voz no disponible
voice-not-installed = Sin instalar
voice-verifying = Verificando la entrada de voz…
voice-downloading = Descargando la entrada de voz…
voice-loading = Cargando o deteniendo la entrada de voz…
voice-ready = Modelo instalado · listo
voice-unloaded = Modelo instalado · sin cargar
hold-preparing = Preparando la entrada de voz…
hold-to-talk = Mantener para hablar
hold-disabled = Mantener para hablar está desactivado. Actívalo en Ajustes → Voz.
hold-listening = Escuchando…
hold-near-limit = Suelta pronto. El micrófono se detiene a los 60 segundos.
hold-stopping = Deteniendo el micrófono…
hold-transcribing = Transcribiendo…
hold-thinking = Pensando…
hold-empty = No se detectó voz. Inténtalo de nuevo.
hold-cancelled = Entrada de voz cancelada.
hold-unavailable = La entrada de voz no está disponible. Reinicia la app si el micrófono sigue activo.
hold-microphone-unavailable = El micrófono no está disponible. Revisa el acceso al micrófono y tu dispositivo de entrada e inténtalo de nuevo.
hold-unconfirmed = Las respuestas quedan en pausa hasta que se confirme que el micrófono está cerrado.
hold-failed = Falló la entrada de voz. Inténtalo de nuevo.
hold-no-connection = No hay ninguna cuenta lista para responder. Abre Ajustes → Conexiones para revisar o conectar una.
hold-lost = No se envió. Mantén presionado para intentarlo de nuevo.
hold-lost-restored = No se envió. Tus palabras están en el cuadro.
picture-not-kept = La imagen no se conservó.
hold-lost-pictured = { hold-lost } { picture-not-kept }
hold-lost-restored-pictured = { hold-lost-restored } { picture-not-kept }
screen-not-included-model = Pantalla no incluida: no se puede compartir la pantalla con este modelo
screen-not-included-not-ready = Pantalla no incluida: la pantalla no estaba lista
screen-not-included-nothing-there = Pantalla no incluida: no hay nada bajo el puntero
screen-not-included-cant-share = Pantalla no incluida: esa ventana no se puede compartir
screen-not-included-unreadable = Pantalla no incluida: hay algo dibujado sobre la ventana bajo tu puntero, así que no pude saber a cuál te referías
screen-not-included-too-large = Pantalla no incluida: la captura de la ventana era demasiado grande
screen-not-included-changed = Pantalla no incluida: la ventana cambió
screen-not-included-mirrored = Pantalla no incluida: las capturas de pantalla aún no funcionan en una pantalla duplicada
screen-not-included-not-permitted = Pantalla no incluida: { $app } no tiene permiso para grabar la pantalla
screen-not-included-turned-off = Pantalla no incluida: desactivaste compartir pantalla
screen-history-attached = Es posible que con este mensaje se haya enviado una captura de la ventana bajo tu puntero. { $app } no guarda la captura en el historial del chat.
show-screen = { $assistant } puede ver lo que ves
show-screen-save-only = El atajo no puede tomar ni enviar capturas de pantalla en esta sesión. El ajuste guarda tu elección, que puede aplicarse después de reiniciar.
nsh-show-screen-help = Con la pantalla compartida, al soltar el atajo de voz se puede enviar una captura de la pantalla bajo tu puntero, junto con tus palabras, al modelo que elegiste, si admite capturas de pantalla. Si usas Claude Code, su proceso local maneja la captura y puede conservar una copia. La captura no se guarda en el historial del chat.
show-screen-changed = Pantalla no incluida: el monitor cambió
screen-not-included-picture-too-large = Pantalla no incluida: la captura de pantalla era demasiado grande
screen-history-changed = Pantalla no incluida: cambió mientras se tomaba la captura de pantalla
screen-note-cant = Mantener para hablar no puede incluir una captura de pantalla en este momento.
screen-note-can = En este momento, mantener para hablar podría enviar una captura de pantalla a { $model }.
marks-skipped = Se omitieron las marcas: es posible que tu pantalla haya cambiado
saved-drawing-rejected = No se pudo mostrar un dibujo guardado.
mac-microphone-usage = Kumo usa tu micrófono cuando lo pruebas o cuando mantienes el atajo para hablar.
mac-folder-usage = { $app } lee archivos de aquí solo cuando nombras o eliges uno.
show-screen-history = Es posible que con este mensaje se haya enviado una captura de tu pantalla. { $app } no guarda la captura en el historial del chat.
image-history = Es posible que se haya enviado lo que adjuntaste a este mensaje. { $app } no guarda imágenes en el historial del chat.
voice-restart-required = La entrada de voz no está disponible. Reinicia la app.
voice-installed-failed = Modelo instalado · entrada de voz no disponible
voice-not-installed-failed = Sin instalar · entrada de voz no disponible
voice-default-model = Parakeet TDT 0.6B v3 · int8
voice-speech-to-text = Voz a texto
voice-installed = Modelo instalado
voice-juniper-voice = La voz de Juniper
voice-spoken-replies-name = Phonon 31M (Q8) · Juniper
voice-model-line = { $does } · { $status } · { $megabytes } MB
voice-install-model = Instalar modelo
voice-retry-model = Reintentar la instalación
voice-load-model = Cargar modelo
voice-cancel-setup = Cancelar la instalación de voz
voice-cancel-help = Se aplica a las instalaciones pendientes de todas las funciones de voz. Parte de la carga o del cierre no se puede detener. Los archivos instalados se conservan.
voice-cancel-accessible = { voice-cancel-setup }. { voice-cancel-help }
voice-starting = Iniciando la instalación…
voice-reloading = Cargando…
voice-cancelling = Cancelando…
voice-removing = Quitando…
settings-assistant-name = Nombre del asistente
settings-user-name = Tu nombre
settings-kumo-name = Nombre de Kumo
settings-user-name-hint = Puedes dejarlo en blanco
settings-help-instructions = Cómo debe ayudarte { $assistant }
settings-help-instructions-hint = Lo que quieras que { $assistant } tenga en cuenta, como un idioma o un tono. Solo para las solicitudes del chat.
settings-help-count = { $count } de { $max } caracteres
settings-help-empty = Escribe algo o vacía el cuadro.
settings-help-too-long = Usa { $max } caracteres o menos.
settings-help-control = Usa texto sin formato, sin caracteres de control.
settings-bar-position = Posición de la barra
settings-bar-position-help = O arrástrala por cualquier borde
settings-bar-position-custom = Posición personalizada
settings-bar-position-nearest = Más cercana: { $position }
settings-show-in-taskbar = Mostrar en la barra de tareas
settings-taskbar-help = Este ajuste no cambia el icono de la bandeja
settings-taskbar-unavailable = Este ajuste no está disponible en este momento.
settings-save-help = Presiona Enter o Tab, o haz clic fuera de un campo de nombre para guardarlo.
settings-field-saved = Guardado
settings-field-unsaved = Sin guardar
settings-version = Versión y compilación
settings-copy-build = Copiar versión y compilación
appearance = Apariencia
appearance-look = Tema
appearance-look-help = Igual que el sistema sigue el modo claro u oscuro de tu sistema
appearance-system = Igual que el sistema
appearance-dusk = Anochecer
appearance-day = Día
appearance-backdrop = Fondo
appearance-backdrop-help = De qué están hechos los paneles de Kumo
appearance-backdrop-note = Difuminado suaviza lo que hay detrás de Kumo. Sólido no deja ver nada.
appearance-blurred = Difuminado
appearance-solid = Sólido
appearance-glass = Cristal
appearance-width = Ancho del panel
appearance-width-help = El ancho con el que se abre { $assistant } desde la barra
appearance-width-small = Pequeño
appearance-width-medium = Mediano
appearance-width-large = Grande
appearance-kumo-rate = Fotogramas de Kumo
appearance-kumo-rate-help = Equilibrado dibuja en cada actualización de la pantalla cuando le prestas atención a Kumo, y unas 30 veces por segundo el resto del tiempo
appearance-kumo-balanced = Equilibrado
appearance-kumo-uncapped = Sin límite
appearance-not-saved = No se guardó el cambio de apariencia.
settings-position-unavailable = No se pudo mover el dock.
taskbar-add-failed = No se pudo agregar a la barra de tareas.
taskbar-remove-failed = No se pudo quitar el botón de la barra de tareas.
taskbar-unconfirmed = No se pudo confirmar el cambio en la barra de tareas.
settings-max-frame-rate = Máximo de fotogramas
settings-max-frame-rate-help = Limita la velocidad con que se animan los dibujos en tu pantalla. { $assistant } tiene su propio ajuste.
settings-frame-rate-automatic = Automático
settings-frame-rate-now = Dibuja a { $fps } fotogramas por segundo en esta pantalla.
settings-model-on-connection = { $model } ({ $connection })
settings-saving = Guardando…
settings-working-quit-warning = Preguntar antes de salir durante una tarea
settings-working-quit-warning-help = Salir interrumpe la tarea.
settings-open-at-login-windows = Abrir al iniciar Windows
settings-open-at-login-macos = Abrir al iniciar sesión
settings-open-at-login-help = Inicia { $app } cuando inicias sesión
settings-login-refused-windows = Windows no lo permitió.
settings-login-refused-macos = macOS no lo permitió.
settings-login-startup-apps = Desactivada en Aplicaciones de inicio, en el Administrador de tareas. Vuelve a activarla ahí.
settings-login-items = Desactivada en Configuración del Sistema, en Elementos de inicio. Actívala ahí.
settings-login-unread-windows = No se pudo consultar esto en Windows.
settings-login-unread-macos = No se pudo consultar esto en macOS.
settings-cancel-quit = Cancelar la salida
settings-choose = Elige una opción
settings-offline = Vuelve a conectarte para cambiar los ajustes.
rename-busy = El nombre del asistente aún se está guardando. Inténtalo de nuevo en un momento.
settings-unavailable = No se pudo enviar ese cambio. Inténtalo de nuevo en un momento.
settings-not-saved = Los ajustes no se guardaron
settings-row-not-saved = No se guardó. Reintenta.
error-settings-refused = No se pudo guardar ese ajuste. Inténtalo de nuevo.
error-config-unreadable = No se puede leer tu archivo de ajustes, así que los cambios no se guardan. Repara o elimina config.toml y luego reinicia.

# Delete everything

erase-group = Tus datos
erase-title = Eliminar todo
erase-row-help = Quita de este equipo los datos de este perfil.
erase-open = Eliminar…
erase-confirm-title = ¿Eliminar todo lo de este perfil?
erase-scope-history = El chat de { $assistant }, todas las tareas y todos sus mensajes y dibujos
erase-scope-connections = Las conexiones y claves guardadas de este perfil y su inicio de sesión de Claude Code en este equipo.
erase-scope-settings = Tus ajustes y opciones, incluidos los nombres que elegiste
erase-scope-logs = Los registros de diagnóstico de { $app }
erase-outside = Esto no elimina nada que ya se haya enviado a un proveedor, las incidencias creadas en GitHub ni las exportaciones y otros archivos guardados fuera de este perfil. Tampoco cierra tus cuentas con los proveedores ni revoca tus claves de API.
erase-models-choice = Quitar también los modelos de voz descargados
erase-models-help = Déjalo sin marcar para conservar los modelos de voz instalados por completo.
erase-models-retry-help = Déjalo sin marcar para reintentar con lo que elegiste antes.
erase-warning = Esto no se puede deshacer. La eliminación puede continuar sin conexión. No podrás volver a usar este perfil hasta que termine. { $app } se reiniciará. Si no se vuelve a abrir, ábrela de nuevo.
erase-cancel = Cancelar
erase-offline = Conéctate al proceso en segundo plano para eliminar este perfil.
erase-in-use = Espera a que termine la operación actual antes de eliminar este perfil.
erase-local-busy = No se envió la solicitud. Espera a que termine la operación actual.
erase-unsent = No se pudo enviar la solicitud al proceso en segundo plano.
erase-requesting = Solicitando la eliminación…
erase-close = Cerrar
erase-busy = No se eliminó nada, porque este perfil está en uso. Detén cualquier respuesta en curso o espera a que termine el trabajo actual. Luego vuelve a abrir { $app } para solicitar la eliminación de nuevo.
erase-failed = No se pudo empezar a eliminar este perfil. No se eliminó nada.
erase-settings-unreadable = { $app } no pudo leer los ajustes de este perfil, así que no sabe qué modelos de voz conservar. No se eliminó nada. Vuelve a abrir { $app } y elimina de nuevo con “{ erase-models-choice }” marcado.
erase-too-old = Este perfil se creó con una versión anterior de { $app } y no se puede borrar, así que no se eliminó nada. Empieza con un perfil nuevo.
erase-old-help = Empezar de nuevo deja en su lugar el perfil anterior y sus inicios de sesión guardados. Al eliminar el perfil nuevo, el proceso también puede detenerse por esos inicios de sesión.
erase-old-guide = Cómo empezar con un perfil nuevo (en inglés, se abre en el navegador)
erase-erasing = Eliminando…
erase-owed = No puedes usar este perfil hasta que termine la eliminación. Si cierras esta ventana, sales de { $app } y la eliminación continúa la próxima vez que la abras.
erase-incomplete = No se pudo terminar de eliminar este perfil.
erase-remaining = Falta borrar o verificar:
erase-rem-history = Chats, tareas y dibujos
erase-rem-connections = Conexiones y claves guardadas
erase-rem-claude = Inicio de sesión de Claude Code
erase-rem-settings = Ajustes y nombres
erase-rem-logs = Registros de diagnóstico
erase-rem-models = Modelos de voz descargados
erase-rem-other = Otros archivos del perfil
erase-connections-help = Un inicio de sesión guardado puede pertenecer a otro perfil. Si { $app } no puede saberlo, no lo toca. Es posible que vuelvas a esta página cada vez que abras la app. Quita un inicio de sesión por tu cuenta solo si sabes que es tuyo. Si tienes dudas, déjalo en su lugar.
erase-connections-guide = Qué hacer con los inicios de sesión que quedan (en inglés, se abre en el navegador)
erase-try-again = Reintentar
erase-retry-pending = Solicitando otro intento de eliminación…
erase-maint-busy = No se pudo iniciar otro intento de eliminación. La eliminación de este perfil sigue pendiente.
erase-opening = Abriendo el perfil nuevo…
erase-complete = Se eliminaron los datos locales de este perfil.
clear-chat-title = Vaciar el chat de { $assistant }
clear-chat-open = Vaciar…
clear-chat-help = Elimina todos los mensajes del chat de { $assistant }. Las tareas se quedan. Pueden quedar copias antiguas en este equipo hasta que se pueda hacer la limpieza.
clear-chat-ask = ¿Vaciar chat de { $assistant }?
clear-chat-outside = Lo que ya enviaste a un modelo se queda en ese servicio. Esto no se puede deshacer.
clear-chat-confirm = Vaciar chat
clear-chat-clearing = Vaciando…
clear-chat-done = Se vació el chat de { $assistant }.
clear-chat-remnants-stay = Se vació el chat de { $assistant }. Quedan copias antiguas en este equipo hasta que se pueda hacer la limpieza.
history-cleanup-pending = Quedan copias antiguas del historial eliminado en este equipo hasta que se pueda hacer la limpieza.
clear-chat-busy = No se vació nada. Inténtalo de nuevo cuando termine el trabajo actual.
clear-chat-failed = No se pudo vaciar el chat. Inténtalo de nuevo.
clear-chat-offline = Conéctate al proceso en segundo plano para vaciar el chat.
erase-others-left = { $count ->
    [one] Quedó 1 entrada más de inicio de sesión de { $app } en { $store }. Este perfil no la creó, así que no se tocó. Puede pertenecer a otra copia de { $app } o a una instalación anterior.
   *[other] Quedaron { $count } entradas más de inicio de sesión de { $app } en { $store }. Este perfil no las creó, así que no se tocaron. Pueden pertenecer a otra copia de { $app } o a una instalación anterior.
}

# Onboarding

onboarding-title = Te damos la bienvenida a { $app }
onboarding-language = Idioma
onboarding-language-name = Español
onboarding-language-help = { $app } está en inglés o en español, según cuál aparezca primero en los idiomas de tu sistema. Después de cambiarlos, sal de { $app } y vuelve a abrirla.
onboarding-back = Atrás
onboarding-greeting = Hola, soy { $assistant }
onboarding-greeting-help = Puedes ponerme otro nombre si quieres.
onboarding-close = Más tarde
onboarding-continue = Continuar
onboarding-finish = Finalizar
onboarding-your-name = Tu nombre
onboarding-user-help = Opcional. Se envía al modelo con el que chateas para que { $assistant } pueda usarlo.
onboarding-connect = Conectar
onboarding-connect-help = Conecta una cuenta aquí, o continúa y conéctala después en Ajustes.
onboarding-permissions = Permisos
onboarding-permissions-help = Permite lo que quieras usar ahora, o cambia estos permisos después en Ajustes.
onboarding-shortcut-title = Atajo
onboarding-voice = Voz
onboarding-voice-help = Opcional. Elige cómo hablas con { $assistant }. Los modelos de voz se instalan o se quitan en Ajustes.
onboarding-voice-unavailable = Puedes continuar con texto. La instalación de voz no está disponible en esta versión.
onboarding-voice-check = Probar micrófono
onboarding-voice-check-help = Prueba tu micrófono sin guardar ni enviar audio.
onboarding-voice-check-stop = Detener
onboarding-voice-heard = { $assistant } te escucha
onboarding-voice-check-busy = El micrófono está ocupado. Inténtalo de nuevo en un momento.
onboarding-ready = Todo listo
onboarding-ready-help = Abre el dock para empezar una conversación. Puedes cambiar estas opciones en Ajustes. { chat-ai-notice }
onboarding-ready-no-model-help = { $assistant } aún necesita un modelo para que puedas chatear. Conecta un plan o una clave, o configura un modelo en este equipo, en Ajustes. Puedes cambiar estas opciones en Ajustes. { chat-ai-notice }
onboarding-tour = Haz un recorrido breve
tour-home = Vivo en el dock, la línea corta de tu pantalla. Apunta a ella para verme.
tour-more = Ahí mi tarjeta tiene Chat, Tareas y Ajustes.
tour-shortcut = Puedes ver o cambiar tu atajo en Ajustes.
onboarding-progress = Paso { $current } de { $total }
onboarding-save-refused = No se pudo guardar el progreso de la configuración inicial. Inténtalo de nuevo.
onboarding-screen-notice = Compartir pantalla
onboarding-screen-privacy = Puedes desactivar compartir pantalla en Ajustes → Privacidad.
shortcut-section = Atajo
shortcut-capture = Presiona para elegir
shortcut-try = Pruébalo aquí
shortcut-save = Guardar atajo
shortcut-unsaved = Sin guardar: { $keys }
shortcut-save-replaces = Cuando lo guardes, este será tu atajo en todas las apps. Para volver atrás, elige Restaurar predeterminado.
shortcut-restore = Restaurar predeterminado
shortcut-pass-through = Otras apps aún pueden responder a estas teclas.
shortcut-instructions = Presiona a la vez al menos dos teclas que no escriban y luego suéltalas. Presiona Esc para cancelar.
shortcut-practice = Mantén presionado el atajo y suéltalo, o tócalo dos veces. Esto no abre el chat, no graba audio ni toma una captura de pantalla.
shortcut-refused = Esa combinación no se admite. Prueba con teclas modificadoras de un lado concreto y, si quieres, una tecla de función al final.
shortcut-cancelled = Se canceló la elección del atajo. Presiona el botón para intentarlo de nuevo.
shortcut-unavailable = El detector del atajo no está disponible.
shortcut-not-granted = Activa { $app } en Privacidad y seguridad › Monitorización de entrada, luego sal de { $app } y vuelve a abrirla.
shortcut-allow = Permitir Monitorización de entrada…
shortcut-show-settings = Mostrar Configuración del Sistema
shortcut-not-now = Ahora no

grant-keys = Monitorización de entrada
grant-keys-purpose = Permite que { $app } detecte el atajo de voz mientras estás en otra app.
grant-keys-path = Está en Configuración del Sistema › Privacidad y seguridad › Monitorización de entrada.
grant-keys-allowed = Monitorización de entrada permitida
grant-microphone-purpose = Permite que { $app } te oiga cuando mantienes presionado para hablar o pruebas el micrófono. La prueba no guarda ni envía audio.
grant-microphone-path = Está en Configuración del Sistema › Privacidad y seguridad › Micrófono.
grant-microphone-allowed = Micrófono permitido
grant-control = Otras apps
grant-control-purpose = macOS pregunta antes de que una app pueda leer y usar otras apps. { $app } aún no lo hace, así que puede quedar desactivado.
grant-control-path-accessibility = Está en Configuración del Sistema › Privacidad y seguridad › Accesibilidad.
grant-control-path-device = Está en Configuración del Sistema › Privacidad y seguridad › Control de dispositivos y acceso a datos.
grant-control-path-override = Está en Configuración del Sistema › Privacidad y seguridad › Anular la protección del sistema y de las apps.
grant-control-allowed = Acceso a otras apps permitido
grant-screen = Grabación de pantalla
grant-screen-purpose = Permite que { $app } tome una captura de pantalla cuando envías una al mantener presionado o con un mensaje.
grant-screen-path = Está en Configuración del Sistema › Privacidad y seguridad › Grabación de audio del sistema y pantalla.
grant-screen-allowed = Grabación de pantalla permitida
grant-unchecked = { $app } no pudo comprobar esto.
grant-off = Desactivado
grant-asked = Solicitado. Sigue desactivado en Configuración del Sistema.
grant-lost = Se desactivó mientras { $app } estaba abierta.
grant-limited = Limitado a las apps que elegiste en Configuración del Sistema.
grant-question = Responde a la pregunta de macOS.
grant-finish = Termina en Configuración del Sistema.
grant-allowed = Permitido
grant-reopen = Permitido. Sal de { $app } y vuelve a abrirla para usarlo.
grant-screen-refused = macOS no permitió la última captura de pantalla. Activa Grabación de pantalla en Configuración del Sistema. Si ya está activada, sal de { $app } y vuelve a abrirla.
grant-allow = Permitir
grant-open-settings = Abrir Configuración
grant-check-again = Volver a comprobar
grant-ask-macos = Que lo pregunte macOS
grant-helper-list = Activa { $app } en la lista. Si no está ahí, agrégala con +.
grant-helper-drag = Arrastra { $app } a la lista, o actívala ahí.
grant-helper-switch = Activa { $app } en la lista.
grant-helper-choose = Presiona +, elige { $app } y luego elige qué apps puede usar.
shortcut-unwired = Esta versión de { $app } aún no detecta atajos.
shortcut-old-value = La combinación guardada no se admite. El perfil usa la predeterminada.
shortcut-voice-over = VoiceOver también usa Control + Opción, así que estas teclas inician comandos de VoiceOver mientras está activado. Elige Restaurar predeterminado para usar { $keys }.
shortcut-escape-start = Con estas teclas, presionar Esc para cancelar también puede abrir Inicio.
shortcut-escape-force-quit = Con estas teclas, presionar Esc para cancelar también puede abrir Forzar salida.
shortcut-unverified = No se pudo verificar el atajo de este perfil. No hay ningún atajo activo.
shortcut-saving = Guardando el atajo…
shortcut-not-saved = El atajo no se guardó.
shortcut-held = Se detectó que lo mantuviste.
shortcut-double-tap = Se detectaron dos toques.
shortcut-tap-to-type = Toca dos veces para escribir
shortcut-left-ctrl = Ctrl izquierdo
shortcut-right-ctrl = Ctrl derecho
shortcut-left-alt = Alt izquierdo
shortcut-left-shift = Mayús izquierda
shortcut-right-shift = Mayús derecha
shortcut-left-win = Windows izquierda
shortcut-right-win = Windows derecha
shortcut-left-control = Control izquierdo
shortcut-right-control = Control derecho
shortcut-left-option = Opción izquierda
shortcut-left-command = Comando izquierdo
shortcut-right-command = Comando derecho

# ChatGPT accounts

accounts-provider = ChatGPT
accounts-waiting = Esperando el estado de la cuenta…
accounts-offline = Vuelve a conectarte para administrar tu cuenta de ChatGPT.
accounts-use-plan = Usa tu plan de ChatGPT
accounts-continue = Continuar con ChatGPT
accounts-signed-out = Sesión cerrada en este equipo
accounts-signing-in = Termina de iniciar sesión en tu navegador
accounts-replace-help = Volver a abrir reemplaza este intento de inicio de sesión.
accounts-cancel = Cancelar
accounts-open-again = Volver a abrir
accounts-busy = Otra copia de la app está usando la cuenta
accounts-busy-help = Cierra la otra copia de la app e inténtalo de nuevo.
accounts-try-again = Reintentar
accounts-check-again = Volver a comprobar
accounts-saved-sign-in-recovered = Se recuperó el inicio de sesión guardado
accounts-load-models = Cargar modelos
accounts-load-models-help = Cargar modelos se conecta con ChatGPT para obtener los modelos que tu plan puede usar.
accounts-checking-saved-sign-in = Comprobando el inicio de sesión guardado en este equipo
accounts-saved-sign-in-missing = Falta una parte del inicio de sesión guardado
-accounts-missing-next-step =
    No puedes reconectar ChatGPT iniciando sesión mientras falte esa parte.
    Si otra cuenta que ya conectaste tiene un modelo disponible, elígelo en { settings-title } → { settings-models } para seguir trabajando.
accounts-saved-sign-in-missing-help =
    { accounts-saved-sign-in-check-help }
    { -accounts-missing-next-step }
    Si los archivos de Kumochi se copiaron de otro equipo, elige { accounts-forget } en { settings-title } → { settings-connections } y vuelve a iniciar sesión.
accounts-saved-sign-in-missing-restart-help =
    { accounts-saved-sign-in-changed-help }
    { -accounts-missing-next-step }
accounts-saved-sign-in-malformed = El inicio de sesión guardado tiene un formato desconocido
accounts-saved-sign-in-unreadable = No se pudo leer el inicio de sesión guardado
accounts-saved-sign-in-changed = El inicio de sesión guardado cambió
accounts-saved-sign-in-changed-help = Reinicia Kumochi para comprobar el inicio de sesión guardado actual.
accounts-saved-sign-in-check-help = Volver a comprobar solo lee el inicio de sesión guardado en este equipo. No abre un navegador ni se conecta con OpenAI.
accounts-using-plan = Usando el plan de ChatGPT
accounts-plan-off = El uso del plan está desactivado
accounts-enable = Activar
accounts-unavailable = El uso del plan de ChatGPT no está disponible para esta cuenta o espacio de trabajo.
accounts-attention = ChatGPT necesita atención
accounts-retry-help = Algo falló temporalmente. Elige Reintentar para volver a probar la cuenta.
accounts-sign-in-again = Volver a iniciar sesión
accounts-session-ended = Vuelve a iniciar sesión en ChatGPT
accounts-manage-usage = Administrar el uso
accounts-sign-out-body = Esto deja de usar tu cuenta y quita de este perfil su inicio de sesión guardado. Kumochi solo intenta cerrar la sesión de OpenAI y eliminar las credenciales guardadas cuando puede demostrar que son suyas. No elimina tus tareas.
accounts-sign-out-registration = Al cerrar sesión también puede quitarse el registro de la app guardado en este equipo. Si ocurre, al volver a iniciar sesión la app se registra de nuevo.
accounts-forget = Olvidar inicio de sesión guardado
accounts-forget-title = ¿Olvidar el inicio de sesión guardado de ChatGPT?
accounts-forget-body = Una parte del inicio de sesión guardado no está en este equipo, como cuando los archivos de Kumochi se copian de otro. Olvidarlo quita lo que queda aquí para que puedas volver a iniciar sesión. Es posible que OpenAI siga mostrando la sesión anterior. Tus tareas y conversaciones se quedan, y la cuenta que inicie sesión después, sea cual sea, puede usarlas, igual que los permisos que diste antes.
accounts-forget-confirm = Olvidar
accounts-dialog-cancel = Cancelar
accounts-signing-out = Cerrando sesión…
accounts-stopped = La app dejó de usar esta cuenta.
accounts-cleanup-refused = Es posible que tu inicio de sesión guardado siga en este equipo.
accounts-not-durable = Hasta que Reintentar funcione, al reiniciar la app se volverá a iniciar tu sesión.
accounts-revocation-pending = OpenAI aún no ha confirmado que la sesión terminó. También puedes desconectar esta app en la configuración de ChatGPT.
accounts-revocation-unconfirmed = OpenAI no confirmó que la sesión terminó. Puedes desconectar esta app en la configuración de ChatGPT.
accounts-earlier-revocation-unconfirmed = OpenAI no ha confirmado que una sesión anterior terminó. Puedes desconectar esta app en la configuración de ChatGPT.
accounts-send-failed = No se pudo enviar esa acción de la cuenta. Inténtalo de nuevo.
accounts-local = En este equipo
accounts-remote = En OpenAI
accounts-sign-out-needs-retry = El cierre de sesión necesita atención
accounts-sign-out-retry-title = ¿Reintentar el cierre de sesión de ChatGPT?
accounts-sign-out-retry-body = Kumochi comprueba tu inicio de sesión guardado y termina de cerrar la sesión si eso seguía pendiente. Si no, tu conexión se mantiene.
accounts-retry-in-settings = { action-retry } está en { settings-title } → { settings-connections }.
accounts-cleanup-refused-help = La app dejó de usar esta cuenta, pero { $store } rechazó una parte del cierre de sesión. Elige Reintentar para volver a intentarlo ahora; la app también lo reintenta cada vez que se inicia.
accounts-not-durable-help = Por ahora la app dejó de usar esta cuenta, pero no pudo registrar el cierre de sesión. Elige Reintentar para terminar.
accounts-backlog-lead = Todavía se están cerrando sesiones anteriores de ChatGPT. Aún no se puede iniciar una sesión nueva.
accounts-backlog-retry = Elige Reintentar para volver a intentarlo ahora. La app también lo reintenta la próxima vez que se inicie.
accounts-backlog-expiry = Una sesión vencida normalmente se quita de esta lista unos 32 días después de haberse agregado. Si cambió el reloj de este equipo, primero reinicia la app con la hora correcta.
accounts-backlog-recovery = También puedes desconectar esta app en la configuración de ChatGPT.
error-sign-in-timed-out = El inicio de sesión tardó demasiado. Inténtalo de nuevo.
error-sign-in-failed = No se pudo terminar de iniciar sesión en ChatGPT. Inténtalo de nuevo.
error-sign-in-other-account = Esa cuenta de ChatGPT es distinta de la que inició sesión en este equipo. Inicia sesión con la misma cuenta.
error-browser-unavailable = No se pudo abrir tu navegador para iniciar sesión.
error-account-offline = No se puede conectar con ChatGPT en este momento. Inténtalo de nuevo.
error-credentials-unavailable = Kumochi no pudo leer o guardar tu inicio de sesión de ChatGPT.
error-trust-store-unavailable = No se pudieron cargar los certificados de confianza de tu sistema, así que la app no puede conectarse a ChatGPT de forma segura.
error-unsupported-platform = Esta función no está disponible en esta plataforma.
error-plan-not-enabled = No se activó el uso del plan. Actívalo para usar tu plan de ChatGPT.
error-account-misconfigured = ChatGPT no aceptó el inicio de sesión de esta app. Volver a intentarlo no servirá.
error-sign-out-not-durable = No se pudo registrar el cierre de sesión en el almacén de credenciales del sistema. La cuenta sigue sin usarse, pero si la app se reinicia antes de que Reintentar funcione, se volverá a iniciar la sesión.
error-session-ended = Tu sesión de ChatGPT terminó. Vuelve a iniciar sesión para seguir usando tu plan.
error-renewal-unconfirmed = ChatGPT no confirmó la renovación de tu sesión. Vuelve a iniciar sesión para continuar.
error-plan-unavailable = Esta cuenta de ChatGPT no puede usar su plan en esta app.
error-usage-limit = Llegaste a un límite de uso de ChatGPT para esta app. Revisa tu uso en la configuración de ChatGPT.
error-account-refused = ChatGPT no aceptó esta cuenta para esa solicitud. Volver a iniciar sesión puede ayudar.
error-request-refused = No se pudo aceptar esa solicitud. Volver a intentarlo no servirá.
error-chatgpt-plan-offline = ChatGPT no puede usar tu plan en este momento. Inténtalo más tarde.
error-chatgpt-unsupported = ChatGPT no admite este tipo de solicitud en Kumochi. Prueba otro modelo.
error-chatgpt-invalid = ChatGPT no pudo aceptar esta solicitud. Cambia el mensaje o elige otro modelo.
error-live-budget-spent = Se agotaron las solicitudes de prueba de esta sesión. Vuelve a abrir la app para restablecerlas.
error-response-unreadable = No se pudo leer la respuesta. Inténtalo de nuevo.
error-sign-in-needed = Inicia sesión en ChatGPT para obtener una respuesta.
error-connection-needed = Conecta una cuenta en Ajustes para obtener una respuesta.
error-local-off = Ahora no hay ningún modelo configurado en este equipo. Agrega su servidor en Ajustes o elige otro modelo.
error-local-not-answering = El servidor de modelos de este equipo no responde. Inícialo e inténtalo de nuevo.
error-local-model-gone = El modelo elegido para esta tarea ya no está en el servidor de modelos de este equipo. Inicia ese modelo o elige otro.
error-local-unsent = El modelo cambió, así que esto no se envió. Lo escribiste para el modelo de este equipo.
error-local-too-long = Ese mensaje es demasiado largo para el modelo de este equipo. Acórtalo, adjunta menos imágenes o inicia el modelo con un contexto más grande.
error-local-remote = Ese modelo se ejecuta en los servidores de Ollama, no en este equipo, así que esto no se envió.
error-local-ollama-old = Kumochi necesita Ollama { $ollama } o posterior. Actualiza Ollama e inténtalo de nuevo.
error-local-unfinished = La solicitud al modelo de este equipo no terminó.
error-local-refused = El modelo de este equipo no aceptó esa solicitud.
error-local-incomplete = La respuesta se cortó porque llegó a su límite de longitud.
error-local-unreadable = No se pudo leer la respuesta del modelo de este equipo.
error-image-unreadable = No pude leer lo que adjuntaste como imágenes que este modelo acepte. Vuelve a adjuntar tus imágenes.
error-image-busy = Otras imágenes aún están en camino. Vuelve a adjuntar las tuyas cuando terminen.
error-image-model-changed = El modelo de este chat cambió después de que adjuntaste imágenes, así que no las envié. Revisa el modelo y vuelve a adjuntarlas.
error-image-model-cant-see = El modelo de este chat no acepta imágenes. Elige uno que sí y vuelve a adjuntar tus imágenes.
error-image-unavailable = Lo que adjuntaste no pudo ir con tu mensaje, así que lo detuve.
error-image-screen-off = Se desactivó mostrar la pantalla, así que detuve esta respuesta. Es posible que lo que adjuntaste ya haya llegado al modelo.
error-image-stopped = Ya no pude confirmar que este modelo acepte imágenes, así que detuve esta respuesta. Es posible que lo que adjuntaste ya haya llegado al modelo.
error-local-moved = Este mensaje era para un modelo de este equipo que no está disponible en este momento. Inicia ese modelo o elige otro.
error-not-repeatable = Ese mensaje no se puede volver a enviar.

# Anthropic

anthropic-title = Clave de API de Anthropic
anthropic-provider = Anthropic
anthropic-inline-intro = Usa una clave limitada a un espacio de trabajo desde Anthropic Console.
anthropic-verify-first = Kumochi comprueba la clave con Anthropic antes de guardarla y cada vez que se inicia Kumochi.
anthropic-checking-saved = Comprobando la clave guardada
anthropic-entry-unavailable = Kumochi no puede aceptar una clave en este momento.
anthropic-placeholder = Escribe o pega una clave
anthropic-submit = Enviar
anthropic-verified = Verificada
anthropic-show-key = Mostrar clave
anthropic-try-again = No se pudo verificar esta clave. Inténtalo de nuevo.
anthropic-intro = Copia una clave de API limitada a un espacio de trabajo desde Anthropic Console.
anthropic-check-disclosure = Kumochi comprueba la clave con Anthropic cuando la pegas y cada vez que se inicia Kumochi.
anthropic-saved-key-check-disclosure = Kumochi comprueba las claves guardadas con Anthropic al iniciarse.
anthropic-billing = Anthropic cobra a tu cuenta por el uso de los modelos.
anthropic-paste = Pegar y comprobar clave
anthropic-paste-unavailable = Esta versión no puede pegar una clave de API de Anthropic. Para agregar o reemplazar una clave, usa una versión que permita pegarla.
anthropic-replace-note = Al pegar, se reemplaza cualquier clave guardada antes de que Anthropic compruebe la nueva.
anthropic-missing = No hay ninguna clave guardada
anthropic-saving = Guardando la clave
anthropic-checking = Comprobando la clave
anthropic-saved = Clave guardada
anthropic-ready = Anthropic aceptó la clave
anthropic-rejected = Clave no aceptada
anthropic-unconfirmed = No se pudo confirmar la clave. Inténtalo de nuevo.
anthropic-check = Volver a comprobar
anthropic-clipboard-invalid = Copia una sola clave de API como texto y vuelve a pegarla.
anthropic-clipboard-too-long = Ese texto es demasiado largo para una clave de API. Copia solo la clave e inténtalo de nuevo.
anthropic-save-failed = No se pudo guardar la clave. Vuelve a pegarla.
anthropic-save-unconfirmed = No se pudo confirmar que se guardó. Comprueba la clave antes de volver a pegarla.
anthropic-removing = Quitando la clave
anthropic-remove-pending = No se confirmó que se quitó: reintenta
anthropic-disconnect-unconfirmed = No se pudo confirmar la desconexión. Inténtalo de nuevo.
anthropic-disconnect-in-settings = Vuelve a desconectar en { settings-title } → { settings-connections }.
anthropic-remove-changed = La clave guardada cambió. Revísala antes de quitarla.
anthropic-remove-body = Esto quita la clave de Kumochi. No revoca la clave en Anthropic.

anthropic-refused-reason = Anthropic no aceptó esta clave de API.
anthropic-subscription-token-reason = Este es un token de suscripción de Claude.
anthropic-admin-key-reason = Las claves de administrador no pueden enviar mensajes.
anthropic-workspace-required-reason = Esta clave necesita un encabezado de espacio de trabajo.
error-anthropic-key-rejected = { anthropic-refused-reason } Revísala y vuelve a pegarla.
error-anthropic-key-format = Eso no parece una clave de API de Anthropic.
error-anthropic-key-subscription-token = { anthropic-subscription-token-reason } Pega una clave de API de Anthropic.
error-anthropic-key-admin-key = { anthropic-admin-key-reason } Pega una clave de API de Anthropic.
error-anthropic-key-workspace-required = { anthropic-workspace-required-reason } Pega una clave limitada a un espacio de trabajo.
error-anthropic-unreachable = No se pudo conectar con Anthropic. Revisa tu conexión o inténtalo más tarde.
error-anthropic-rate-limited = Anthropic está limitando las solicitudes de esta clave. Inténtalo de nuevo en un momento.
error-anthropic-credit = Se te acabó el crédito de la API. Revisa Billing en Claude Console.
error-anthropic-spend-limit = Llegaste a tu límite de gasto de Anthropic. Revisa Spend limits en Claude Console.
error-anthropic-billing = Revisa tus datos de facturación en Claude Console.
error-anthropic-permission = Esta clave de Anthropic no puede hacer eso. Revisa su espacio de trabajo en Claude Console.
error-anthropic-too-large = Este mensaje es demasiado grande para Anthropic. Envía un mensaje más corto o una imagen más pequeña.
error-anthropic-invalid = Anthropic no pudo aceptar esta solicitud. Cambia el mensaje o elige otro modelo.
error-anthropic-busy = Anthropic está ocupado. Inténtalo más tarde.
error-anthropic-retention = Anthropic solo ejecuta este modelo cuando la retención de datos de 30 días está activada, y con esta clave está desactivada. Elige otro modelo.
error-anthropic-answer-limit = La respuesta llegó al límite que Kumochi fija para cada una. Prueba a pedir algo más corto.

# Claude Code

error-claude-code-not-found = Claude Code no está instalado o no está donde Kumochi lo busca.
error-claude-code-unsupported = Kumochi aún no puede usar esta instalación de Claude Code.
error-claude-code-signed-out = Claude Code no tiene la sesión iniciada. Conéctalo en Conexiones.
error-claude-code-failed = Claude Code no se inició correctamente. Actualiza Claude Code o inténtalo de nuevo.
error-claude-code-folder = Kumochi no puede usar su carpeta de Claude Code. Para eliminar solo esa carpeta, elige Desconectar en Ajustes → Conexiones.
error-claude-code-folder-macos = Claude Code no se puede usar aquí, porque Kumochi no pudo asegurarse de eliminar todo lo que guarda en este Mac. Para eliminar la carpeta de Claude Code de Kumochi, elige Desconectar en Ajustes → Conexiones.
error-claude-billing = Claude Code no pudo cobrar a tu cuenta. Revisa la facturación en Claude.
error-claude-auth = Claude Code no pudo usar tu inicio de sesión. Revisa Conexiones.
error-claude-access = Tu cuenta no puede usar Claude Code aquí. Consulta con tu organización.
error-claude-rate-limited = Llegaste a un límite de uso de Claude Code. Inténtalo más tarde.
error-claude-invalid = Claude Code no pudo aceptar esta solicitud. Cambia el mensaje o elige otro modelo.
error-claude-overloaded = Claude Code está ocupado. Inténtalo más tarde.
error-claude-code-budget = Se agotaron las solicitudes de prueba de Claude Code de esta sesión. Vuelve a abrir la app para restablecerlas.
error-claude-code-cleanup-pending = Kumochi no pudo terminar de eliminar su carpeta de Claude Code. Cierra lo que esté usando esa carpeta y vuelve a elegir Desconectar en Ajustes → Conexiones.
error-claude-code-cleanup-pending-macos = Kumochi no pudo terminar de eliminar su inicio de sesión de Claude Code. Desbloquea tu llavero de inicio de sesión y cierra lo que esté usando la carpeta de Claude Code de Kumochi; luego vuelve a elegir Desconectar en Ajustes → Conexiones.
error-claude-code-unavailable = Claude Code no está disponible. Reinicia Kumochi antes de intentarlo de nuevo.
error-claude-code-busy = Claude Code aún está terminando una pregunta anterior. Inténtalo de nuevo en un momento.
error-claude-code-draw-as-text = El dibujo llegó como texto en lugar de dibujarse. Prueba a pedirlo de nuevo.
claude-provider = Claude Code
local-provider = Este equipo
claude-review = Conectar…
claude-connect = Iniciar sesión…
claude-find = Volver a buscar
claude-policy-notice = La configuración de Claude Code que tu organización Team o Enterprise administra desde el servidor, y cualquier archivo de configuración administrada en este equipo, también se aplican a las preguntas de Kumochi. Kumochi no puede ver esa configuración. Los planes personales no tienen configuración administrada por una organización.
claude-before = Se abrirá una ventana de Claude Code. Puedes iniciar sesión con una suscripción de Claude o a través de Anthropic Console.
claude-during = Continúa en la ventana de Claude Code y elige cómo quieres iniciar sesión.
claude-fallback = Si tu navegador no se abre, abre por tu cuenta el enlace que aparece en esa ventana, inicia sesión y autoriza el acceso. Si Claude Code pide un código, cópialo de la página, pégalo en la ventana de Claude Code y presiona Enter.
claude-deadline = El inicio de sesión se detiene a los cinco minutos. Puedes cancelarlo o volver a intentarlo después.
claude-before-macos = Se abrirá tu navegador para que inicies sesión con tu suscripción de Claude.
claude-during-macos = Continúa en tu navegador e inicia sesión con tu suscripción de Claude.
claude-fallback-macos = Si tu navegador no se abre, o la página te da un código para pegar, cancela y vuelve a intentarlo.
claude-disconnect-body = Esto elimina la carpeta de Claude Code de Kumochi y lo desconecta de este perfil. No cierra la sesión en Anthropic ni cambia los inicios de sesión de otras apps.
claude-disconnect-body-macos = Esto elimina la carpeta de Claude Code de Kumochi y su inicio de sesión en tu llavero de inicio de sesión, y lo desconecta de este perfil. No cierra la sesión en Anthropic ni cambia los inicios de sesión de otras apps.
claude-status-waiting = Esperando el estado de Claude Code…
claude-status-finding = Buscando Claude Code…
claude-status-not-found = No se encontró Claude Code.
claude-status-off = Claude Code está desactivado en la configuración.
claude-status-out = Claude Code { $version } no tiene la sesión iniciada.
claude-status-ready = Claude Code { $version } está listo.
claude-status-signing = Iniciando sesión…
claude-status-unfinished = El inicio de sesión no terminó. Vuelve a intentarlo y termínalo en tu navegador. Kumochi no puede recibir un código pegado en un Mac.
claude-status-disconnecting = Quitando el inicio de sesión de Claude Code de Kumochi…
claude-status-in-use = Otra sesión de Kumochi está usando Claude Code. Cierra esa sesión y vuelve a buscar.
claude-status-unavailable = Claude Code no está disponible. Reinicia Kumochi antes de intentarlo de nuevo.
claude-status-unsupported =
    { $reason ->
        [shim] Esta instalación de Claude Code es un envoltorio o shim, no el ejecutable nativo.
        [elsewhere] Claude Code guardó este inicio de sesión donde Kumochi no puede encontrarlo, así que Kumochi no puede usarlo. Desconectar elimina lo que Kumochi encuentre, pero el inicio de sesión puede quedarse en este Mac. Puedes cerrarlo en la página de tu cuenta de Claude.
       *[store] Esta versión no puede usar el almacén de inicio de sesión de Claude Code.
    }

# Voice

error-voice-no-space = No hay suficiente espacio libre en el disco para instalar la voz.
error-voice-download = No se pudo descargar la voz. Revisa tu conexión o inténtalo más tarde.
error-voice-corrupt = Un archivo de voz no era el que Kumochi esperaba, así que no se usó.
error-voice-storage = Kumochi no pudo leer, escribir o eliminar sus archivos de voz.
error-voice-load = No se pudo iniciar la voz.
error-voice-runtime-missing = Esto necesita { voice-runtime-package } (guía en inglés). Instálalo e inténtalo de nuevo.
error-voice-model-path = La carpeta del modelo de voz pasa por un vínculo o una ubicación de red, o tiene permisos no seguros. Usa una carpeta local normal.
error-drawing-replacement-failed = No se pudo dibujar el reemplazo. Se quitaron tus dibujos anteriores.
error-drawing-not-returned = No llegó ningún dibujo.
error-screen-unavailable = La pantalla ya no está disponible, así que se detuvo este turno.
error-screen-picture-stopped = Kumochi ya no puede confirmar que este modelo pueda recibir capturas de pantalla, así que detuvo esta respuesta. Es posible que la captura de pantalla ya haya llegado al modelo.
error-screen-connection-changed = La conexión de Claude Code cambió durante esta respuesta, así que se detuvo. Es posible que la captura de pantalla ya haya llegado al modelo.
error-screen-display-changed = No se pudo incluir tu pantalla: el monitor cambió. No se envió nada.
error-screen-mirrored = No se pudo incluir tu pantalla: las capturas de pantalla aún no funcionan en una pantalla duplicada. No se envió nada.
error-screen-not-permitted = No se pudo incluir tu pantalla: macOS no permitió la captura de pantalla. No se envió nada.
error-voice-unavailable = La voz no se puede instalar, cargar ni quitar en este momento.
dismiss-one = Quitar uno…
dismiss-instructions = Apunta a un dibujo o una marca en pantalla y activa Quitar en el puntero, o elige uno de la lista de abajo.
dismiss-point = Quitar en el puntero
dismiss-card = Quitar dibujo { $words }
dismiss-titled = Quitar “{ "\u2068" }{ $words }{ "\u2069" }”
dismiss-mark = Quitar marca en pantalla { $words }
dismiss-choice-position = { $choice } { $position }
dismiss-place = ({ $place })
dismiss-place-more = { $first }, { $second }
dismiss-left = izquierda
dismiss-middle = centro
dismiss-right = derecha
dismiss-upper = arriba
dismiss-lower = abajo
dismiss-cancel = Cancelar
dismiss-checking = Comprobando qué hay en pantalla…
dismiss-unavailable = No hay ningún dibujo ni marca que se pueda quitar.
dismiss-moving = No se puede señalar mientras algo que Kumochi dibujó se mueve o cambia. Elígelo en la lista de abajo.
dismiss-changed = Lo que hay en pantalla cambió, así que no se quitó nada. Elige de nuevo en la lista de abajo.

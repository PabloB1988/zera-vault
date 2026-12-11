# Zera

> **Zera** (hebreo זרע, “semilla”) — tu bóveda de ideas que germinan.

Aplicación de escritorio para capturar y conectar ideas sueltas —prédicas, proyectos, aplicaciones o cualquier ocurrencia— sobre una bóveda local de archivos Markdown. Construida con Rust, `eframe` y `egui`. La interfaz puede ser oscura o clara y no depende de Obsidian.

## Funciones

- Abrir una bóveda local y recorrer sus notas `.md` de forma recursiva.
- Crear notas nuevas y notas diarias con plantilla.
- Editar, guardar con `Cmd/Ctrl+S` y buscar por título o contenido.
- Vista previa Markdown con enlaces `[[nota]]`, `[[nota|alias]]` y `[[nota#sección]]` clickeables.
- Panel de conexiones con enlaces salientes y backlinks; los enlaces rotos se marcan en rojo.
- Grafo central con zoom, desplazamiento y arrastre de nodos.
- Ventana flotante de IA conectada a cualquier API compatible con OpenAI. Por defecto usa OmniRoute y el modelo `auto/coding:free`.
- Plantillas con variables `{{titulo}}`, `{{fecha}}`, `{{dia}}`, `{{mes}}` y `{{anio}}`, y frontmatter YAML en las notas.
- Backup automático de la bóveda con Git local: historial, restauración de versiones y confirmación manual.
- La API key se guarda en el Llavero de macOS, nunca en el código ni en la configuración.

## Estructura

- `src/main.rs`: interfaz `eframe/egui`, estado de la aplicación y pegamento con la UI.
- `src/lib.rs`: librería `notes_core`.
- `src/model.rs`: tipos compartidos de notas y enlaces.
- `src/vault.rs`: recorrido de la bóveda, parseo de enlaces, frontmatter, plantillas y utilidades de fechas/nombres.
- `src/git.rs`: backup Git local (init, commit, historial y restauración).
- `src/ai.rs`: Llavero de macOS, llamada normal y streaming SSE a la API compatible con OpenAI.
- `server/`: servicio HTTP (API + PWA embebida) para acceder a la bóveda desde el teléfono.

La lógica de la bóveda no depende de `egui`, lo que permite reutilizarla en una futura versión web.

## Ejecutar

```bash
cargo run
```

Para una captura automática:

```bash
cargo run -- --screenshot /ruta/captura.png
```

El nombre visible y el identificador de persistencia son **Zera**. La configuración (bóveda, tema, tamaño de letra, base URL, modelo de IA y backup Git) se guarda en:

```text
~/Library/Application Support/Zera/app.ron
```

La carpeta anterior `Obsidian-Rebuilt/app.ron` se conservó como respaldo de la migración.

## Verificar

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

La integración de IA requiere una API key y conexión a internet. El botón **Probar** del panel valida la configuración; **Sugerir conexiones** analiza la nota actual y propone vínculos.

Las dos pruebas `omniroute_call_smoke_test` y `omniroute_stream_smoke_test` están marcadas como `ignored`: hacen llamadas reales a OmniRoute, necesitan una clave y consumen cuota. Para ejecutarlas de forma explícita:

```bash
OMNI_TEST_KEY=... cargo test omniroute_call_smoke_test -- --ignored
cargo test omniroute_stream_smoke_test -- --ignored
```

## Fase 1: captura y organización

- Captura rápida con `Cmd/Ctrl+K`: abre el cuadro con el cursor listo para escribir.
- `Cmd/Ctrl+Enter` guarda la captura; la primera línea se usa como título y el resto como cuerpo, sin duplicar texto.
- Crear carpetas desde la barra lateral.
- Renombrar y eliminar notas con clic derecho en la lista; al renombrar se guardan antes los cambios pendientes.
- Etiquetas `#tag` detectadas automáticamente y filtro por etiqueta.
- Búsqueda por nombre y contenido, con conteo de resultados.
- Nota diaria con plantilla de ideas, conexiones y próximo paso.

## Fase 2: conexiones

- El asistente de IA es una ventana flotante que se abre y cierra con **✨ Asistente IA**; ya no ocupa un panel fijo.
- Al escribir `[[` en el editor aparece una barra de notas para insertar un enlace con un clic.
- El panel **Conexiones** muestra enlaces salientes, backlinks y menciones sin enlace (notas que nombran el título pero no lo enlazan).
- Al pasar el mouse por un enlace del editor o por un enlace saliente se muestra un resumen de la nota destino.

## Fase 3: IA útil

- La IA recibe contexto relevante: nota actual, etiquetas, backlinks, notas relacionadas y menciones, no solo una lista de títulos.
- Las respuestas con `[[enlaces]]` se convierten en botones **+ [[Nota]]** para insertarlos en la nota actual.
- La inserción respeta el cursor, agrega espacios cuando hace falta y actualiza las conexiones al instante.
- **Guardar como nota** crea una nota nueva con la respuesta.
- **Añadir a la nota** agrega la respuesta al final de la nota actual bajo `## Sugerencia IA`.
- La IA nunca modifica la nota por sí sola: tú decides insertar enlaces, guardar como nota o añadir a la nota actual.
- La respuesta llega en streaming cuando el proveedor lo soporta; si no, se acepta una respuesta JSON normal.
- Botón **Detener** para cancelar una consulta en curso.

## Fase 3: ajustes y apariencia

- Pestaña **Ajustes** en la barra lateral.
- Tema **Oscuro** o **Claro**; el grafo adapta sus colores.
- Tamaño de letra ajustable entre 10 y 22 puntos, aplicado al instante.
- Configuración de IA reutilizable: API key, Llavero, Base URL, modelo y botón **Probar**.
- El tema y el tamaño de letra se guardan al cerrar la aplicación.

## Autoguardado y cierre

- Los cambios se guardan automáticamente 1,5 segundos después de dejar de editar.
- Al cerrar la ventana se guarda la nota pendiente; si el guardado falla, el cierre se cancela para no perder texto.
- **Ajustes** y la ventana de IA tienen desplazamiento propio cuando el contenido no cabe, incluso con letra grande.

## Fase 4: agilidad

- Paleta de comandos con `Cmd/Ctrl+P` (o el botón **⌕ Comandos**): crear nota, diaria, captura rápida, abrir grafo, alternar vista previa, guardar, cambiar de pestaña, abrir/cerrar IA, renombrar, eliminar y abrir bóveda.
- Al renombrar una nota se actualizan los `[[enlaces]]` en todas las notas de la bóveda, conservando alias y secciones (`[[Nota#Sección|alias]]`).
- Los enlaces con sección (`[[Nota#Sección]]`) abren la nota y colocan el cursor en ese encabezado.

## Fase 4b: foco y correcciones con IA

- El grafo puede filtrarse por **Todas**, **Vecindario** (nota actual + enlaces salientes + backlinks), etiqueta `#tag` o carpeta. El filtro se aplica al ajustar y al hacer clic en los nodos.
- Hay un botón flotante **✨ IA** abajo a la derecha para abrir o cerrar el asistente sin buscar en la barra lateral.
- El botón **🛠 Mejorar nota** pide a la IA un título y etiquetas para la nota actual.
- Los botones **🏷 Etiquetas** y **✎ Título** permiten pedir solo una de las dos correcciones.
- Las propuestas aparecen en **Correcciones propuestas**: **Aplicar etiquetas** reemplaza o agrega la línea `tags:`, y **Aplicar titulo** renombra el archivo actualizando los enlaces de toda la bóveda.
- La IA solo propone: nada se escribe en la nota hasta que confirmes con los botones de aplicación.

## Fase 5: estructura y respaldo

### Plantillas y frontmatter

- La primera vez que abres una bóveda se crean plantillas en `.zera/templates` (carpeta oculta, no aparece como nota): **Predica**, **Proyecto** y **Nota rápida**.
- Selecciona una plantilla en la barra lateral y la próxima nota (o la nota creada con **Crear**) se genera con su contenido. La nota diaria usa una plantilla cuyo nombre contenga «diar» si existe.
- Las variables `{{titulo}}`, `{{fecha}}`, `{{dia}}`, `{{mes}}` y `{{anio}}` se sustituyen al crear; las desconocidas se dejan vacías.
- El frontmatter YAML entre `---` se interpreta: sus campos se muestran arriba en la vista previa y el cuerpo se renderiza sin el bloque.
- **Aplicar etiquetas** escribe dentro del frontmatter cuando la nota lo tiene; si no, mantiene la línea `tags:`.

### Backup Git

- En **Ajustes → Backup Git** puedes activar el guardado automático, elegir el intervalo (1–1440 minutos) e iniciar el repositorio.
- Git usa una identidad local (`Zera <zera@local>`), sin depender de tu configuración global.
- Se confirman automáticamente los cambios al guardar, crear, renombrar o eliminar notas, y al aplicar etiquetas con IA; el intervalo evita confirmaciones excesivas.
- **Guardar ahora** genera un backup manual; **Ver historial** (o `Cmd/Ctrl+P` → *Ver historial Git*) muestra los commits con sus archivos.
- **Restaurar** recupera una versión anterior como una nota nueva (`nombre-hash.md`), sin sobrescribir la nota actual.
- Toda la historia vive en `.git` dentro de la bóveda; no se envía a ningún servidor.

## Fase 7a: servicio API

`server/` contiene `zera-server`, un servicio HTTP (Axum) que expone la misma bóveda para clientes web y móviles.

- Configuración por variables de entorno: `ZERA_VAULT` (ruta de la bóveda), `ZERA_AUTH_TOKEN` (token Bearer) y `ZERA_BIND` (por defecto `127.0.0.1:3000`).
- Todas las rutas `/api/*`, salvo `/api/health`, exigen `Authorization: Bearer <token>`; la comparación es de tiempo constante.
- Endpoints: listar y crear notas (`GET`/`POST /api/notes`), leer, guardar y borrar (`GET`/`PUT`/`DELETE /api/notes/{ruta}`), buscar (`POST /api/search`) y Git (`GET /api/git/log`, `POST /api/git/commit`).
- Las rutas se validan contra la raíz de la bóveda: se rechazan absolutas, `..` y enlaces simbólicos que salgan de ella.
- Ejecutar en local: `cd server && cargo run`. Para probar: `curl -H "Authorization: Bearer …" http://127.0.0.1:3000/api/notes`.
- Pruebas: `cd server && cargo test` (incluye validación de rutas, lectura/escritura, autenticación y assets embebidos).

## Fase 7b: PWA y proxy de IA

- La PWA está embebida en el binario (`include_str!`): abre `http://<servidor>/` y funciona como app instalable (manifest y service worker).
- La interfaz permite entrar con el token, buscar y crear notas, editar y guardar, borrar, hacer commit Git, ver el historial y preguntar a la IA.
- `POST /api/ai` recibe `{ "prompt": "…", "model"?: "…" }` y consulta OmniRoute en el servidor. La API key **nunca** viaja al navegador: se lee de `OMNIROUTE_API_KEY`.
- Variables nuevas: `OMNIROUTE_API_KEY` (obligatoria para `/api/ai`), `OMNIROUTE_BASE_URL` (por defecto el endpoint del VPS) y `OMNIROUTE_MODEL` (por defecto `auto/coding:free`).
- Sin clave, `/api/ai` responde `503`; sin token, `401`; con `prompt` vacío, `400`.
- El service worker guarda solo la interfaz (`/`, CSS, JS, manifest); las notas siempre se leen de la API y no se guardan en caché.

## Fase 7c: captura rápida y clasificación

- `POST /api/capture` recibe `{ "content": "…" }`: guarda la nota suelta y usa OmniRoute para proponer título, carpeta y etiquetas libres. Aplica el resultado al frontmatter (`title`, `carpeta`, `tags`) y coloca el archivo en esa carpeta.
- Si la IA falla o no devuelve JSON válido, la nota se guarda igual en `inbox/` con la etiqueta `inbox` (`classified: false`). La respuesta incluye `path`, `folder`, `tags` y `classified`.
- `POST /api/reclassify` recibe `{ "path": "…", "tags": [ … ], "folder": "…" }`: reemplaza etiquetas, actualiza `carpeta` y mueve el archivo si cambió de carpeta. Devuelve la nueva ruta.
- La PWA tiene dos pestañas: **Capturar** (área de texto + «Guardar y clasificar», también ⌘/Ctrl+Enter) y **Revisar** (lista con etiquetas, editor, campos de carpeta/etiquetas y botón «Reclasificar»).
- El service worker pasó a `zera-shell-v2` para que los teléfonos recojan la interfaz nueva.

### Sincronización con la app de escritorio

- La app de escritorio tiene un botón **Sincronizar desde VPS** en Ajustes → Backup Git (y el comando «Sincronizar desde VPS» en la paleta ⌘/Ctrl+P).
- Usa `rsync` sobre SSH con `~/.ssh/oracle_vps` y trae las notas del volumen `/vault` del servidor a la bóveda local. No borra notas locales y omite `.git` y `.zera`.
- Al terminar actualiza la lista y el grafo; el estado se muestra en la barra. Si hay cambios sin guardar, primero los guarda.
- Para que las notas del teléfono aparezcan en el grafo, abre la app de escritorio y pulsa ese botón.

@139@

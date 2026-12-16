# jaque

Lichess en la terminal: entras con tu cuenta, buscas rival, juegas contra Stockfish o retas a un amigo. El tablero se dibuja en pixel art cuando hay sitio, y si no, con símbolos o letras.

Hecho como rymus: un solo loop recibe mensajes (teclas, mouse, las líneas que manda Lichess, las respuestas de lo que es lento) y solo se redibujan las líneas que cambian.

## Instalar

**Un Mac con Apple silicon:** descarga el último archivo de [Releases](https://github.com/Skryensya/jaque/releases).

```sh
tar -xzf jaque-v*-aarch64-apple-darwin.tar.gz
cd jaque-v*-aarch64-apple-darwin
xattr -d com.apple.quarantine jaque 2>/dev/null   # el binario no está firmado
./jaque
```

**Desde el código** (cualquier Mac o Linux, con Rust):

```sh
git clone https://github.com/Skryensya/jaque.git
cd jaque
cargo install --path .
```

Para el tablero de análisis conviene tener Stockfish (`brew install stockfish`); sin él, jaque usa la evaluación en la nube de Lichess.

La primera vez, `⏎` abre Lichess en el navegador, das permiso a jaque y vuelves. El token se guarda en `~/.jaque/token` (solo tú puedes leerlo). Otras formas de entrar: `jaque --token lip_…` o `LICHESS_TOKEN=… jaque`. Para salir: `jaque logout`, o Config → Salir de la cuenta, que además revoca el token.

Lo que falla queda en `~/.jaque/errors.log`, una línea por error.

## Qué hace

- **Buscar rival**: partidas rápidas (desde 5+5, 6+3 y 8+0, las más rápidas que Lichess cuenta como rápidas) y clásicas (Lichess no deja que las apps busquen partidas bala o relámpago), con puntos o amistosas.
- **A tu medida**: contra Stockfish (nivel 1 a 8) o retando a un amigo, con cualquier reloj desde relámpago (1+3 y 2+2 son los más rápidos: Lichess no deja jugar bala desde apps), y eliges si juegas con blancas, con negras o al azar.
- **Tus partidas y retos**: las partidas en curso (primero las que te toca jugar), los retos que te llegan (`⏎` acepta, `x` rechaza) y tus puntuaciones.
- **Jugar con notación** (lo normal): en la partida siempre hay un campo abierto. Escribes `e4`, `Nf3`, `O-O`, `exd5`, `e8=Q` o `e2e4` y `⏎`; `Tab` completa. Mientras escribes, el tablero marca qué piezas pueden hacer esa jugada y adónde irían (`N` marca los caballos, `e2` lo que sale de e2). Una jugada a medias como `e8` pregunta en qué coronar. Si no es tu turno, lo que escribes queda como premove. Los comandos van con `Ctrl` y una letra (`^f` girar, `^v` vista, `^d` tablas, `^x` rechazar, `^t` deshacer, `^r` rendirse, `^a` abortar, `^o` Lichess) o con `:` (`:tablas`, `:rendirse`, `:girar`…, que también se completan).
- **Premoves, como en Lichess**: durante el turno del rival eliges una pieza y su destino (clic, cursor o escribiéndola). Los destinos van según cómo se mueve la pieza, aunque haya algo en medio, porque puede que ya no esté. La premove se marca en azul y se juega en cuanto el rival mueve, si es legal; si no, se cancela. Los peones coronan en dama, y `Esc` o clic derecho la borran.
- **Otras entradas** (Config → Entrada): *cursor* (flechas o `hjkl` y `⏎`, una letra por comando, `/` para escribir) o *mixta* (escribes y además mueves el cursor). El mouse funciona siempre.
- **Notación** (Config → Notación): inglesa (`Nf3`), española (`Cf3`: **R**ey, **D**ama, **T**orre, **A**lfil, **C**aballo) o figuras (`♞f3`). Se aplica a lo que escribes y a lo que lees.
- **Vista 3D** (`^v`, o Config → Vista): el tablero en perspectiva, con su grosor, las piezas de pie y su sombra, y las jugadas que se deslizan. `[` `]` lo giran y `{` `}` lo inclinan, con animación, y `^f` le da media vuelta. Con piezas en *dibujo* se ve en pixel art; con *símbolos* o *letras*, todo en ASCII. Un clic en una casilla también funciona en 3D.
- **La partida**: relojes en números grandes, el material ganado y las jugadas, que puedes repasar (`← →` con notación, `⇧← ⇧→` siempre). Tablas, deshacer, rendirse (pregunta antes), abortar y reclamar la victoria si el rival se fue.
- **Gráficos de verdad** (Config → Gráficos): en Ghostty, kitty o WezTerm el tablero es una imagen en pixel art, plana o en 3D. Se dibuja a 16 pixeles por casilla y se amplía en bloques nítidos. Las piezas llevan contorno, brillo y sombra; el jaque se marca con un halo en bandas y el cursor como un marco de un pixel. Las coordenadas siguen siendo texto y los modales quedan encima. En otras terminales se dibuja con caracteres, con los mismos sprites.
- **Chat**: los últimos mensajes se ven en el panel; `^e` (o `m` con cursor) abre el chat con su historial, y `:chat hola` escribe sin abrirlo.
- **Historial** (pestaña 3): tus partidas con el rival, el resultado, los puntos ganados o perdidos, la apertura, el reloj y la fecha. `⏎` abre una en el análisis y `o` la abre en Lichess.
- **Tablero de análisis**: recorres la partida con `← →`, juegas tus propias variantes (con clic, cursor o notación) y `r` o `:volver` regresan a la partida. El motor no corre solo: `s` (o `^s`) lo enciende y muestra la barra de evaluación, la cifra en grande, las tres mejores líneas y la mejor jugada en azul. La evaluación viene de Stockfish en tu equipo (`brew install stockfish`) o, si no lo tienes, de la nube de Lichess. `:fen …` analiza cualquier posición. Una partida en curso no se puede analizar: se abre al terminar (`a` o `^y`).
- **Análisis del ordenador**: `a` (o `^a`, `:analizar`) pasa Stockfish por toda la partida, una sola vez, y te la cuenta como Lichess. Marca cada jugada como `?!` imprecisión, `?` error o `??` error grave, con los colores de Lichess, y dice cuál era la mejor («Error grave. Lo mejor era Nf3.»). También da la precisión y la pérdida media de cada jugador, la evaluación en cada posición y un gráfico de ventaja. Si la partida ya se había analizado en Lichess, su análisis llega con el historial.
- **Retos**: el ejercicio del día de Lichess y otros al azar, desde *Entrenar* en Inicio. Juegas tus jugadas y el rival responde solo. Si te equivocas, la jugada se deshace y pruebas otra; cualquier mate vale. `^p` da una pista (primero la pieza y luego la jugada), `^g` muestra la solución y `^n` trae otro reto. El motor se enciende cuando terminas y `← →` repasan la partida de donde salió. Inicio muestra cómo te fue con los retos de hoy.
- **Avisos**: si la ventana no está al frente, una notificación de macOS te avisa cuando te toca, cuando empieza o termina una partida y cuando alguien te reta. El título de la ventana dice «te toca».
- **Config**: la entrada, la notación, la vista, el estilo de las piezas, los colores del tablero, el tamaño, las coordenadas, los relojes, el modo claro u oscuro, el color de acento y los bordes.

`?` muestra todas las teclas. `1`–`6` cambian de pestaña. `Cmd Shift R` (en Ghostty y kitty) reinicia jaque, por ejemplo para cargar una versión nueva, y vuelve a la misma pestaña: la partida abierta, el análisis en la misma jugada o el historial en la misma partida.

## Dónde está cada cosa

```
src/
├── main.rs     arranque, la terminal, el loop principal
├── app.rs      el estado, las teclas, el mouse, lo que pasa con cada mensaje
├── render.rs   la pantalla entera como un string
├── board.rs    el tablero: piezas dibujadas, símbolos o letras, a cualquier tamaño
├── pieces.rs   las piezas en pixel art (8×8 y 16×16), ampliadas en bloques
├── image.rs    el tablero como imagen (PNG por el protocolo de kitty), en Ghostty, kitty y WezTerm
├── analysis.rs el tablero de análisis: la línea de jugadas, tus variantes, la evaluación
├── review.rs   el análisis del ordenador: cada jugada juzgada como en Lichess, precisión, gráfico
├── puzzle.rs   los retos de Lichess: el del día y al azar, resueltos en el tablero de análisis
├── engine.rs   Stockfish en tu equipo, por UCI
├── view3d.rs   el tablero en 3D: una cámara que gira a su alrededor, en color o en ASCII
├── game.rs     una partida: jugadas, posiciones, relojes, cómo terminó
├── lichess.rs  la API de Lichess y sus streams
├── auth.rs     entrar con Lichess (OAuth PKCE, sin registrar ninguna app)
├── store.rs    el token y la configuración, en ~/.jaque
└── ui.rs       marcos, pestañas, teclas, modales, anchos de texto
```

## Tests

```sh
cargo test
```

Sin red. Comprueban, entre otras cosas, que todas las vistas llenan la pantalla exactamente en varios tamaños. `JAQUE_DUMP=dir cargo test dump -- --ignored` guarda algunas pantallas en ANSI para verlas.

# El planeta de hexágonos

El mundo es una esfera dividida con la rejilla H3 en resolución 7: unos 98,8 millones de
hexágonos. En el juego cada uno representa unos 100 km. Cada ciudad ocupa uno.

## Cómo probarlo

```sh
./scripts/build-client3d.sh   # Windows: .\scripts\build-client3d.ps1
cargo run --release -p server # http://localhost:8080
```

Dentro de una ciudad, pulsa **M** (o el botón *Planeta*), o aleja la cámara del todo.
- Arrastra o usa WASD para moverte por el globo, la rueda para acercarte o alejarte y el
  botón derecho para girar.
- Al acercarte del todo a una ciudad entras en ella; también se entra con un clic en su
  hexágono, en su nombre o en la lista de la derecha.
- Los hexágonos claros son los que se pueden fundar. Con un clic sale el panel para fundar
  ahí una ciudad nueva; el servidor la crea como pueblo y entras en ella.

## Qué hay

- **Planeta procedural** (`crates/protocol/src/planet.rs`). Tierra y mar salen de un ruido 3D
  sobre la esfera, a partir de la semilla del mundo: continentes de miles de km con costas,
  islas y lagos a la escala de unos pocos hexágonos. Ronda el 50 % de tierra. Servidor y
  cliente lo calculan igual, así que un hexágono vacío no ocupa nada en disco ni en la red:
  solo viaja la semilla y la lista de ciudades.
- **Ciudades en hexágonos reales.** Las primeras se colocan juntas alrededor de un hexágono
  de tierra rodeado de tierra. Cada ciudad tiene nombre (sale del hexágono).
- **Vecinas por cercanía.** Dos ciudades a 2 hexágonos o menos son vecinas: las une la
  carretera y comparten mercado de trabajo y servicios. Antes eran un anillo fijo.
- **Fundar ciudades.** Se puede fundar en tierra, en un hexágono libre a 2 hexágonos o
  menos de una ciudad que ya existe (las regiones se abren poco a poco alrededor de lo
  habitado). Los 12 pentágonos de la esfera quedan como zonas especiales sin construir.
  La ciudad nueva va al worker con menos ciudades y sus vecinas la ven al momento. El dinero
  y la población que trae entran en el libro contable, que sigue cuadrando (test
  `found_a_city_next_to_the_others`).
- **Vista del planeta en el cliente** (`crates/client3d/src/planet_view.rs`), con niveles de
  detalle que usan la propia rejilla H3: de cerca los hexágonos de resolución 7 con su
  borde (ciudades en naranja, los que se pueden fundar en claro, los cerrados más oscuros y
  el agua en azul) y de lejos hexágonos de resolución 5, 3 y 2 hasta ver el globo entero.
  Cada ciudad es una columna con su nombre y habitantes.

![Región: las ciudades y los hexágonos donde se puede fundar](captura-planeta-region.png)

![Fundar una ciudad](captura-planeta-fundar.png)

![El globo](captura-planeta-globo.png)

## Guardar el mundo

El servidor guarda todo el mundo (semilla del planeta, reloj, ciudades con sus ciudadanos,
mensajes y traslados en camino) en `mundo.bin` cada hora de juego y al pulsar Ctrl+C, y lo carga
al arrancar. Escribe primero `mundo.bin.tmp` y lo renombra, así un corte no deja el fichero a
medias. Al cargar, las ciudades se reparten entre los workers que haya, aunque sean otro número
que al guardar; el test `save_and_load_continue_the_same_world` comprueba que el mundo cargado
sigue exactamente igual que el original.

## Cuentas de jugador

Se entra escribiendo un nombre (arriba a la derecha). El servidor crea la cuenta y da una
clave aleatoria de 128 bits que el navegador guarda en `localStorage`, así que al recargar se
vuelve a entrar solo. Todavía no hay contraseña: la cuenta vive en ese navegador.

- Cada ciudad tiene como mucho un dueño, y solo él construye, derriba o cambia impuestos;
  el servidor rechaza las órdenes de los demás. Los demás la miran (la barra solo deja
  "Mirar" y "Planeta").
- Un jugador gobierna una ciudad (`accounts::MAX_CITIES`): la funda en el planeta o se
  queda una sin dueño con el botón "Quedármela".
- Las cuentas se guardan en `mundo.bin` junto al mundo; un `mundo.bin` anterior se carga
  con todas las ciudades sin dueño.
- Se guarda la última vez que entró cada jugador, para el abandono de ciudades.

## Terreno desde el planeta

El terreno de cada ciudad sale del hexágono del planeta donde está
(`protocol::terrain::Landscape::of_cell`):

- **Costa:** si alguno de los 6 hexágonos de alrededor es mar, la ciudad tiene mar con
  playa. Con 1-2 vecinos de mar la orilla queda a un 82 % del mapa; con 3 o más, a la
  mitad y sin río. El mapa se orienta siempre con la entrada al oeste, así que el mar
  queda al este y el pueblo inicial siempre está tierra adentro (a 1,1 km o más del agua).
- **Colinas:** su altura depende de la altura del hexágono en el planeta (×0,45 en
  llanura hasta ×2,2 en montaña; la costa nunca pasa de ×1).
- **Río:** en unas 3 de cada 4 ciudades de interior y 2 de cada 3 de costa.

El paisaje se guarda en el snapshot de la ciudad, así que el terreno de una ciudad no
cambia nunca aunque cambie la fórmula; las ciudades guardadas antes de este cambio
conservan el terreno de siempre (colinas ×1 y río). El mensaje `Layout` manda el
`Terrain` entero (semilla, relieve y paisaje).

## Pendiente

- Ciudades abandonadas que se vacían y dejan el hexágono libre.
- Trenes, aeropuertos y puertos entre hexágonos.

# Jugar: construir en 3D (calles libres y cliente Bevy)

Primer hito jugable. Cada ciudad empieza como un pueblo de unos 10 vecinos y crece con lo que
construye el jugador desde el navegador, en 3D. El servidor sigue siendo el único que decide.

![Calles rectas y curvas](captura-3d-calles-curvas.png)

## Cómo probarlo

```sh
# una vez
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130

./scripts/build-client3d.sh        # Linux/macOS
.\scripts\build-client3d.ps1       # Windows (PowerShell)

cargo run --release -p server      # y abrir http://localhost:8080
```

`--big` arranca con las ciudades grandes en rejilla del paso 4, en vez de pueblos.
La vista 2D anterior sigue en http://localhost:8080/2d.html (útil para depurar).

**Controles:** botón derecho o Q/E para girar, rueda para acercar, WASD o arrastrar (en modo
Mirar) para moverse. Herramientas con la barra de abajo o las teclas 1-8: Mirar, Calle (10 €/m),
Avenida (20 €/m), Curva (clic inicio, clic punto de curva, clic final), Viviendas, Comercio,
Oficinas (arrastrar para pintar solares) y Colegio (50.000 €, un clic). Las calles se
encadenan como en Skylines: la siguiente empieza donde acabó la anterior. Esc cancela, Ctrl
desactiva el enganche.

## Qué hay en el servidor

- **Red de calles libre.** Un grafo de cruces con posición en metros y tramos curvos (Bézier
  cuadrática). Una calle nueva se engancha a cruces o tramos cercanos (8 m) y, donde corta otra
  calle, crea un cruce y parte los tramos. La rejilla de las ciudades grandes es solo un caso
  particular del mismo grafo.
- **Rutas.** La misma CCH de antes, ahora sobre cualquier red: el orden sale de una disección
  anidada geométrica (partir por la mediana del eje largo). Se rehace la estructura al cambiar
  la forma de la red; el tráfico se sigue aplicando solo con personalización.
- **Puertas, no cruces.** Cada edificio da a un tramo de calle en una posición concreta. Un
  viaje prueba a salir por cada extremo del tramo de origen y a entrar por cada extremo del de
  destino, y se queda la combinación más rápida. Si los dos están en el mismo tramo, va directo.
- **Solares como en Skylines.** Al construir una calle aparecen solares de 20 m a ambos lados,
  mirando a la calle. Si una calle nueva pasa por encima de un solar vacío, se anula; si pasa
  por encima de un edificio, la orden se rechaza.
- **Crecimiento real.** Zonificar es gratis (lo construyen inversores de fuera); el colegio lo
  paga la ciudad. Las obras van aceleradas (viviendas 30 min de juego, comercio y oficinas
  45 min, colegio 1 h). Cada 15 min de juego llegan inmigrantes solo si hay vivienda libre y al
  menos un puesto libre para un adulto, y los residentes sin trabajo o sin colegio buscan uno.
- **Libro contable.** El dinero que entra o sale del mundo (subvención inicial, ahorros de los
  inmigrantes, capital de empresas nuevas, pagos de obras) se apunta aparte, así que el libro
  sigue cuadrando: `dinero total − dinero externo` no cambia nunca.
- **Determinismo.** Las órdenes se aplican entre pasos. El test
  `small_cities_grow_with_what_is_built` construye calles, curvas y zonas, simula un día y
  comprueba que da el mismo mundo con 1 o 2 workers y tras mover la ciudad de worker.

## Qué hay en el cliente (`crates/client3d`)

- Bevy 0.20 compilado a wasm, con WebGL2 (funciona en cualquier navegador moderno).
- Calles como mallas generadas a lo largo de cada curva (acera, calzada, línea central en
  avenidas) y discos en los cruces. Coches que siguen las curvas desde la puerta de salida
  hasta la de llegada, circulando por la derecha.
- La interfaz (panel, barra de herramientas, avisos) es HTML con `web/theme.css`.

### Cambiar el arte sin tocar código

Todo lo visible sale de [`web/assets/catalog.json`](../web/assets/catalog.json):

| Entrada | Qué es |
| --- | --- |
| `buildings.residential` / `shop` / `office` / `school` / `gateway` | Variantes de cada tipo de edificio. Cada solar elige una fija. |
| `construction` | Edificio en obras |
| `empty_lot` | Solar libre (solo se ve con las herramientas de zona) |
| `roads.local` / `roads.avenue` | Ancho y colores de calzada, aceras y línea central |
| `vehicles` | Variantes de coche |
| `street_props` | Decoración a lo largo de las aceras (farolas, papeleras...), una cada `every_m` metros |
| `terrain` | Colores del suelo |

Cada entrada es una caja de relleno (`box`, `color`) o un modelo: pon
`"model": "models/mi_casa.glb#Scene0"` y deja el fichero en `web/assets/models/`. Los modelos
deben mirar hacia +Z (la fachada hacia la calle); si no, `yaw_deg` lo corrige, y `scale`
ajusta el tamaño. El catálogo se lee al cargar la página: no hace falta recompilar.

Los iconos de la barra son `<img>` en `web/index.html` (ahora vacíos) y los colores del panel
están en `web/theme.css`.

## Números

- El cliente pesa 32 MB de wasm (7,7 MB comprimido con gzip, que es lo que manda el servidor).
- Ciudad grande de prueba (`--big`, 16.000 habitantes): ~200 coches a la vez en hora punta,
  fluido en un navegador normal. En la máquina de pruebas sin GPU (render por software) también
  funciona, más lento.
- Bench de una ciudad de 200.000 habitantes tras el cambio de red: 0,017 % de un núcleo, sin
  cambios apreciables.

![Pintar zonas](captura-3d-zonas.png)

![Ciudad grande en 3D](captura-3d-ciudad-grande.png)

## Pendiente

- Herramienta de rejilla (varias calles paralelas de una vez) y demoler.
- Calles con desnivel y puentes; terreno con relieve.
- Malla de calle a partir de un modelo del catálogo (ahora el perfil son colores).
- Mercado de trabajo entre ciudades vecinas para los inmigrantes (ahora solo buscan en su ciudad).
- Mandar solo los cambios del plano en vez del plano entero.

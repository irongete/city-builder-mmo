# City Builder MMO

City builder web multijugador masivo en Rust. Toda la simulación vive en el servidor: cada
ciudadano es una persona real con casa, trabajo o colegio y dinero concretos.

Diseño técnico: ver el documento "City Builder MMO: diseño técnico" del proyecto.

## Jugar en el navegador (3D)

```sh
# una vez
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130
# compilar el cliente 3D y arrancar el servidor (necesita Node.js)
npm run start                        # npm run start -- --big para la ciudad grande
```

`npm run start` hace lo mismo que `./scripts/build-client3d.sh` (en Windows
`.\scripts\build-client3d.ps1`) seguido de `cargo run --release -p server`. `npm run build`
solo compila el cliente.

El mundo se guarda en `mundo.bin` (cada hora de juego y al cerrar con Ctrl+C) y se carga al
arrancar. `npm run start -- --nuevo` empieza un mundo nuevo; `--mundo <ruta>` usa otro fichero.

Para construir hay que entrar con un nombre (arriba a la derecha) y quedarse una ciudad sin
dueño o fundar una en el planeta. Las ciudades de otros jugadores solo se miran.

Y abrir http://localhost:8080. Cada ciudad empieza como un pueblo y crece con lo que construyes:
calles rectas y curvas, zonas y colegios. Todo el arte se cambia en `web/assets/catalog.json`.
Más en [docs/resultados-jugar-3d.md](docs/resultados-jugar-3d.md).

## Publicar

El juego está en <https://irongete.com/city-builder-mmo/>. Para subir una versión nueva, ver
[docs/despliegue.md](docs/despliegue.md).

## Medir el rendimiento

Las builds de desarrollo miden cada bloque de la simulación y lo exponen en
http://localhost:8080/metrics. Con Docker, `docker compose up -d` en `observabilidad/` arranca
Prometheus y Grafana (http://localhost:3000) con el panel ya hecho. Producción, sin medidas:
`npm run start -- --produccion`. Más en [observabilidad/README.md](observabilidad/README.md).

## Estado

- Paso 2: **prototipo de un worker** que simula una ciudad (un hexágono).
  Resultados en [docs/resultados-paso2.md](docs/resultados-paso2.md).
- Paso 3: **varias ciudades en varios workers**, con viajes entre ellas y migración en caliente.
  Resultados en [docs/resultados-paso3.md](docs/resultados-paso3.md).
- Paso 4: **servidor en tiempo real y cliente web** en Rust/wasm, y reparto de ciudades por carga.
  Detalles en [docs/resultados-paso4.md](docs/resultados-paso4.md).
- Jugar: **construir en 3D** con calles libres (curvas, cruces automáticos), solares, obras,
  inmigración real y cliente Bevy. Detalles en [docs/resultados-jugar-3d.md](docs/resultados-jugar-3d.md).

## Estructura

| Ruta | Qué contiene |
| --- | --- |
| `crates/sim-core` | Núcleo: ciudad en columnas, rueda de eventos, rutinas, rutas (CCH), snapshot, mundo con workers |
| `crates/bench` | Binarios de medida: `bench` (una ciudad), `world` (varias ciudades y workers), `balance` (reparto por carga), `routes` (rutas) |
| `crates/protocol` | Mensajes entre servidor y cliente, compartidos por ambos |
| `crates/server` | Servidor de juego: mundo en tiempo real + WebSocket + ficheros del cliente |
| `crates/client3d` | Cliente 3D (Bevy → wasm); se compila en `web/pkg3d` con `scripts/build-client3d.sh` |
| `crates/client` | Vista 2D de depuración (Rust → wasm); compilada en `web/pkg`, en `/2d.html` |
| `observabilidad/` | Prometheus + Grafana (Docker) con el panel de rendimiento de la simulación |
| `web/` | Páginas del cliente, tema (`theme.css`) y catálogo de arte (`assets/catalog.json`) |

## Uso

```sh
cargo test --release
# ciudadanos, días de juego, minutos entre refrescos de tráfico
cargo run --release -p bench -- 1000000 2 15
# progreso hora a hora
PROGRESS=1 cargo run --release -p bench -- 200000 1 15
# ciudades, ciudadanos por ciudad, workers, días
cargo run --release -p bench --bin world -- 8 200000 4 2
```

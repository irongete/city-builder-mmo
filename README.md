# City Builder MMO

City builder web multijugador masivo en Rust. Toda la simulación vive en el servidor: cada
ciudadano es una persona real con casa, trabajo o colegio y dinero concretos.

Diseño técnico: ver el documento "City Builder MMO: diseño técnico" del proyecto.

## Estado

- Paso 2: **prototipo de un worker** que simula una ciudad (un hexágono).
  Resultados en [docs/resultados-paso2.md](docs/resultados-paso2.md).
- Paso 3: **varias ciudades en varios workers**, con viajes entre ellas y migración en caliente.
  Resultados en [docs/resultados-paso3.md](docs/resultados-paso3.md).

## Estructura

| Ruta | Qué contiene |
| --- | --- |
| `crates/sim-core` | Núcleo: ciudad en columnas, rueda de eventos, rutinas, rutas (CCH), snapshot, mundo con workers |
| `crates/bench` | Binarios de medida: `bench` (una ciudad) y `world` (varias ciudades y workers) |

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

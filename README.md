# City Builder MMO

City builder web multijugador masivo en Rust. Toda la simulación vive en el servidor: cada
ciudadano es una persona real con casa, trabajo o colegio y dinero concretos.

Diseño técnico: ver el documento "City Builder MMO: diseño técnico" del proyecto.

## Estado

Paso 2 del plan: **prototipo de un worker sin gráficos** que simula una ciudad (un hexágono).
Resultados medidos en [docs/resultados-paso2.md](docs/resultados-paso2.md).

## Estructura

| Ruta | Qué contiene |
| --- | --- |
| `crates/sim-core` | Núcleo: ciudad en columnas, rueda de eventos, rutinas, rutas (CCH), snapshot |
| `crates/bench` | Binario que genera una ciudad, la simula y mide todo |

## Uso

```sh
cargo test --release
# ciudadanos, días de juego, minutos entre refrescos de tráfico
cargo run --release -p bench -- 1000000 2 15
# progreso hora a hora
PROGRESS=1 cargo run --release -p bench -- 200000 1 15
```

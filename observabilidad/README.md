# Medir el rendimiento de la simulación

En las builds de desarrollo el servidor mide cada bloque de la simulación y lo expone en
`http://localhost:8080/metrics` (formato Prometheus). En producción no existe nada de esto:
el código de medida ni se compila.

## Arrancar

1. El juego, como siempre: `npm run start` (build de desarrollo, con métricas).
2. Prometheus y Grafana (necesita Docker Desktop): en esta carpeta, `docker compose up -d`.
3. Abre <http://localhost:3000>: entra directo al panel **Simulación · rendimiento**.

Prometheus queda en <http://localhost:9090> y guarda 15 días. Para pararlos:
`docker compose down` (con `-v` borra también los datos).

![Panel de Grafana](../docs/captura-grafana-simulacion.png)

## Qué se mide

Cada bloque tiene un histograma `sim_medida_segundos{medida, padre}`. Los tiempos son
inclusivos (un bloque incluye a sus hijos) y `padre` dice dónde está cada uno:

- **servidor.ciclo**: un ciclo del hilo de simulación. Hijos: `mundo.paso`, `servidor.planos`,
  `servidor.viajes`, `servidor.estadisticas`, `servidor.abandonos`, `servidor.guardar`.
- **mundo.paso**: reparto de viajeros entre workers, espera a los workers, mercado de trabajo,
  ciudades vacías, rebalanceo y migraciones.
- **worker.paso** → **ciudad.paso** → `ciudad.entregar` y `ciudad.simular`.
- **ciudad.simular**: rueda de citas, `ciudad.eventos`, congestión, cierres, y cada tarea
  periódica (`ciudad.dia.*`, `ciudad.hora.*`, `ciudad.minuto.*`, `ciudad.crecimiento`).
- **ciudad.eventos**: un bloque por acción de ciudadano (`ciudad.evento.despertarse`, ...).
- Trabajo que cruza varias acciones (padre `ciudad.eventos:dentro`): `ciudad.rutas` (CCH),
  `ciudad.decidir_ocio`, `ciudad.buscar_tienda`, `ciudad.vida_noche`, `ciudad.instalarse`.
- Otras órdenes a los workers: informe, plano, mercado, guardar, soltar/adoptar ciudad.

Además: `sim_ciclo_uso_presupuesto` (fracción del tiempo real de un paso que se gasta en
simularlo; por encima de 1 no da abasto), `sim_ciclo_retraso_segundos`, CPU por ciudad y por
worker, eventos y residentes por ciudad.

En el panel, la variable **Padre** de arriba baja de nivel: elige `ciudad.simular` o
`ciudad.eventos` para ver sus hijos.

## Añadir un punto de medida

1. Añade una línea en la lista `medidas!` de `crates/sim-core/src/metrics.rs`
   (nombre con puntos, padre y descripción).
2. En el código: `let _m = metrics::medir(Medida::LoNuevo);` al principio del bloque.

Sin la feature `metricas`, `medir` devuelve un tipo vacío y el compilador lo borra.

## Coste

Medir cuesta ~20 ns por punto (dos lecturas del reloj y una suma en una tabla del hilo,
sin bloqueos). Con el benchmark de 200.000 ciudadanos la diferencia está dentro del ruido
(±2 %).

## Builds

| Build | Cómo | Métricas |
|---|---|---|
| Desarrollo | `npm run start` / `cargo run --release -p server` | sí, `/metrics` |
| Producción | `npm run start -- --produccion` / `cargo build --release -p server --no-default-features` | no |
| Benchmark | `cargo run --release -p bench` | tabla de tiempos al final (`--no-default-features` la quita) |

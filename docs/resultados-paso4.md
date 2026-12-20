# Paso 4: el mundo en el navegador

Desde esta versión el servidor simula varias ciudades en tiempo real (acelerado para la demo) y
un cliente web en Rust/wasm las muestra en directo.

![Ciudad completa](captura-cliente-ciudad.png)

![Con zoom](captura-cliente-zoom.png)

## Cómo arrancarlo

```sh
cargo run --release -p server
# y abrir http://localhost:8080
```

Opciones: `--cities 3 --citizens 30000 --workers 2 --speed 60 --start 6.5 --port 8080`.
`--speed 60` significa que un minuto de juego dura un segundo real; con `--speed 1` es tiempo
real, como en el juego final. `--start 6.5` arranca el mundo a las 6:30, justo antes de la hora
punta.

El cliente ya compilado está en `web/pkg`, así que no hace falta instalar nada más que Rust.
Para recompilarlo: `scripts/build-client.sh` (necesita el target `wasm32-unknown-unknown` y
`wasm-bindgen-cli` 0.2.130).

## Qué se ve

- El plano de la ciudad: calles, avenidas cada 1 km y cada edificio coloreado por tipo.
- Cada punto es un ciudadano real en un viaje real (de casa al trabajo, al colegio, a un comercio,
  o hacia el punto de salida para ir a otra ciudad). En hora punta se ven las avenidas llenas y la
  cola en la salida hacia otras ciudades.
- Panel con la hora de juego, quién está en la ciudad, visitantes de otras ciudades, vecinos que
  están fuera, tesorería, ventas y en qué worker se está simulando la ciudad en ese momento (cambia
  cuando el coordinador la mueve por carga).
- Botones para cambiar de ciudad, arrastrar para moverse y rueda para hacer zoom.

## Cómo funciona

- **Crate `protocol`**, compartido por servidor y cliente: mensajes binarios con postcard.
- **Servidor (`crates/server`)**: un hilo avanza el mundo un paso de 60 s de juego cada 60/speed
  segundos reales. Los viajes que empiezan se envían con su ruta por WebSocket solo a quien mira esa
  ciudad. Quien empieza a mirar una ciudad recibe el plano y los viajes en curso. Sirve también los
  ficheros del cliente.
- **Cliente (`crates/client`)**: réplica de solo lectura. Con la ruta, la hora de salida y la de
  llegada, anima a cada ciudadano por sí mismo: el servidor no manda posiciones fotograma a
  fotograma, tal como prevé el diseño. Dibuja con Canvas 2D; el diseño prevé wgpu más adelante.

Con 3 ciudades de 20.000 a 28.000 habitantes y velocidad ×60, en hora punta se mueven unos 300
ciudadanos a la vez en pantalla y el servidor envía unos 4 KB por segundo y ciudad mirada.

## También en esta versión

- **Reparto por carga:** cada hora de juego el coordinador mide la CPU de cada ciudad y mueve
  ciudades del worker más cargado al menos cargado. Con 8 ciudades de tamaño variable y 4 workers,
  la aceleración frente a 1 worker pasó de 2,91× a 3,07× ([detalle](bench-reparto-por-carga.txt)).
  Una mejora modesta: con ciudades parecidas el desequilibrio ya era bajo. El resultado de la
  simulación es idéntico en todos los casos.
- **Rutas:** medido con `cargo run --release -p bench --bin routes`. De los 160 µs por consulta,
  casi todo es la búsqueda en la estructura CCH, no reconstruir la ruta. Optimizarlo (poda de la
  búsqueda o personalización perfecta) queda aplazado porque hoy cuesta el 0,33 % de un núcleo por
  ciudad de un millón.

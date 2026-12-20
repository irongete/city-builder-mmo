# Paso 2: resultados del prototipo de worker

Medido el 20 de diciembre de 2026 en un contenedor de 4 núcleos y 15 GB, **en un solo hilo**,
con `cargo run --release -p bench -- 1000000 2 15`. Salida completa en
[bench-1m-2dias.txt](bench-1m-2dias.txt) y progreso por hora en
[bench-1m-progreso-por-hora.txt](bench-1m-progreso-por-hora.txt).

## Conclusión

Una ciudad de 1 millón de ciudadanos reales cuesta en tiempo real **un 0,33 % de un núcleo de
media y alrededor de un 1 % en hora punta**, ocupa **unos 220 MB** y se mueve de worker en
**menos de un segundo**. El diseño aguanta. El coste está casi entero en las rutas (96 %), que es
lo siguiente a optimizar.

## Qué simula

- Ciudad de 18,3 × 18,3 km sobre una rejilla de calles de 183 × 183 cruces, con avenidas cada 1 km.
- 25.246 edificios de viviendas (568.076 unidades, 75 % ocupadas), 3.593 comercios, 3.062 oficinas
  e industrias y 1.588 colegios.
- 1.000.000 de ciudadanos en 425.246 hogares: 533.545 con empleo real, 235.177 escolares con plaza
  real, 139.606 jubilados. Nombre y apellido familiar derivados de la semilla (0 bytes).
- Rutina diaria por eventos: despertarse, desayunar, ir al trabajo o colegio, jornada, ocio
  opcional en un comercio real con aforo y precio, volver a casa, dormir.
- Economía de libro cerrado: sueldos pagados de la caja de cada empresa, compras, IRPF 10 % e
  IVA 8 % a la tesorería. **El dinero total es idéntico antes y después** (comprobado).
- Tráfico: cada viaje real suma carga a los tramos que recorre; cada 15 min de juego la carga
  se convierte en tiempos de recorrido (curva BPR) y las rutas siguientes evitan los atascos.

## Cifras (1 millón de ciudadanos, 2 días de juego)

| Medida | Resultado |
| --- | --- |
| Eventos por ciudadano y día | 6 (11,5 millones en 2 días) |
| Viajes por ciudadano y día | 1,9, de 8,4 min de media |
| Velocidad de simulación | 299× tiempo real, unos 20.000 eventos/s en un hilo |
| CPU en tiempo real, media del día | 0,33 % de un núcleo |
| CPU en tiempo real, hora punta (8 a 9 h) | unos 37 s por hora de juego, el 1 % de un núcleo |
| Consulta de ruta | 145 µs de media, 58 tramos por ruta |
| Refresco de congestión | 107 ms, igual con o sin atasco |
| Estado por ciudadano | 44 B → 44 MB |
| Memoria total del proceso | 219 MB (83 MB son la rueda de eventos) |
| Snapshot | 45,6 MB en bruto, 17,1 MB con zstd |
| Guardar snapshot | 19 ms serializar + 162 ms comprimir |
| Cargar snapshot | 62 ms descomprimir + 10 ms leer + 534 ms reconstruir la estructura de calles |
| Estado tras cargar | idéntico (huella comprobada) |

Con 20.000 y 200.000 ciudadanos también se comprobó que la copia migrada y la original siguen
idénticas tras 6 horas más de juego: la simulación es determinista.

## Lo que aprendimos

1. **Las decisiones son baratas; las rutas no.** El 96 % del tiempo son consultas de ruta.
2. **Una CH clásica no sirve con tráfico dinámico.** La primera versión usaba el crate
   `fast_paths` re-preparado con orden fijo. En hora punta, con congestión ×10, un refresco pasó
   de 0,2 s a 237 s y las consultas de 6 µs a 274 µs. Con una CCH propia (disección anidada +
   personalización), el refresco cuesta siempre lo mismo, 107 ms. Esto confirma la decisión del
   documento de diseño.
3. **La ciudad generada se colapsa en hora punta** (congestión ×10 en algunos tramos): medio
   millón de personas van en coche a la vez por una red con pocas avenidas. Es un problema de
   jugabilidad (transporte público, horarios escalonados), no de rendimiento.
4. **Migrar una ciudad cuesta menos de 1 s**, y la mayor parte es reconstruir la estructura de
   calles en destino. Se puede quitar guardando la estructura CCH en el snapshot.

## Siguientes optimizaciones

- Rutas: consultas CCH con poda (hoy se recorre todo el árbol de eliminación) y reutilizar la
  ruta habitual de cada ciudadano cuando el tráfico no ha cambiado mucho. Objetivo: de 145 µs a
  menos de 20 µs.
- Rueda de eventos: compactar las cubetas (83 MB es casi el doble del estado de los ciudadanos).
- Snapshot: incluir la estructura CCH para que cargar no la reconstruya.
- Paralelismo: un worker ejecutará muchas ciudades en paralelo, una por hilo.

## Simplificaciones del prototipo

- Rejilla regular de calles y un edificio por cruce.
- Todos los viajes son en coche; no hay transporte público ni a pie.
- Sin fines de semana, nacimientos, muertes ni mudanzas.
- Las oficinas solo pagan sueldos (sin ingresos propios): con 60 días de caja inicial basta.

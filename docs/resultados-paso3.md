# Paso 3: resultados con varias ciudades y workers

Medido el 20 de diciembre de 2026 en un contenedor de 4 núcleos, con
`cargo run --release -p bench --bin world -- 8 200000 4 2`. Salida completa en
[bench-paso3-8x200k.txt](bench-paso3-8x200k.txt).

## Conclusión

El modelo "el ciudadano pertenece a la ciudad donde está" funciona entre workers. Con
1,6 millones de ciudadanos en 8 ciudades y 4 workers, casi 800.000 traspasos entre ciudades en
2 días no duplicaron ni perdieron a nadie, el dinero cuadra al céntimo, y mover una ciudad de
200.000 habitantes de worker en plena hora punta tardó **172 ms**. El resultado final es
**idéntico** al del mismo mundo en un solo worker sin migraciones.

## Qué se ha construido

- **Id global estable** por ciudadano (hexágono de residencia + hueco), ficha de ausente en su
  ciudad mientras está fuera, y huecos reutilizables para visitantes.
- **Viajes entre ciudades** por un punto de paso. Al llegar al punto de salida, el registro
  completo del ciudadano (con su dinero) se exporta; la ciudad destino lo importa y decide todo
  lo que hace allí. El trayecto entre puntos de paso dura 15 min.
- **Empleo real en otra ciudad:** el 15 % de los empleados intercambia su puesto con alguien de
  una ciudad vecina. Cobran de la empresa de la ciudad donde trabajan, en esa ciudad.
- **Turismo:** algunos adultos con tiempo libre van a una ciudad vecina, compran en comercios
  reales de allí (con aforo) y pagan allí el IVA.
- **Workers** como hilos dueños de varias ciudades, con un **coordinador** que guarda el
  directorio hexágono → worker (con época) y encamina los traspasos.
- **Avance sincronizado por pasos de 60 s.** Como un viaje entre ciudades dura 15 min, quien sale
  en un paso siempre llega en uno posterior: los workers no se esperan dentro del paso y la
  simulación es determinista.
- **Migración en caliente:** entre dos pasos, el worker origen suelta la ciudad como snapshot, el
  destino la adopta y el directorio sube de época. Los viajeros en camino se entregan al nuevo
  dueño.
- **Traspasos idempotentes:** cada salida lleva un número de secuencia; el destino descarta lo
  ya recibido. La prueba inyecta 1 duplicado de cada 500 traspasos a propósito.
- Test automático (`cargo test`) con 3 ciudades, 2 workers, 2 migraciones y duplicados.

## Cifras (8 ciudades × 200.000, 4 workers, 2 días)

| Medida | Resultado |
| --- | --- |
| Población | 1.600.000; 120.080 trabajan en una ciudad vecina |
| Eventos | 20,1 millones (6,3 por ciudadano y día) |
| Salidas y entradas entre ciudades | 794.958 cada una; 157.319 viajes de turismo |
| Duplicados inyectados / descartados | 1.623 / 1.623 |
| Visitantes en cada ciudad a las 13:00 | unos 15.300 (7,6 %) |
| Velocidad | 1.670× tiempo real con 4 workers; 103,5 s para 2 días |
| Paso más lento de 60 s de juego | 22 ms de mediana, 184 ms el peor (el presupuesto en tiempo real es 60.000 ms) |
| Migración de una ciudad de 200.000 en hora punta | 172 ms en total, snapshot de 3,9 MB, 76 viajeros redirigidos |
| Migración a mediodía | 239 ms, snapshot de 4,9 MB |
| Personas y dinero (13:00 y medianoche) | cuadran exactamente, contando a los que están en la carretera |
| Mismo mundo en 1 worker, sin migraciones ni duplicados | estado final idéntico ciudad a ciudad |

## Lo que aprendimos

1. **El margen del viaje entre ciudades es lo que hace barato el reparto.** Los workers solo se
   sincronizan cada paso, y cualquier latencia de red menor que el trayecto (15 min de juego) no
   se nota.
2. **4 workers fueron 2,4× más rápidos que 1, no 4×.** Tras las migraciones un worker acabó con 3
   ciudades y otro con 1, y todos esperan al más lento en cada paso. El coordinador tendrá que
   repartir por carga medida, no por número de ciudades.
3. **Ordenar los eventos de cada segundo por hueco** fue necesario para que una ciudad
   reconstruida tras migrar dé exactamente el mismo resultado.

## Pendiente para producción

- Red real entre máquinas en vez de canales: confirmación y reintento de traspasos (el destino ya
  es idempotente) y reenvío desde el worker viejo durante la migración.
- Reparto por carga medida y migraciones automáticas.
- El registro de traspasos recibidos crece sin límite; hay que podarlo por antigüedad.
- Puntos de paso por conexión real (carretera, tren, aeropuerto) en vez de uno por ciudad.
- Familias coordinadas entre ciudades (por ejemplo, mudarse juntos).

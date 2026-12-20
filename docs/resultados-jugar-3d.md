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
Mirar) para moverse. Herramientas con la barra de abajo o las teclas 0-9: Mirar (1), Calle (2,
10 €/m), Avenida (3, 20 €/m), Curva (4: clic inicio, clic punto de curva, clic final), Rejilla
(5: clic esquina, clic largo, clic fondo; manzanas de 96 m), Viviendas, Comercio, Oficinas
(6-8, arrastrar para pintar solares), Colegio (9, 50.000 €, un clic) y Derribar (0: apunta a un
edificio o, si no hay ninguno, a una calle). Las calles se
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

- **Derribar.** Un edificio derribado cierra (capacidad 0): sus vecinos se mudan a otra
  vivienda libre al levantarse o, si no la hay, la familia entera se va de la ciudad por la
  entrada (emigra de verdad, con su dinero); sus trabajadores quedan despedidos al llegar al
  trabajo. Cuando se vacía, se tira y el solar queda libre. Una calle solo se puede quitar si
  ningún edificio da a ella y si todo sigue conectado con la entrada; devuelve el 25 %.
- **Trabajo entre ciudades vecinas.** Cada hora de juego el coordinador junta los parados y
  los puestos libres de todas las ciudades y empareja por distancia: la ciudad del puesto
  reserva la plaza y responde; si el vecino ya la había dado, se libera. Es determinista con
  cualquier reparto de workers (los mensajes se entregan entre pasos, ordenados). Además, una
  ciudad con viviendas libres pero sin puestos acepta inmigrantes si una vecina tiene trabajo.
  Test `demolish_and_work_in_the_neighbor_city`: 341 vecinos contratados en la ciudad de al
  lado, 76 emigrados al derribar sus casas, ningún edificio a medio derribar al final.

- **Economía de la ciudad.** El jugador fija el impuesto sobre la renta (sale de cada sueldo
  real) y el de ventas (de cada compra real), de 0 a 30 %. La ciudad paga cada hora el
  mantenimiento de sus calles (1 % al día de lo que costaron) y de sus colegios (100 € al día
  más 5 € por alumno); ese dinero sale del mundo y se apunta como externo, así que el libro
  sigue cuadrando. Cada familia de fuera decide si viene según los impuestos: con 25 % de
  renta y 20 % de ventas, el test `taxes_pay_for_roads_and_schools` acaba con 118 vecinos
  frente a 567 con los tipos de partida, aunque cobra más por cada euro de sueldo.
- **Las oficinas cobran de clientes reales.** Cada venta de una tienda (ya sin impuesto)
  paga un 40 % en servicios a las oficinas (gestoría, publicidad, informática…). Cada hora ese
  dinero se reparte entre las oficinas de la ciudad según su plantilla; si la ciudad no tiene
  ninguna, el mercado lo manda a la vecina con más puestos de oficina, como mensaje
  determinista (el dinero en camino cuenta en el libro).
- **El gasto sigue a los ingresos.** En cada visita a una tienda se compran más o menos cosas
  según los ahorros (1 a 20 unidades). Del día 10 al 20 del test los vecinos gastan en tiendas
  prácticamente todo lo que cobran (antes, un 6 %).
- **Sueldos que se ajustan solos.** Cada noche cada empresa compara su caja con la del día
  anterior: si pierde baja sueldos un 3 %, si gana y tiene 30 días de nómina de colchón los
  sube un 3 % (entre 30 y 400 € al día). En una ciudad con muchas oficinas y pocas tiendas los
  sueldos de oficina bajan, que es la señal para zonificar comercio.
- **Demanda real**, en personas y no en un índice: viviendas = puestos libres que esperan
  vecino porque no queda casa; comercio = ratos de ocio que no encontraron tienda (llena,
  ninguna o sin dinero); trabajo = parados sin ningún puesto libre.

- **Parques.** Cuestan 10.000 € y 50 € al día. Un vecino sin hambre a veces prefiere pasear
  por un parque a menos de 600 m (gratis) en vez de ir de tiendas, y las familias que llegan
  prefieren casas con parque cerca. Demanda: vecinos sin parque a distancia de paseo.
- **Bomberos e incendios reales.** El parque de bomberos cuesta 40.000 € y da 12-20 puestos
  cuyos sueldos pone la ciudad (más 100 € al día). Cada edificio puede arder (de media una vez
  cada 300 días). Si hay bomberos con plantilla a menos de 1,5 km, van por la calle y lo
  apagan; si no, el edificio se pierde y sus vecinos se mudan o se van. En el test, la ciudad
  con bomberos apagó 6 de 7 incendios y la que no tenía perdió los 6.
- **Sanidad con enfermos reales.** El centro de salud cuesta 60.000 € y da 8-16 puestos de
  médico (sueldos y 150 € al día los paga la ciudad) y 20-40 sitios para pacientes a la vez.
  Algunos días un vecino se levanta enfermo (más a menudo los niños y los mayores): si hay un
  centro de salud con médicos y sitio a menos de 2 km de su casa, va por la calle, le
  atienden 45-120 minutos y vuelve a casa; si no, pasa el día en casa sin médico. En los dos
  casos no va a trabajar ni al colegio ese día, así que no cobra.
- **Policía y robos reales.** La comisaría cuesta 35.000 € y da 10-18 puestos (más 80 € al
  día). Cada hora, algún vecino en paro puede intentar robar en una tienda de la ciudad: si
  hay una comisaría con policías a menos de 1,5 km de la tienda, le paran; si no, el dinero
  pasa de verdad de la caja de la tienda a su bolsillo (el libro sigue cerrado). En el test,
  al cerrar las oficinas de dos pueblos, el que tenía comisaría paró los 28 intentos y el otro
  sufrió 31 robos.
- **Los servicios de emergencia contratan primero.** Bomberos, policía y centros de salud se
  llevan antes que nadie a quien busca trabajo, porque sin plantilla no sirven de nada.
- Las familias que llegan prefieren casas con comisaría y centro de salud cerca, como con
  parques y bomberos. Demanda: vecinos sin comisaría / sin centro de salud a su alcance.
- **Comercio con productos** (`sim-core/src/goods.rs`, un módulo que se engancha a la
  simulación de la ciudad). Zona nueva, «Industria» (tecla I): cada fábrica produce un tipo
  de producto (alimentación, ropa u hogar), 6 unidades por hora por cada trabajador que está
  dentro, y lo guarda en su almacén (hasta 3.000). Cada tienda vende un producto y tiene
  existencias reales: cada compra gasta unidades y sin existencias no vende. Cada hora, la
  tienda con menos de 150 unidades pide hasta llenar (300), pagando por adelantado:
  - a la fábrica de su producto más cercana de la ciudad (al 45 % del precio de venta): sale
    un camión de la fábrica que llega por la calle a la puerta de la tienda;
  - si no hay, a la ciudad vecina con más existencias de ese producto: el pedido viaja como
    mensaje con el dinero, la vecina lo sirve de sus fábricas, el camión sale por su
    carretera, llega por la de la tienda y cruza la ciudad; lo que no pueda servir lo devuelve;
  - si tampoco, a un mayorista de fuera del mapa (al 65 %): el dinero sale del mundo y el
    camión entra por la carretera. Esas unidades son la demanda de industria del panel.
  Como la tienda ya paga la mercancía, ahora da a las oficinas el 20 % de cada venta en vez
  del 40 %. Las ciudades grandes de prueba (`--big`) siguen vendiendo sin existencias.
  En el test, el pueblo con industria fabricó 56.000 unidades, abasteció sus tiendas y vendió
  15.000 a las tiendas de su vecina, que solo trajo de fuera lo que nadie fabricaba cerca.
- **Carretera entre ciudades.** Desde la entrada sale una carretera hacia las vecinas, con un
  cartel que dice a cuáles lleva y cuánta gente sale y llega. Los viajes a otra ciudad se ven
  saliendo por esa carretera y llegando por la de la otra.
- **Solo cambios del plano.** Quien ya mira una ciudad recibe solo lo que ha cambiado (cruces,
  tramos y solares por índice, con número de versión); si le falta una versión, pide el plano
  entero. Quien llega nuevo recibe el plano entero.
- **Relieve, río y puentes.** Cada ciudad nueva tiene colinas, algún lago y un río que la
  cruza de norte a sur. El terreno sale de una semilla (`crates/protocol/src/terrain.rs`):
  servidor y cliente lo calculan igual, así que no ocupa nada en el servidor ni en la red.
  Las calles siguen el terreno con una pendiente máxima del 14 %: donde haría falta más, se
  levantan sobre terraplén o viaducto. Para cruzar agua se hace un puente (tablero a 5 m sobre
  el agua, hasta 500 m de largo) y cada metro en puente cuesta 5 veces más. No se puede
  empezar ni acabar una calle en el agua, ni cruzar dos calles encima del agua, y no salen
  solares sobre un puente, en el agua ni en una cuesta de más de 3 m. El pueblo inicial queda
  en llano. Las ciudades grandes de prueba (`--big`) siguen siendo llanas.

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
| `terrain` | Colores del suelo: `color` (hierba), `sand_color` (orillas), `high_color` (cumbres), `outside_color` (fuera de la ciudad) y `water_color` |
| `bridge_pillar` | Pilar de los puentes y viaductos (opcional; si no está, un pilar gris), uno cada ~24 m |

Cada entrada es una caja de relleno (`box`, `color`) o un modelo: pon
`"model": "models/mi_casa.glb#Scene0"` y deja el fichero en `web/assets/models/`. Los modelos
deben mirar hacia +Z (la fachada hacia la calle); si no, `yaw_deg` lo corrige, y `scale`
ajusta el tamaño. El catálogo se lee al cargar la página: no hace falta recompilar.

Los iconos de la barra son `<img>` en `web/index.html` (ahora vacíos) y los colores del panel
están en `web/theme.css`.


**Calles.** Cada estilo de `roads` en el catálogo admite, además de colores:
- `texture` y `sidewalk_texture`: imágenes que se repiten a lo largo de la calle cada
  `texture_length_m` metros (el ancho de la imagen va de acera a acera). Vienen de ejemplo
  `textures/calzada.png`, `textures/avenida.png` y `textures/acera.png`.
- `segment`: una pieza glTF (`mesh`, `material`, `length_m`) modelada con x de lado a lado,
  y hacia arriba y z a lo largo (de 0 a `length_m`). Se repite y se dobla siguiendo cada
  curva. Hay un ejemplo en `models/ejemplo_bulevar.gltf`: en el catálogo, renombra
  `_segment` a `segment` en la avenida para verlo.
- `junction`: una forma (caja o modelo) que se pone en cada cruce.

Las formas de relleno admiten `parts`: cajas extra con `offset` (árboles del parque,
torre de los bomberos), para que el relleno sea legible hasta que llegue el arte de verdad.

![Calles con textura](captura-3d-texturas.png)

**Relieve.** Al construir, la vista previa dice cuántos metros irán en puente y el precio
con el puente incluido, y avisa antes del clic si la calle no se puede hacer (fuera de la
ciudad, empieza en el agua, puente demasiado largo, faltan fondos). Los coches suben y bajan
con la calle. Para capturas o para enlazar una vista, `#cam=x,z,distancia,giro,inclinación`
en la dirección fija la cámara (por ejemplo `http://localhost:8080/#cam=1700,1300,300,2.2,0.2`).

![Río y calle con puente vistos desde arriba](captura-3d-rio.png)

![Puente sobre el río, con el pueblo al fondo](captura-3d-puente.png)

## Números

- El cliente pesa 32 MB de wasm (7,7 MB comprimido con gzip, que es lo que manda el servidor).
- Ciudad grande de prueba (`--big`, 16.000 habitantes): ~200 coches a la vez en hora punta,
  fluido en un navegador normal. En la máquina de pruebas sin GPU (render por software) también
  funciona, más lento.
- Bench de una ciudad de 200.000 habitantes tras el cambio de red: 0,017 % de un núcleo, sin
  cambios apreciables.

![Pintar zonas](captura-3d-zonas.png)

![Rejilla de 2×2 manzanas cruzando la avenida](captura-3d-rejilla.png)

![Presupuesto y demanda](captura-3d-presupuesto.png)

![Ciudad grande en 3D](captura-3d-ciudad-grande.png)

## Pendiente

- Otros servicios que pidan los vecinos (transporte público, residuos...).
- Comercio: materias primas para las fábricas, más productos y precios que cambien con la
  oferta y la demanda.
- Productos concretos y cadenas de suministro entre empresas (módulo de comercio).
- Relieve: allanar o excavar terreno a mano, túneles y puentes con arco o colgantes.

## Familia y ciclo de vida

Módulo `sim-core/src/life.rs`, solo en las ciudades que crecen. La vida va acelerada como
las obras: `DAYS_PER_YEAR = 1` (un año de vida por día real; una vida dura unos 3 meses).

- Cumpleaños y muertes al acostarse, en casa: a los 18 deja el colegio y busca trabajo, a
  los 67 se jubila. La probabilidad de morir sube con la edad (esperanza de vida ≈ 85).
  Su dinero pasa a la familia o, si no queda nadie, a la ciudad; si era el último de la
  casa, la vivienda queda libre.
- A medianoche: parejas con mujer en edad fértil tienen hijos en su propia vivienda (hasta
  6 por hogar); jóvenes de 20-35 se independizan solo si hay una vivienda libre real; los
  adultos sin pareja se emparejan y uno de los dos hogares deja su casa libre.
- El sexo y el nombre salen del id global, así que son iguales en cualquier ciudad; el
  apellido es el del hogar.
- Sin columnas nuevas: los mundos guardados antes cargan igual.
- Test `citizens_are_born_pair_up_move_out_and_die`: en 40 días, 708 nacimientos,
  636 muertes, 123 parejas, 72 independizados, 569 jubilaciones; población estable
  (≈1.750) y todas las viviendas cuadran cada día.

## Impuesto a empresas

Al cerrar cada día, cada tienda, oficina y fábrica que ha ganado dinero (su caja ha
crecido en el día, después de sueldos y compras) paga a su ciudad un porcentaje de ese
beneficio (`BUSINESS_TAX_PCT`, 10 % por defecto, ajustable de 0 a 30 % desde el panel de
presupuesto). Las que pierden no pagan. Al cobrarse al cierre, sale en la columna "Ayer".
Menos caja para la empresa también la hace subir menos los sueldos (`review_wages`).
El tipo se guarda en el snapshot sin cambiar el formato (segundo byte del primer valor del
presupuesto); las ciudades guardadas antes empiezan con el 10 %.
Test (`taxes_pay_for_roads_and_schools`): con el 10 % se cobraron 5.317 € sobre 475.967 €
de ventas; con el 25 %, 9.173 € sobre 549.280 €.

## Abandono de ciudades

Si el dueño de una ciudad pasa `--abandono-dias` días de juego (7 por defecto) sin entrar
ni dar órdenes, la ciudad se abandona (`World::abandon`, módulo `sim-core/src/abandon.rs`):
- Se queda sin dueño (el jugador puede fundar otra) y ya no admite órdenes.
- Cierran a la vez empresas, colegios y servicios; quien trabajaba allí, aunque viniera
  de otra ciudad, se queda sin puesto.
- Cada medianoche cierra un tercio de las viviendas que quedan. Cada familia sin casa se
  muda junta a la ciudad vecina con más viviendas libres (según el mercado de cada hora) y
  ocupa allí una vivienda libre real, con id nuevo; si ya no queda ninguna, se va del
  mundo. Esto vale también para las casas derribadas en cualquier ciudad sin otra libre.
- Ya no llegan inmigrantes ni nace nadie. Las demás ciudades dejan de contarla como vecina
  (turismo, trabajo, productos, servicios).
- Cuando no queda nadie (ni vecinos, ni visitantes, ni nadie de camino con dinero), el
  mundo la borra: lo que quedaba en caja sale del mundo, su hexágono queda libre para
  fundar otra ciudad y a los clientes les llega `CityGone`.
Test `abandoned_city_empties_into_its_neighbors_and_frees_the_hex`: de 1.180 vecinos,
933 se mudan a las vecinas (904 consiguen casa) y 222 se van del mundo; la ciudad se borra
el día 12 (8 días después) y el hexágono se vuelve a fundar. Dinero y personas cuadran.

## Mudanzas por trabajo

Cada medianoche, una familia cuyos adultos con trabajo lo tienen todos en la misma ciudad
vecina se muda allí (probabilidad 0,2 al día) si esa ciudad tiene viviendas libres según
el mercado de cada hora (`CityMsg::HomesIn`). Se van juntos cuando están todos en casa,
conservan el puesto en la ciudad de destino y los niños buscan colegio allí. Como el
mercado de trabajo ya coloca a los parados en puestos de las vecinas, un parado que
encuentra trabajo fuera acaba viviendo donde trabaja. Las mudanzas por abandono o derribo
también conservan ahora un puesto en la ciudad de destino.
Test `families_move_to_the_city_where_they_work`: un pueblo con casas y sin trabajo junto
a otro con oficinas; cuando el segundo construye viviendas, 340 personas se mudan a él en
5 días (336 consiguen casa; 4 llegan cuando un inmigrante ya la había ocupado y se van del
mundo).

## Decisiones por necesidades

Módulo `sim-core/src/needs.rs`. En su tiempo libre (al salir del trabajo o del colegio, o
en un día libre) cada vecino puntúa las opciones reales que tiene a mano y elige la de
más utilidad:
- Casa: cansancio, y más de noche (antes de las 7 o desde las 21).
- Comer: hambre; solo una tienda de alimentación con género y aforo libre.
- Compras (ropa, hogar): falta de diversión; con dinero para pagarlo.
- Parque: falta de diversión, gratis; peor con mucha hambre. También niños desde 6 años.
- Turismo en una vecina: falta de diversión, con ahorros; se le ocurre con la
  probabilidad de turismo de la ciudad y compite con lo demás.
La distancia (0,25 por km) y no poder gastar mucho restan; cada rasgo de personalidad
(`c_traits`) multiplica el gusto por cada opción entre 0,7 y 1,3; un poco de azar evita que
todos elijan igual. Lo que se compra tiene efecto: comer quita mucha hambre, ropa y hogar
divierten más. En el trabajo ya solo se toma un bocadillo, así que al salir hay hambre de
verdad. El panel muestra el reparto de lo que eligen.
Pendiente: una necesidad de salud continua (hoy se enferma al azar al despertar).

## Salud como necesidad

Cada vecino tiene una salud de 0 a 255, guardada en el byte alto de `c_traits` (viaja con
él entre ciudades y se guarda sin columnas nuevas; los mundos antiguos empiezan con una
salud al azar que se va ajustando). Cada noche cambia: la edad la desgasta (−2 niños,
−3 adultos, −6 desde 60, −10 desde 75), dormir suma 4, divertirse mucho suma 3 y aburrirse
resta 4, el hambre fuerte resta 4 y vivir a menos de 600 m de un parque suma 3.
- Enfermar al despertar depende de la salud (1 de cada 150 días con buena salud, casi la
  mitad con muy mala), ya no solo de la edad.
- El médico sube la salud 100; un día de reposo en casa sin médico, 25.
- Con mala salud se muere antes (hasta el triple de probable).
- En el tiempo libre, quien se encuentra mal (salud < 55 %) puede elegir ir al médico si
  hay un centro de salud con sitio (opción "médico" de `needs`).
- El panel muestra la salud media de los vecinos.

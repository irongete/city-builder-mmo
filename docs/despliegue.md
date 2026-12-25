# Despliegue

El juego está publicado en <https://irongete.com/city-builder-mmo/>.

Cloudflare → Nginx Proxy Manager (ruta `/city-builder-mmo` del host `irongete.com`) →
contenedor `city-builder-mmo:8080`, en la red Docker `npm`.

## Publicar una versión nueva

Subir los cambios a `main` y lanzar el job `city-builder-mmo` en Jenkins. El job construye la
imagen (`Dockerfile`), para el contenedor anterior y arranca el nuevo:

```sh
docker build --memory=6g --memory-swap=6g --cpu-shares=256 -t city-builder-mmo:latest .
docker stop -t 60 city-builder-mmo || true
docker rm city-builder-mmo || true
docker run -d --name city-builder-mmo --network npm --restart unless-stopped \
  -v city-builder-mmo-data:/data city-builder-mmo:latest \
  --base /city-builder-mmo --abandono-dias 420
```

- El mundo y las cuentas viven en el volumen `city-builder-mmo-data` (`/data/mundo.bin`), así
  que sobreviven a los despliegues. Al parar, el servidor guarda antes de salir (`SIGINT`).
- Si una versión nueva no entiende el fichero guardado, empieza un mundo nuevo y deja el
  anterior en `/data/mundo.bin.sin-cargar-<fecha>`.
- `--abandono-dias` cuenta días de juego: a 60×, 420 son 7 días reales.
- La imagen se compila sin medidas: no hay `/metrics`.
- Si solo cambia el arte de `web/` (salvo `catalog.json`), Docker reutiliza lo compilado y el despliegue es rápido.

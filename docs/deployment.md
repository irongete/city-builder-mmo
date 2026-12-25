# Deployment

The game is published at <https://irongete.com/city-builder-mmo/>.

Cloudflare → Nginx Proxy Manager (path `/city-builder-mmo` of the host `irongete.com`) →
container `city-builder-mmo:8080`, on the Docker network `npm`.

## Publishing a new version

Push the changes to `main` and run the `city-builder-mmo` job in Jenkins. The job builds the
image (`Dockerfile`), stops the previous container and starts the new one:

```sh
docker build --memory=6g --memory-swap=6g --cpu-shares=256 -t city-builder-mmo:latest .
docker stop -t 60 city-builder-mmo || true
docker rm city-builder-mmo || true
docker run -d --name city-builder-mmo --network npm --restart unless-stopped \
  -v city-builder-mmo-data:/data city-builder-mmo:latest \
  --base /city-builder-mmo --abandon-days 420
```

- The world and the accounts live in the `city-builder-mmo-data` volume (`/data/world.bin`), so
  they survive deployments. When stopping, the server saves before exiting (`SIGINT`).
- If a new version does not understand the saved file, it starts a new world and keeps the
  previous one in `/data/world.bin.unreadable-<timestamp>`.
- `--abandon-days` counts game days: at 60×, 420 are 7 real days.
- The image is built without metrics: there is no `/metrics`.
- If only the art in `web/` changes (except `catalog.json`), Docker reuses the compiled part and
  the deployment is quick.

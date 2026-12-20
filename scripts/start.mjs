// npm run start: compila el cliente 3D y arranca el servidor (http://localhost:8080).
// Lo que vaya detrás de `--` pasa al servidor: npm run start -- --big
// npm run build: solo compila el cliente 3D.
import { spawnSync } from "node:child_process";

const win = process.platform === "win32";
const args = process.argv.slice(2);
const onlyBuild = args.includes("--solo-compilar");

function run(cmd, cmdArgs) {
  const r = spawnSync(cmd, cmdArgs, { stdio: "inherit", shell: false });
  if (r.error) {
    console.error(`No se pudo ejecutar ${cmd}: ${r.error.message}`);
    process.exit(1);
  }
  if (r.status !== 0) process.exit(r.status ?? 1);
}

console.log("== Compilando el cliente 3D ==");
if (win) {
  run("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "scripts\\build-client3d.ps1"]);
} else {
  run("bash", ["scripts/build-client3d.sh"]);
}
if (onlyBuild) process.exit(0);

console.log("== Arrancando el servidor: abre http://localhost:8080 ==");
run("cargo", ["run", "--release", "-p", "server", "--", ...args.filter((a) => a !== "--solo-compilar")]);

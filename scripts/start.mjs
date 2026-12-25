// npm run start: builds the 3D client and starts the server (http://localhost:8080).
// Whatever follows `--` goes to the server: npm run start -- --big
// npm run build: only builds the 3D client.
// npm run start -- --production: server without measuring points or /metrics.
import { spawnSync } from "node:child_process";

const win = process.platform === "win32";
const args = process.argv.slice(2);
const onlyBuild = args.includes("--build-only");
const prod = args.includes("--production");

function run(cmd, cmdArgs) {
  const r = spawnSync(cmd, cmdArgs, { stdio: "inherit", shell: false });
  if (r.error) {
    console.error(`Could not run ${cmd}: ${r.error.message}`);
    process.exit(1);
  }
  if (r.status !== 0) process.exit(r.status ?? 1);
}

console.log("== Building the 3D client ==");
if (win) {
  run("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "scripts\\build-client3d.ps1"]);
} else {
  run("bash", ["scripts/build-client3d.sh"]);
}
if (onlyBuild) process.exit(0);

console.log("== Starting the server: open http://localhost:8080 ==");
if (!prod) {
  console.log("(development build: metrics at http://localhost:8080/metrics, see observability/)");
}
const cargoArgs = ["run", "--release", "-p", "server", ...(prod ? ["--no-default-features"] : [])];
const serverArgs = args.filter((a) => a !== "--build-only" && a !== "--production");
run("cargo", [...cargoArgs, "--", ...serverArgs]);

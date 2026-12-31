const { readFileSync } = require("node:fs");
const path = require("node:path");

function checkVersion(files, releaseRef) {
  const { packageJson, tauri, manifest, lock } = files;
  const field = (text, name) => text?.match(new RegExp('^' + name + '\\s*=\\s*"([^"]+)"', 'm'))?.[1];
  const manifestPackage = manifest.split(/^\[package\]\s*$/m)[1]?.split(/^\[/m)[0];
  const rustName = field(manifestPackage, "name");
  const entries = lock.split(/^\[\[package\]\]\s*$/m)
    .filter((item) => field(item, "name") === rustName);
  const version = packageJson.version;
  if (!/^\d+\.\d+\.\d+$/.test(version) || rustName !== packageJson.name ||
      entries.length !== 1 || [tauri.version, field(manifestPackage, "version"),
        field(entries[0], "version")].some((v) => v !== version)) {
    throw new Error("Versions must agree in package.json, tauri.conf.json, Cargo.toml and Cargo.lock.");
  }
  if (releaseRef !== undefined && releaseRef !== "refs/tags/v" + version) {
    throw new Error("A release requires the existing tag v" + version + ".");
  }
  return version;
}

function readVersions() {
  const read = (file) => readFileSync(path.join(__dirname, "..", file), "utf8");
  return {
    packageJson: JSON.parse(read("package.json")),
    tauri: JSON.parse(read("src-tauri/tauri.conf.json")),
    manifest: read("src-tauri/Cargo.toml"),
    lock: read("src-tauri/Cargo.lock"),
  };
}

if (require.main === module) {
  const releaseRef = process.argv.includes("--release") ? (process.env.GITHUB_REF ?? "") : undefined;
  console.log("CC Switch Lite", checkVersion(readVersions(), releaseRef));
}

module.exports = { checkVersion, readVersions };

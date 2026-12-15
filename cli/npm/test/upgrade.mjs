// Installs thencee through npm, as `npx thencee` does, from a registry on
// this machine, then a newer release, and checks that the newer one replaces
// the copy in ~/.thencee/bin that prompt hooks and background sync run.
// It needs a debug build of thencee, which honours a test home and version:
//
//   THENCEE_TEST_BINARY=cli/target/debug/thencee node --test cli/npm/test/upgrade.mjs
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  binaryName,
  candidates,
  detectLibc,
  packageName,
} from "../thencee/lib/platform.mjs";

const binary = process.env.THENCEE_TEST_BINARY;
const template = join(dirname(fileURLToPath(import.meta.url)), "..", "thencee");
const platform = candidates(process.platform, process.arch, detectLibc())[0];

// npm's own command line, which this Node runs, so Windows needs no shell:
// beside Node, as installers put it, or where the `npm` on PATH leads.
const npm = [
  join(dirname(process.execPath), "node_modules", "npm", "bin", "npm-cli.js"),
  join(
    dirname(process.execPath),
    "..",
    "lib",
    "node_modules",
    "npm",
    "bin",
    "npm-cli.js",
  ),
  ...(process.env.PATH ?? "")
    .split(delimiter)
    .map((folder) => join(folder, "npm"))
    .filter((path) => existsSync(path))
    .map((path) => realpathSync(path)),
].find((path) => path.endsWith("npm-cli.js") && existsSync(path));

const sha = (algorithm, bytes, encoding) =>
  createHash(algorithm).update(bytes).digest(encoding);

// The release of `version`: the main package and this machine's platform
// package, whose binary is thencee with the version after it, so each
// release's binary differs.
function release(work, version, npmrc) {
  const folder = join(work, "packages", version);
  const main = join(folder, "thencee");
  const native = join(folder, "native");
  cpSync(join(template, "bin"), join(main, "bin"), { recursive: true });
  cpSync(join(template, "lib"), join(main, "lib"), { recursive: true });
  const manifest = JSON.parse(readFileSync(join(template, "package.json")));
  writeFileSync(
    join(main, "package.json"),
    JSON.stringify({
      ...manifest,
      version,
      optionalDependencies: { [packageName(platform)]: version },
    }),
  );
  mkdirSync(join(native, "bin"), { recursive: true });
  const bytes = Buffer.concat([readFileSync(binary), Buffer.from(version)]);
  const file = join(native, "bin", binaryName(process.platform));
  writeFileSync(file, bytes);
  chmodSync(file, 0o755);
  writeFileSync(
    join(native, "package.json"),
    JSON.stringify({
      name: packageName(platform),
      version,
      os: [platform.os],
      cpu: [platform.cpu],
      ...(platform.libc ? { libc: [platform.libc] } : {}),
      files: ["bin"],
    }),
  );
  const tarballs = join(work, "tarballs");
  mkdirSync(tarballs, { recursive: true });
  const packed = [main, native].map((path) => {
    const result = spawnSync(
      process.execPath,
      [npm, "pack", "--json", "--pack-destination", tarballs],
      { cwd: path, encoding: "utf8", env: npmrc },
    );
    assert.equal(result.status, 0, result.stderr);
    const [{ filename }] = JSON.parse(result.stdout);
    const manifest = JSON.parse(readFileSync(join(path, "package.json")));
    return { manifest, tarball: join(tarballs, filename) };
  });
  return { packages: packed, bytes };
}

// Serves each package's metadata and tarballs, as the npm registry does.
async function registry(packages) {
  const server = createServer((request, response) => {
    const path = decodeURIComponent(request.url.split("?")[0]).slice(1);
    const tarball = packages.find(
      ({ tarball }) => path === `tarballs/${tarball.split(/[\\/]/).pop()}`,
    );
    if (tarball) {
      response.writeHead(200, { "content-type": "application/octet-stream" });
      response.end(readFileSync(tarball.tarball));
      return;
    }
    const versions = packages.filter(({ manifest }) => manifest.name === path);
    if (versions.length === 0) {
      response.writeHead(404, { "content-type": "application/json" });
      response.end('{"error":"Not found"}');
      return;
    }
    const origin = `http://127.0.0.1:${server.address().port}`;
    response.writeHead(200, { "content-type": "application/json" });
    response.end(
      JSON.stringify({
        name: path,
        "dist-tags": { latest: versions.at(-1).manifest.version },
        versions: Object.fromEntries(
          versions.map(({ manifest, tarball }) => {
            const bytes = readFileSync(tarball);
            return [
              manifest.version,
              {
                ...manifest,
                dist: {
                  tarball: `${origin}/tarballs/${tarball.split(/[\\/]/).pop()}`,
                  shasum: sha("sha1", bytes, "hex"),
                  integrity: `sha512-${sha("sha512", bytes, "base64")}`,
                },
              },
            ];
          }),
        ),
      }),
    );
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  return server;
}

void test(
  "a newer thencee that npm runs replaces the pinned copy, and an older one doesn't",
  {
    skip:
      (!binary && "set THENCEE_TEST_BINARY to a debug build of thencee") ||
      (!npm && "needs npm beside Node") ||
      (!platform && "no thencee build for this machine"),
  },
  async (t) => {
    // thencee names files by their canonical path: on macOS the temporary
    // folder is behind a link, and on Windows it can have a short name.
    const work = realpathSync.native(
      mkdtempSync(join(tmpdir(), "thencee-upgrade-")),
    );
    t.after(() => rmSync(work, { recursive: true, force: true }));
    const home = join(work, "home");
    mkdirSync(home);
    // npm uses only this test's settings, cache and registry.
    writeFileSync(join(work, "npmrc"), "");
    writeFileSync(join(work, "global-npmrc"), "");
    const npmrc = {
      ...process.env,
      npm_config_userconfig: join(work, "npmrc"),
      npm_config_globalconfig: join(work, "global-npmrc"),
      npm_config_cache: join(work, "npm-cache"),
      npm_config_prefix: join(work, "prefix"),
      npm_config_update_notifier: "false",
      npm_config_audit: "false",
      npm_config_fund: "false",
      npm_config_loglevel: "error",
    };
    const first = release(work, "1.0.0", npmrc);
    const second = release(work, "1.1.0", npmrc);
    const server = await registry([...first.packages, ...second.packages]);
    t.after(() => server.close());
    const environment = {
      ...npmrc,
      npm_config_registry: `http://127.0.0.1:${server.address().port}/`,
      THENCEE_TEST_HOME: home,
      HOME: home,
      XDG_CONFIG_HOME: join(home, ".config"),
    };
    for (const name of ["THENCEE_TOKEN", "THENCEE_SERVER", "THENCEE_LAUNCHER"])
      delete environment[name];

    // `npx thencee@<version> <args>`, with the binary reporting that version.
    const npx = (version, ...args) =>
      new Promise((done) => {
        const child = spawn(
          process.execPath,
          [
            npm,
            "exec",
            "--yes",
            `--package=thencee@${version}`,
            "--",
            "thencee",
            ...args,
          ],
          {
            cwd: work,
            env: { ...environment, THENCEE_TEST_VERSION: version },
          },
        );
        let stdout = "";
        let stderr = "";
        child.stdout.on("data", (chunk) => (stdout += chunk));
        child.stderr.on("data", (chunk) => (stderr += chunk));
        child.on("exit", (status) => done({ status, stdout, stderr }));
      });
    const pinned = join(home, ".thencee", "bin", binaryName(process.platform));
    const record = () =>
      JSON.parse(readFileSync(join(home, ".thencee", "bin", "version.json")));

    const installed = await npx("1.0.0", "install", "--json");
    assert.equal(installed.status, 0, installed.stderr);
    assert.equal(JSON.parse(installed.stdout).change, "installed");
    assert.deepEqual(readFileSync(pinned), first.bytes);
    assert.equal(record().thencee.version, "1.0.0");
    assert.equal(record().thencee.sha256, sha("sha256", first.bytes, "hex"));

    // npx runs 1.1.0 from another folder of its cache, which replaces the
    // pinned copy before the command runs.
    const upgraded = await npx("1.1.0", "status", "--json");
    assert.match(upgraded.stderr, /background sync run is now 1\.1\.0\./);
    assert.deepEqual(readFileSync(pinned), second.bytes);
    assert.equal(record().thencee.version, "1.1.0");
    assert.equal(record().thencee.sha256, sha("sha256", second.bytes, "hex"));
    const status = JSON.parse(upgraded.stdout).pinned;
    assert.equal(status.version, "1.1.0");
    assert.equal(status.outdated, false);
    assert.equal(status.path, pinned);
    const npxFolders = readdirSync(join(work, "npm-cache", "_npx"));
    assert.equal(npxFolders.length, 2);

    // The older release, still in npx's cache, never replaces it.
    const older = await npx("1.0.0", "--version");
    assert.equal(older.status, 0, older.stderr);
    assert.doesNotMatch(older.stderr, /is now/);
    assert.deepEqual(readFileSync(pinned), second.bytes);

    // Hooks and the scheduler start the pinned copy directly, without npm.
    const alone = spawnSync(pinned, ["--version"], {
      encoding: "utf8",
      env: { ...environment, THENCEE_TEST_VERSION: "" },
    });
    assert.equal(alone.status, 0, alone.stderr);
    assert.match(alone.stdout, /^thencee /);
  },
);

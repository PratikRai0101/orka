// Run with: node --test "cli/npm/test/*.mjs"
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  cpSync,
  readFileSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  candidates,
  detectLibc,
  fullPackageName,
  fullPlatforms,
  locate,
  packageName,
  platforms,
} from "../thencee/lib/platform.mjs";

const template = join(dirname(fileURLToPath(import.meta.url)), "..", "thencee");
const names = (list) => list.map((platform) => platform.name);

void test("every release target has one package", () => {
  assert.deepEqual(names(platforms), [
    "darwin-arm64",
    "darwin-x64",
    "linux-x64-gnu",
    "linux-arm64-gnu",
    "linux-x64-musl",
    "linux-arm64-musl",
    "win32-x64-msvc",
    "win32-arm64-msvc",
  ]);
  for (const platform of platforms)
    assert.equal(platform.libc !== undefined, platform.os === "linux");
});

void test("glibc systems fall back to the static musl build", () => {
  assert.deepEqual(names(candidates("darwin", "arm64")), ["darwin-arm64"]);
  assert.deepEqual(names(candidates("win32", "x64")), ["win32-x64-msvc"]);
  assert.deepEqual(names(candidates("linux", "x64", "glibc")), [
    "linux-x64-gnu",
    "linux-x64-musl",
  ]);
  assert.deepEqual(names(candidates("linux", "arm64", "musl")), [
    "linux-arm64-musl",
  ]);
  assert.deepEqual(candidates("freebsd", "x64"), []);
});

// A resolver that knows only the given packages, installed under /pkgs.
const installed =
  (...packages) =>
  (request) => {
    const name = request.replace(/\/package\.json$/, "");
    if (!packages.includes(name)) throw new Error(`Cannot find ${request}`);
    return join("/pkgs", name, "package.json");
  };
const everything = () => true;

void test("the installed package for this machine is used", () => {
  const found = locate({
    os: "linux",
    cpu: "x64",
    libc: "glibc",
    resolve: installed(
      "@thencee/cli-linux-x64-gnu",
      "@thencee/cli-linux-x64-musl",
    ),
    exists: everything,
  });
  assert.equal(found.platform.name, "linux-x64-gnu");
  assert.equal(
    found.binary,
    join("/pkgs/@thencee/cli-linux-x64-gnu/bin/thencee"),
  );

  const musl = locate({
    os: "linux",
    cpu: "x64",
    libc: "glibc",
    resolve: installed("@thencee/cli-linux-x64-musl"),
    exists: everything,
  });
  assert.equal(musl.platform.name, "linux-x64-musl");

  const windows = locate({
    os: "win32",
    cpu: "arm64",
    resolve: installed("@thencee/cli-win32-arm64-msvc"),
    exists: everything,
  });
  assert.match(windows.binary, /thencee\.exe$/);
});

void test("a musl system never uses the glibc build", () => {
  const found = locate({
    os: "linux",
    cpu: "arm64",
    libc: "musl",
    resolve: installed("@thencee/cli-linux-arm64-gnu"),
    exists: everything,
  });
  assert.match(found.error, /@thencee\/cli-linux-arm64-musl/);
});

void test("a package without its binary is skipped", () => {
  const found = locate({
    os: "linux",
    cpu: "x64",
    libc: "glibc",
    resolve: installed(
      "@thencee/cli-linux-x64-gnu",
      "@thencee/cli-linux-x64-musl",
    ),
    exists: (path) => path.includes("musl"),
  });
  assert.equal(found.platform.name, "linux-x64-musl");
});

void test("missing packages explain optional dependencies", () => {
  const found = locate({
    os: "darwin",
    cpu: "x64",
    resolve: installed(),
    exists: everything,
  });
  assert.match(found.error, /--omit=optional/);
  assert.match(found.error, /@thencee\/cli-darwin-x64/);
  assert.match(
    locate({
      os: "aix",
      cpu: "ppc64",
      resolve: installed(),
      exists: everything,
    }).error,
    /no thencee build for aix on ppc64/,
  );
});

void test("the full package requires a companion for its platform and libc", () => {
  const found = locate({
    os: "linux",
    cpu: "arm64",
    libc: "glibc",
    full: true,
    resolve: installed(
      "@thencee/cli-linux-arm64-gnu",
      "@thencee/cli-linux-arm64-gnu-full",
    ),
    exists: everything,
  });
  assert.match(found.binary, /cli-linux-arm64-gnu-full/);
  assert.match(
    locate({
      os: "linux",
      cpu: "arm64",
      libc: "glibc",
      full: true,
      resolve: installed("@thencee/cli-linux-arm64-gnu-full"),
      exists: (path) => !path.endsWith("thencee-engine"),
    }).error,
    /@thencee\/cli-linux-arm64-gnu-full/,
  );
  assert.match(
    locate({
      os: "linux",
      cpu: "arm64",
      libc: "musl",
      full: true,
      resolve: installed(),
    }).error,
    /no @thencee\/full build .*musl/,
  );
});

// Installs the launcher and a stand-in binary the way npm lays them out.
function install(script, { companion } = {}) {
  const folder = mkdtempSync(join(tmpdir(), "thencee-launcher-"));
  const modules = join(folder, "node_modules");
  const full = companion !== undefined;
  const root = join(modules, full ? fullPackageName : "thencee");
  cpSync(template, root, { recursive: true });
  if (full) {
    const manifest = join(root, "package.json");
    const data = JSON.parse(readFileSync(manifest, "utf8"));
    writeFileSync(manifest, JSON.stringify({ ...data, name: fullPackageName }));
  }
  if (script !== undefined) {
    const [platform] = candidates(process.platform, process.arch, detectLibc());
    const target = join(modules, packageName(platform, full));
    mkdirSync(join(target, "bin"), { recursive: true });
    writeFileSync(join(target, "package.json"), "{}\n");
    writeFileSync(join(target, "bin", "thencee"), script);
    chmodSync(join(target, "bin", "thencee"), 0o755);
    if (full) {
      const engine = join(target, "bin", "thencee-engine");
      writeFileSync(engine, companion);
      chmodSync(engine, 0o755);
    }
  }
  return {
    folder,
    run: (...args) =>
      spawnSync(process.execPath, [join(root, "bin", "thencee.mjs"), ...args], {
        encoding: "utf8",
      }),
  };
}

const unix = {
  skip: process.platform === "win32" && "needs a shell script binary",
};

void test("arguments, output and exit codes pass through", unix, (t) => {
  const { folder, run } = install(
    '#!/bin/sh\nprintf "%s|" "$@"\necho "to stderr" >&2\nexit 3\n',
  );
  t.after(() => rmSync(folder, { recursive: true, force: true }));
  const result = run("share", "a file.md", "--json");
  assert.equal(result.stdout, "share|a file.md|--json|");
  assert.equal(result.stderr, "to stderr\n");
  assert.equal(result.status, 3);
});

void test("the launcher tells the binary that npm started it", unix, (t) => {
  const { folder, run } = install(
    '#!/bin/sh\nprintf "%s" "$THENCEE_LAUNCHER"\n',
  );
  t.after(() => rmSync(folder, { recursive: true, force: true }));
  const result = run("status");
  assert.equal(result.stdout, "npm");
  assert.equal(result.status, 0, result.stderr);
});

void test(
  "a binary stopped by a signal stops the launcher the same way",
  unix,
  (t) => {
    const { folder, run } = install("#!/bin/sh\nkill -TERM $$\n");
    t.after(() => rmSync(folder, { recursive: true, force: true }));
    const result = run();
    assert.equal(result.signal, "SIGTERM");
  },
);

void test("the launcher explains a missing platform package", (t) => {
  const { folder, run } = install();
  t.after(() => rmSync(folder, { recursive: true, force: true }));
  const result = run("status");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /^thencee: Couldn't find the thencee binary/);
  assert.match(result.stderr, /--omit=optional/);
});

void test(
  "the full launcher preserves the CLI's sibling path to the engine",
  {
    skip:
      unix.skip ||
      !fullPlatforms.includes(
        candidates(process.platform, process.arch, detectLibc())[0],
      ),
  },
  (t) => {
    const { folder, run } = install(
      '#!/bin/sh\nexec "${0%/*}/thencee-engine" "$@"\n',
      {
        companion: '#!/bin/sh\nprintf "%s|\\n" "$@"\n',
      },
    );
    t.after(() => rmSync(folder, { recursive: true, force: true }));
    const result = run("sync", "--engine");
    assert.equal(result.stdout, "sync|\n--engine|\n");
    assert.equal(result.status, 0, result.stderr);
  },
);

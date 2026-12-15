import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFile,
  mkdir,
  mkdtemp,
  readFile,
  realpath,
  readdir,
  rm,
  stat,
  writeFile,
  chmod,
} from "node:fs/promises";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { parseEnv } from "node:util";

const composeAvailable =
  spawnSync("docker", ["compose", "version"], { stdio: "ignore" }).status === 0;

await test(
  "operator archive installs a pinned image with isolated volumes and no source workspace",
  { skip: !composeAvailable },
  async () => {
    const directory = await mkdtemp(join(tmpdir(), "orka-operator-test-"));
    try {
      const archive = join(directory, "release.tar.gz");
      const packaged = spawnSync(
        process.execPath,
        ["scripts/release/package-operator.mjs", "orka-test:operator", archive],
        { encoding: "utf8" },
      );
      assert.equal(packaged.status, 0, packaged.stderr);
      assert.equal(
        spawnSync("tar", ["-xzf", archive, "-C", directory]).status,
        0,
      );
      const root = await realpath(join(directory, "orka-server"));
      const files = await readdir(root);
      assert.equal(
        await readFile(join(root, "deploy/ec2/Caddyfile.shipped"), "utf8"),
        await readFile("deploy/ec2/Caddyfile.shipped", "utf8"),
        "An archive's upgrade needs the list of shipped Caddyfiles",
      );
      for (const excluded of [
        "package.json",
        "package-lock.json",
        "packages",
        "node_modules",
        "tests",
        "scripts",
        "apps",
      ])
        assert.ok(
          !files.includes(excluded),
          `${excluded} must not ship to operators`,
        );
      const configured = spawnSync(
        "sh",
        ["./configure.sh", "localhost", "--port", "8181"],
        { cwd: root, encoding: "utf8" },
      );
      assert.equal(configured.status, 0, configured.stderr);
      const env = parseEnv(await readFile(join(root, ".env"), "utf8"));
      assert.equal(env.ORKA_IMAGE, "orka-test:operator");
      const rendered = spawnSync(
        "docker",
        ["compose", "--profile", "tools", "config", "--format", "json"],
        { cwd: root, encoding: "utf8" },
      );
      assert.equal(rendered.status, 0, rendered.stderr);
      const config = JSON.parse(rendered.stdout);
      assert.equal(config.services.api.build, undefined);
      assert.equal(config.services.api.image, env.ORKA_IMAGE);
      assert.equal(config.services.admin.image, env.ORKA_IMAGE);
      assert.equal(config.services.api.ports[0].host_ip, "127.0.0.1");
      assert.equal(config.services.api.ports[0].published, "8181");
      for (const volume of Object.values(config.volumes) as { name: string }[])
        assert.ok(volume.name.startsWith(env.COMPOSE_PROJECT_NAME + "_"));
      assert.ok(
        config.services.db.volumes.some(
          (v: { source: string }) =>
            v.source === join(root, "deploy/ec2/init-db.sh"),
        ),
      );
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  },
);

await test("ordinary start never builds or pulls, and restore refuses an existing installation", async () => {
  const directory = await mkdtemp(join(tmpdir(), "orka-operator-lifecycle-"));
  try {
    await mkdir(join(directory, "deploy/self-hosted"), { recursive: true });
    for (const file of [
      "orka-server",
      "configure.sh",
      "deploy/self-hosted/.env.example",
      "deploy/self-hosted/restore.sh",
    ])
      await copyFile(file, join(directory, file));
    assert.equal(
      spawnSync("sh", ["./configure.sh", "localhost"], {
        cwd: directory,
        stdio: "ignore",
      }).status,
      0,
    );
    const before = await readFile(join(directory, ".env"), "utf8");
    const bin = join(directory, "bin"),
      calls = join(directory, "calls");
    await mkdir(bin);
    await writeFile(
      join(bin, "docker"),
      '#!/bin/sh\nprintf "%s\\n" "$*" >> "$ORKA_TEST_DOCKER_CALLS"\nexit 0\n',
    );
    await chmod(join(bin, "docker"), 0o755);
    const run = (...args: string[]) =>
      spawnSync("sh", ["./orka-server", ...args], {
        cwd: directory,
        encoding: "utf8",
        env: {
          ...process.env,
          PATH: `${bin}:${process.env.PATH}`,
          ORKA_TEST_DOCKER_CALLS: calls,
        },
      });
    assert.equal(run("start").status, 0);
    const operations = await readFile(calls, "utf8");
    assert.match(operations, /up --no-build --pull never/);
    assert.doesNotMatch(
      operations,
      /(?:^|\n).* compose .* (?:build api|pull --policy)/,
    );
    const restored = run("restore", resolve(directory, "backup"));
    assert.notEqual(restored.status, 0);
    assert.match(restored.stderr, /fresh installation/);
    assert.equal(await readFile(join(directory, ".env"), "utf8"), before);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

for (const mode of ["local", "public"])
  await test(`restore prepares an empty Docker image cache for ${mode} installations`, async () => {
    const directory = await mkdtemp(join(tmpdir(), "orka-restore-cold-cache-"));
    try {
      for (const name of [
        "bin",
        "cache",
        "backup",
        "deploy/self-hosted",
        "deploy/ec2",
      ])
        await mkdir(join(directory, name), { recursive: true });
      for (const file of ["orka-server", "deploy/self-hosted/restore.sh"])
        await copyFile(file, join(directory, file));
      await writeFile(
        join(directory, "deploy/ec2/restore-check.sh"),
        "#!/bin/sh\nexit 0\n",
      );
      await writeFile(
        join(directory, "backup/operator.env"),
        `COMPOSE_PROJECT_NAME=orka-recovery-fixture\nORKA_SERVER_MODE=${mode}\nDOMAIN=${mode === "local" ? "localhost" : "sync.example.test"}\nORKA_IMAGE=fixture/server:1\n`,
      );
      await writeFile(
        join(directory, "backup/database.dump"),
        "fixture database",
      );
      await writeFile(join(directory, "backup/blobs.tar"), "fixture blobs");
      await writeFile(
        join(directory, "bin/docker"),
        `#!/bin/sh
set -eu
case "$1" in
  ps|volume|info) exit 0 ;;
  image) test -f "$ORKA_TEST_CACHE/api" ;;
  pull) touch "$ORKA_TEST_CACHE/api" ;;
  compose)
    shift
    case "$1" in
      pull) shift; [ "$1" != --policy ] || shift 2; for service in "$@"; do touch "$ORKA_TEST_CACHE/$service"; done ;;
      up)
        db_only=false
        for argument in "$@"; do if [ "$argument" = db ]; then db_only=true; fi; done
        required=db
        if [ "$db_only" = false ]; then required="db auth api"; if [ "$ORKA_TEST_MODE" = public ]; then required="$required caddy"; fi; fi
        for service in $required; do test -f "$ORKA_TEST_CACHE/$service" || { echo "Missing $service image on replacement host" >&2; exit 1; }; done ;;
      exec|run) cat >/dev/null ;;
      version|config) exit 0 ;;
    esac ;;
esac
`,
      );
      await chmod(join(directory, "bin/docker"), 0o755);
      const result = spawnSync(
        "sh",
        ["deploy/self-hosted/restore.sh", join(directory, "backup")],
        {
          cwd: directory,
          encoding: "utf8",
          env: {
            ...process.env,
            PATH: `${join(directory, "bin")}:${process.env.PATH}`,
            ORKA_TEST_CACHE: join(directory, "cache"),
            ORKA_TEST_MODE: mode,
          },
        },
      );
      assert.equal(result.status, 0, result.stderr);
      assert.match(result.stdout, /Recovery completed/);
      assert.deepEqual(
        (await readdir(join(directory, "cache"))).sort(),
        mode === "local"
          ? ["api", "auth", "db"]
          : ["api", "auth", "caddy", "db"],
      );
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

const released = await readFile("deploy/ec2/Caddyfile", "utf8");
// Later releases' Caddyfiles, and an operator's site added to a Caddyfile
// with and without the log filter. None of them shipped.
const nextRelease = released + "\n# A later release\n";
const laterRelease = nextRelease + "# The release after it\n";
const site = 'custom.example.test {\n    respond "Hello"\n}\n';
const changedWithFilter = released + "\n" + site;
const changedWithoutFilter =
  "{$DOMAIN} {\n    reverse_proxy api:8080\n}\n\n" + site;
// The fields of this release's log filter, which a warning lists as lines.
const filterLines = released
  .split("\n")
  .map((line) => line.trim())
  .filter((line) => line.startsWith("request>"));
const digest = (bytes: Buffer | string) =>
  createHash("sha256").update(bytes).digest("hex");

type CaddyInstallation = {
  archive: boolean;
  installed: string | null;
  custom?: string;
};
type CaddyUpgrade = {
  reference?: string;
  image?: string | null;
  shipped?: string[];
  caddyRunning?: boolean;
  reloadFails?: boolean;
};

// A public installation with a fake Docker for upgrades: backups are stubbed,
// Compose succeeds, `docker run ... cat` prints a file of the image, and
// Caddy's reload saves what it reads on stdin and what the installed
// Caddyfile held then. `installed` is the installation's Caddyfile, or null
// for none, and `custom` a Caddyfile that CADDY_CONFIG names.
async function caddyInstallation({
  archive,
  installed,
  custom,
}: CaddyInstallation) {
  const directory = await mkdtemp(join(tmpdir(), "orka-operator-caddy-"));
  for (const name of ["bin", "deploy/self-hosted", "deploy/ec2"])
    await mkdir(join(directory, name), { recursive: true });
  for (const file of [
    "orka-server",
    "configure.sh",
    "deploy/self-hosted/.env.example",
    "deploy/ec2/Caddyfile.shipped",
  ])
    await copyFile(file, join(directory, file));
  await writeFile(join(directory, "deploy/ec2/backup.sh"), 'mkdir -p "$1"\n');
  await writeFile(join(directory, "deploy/ec2/restore-check.sh"), "exit 0\n");
  if (archive)
    await writeFile(join(directory, ".release-image"), "fixture/orka:2\n");
  else await writeFile(join(directory, "deploy/Dockerfile"), "FROM scratch\n");
  const caddyfile = join(directory, "deploy/ec2/Caddyfile");
  if (installed !== null) await writeFile(caddyfile, installed);
  const configured = spawnSync("sh", ["./configure.sh", "sync.example.test"], {
    cwd: directory,
    encoding: "utf8",
  });
  assert.equal(configured.status, 0, configured.stderr);
  if (custom !== undefined) {
    await writeFile(join(directory, "deploy/ec2/custom.caddy"), custom);
    const env = await readFile(join(directory, ".env"), "utf8");
    await writeFile(
      join(directory, ".env"),
      env + "CADDY_CONFIG=custom.caddy\n",
    );
  }
  await writeFile(
    join(directory, "bin/docker"),
    `#!/bin/sh
printf '%s\\n' "$*" >> "$ORKA_TEST_DOCKER_CALLS"
case "$*" in
  "run --rm --pull never --network none --entrypoint cat "*)
    exec cat "$ORKA_TEST_IMAGES/$(printf '%s' "$9" | tr '/:' '__')/\${10#/usr/share/orka/}" ;;
  *" ps -q --status running caddy") if [ "$ORKA_TEST_CADDY_RUNNING" = 1 ]; then echo caddy-container; fi ;;
  *" exec -T caddy caddy reload --config - --adapter caddyfile")
    cat > "$ORKA_TEST_RELOADED"
    cp deploy/ec2/Caddyfile "$ORKA_TEST_INSTALLED_AT_RELOAD" 2>/dev/null
    if [ "$ORKA_TEST_RELOAD_FAILS" = 1 ]; then echo 'Error: adapting config' >&2; exit 1; fi ;;
esac
exit 0
`,
  );
  await chmod(join(directory, "bin/docker"), 0o755);
  const read = (path: string) => readFile(path, "utf8").catch(() => undefined);
  const mode = (path: string) =>
    stat(path).then(
      (file) => file.mode & 0o777,
      () => undefined,
    );
  return {
    // Upgrades to the image `reference`, with `upgrade --image` unless it is
    // the installed one. `image` is the image's Caddyfile, or null for none,
    // and `shipped` its list of shipped Caddyfiles, if it has one.
    async upgrade({
      reference = "fixture/orka:2",
      image = released,
      shipped,
      caddyRunning = true,
      reloadFails = false,
    }: CaddyUpgrade = {}) {
      const files = join(directory, "images", reference.replace(/[/:]/g, "_"));
      await mkdir(files, { recursive: true });
      if (image !== null) await writeFile(join(files, "Caddyfile"), image);
      if (shipped)
        await writeFile(
          join(files, "Caddyfile.shipped"),
          shipped.map((hash) => hash + "\n").join(""),
        );
      const calls = join(directory, "calls"),
        reloaded = join(directory, "reloaded"),
        installedAtReload = join(directory, "installed-at-reload");
      for (const file of [calls, reloaded, installedAtReload])
        await rm(file, { force: true });
      const result = spawnSync(
        "sh",
        [
          "./orka-server",
          "upgrade",
          ...(reference === "fixture/orka:2" ? [] : ["--image", reference]),
        ],
        {
          cwd: directory,
          encoding: "utf8",
          env: {
            ...process.env,
            PATH: `${join(directory, "bin")}:${process.env.PATH}`,
            ORKA_TEST_DOCKER_CALLS: calls,
            ORKA_TEST_IMAGES: join(directory, "images"),
            ORKA_TEST_RELOADED: reloaded,
            ORKA_TEST_INSTALLED_AT_RELOAD: installedAtReload,
            ORKA_TEST_CADDY_RUNNING: caddyRunning ? "1" : "0",
            ORKA_TEST_RELOAD_FAILS: reloadFails ? "1" : "0",
          },
        },
      );
      return {
        result,
        calls: (await readFile(calls, "utf8")).split("\n"),
        caddyfile: await read(caddyfile),
        caddyfileMode: await mode(caddyfile),
        saved: await read(caddyfile + ".new"),
        savedMode: await mode(caddyfile + ".new"),
        rejected: await read(caddyfile + ".rejected"),
        recorded: await read(
          join(directory, ".runtime/installed-caddyfile.sha256"),
        ),
        reloaded: await read(reloaded),
        installedAtReload: await read(installedAtReload),
      };
    },
    remove: () => rm(directory, { recursive: true, force: true }),
  };
}

// One upgrade of a new installation.
async function upgradeWithCaddy({
  archive,
  installed,
  custom,
  ...upgrade
}: CaddyInstallation & CaddyUpgrade) {
  const installation = await caddyInstallation({ archive, installed, custom });
  try {
    return await installation.upgrade(upgrade);
  } finally {
    await installation.remove();
  }
}

// Checks that the upgrade reloaded Caddy after starting the services and
// before doctor, without restarting it.
function assertReloadedInPlace(calls: string[]) {
  const position = (pattern: RegExp) =>
    calls.findIndex((call) => pattern.test(call));
  const reload = position(/ exec -T caddy caddy reload /);
  assert.ok(position(/ up --no-build /) < reload, "reload after start");
  assert.ok(
    reload < position(/ exec -T api orka-server doctor$/),
    "reload before doctor",
  );
  assert.equal(
    calls.filter((call) => / (?:restart|stop|down|rm)\b.*caddy/.test(call))
      .length,
    0,
    "Caddy keeps running",
  );
}

await test("a checkout's upgrade loads its pulled Caddyfile into a running Caddy", async () => {
  const upgraded = await upgradeWithCaddy({
    archive: false,
    installed: released,
  });
  assert.equal(upgraded.result.status, 0, upgraded.result.stderr);
  assert.equal(upgraded.reloaded, released);
  assert.match(
    upgraded.result.stdout,
    /Caddy loaded deploy\/ec2\/Caddyfile without restarting/,
  );
  assert.equal(
    upgraded.calls.some((call) => call.startsWith("run ")),
    false,
    "a checkout keeps the Caddyfile Git gave it",
  );
  assertReloadedInPlace(upgraded.calls);
});

// Checks that a warning lists every line of the release's log filter, as
// `reference` has them, and shows how to check and load `loaded`.
function assertFilterWarning(
  warning: string,
  loaded: string,
  reference: string,
) {
  assert.ok(
    warning.includes(
      `${loaded}'s log filter is missing these lines from ${reference}:\n` +
        filterLines.map((line) => `    ${line}\n`).join(""),
    ),
    warning,
  );
  assert.match(
    warning,
    /invite links, signed blob links, sign-in tokens and keys/,
  );
  // Caddy keeps one filter per field and merges only regexps.
  assert.match(
    warning,
    /Remove an older request>uri query \{ \.\.\. \} filter from that block if it has one: a regexp added after it silently replaces it, and one added before it stops the file from loading\./,
  );
  for (const command of ["validate", "reload"])
    assert.ok(
      warning.includes(
        `docker compose exec -T caddy caddy ${command} --config - --adapter caddyfile < ${loaded}`,
      ),
      `The warning must show how to ${command} ${loaded}`,
    );
}

const ranDoctor = (calls: string[]) =>
  calls.some((call) => / exec -T api orka-server doctor$/.test(call));

await test("an archive's upgrade loads a release's Caddyfile before it replaces one that a release shipped", async () => {
  const upgraded = await upgradeWithCaddy({
    archive: true,
    installed: released,
    image: nextRelease,
  });
  assert.equal(upgraded.result.status, 0, upgraded.result.stderr);
  assert.equal(upgraded.reloaded, nextRelease);
  assert.equal(
    upgraded.installedAtReload,
    released,
    "Caddy loads the release's Caddyfile while the old one is still installed",
  );
  assert.equal(upgraded.caddyfile, nextRelease);
  assert.equal(upgraded.caddyfileMode, 0o644);
  assert.equal(upgraded.recorded, digest(nextRelease) + "\n");
  assert.equal(upgraded.saved, undefined);
  assert.doesNotMatch(upgraded.result.stderr, /local changes/);
  assertReloadedInPlace(upgraded.calls);
});

await test("an archive's upgrade replaces a Caddyfile that its image's list names", async () => {
  // Neither the archive's list nor a record of upgrade's knows this file.
  const upgraded = await upgradeWithCaddy({
    archive: true,
    installed: nextRelease,
    image: laterRelease,
    shipped: [digest(released), digest(nextRelease)],
  });
  assert.equal(upgraded.result.status, 0, upgraded.result.stderr);
  assert.equal(upgraded.caddyfile, laterRelease);
  assert.equal(upgraded.saved, undefined);
  assert.doesNotMatch(upgraded.result.stderr, /local changes/);
});

await test("an archive's second image-only upgrade replaces the Caddyfile the first one installed", async () => {
  const installation = await caddyInstallation({
    archive: true,
    installed: released,
  });
  try {
    const first = await installation.upgrade({
      reference: "fixture/orka:3",
      image: nextRelease,
    });
    assert.equal(first.result.status, 0, first.result.stderr);
    assert.equal(first.caddyfile, nextRelease);
    // Neither image lists its Caddyfile, so only upgrade's record of what it
    // installed shows that the file is unchanged.
    const second = await installation.upgrade({
      reference: "fixture/orka:4",
      image: laterRelease,
    });
    assert.equal(second.result.status, 0, second.result.stderr);
    assert.equal(second.caddyfile, laterRelease);
    assert.equal(second.saved, undefined);
    assert.doesNotMatch(second.result.stderr, /local changes/);
  } finally {
    await installation.remove();
  }
});

await test("an archive's upgrade keeps a changed Caddyfile, saves the release's beside it and warns", async () => {
  const kept = await upgradeWithCaddy({
    archive: true,
    installed: changedWithoutFilter,
  });
  assert.equal(kept.result.status, 0, kept.result.stderr);
  assert.equal(kept.caddyfile, changedWithoutFilter);
  assert.equal(kept.saved, released);
  assert.equal(kept.savedMode, 0o644);
  assert.equal(kept.recorded, undefined);
  // The upgrade goes on with the operator's file.
  assert.equal(kept.reloaded, changedWithoutFilter);
  assertReloadedInPlace(kept.calls);
  assert.match(
    kept.result.stderr,
    /deploy\/ec2\/Caddyfile has local changes, so upgrade kept it and saved this release's version as deploy\/ec2\/Caddyfile\.new/,
  );
  assertFilterWarning(
    kept.result.stderr,
    "deploy/ec2/Caddyfile",
    "deploy/ec2/Caddyfile.new",
  );
  // A changed file that already has the filter only hears about Caddyfile.new.
  const filtered = await upgradeWithCaddy({
    archive: true,
    installed: changedWithFilter,
  });
  assert.equal(filtered.result.status, 0, filtered.result.stderr);
  assert.equal(filtered.caddyfile, changedWithFilter);
  assert.equal(filtered.saved, released);
  assert.match(filtered.result.stderr, /has local changes/);
  assert.match(filtered.result.stderr, /caddy validate --config -/);
  assert.doesNotMatch(filtered.result.stderr, /missing these lines/);
});

for (const archive of [false, true])
  await test(`an upgrade warns when the Caddyfile that CADDY_CONFIG names lacks the log filter (${archive ? "operator archive" : "checkout"})`, async () => {
    const custom = await upgradeWithCaddy({
      archive,
      installed: released,
      custom: changedWithoutFilter,
      image: nextRelease,
    });
    assert.equal(custom.result.status, 0, custom.result.stderr);
    assert.equal(custom.reloaded, changedWithoutFilter);
    assertFilterWarning(
      custom.result.stderr,
      "deploy/ec2/custom.caddy",
      "deploy/ec2/Caddyfile",
    );
    // An archive keeps deploy/ec2/Caddyfile current to compare against.
    assert.equal(custom.caddyfile, archive ? nextRelease : released);
    const filtered = await upgradeWithCaddy({
      archive,
      installed: released,
      custom: changedWithFilter,
    });
    assert.equal(filtered.result.status, 0, filtered.result.stderr);
    assert.equal(filtered.reloaded, changedWithFilter);
    assert.doesNotMatch(filtered.result.stderr, /missing these lines/);
  });

await test("an archive's upgrade says when its image has no Caddyfile", async () => {
  const upgraded = await upgradeWithCaddy({
    archive: true,
    installed: released,
    image: null,
  });
  assert.equal(upgraded.result.status, 0, upgraded.result.stderr);
  assert.match(
    upgraded.result.stderr,
    /Could not read a Caddyfile from fixture\/orka:2, so upgrade left deploy\/ec2\/Caddyfile as it is/,
  );
  assert.equal(upgraded.caddyfile, released);
  assert.equal(upgraded.saved, undefined);
  assert.equal(upgraded.reloaded, released);
});

await test("an archive's upgrade installs a missing Caddyfile", async () => {
  const upgraded = await upgradeWithCaddy({ archive: true, installed: null });
  assert.equal(upgraded.result.status, 0, upgraded.result.stderr);
  assert.equal(upgraded.caddyfile, released);
  assert.equal(upgraded.caddyfileMode, 0o644);
  assert.equal(upgraded.recorded, digest(released) + "\n");
  assert.equal(upgraded.saved, undefined);
  assert.equal(upgraded.reloaded, released);
});

await test("a checkout's Caddyfile that doesn't load leaves Caddy's configuration and stops the upgrade", async () => {
  const refused = await upgradeWithCaddy({
    archive: false,
    installed: released,
    reloadFails: true,
  });
  assert.notEqual(refused.result.status, 0);
  assert.match(refused.result.stderr, /Error: adapting config/);
  assert.match(
    refused.result.stderr,
    /Caddy kept its previous configuration because deploy\/ec2\/Caddyfile did not load/,
  );
  assert.equal(ranDoctor(refused.calls), false);
});

await test("an archive's upgrade keeps its Caddyfile when Caddy rejects the release's", async () => {
  const installation = await caddyInstallation({
    archive: true,
    installed: released,
  });
  try {
    const refused = await installation.upgrade({
      image: nextRelease,
      reloadFails: true,
    });
    assert.notEqual(refused.result.status, 0);
    assert.equal(refused.reloaded, nextRelease);
    assert.equal(refused.caddyfile, released);
    assert.equal(refused.rejected, nextRelease);
    assert.equal(refused.recorded, undefined);
    assert.match(refused.result.stderr, /Error: adapting config/);
    assert.match(
      refused.result.stderr,
      /Caddy kept its previous configuration[^\n]*left deploy\/ec2\/Caddyfile as it was[^\n]*deploy\/ec2\/Caddyfile\.rejected/,
    );
    assert.equal(ranDoctor(refused.calls), false);
    // A later upgrade that Caddy accepts installs it and drops the rejected
    // copy.
    const retried = await installation.upgrade({ image: nextRelease });
    assert.equal(retried.result.status, 0, retried.result.stderr);
    assert.equal(retried.caddyfile, nextRelease);
    assert.equal(retried.rejected, undefined);
  } finally {
    await installation.remove();
  }
});

await test("an archive's upgrade installs the Caddyfile and leaves a stopped Caddy alone", async () => {
  const stopped = await upgradeWithCaddy({
    archive: true,
    installed: released,
    image: nextRelease,
    caddyRunning: false,
  });
  assert.equal(stopped.result.status, 0, stopped.result.stderr);
  assert.equal(stopped.caddyfile, nextRelease);
  assert.equal(stopped.recorded, digest(nextRelease) + "\n");
  assert.equal(stopped.reloaded, undefined);
});

await test("the shipped Caddyfile list has every Caddyfile in the history", async () => {
  const shipped = (
    await readFile("deploy/ec2/Caddyfile.shipped", "utf8")
  ).split("\n");
  assert.ok(
    shipped.includes(digest(released)),
    "Add the new deploy/ec2/Caddyfile's SHA-256 to deploy/ec2/Caddyfile.shipped",
  );
  // A shallow clone or a copy without Git checks fewer versions.
  const history = spawnSync(
    "git",
    ["log", "--format=%H", "--", "deploy/ec2/Caddyfile"],
    { encoding: "utf8" },
  );
  for (const commit of history.status === 0
    ? history.stdout.split("\n").filter(Boolean)
    : []) {
    const version = spawnSync("git", [
      "show",
      `${commit}:./deploy/ec2/Caddyfile`,
    ]);
    if (version.status === 0)
      assert.ok(
        shipped.includes(digest(version.stdout)),
        `deploy/ec2/Caddyfile from ${commit} is missing from deploy/ec2/Caddyfile.shipped`,
      );
  }
});

await test("session cleanup operator defaults to preview and forwards only explicit apply", async () => {
  const directory = await mkdtemp(
    join(tmpdir(), "orka-operator-session-retention-"),
  );
  try {
    await mkdir(join(directory, "deploy/self-hosted"), { recursive: true });
    for (const file of [
      "orka-server",
      "configure.sh",
      "deploy/self-hosted/.env.example",
    ])
      await copyFile(file, join(directory, file));
    const configured = spawnSync("sh", ["./configure.sh", "localhost"], {
      cwd: directory,
      encoding: "utf8",
    });
    assert.equal(configured.status, 0, configured.stderr);
    const before = await readFile(join(directory, ".env"), "utf8");
    const bin = join(directory, "bin"),
      calls = join(directory, "calls");
    await mkdir(bin);
    await writeFile(
      join(bin, "docker"),
      '#!/bin/sh\nprintf "%s\\n" "$*" >> "$ORKA_TEST_DOCKER_CALLS"\nexit 0\n',
    );
    await chmod(join(bin, "docker"), 0o755);
    const run = (...args: string[]) =>
      spawnSync("sh", ["./orka-server", "prune-session-history", ...args], {
        cwd: directory,
        encoding: "utf8",
        env: {
          ...process.env,
          PATH: `${bin}:${process.env.PATH}`,
          ORKA_TEST_DOCKER_CALLS: calls,
        },
      });
    assert.equal(run().status, 0);
    assert.equal(run("--apply").status, 0);
    assert.notEqual(run("--unknown").status, 0);
    assert.notEqual(run("--apply", "--apply").status, 0);
    const operations = await readFile(calls, "utf8");
    assert.match(operations, /exec -T api orka-server prune-session-history\n/);
    assert.match(
      operations,
      /exec -T api orka-server prune-session-history --apply\n/,
    );
    assert.equal(
      (operations.match(/exec -T api orka-server prune-session-history/g) ?? [])
        .length,
      2,
    );
    assert.equal(await readFile(join(directory, ".env"), "utf8"), before);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

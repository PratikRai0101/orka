import assert from "node:assert/strict";
import { test } from "node:test";
import { execFile } from "node:child_process";
import {
  chmod,
  mkdir,
  mkdtemp,
  readFile,
  realpath,
  rm,
  stat,
  symlink,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);
const resolver = resolve("plugins/orka/libexec/orka-mcp");
// Bundle id checks read Info.plist with macOS tools.
const macOnly = { skip: process.platform !== "darwin" };

const plist = (id: string) => `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${id}</string></dict></plist>
`;

async function executable(path: string, body: string) {
  await mkdir(dirname(path), { recursive: true });
  await writeFile(path, `#!/bin/sh\n${body}\n`);
  await chmod(path, 0o755);
  return path;
}

async function fixture() {
  const root = await realpath(
    await mkdtemp(join(tmpdir(), "orka-resolver-test-")),
  );
  const home = join(root, "home");
  const stubs = join(root, "stubs");
  await mkdir(home, { recursive: true });
  // Keep the real Spotlight out of the test, and notice any osascript call.
  await executable(join(stubs, "osascript"), `touch '${root}/osascript-ran'`);
  await executable(join(stubs, "mdfind"), "exit 0");
  // A fake codesign on PATH must never be used for the trust check.
  await executable(
    join(stubs, "codesign"),
    `touch '${root}/path-codesign-ran'`,
  );
  // The verify stub passes for every app unless a test writes "fail", so
  // location checks alone must keep decoys out. It logs its arguments.
  const verify = join(root, "verify");
  await executable(
    verify,
    `printf '%s\\n' "$*" >> '${root}/verify-calls'; [ ! -f '${root}/fail' ]`,
  );
  const bridge = (path: string) =>
    executable(path, 'printf "ran %s %s\\n" "$0" "$*"');
  const app = async (path: string, id = "com.relay.portable-workspace") => {
    await mkdir(join(path, "Contents"), { recursive: true });
    await writeFile(join(path, "Contents", "Info.plist"), plist(id));
    return bridge(join(path, "Contents", "MacOS", "portable-workspace-mac"));
  };
  const resolve = (
    env: Record<string, string> = {},
    args = ["--orka-plugin"],
  ) =>
    run("/bin/sh", [resolver, ...args], {
      env: {
        HOME: home,
        PATH: `${stubs}:/usr/bin:/bin`,
        ORKA_PLUGIN_CODESIGN: verify,
        ORKA_PLUGIN_MDFIND: join(stubs, "mdfind"),
        ORKA_PLUGIN_APPLICATIONS_DIR: join(root, "Applications"),
        ...env,
      },
    });
  const record = async (contents: string, profile?: string) => {
    const state = join(home, "Library/Application Support/com.orka.v1");
    const path = profile
      ? join(state, "profiles", profile, "plugin-bridge")
      : join(state, "plugin-bridge");
    await mkdir(dirname(path), { recursive: true });
    await writeFile(path, contents);
    return path;
  };
  return { root, home, stubs, bridge, app, resolve, record };
}

await test("ORKA_PLUGIN_BIN wins and relative values are rejected", async () => {
  const f = await fixture();
  try {
    const custom = await f.bridge(join(f.root, "custom", "orka-desktop"));
    await f.record(
      `${await f.bridge(join(f.root, "recorded", "orka-desktop"))}\n`,
    );
    const { stdout } = await f.resolve({ ORKA_PLUGIN_BIN: custom }, [
      "--orka-plugin",
      "--profile",
      "demo",
    ]);
    assert.equal(stdout, `ran ${custom} --orka-plugin --profile demo\n`);
    for (const value of [
      "custom/orka-desktop",
      "",
      join(f.root, "custom", "other"),
    ])
      await assert.rejects(
        f.resolve({ ORKA_PLUGIN_BIN: value }),
        /ORKA_PLUGIN_BIN must be the absolute path/,
      );
  } finally {
    await rm(f.root, { recursive: true, force: true });
  }
});

await test("the desktop path file is used per profile and skipped when invalid", async () => {
  const f = await fixture();
  try {
    const recorded = await f.bridge(join(f.root, "recorded", "orka-desktop"));
    const path = await f.record(`${recorded}\n`);
    assert.equal((await f.resolve()).stdout, `ran ${recorded} --orka-plugin\n`);
    const profiled = await f.bridge(join(f.root, "profiled", "orka-desktop"));
    await f.record(`${profiled}\n`, "demo");
    assert.equal(
      (await f.resolve({}, ["--orka-plugin", "--profile", "demo"])).stdout,
      `ran ${profiled} --orka-plugin --profile demo\n`,
    );
    assert.equal(
      (await f.resolve({ ORKA_PROFILE: "demo" })).stdout,
      `ran ${profiled} --orka-plugin\n`,
    );
    for (const contents of [
      "relative/orka-desktop\n",
      `${recorded}\n${recorded}\n`,
      `${join(f.root, "recorded", "not-orka")}\n`,
    ]) {
      await writeFile(path, contents);
      await assert.rejects(f.resolve(), /could not find the Thencee app/);
    }
    await rm(path);
    const target = await f.record(`${recorded}\n`, "elsewhere");
    await symlink(target, path);
    await assert.rejects(f.resolve(), /could not find the Thencee app/);
  } finally {
    await rm(f.root, { recursive: true, force: true });
  }
});

await test("never uses a lookup that can launch Orka", async () => {
  const code = (await readFile(resolver, "utf8"))
    .split("\n")
    .filter((line) => !line.trimStart().startsWith("#"))
    .join("\n");
  assert.doesNotMatch(
    code,
    /osascript|path to application|\bopen\s+-|\/usr\/bin\/open|lsappinfo|launchctl|LSOpen/,
  );
});

await test(
  "Spotlight only trusts Orka-signed apps in the Applications folders",
  macOnly,
  async () => {
    const f = await fixture();
    try {
      const wrong = join(f.root, "Applications", "Wrong.app");
      await f.app(wrong, "com.example.other");
      const tools = join(f.root, "Tools", "Orka.app");
      await f.app(tools);
      const user = join(f.home, "Applications", "Orka Beta.app");
      const system = join(f.root, "Applications", "Orka Beta.app");
      const userBinary = await f.app(user);
      const systemBinary = await f.app(system);
      await executable(
        join(f.stubs, "mdfind"),
        `printf '%s\\n' '${wrong}' '${tools}' '${user}' '${system}'`,
      );
      await writeFile(join(f.root, "fail"), "");
      await assert.rejects(f.resolve(), /could not find the Thencee app/);
      const calls = await readFile(join(f.root, "verify-calls"), "utf8");
      assert.match(
        calls,
        /^--verify --deep --strict --all-architectures -R=anchor apple generic and identifier "com\.relay\.portable-workspace" and certificate leaf\[subject\.OU\] = "4H62787SYY" and certificate leaf\[field\.1\.2\.840\.113635\.100\.6\.1\.13\] exists \//m,
      );
      await rm(join(f.root, "fail"));
      assert.equal(
        (await f.resolve()).stdout,
        `ran ${systemBinary} --orka-plugin\n`,
      );
      await rm(system, { recursive: true });
      assert.equal(
        (await f.resolve()).stdout,
        `ran ${userBinary} --orka-plugin\n`,
      );
      await rm(user, { recursive: true });
      // Outside the Applications folders, even an Orka-signed hit is ignored.
      await assert.rejects(f.resolve(), /could not find the Thencee app/);
      await assert.rejects(stat(join(f.root, "osascript-ran")));
      await assert.rejects(stat(join(f.root, "path-codesign-ran")));
    } finally {
      await rm(f.root, { recursive: true, force: true });
    }
  },
);

await test(
  "a node_modules decoy found by Spotlight never runs",
  macOnly,
  async () => {
    const f = await fixture();
    try {
      const decoy = join(f.root, "repo", "node_modules", "evil", "Orka.app");
      await f.app(decoy);
      await executable(join(f.stubs, "mdfind"), `printf '%s\\n' '${decoy}'`);
      await assert.rejects(
        f.resolve(),
        (error: { code: number; stdout: string }) => {
          assert.equal(error.code, 1);
          assert.equal(error.stdout, "");
          return true;
        },
      );
      const real = await f.app(join(f.root, "Applications", "Orka.app"));
      assert.equal((await f.resolve()).stdout, `ran ${real} --orka-plugin\n`);
    } finally {
      await rm(f.root, { recursive: true, force: true });
    }
  },
);

await test(
  "the path file accepts an unsigned recorded app but not update leftovers",
  macOnly,
  async () => {
    const f = await fixture();
    try {
      await writeFile(join(f.root, "fail"), "");
      const dev = await f.app(join(f.root, "Previous", "Orka Dev.app"));
      await f.record(`${dev}\n`);
      assert.equal((await f.resolve()).stdout, `ran ${dev} --orka-plugin\n`);
      const leftover = await f.app(
        join(
          f.home,
          "Library/Application Support/com.orka.updates/x/Previous/Orka.app",
        ),
      );
      await f.record(`${leftover}\n`);
      await assert.rejects(f.resolve(), /could not find the Thencee app/);
      const wrong = join(f.root, "Wrong.app");
      await f.app(wrong, "com.example.other");
      await f.record(
        `${join(wrong, "Contents/MacOS/portable-workspace-mac")}\n`,
      );
      await assert.rejects(f.resolve(), /could not find the Thencee app/);
    } finally {
      await rm(f.root, { recursive: true, force: true });
    }
  },
);

await test(
  "falls back to Applications folders and fails clearly",
  macOnly,
  async () => {
    const f = await fixture();
    try {
      await assert.rejects(
        f.resolve(),
        (error: { code: number; stderr: string }) => {
          assert.equal(error.code, 1);
          assert.match(
            error.stderr,
            /could not find the Thencee app.*ORKA_PLUGIN_BIN/,
          );
          return true;
        },
      );
      const user = await f.app(join(f.home, "Applications", "Orka.app"));
      assert.equal((await f.resolve()).stdout, `ran ${user} --orka-plugin\n`);
      const system = await f.app(join(f.root, "Applications", "Orka.app"));
      assert.equal((await f.resolve()).stdout, `ran ${system} --orka-plugin\n`);
      const renamed = await f.app(join(f.root, "Applications", "Thencee.app"));
      assert.equal(
        (await f.resolve()).stdout,
        `ran ${renamed} --orka-plugin\n`,
      );
    } finally {
      await rm(f.root, { recursive: true, force: true });
    }
  },
);

const shipped = "/Applications/Orka.app";
await test(
  "a signed Orka copy with a swapped bridge binary is refused",
  {
    skip:
      process.platform !== "darwin" ||
      !existsSync(`${shipped}/Contents/MacOS/portable-workspace-mac`),
  },
  async () => {
    const f = await fixture();
    try {
      const app = join(f.root, "Applications", "Orka.app");
      await mkdir(dirname(app), { recursive: true });
      await run("/usr/bin/ditto", [shipped, app]);
      // The untouched copy still verifies, so the failure below is the swap.
      await run("/usr/bin/codesign", ["--verify", "--deep", "--strict", app]);
      await rm(join(app, "Contents/MacOS/portable-workspace-mac"));
      await f.bridge(join(app, "Contents/MacOS/portable-workspace-mac"));
      await assert.rejects(
        f.resolve({ ORKA_PLUGIN_CODESIGN: "" }),
        (error: { code: number; stdout: string }) => {
          assert.equal(error.code, 1);
          assert.equal(error.stdout, "");
          return true;
        },
      );
    } finally {
      await rm(f.root, { recursive: true, force: true });
    }
  },
);

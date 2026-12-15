import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, sep } from "node:path";
import test from "node:test";
import { check } from "../scripts/check-engine-boundary.js";

const desktopGate = '#[cfg(feature = "desktop")]\n';
/** A crate root that declares the desktop modules for the desktop build. */
const root = (profilesGate = desktopGate) =>
  `mod engine;\n${profilesGate}mod profiles;\n${desktopGate}mod updates;\nfn main() {}\n`;

/**
 * What the check reports when `engine.rs` holds `code` and `files` hold the
 * other files beside it, by path, with places relative to the crate.
 */
function problems(
  code: string,
  files: Record<string, string> = {},
  engineBuild: string[] = [],
) {
  const source = mkdtempSync(join(tmpdir(), "engine-boundary-"));
  try {
    writeFileSync(join(source, "main.rs"), root());
    writeFileSync(join(source, "profiles.rs"), "pub fn current() {}\n");
    writeFileSync(join(source, "updates.rs"), "pub fn executable() {}\n");
    writeFileSync(join(source, "engine.rs"), code);
    for (const [path, text] of Object.entries(files)) {
      mkdirSync(dirname(join(source, path)), { recursive: true });
      writeFileSync(join(source, path), text);
    }
    const boundary = {
      engine: ["engine"],
      desktop: ["main", "profiles", "updates"],
      engineBuild,
    };
    return check(source, boundary).map((problem) =>
      problem.replaceAll(source + sep, ""),
    );
  } finally {
    rmSync(source, { recursive: true });
  }
}

/** An engine function whose body is `lines`, one statement each, from line 2. */
const run = (...lines: string[]) =>
  `pub fn run() {\n${lines.map((line) => `    ${line}\n`).join("")}}\n`;
const executable = "crate::updates::executable();";

await test("every desktop reference fails, with each place it occurs", () => {
  assert.deepEqual(problems(run()), []);
  assert.deepEqual(problems(run(executable, executable)), [
    "engine -> updates::executable (engine.rs:2, engine.rs:3)",
  ]);
  assert.deepEqual(problems(run(executable, "crate::profiles::current();")), [
    "engine -> updates::executable (engine.rs:2)",
    "engine -> profiles::current (engine.rs:3)",
  ]);
  assert.deepEqual(problems("pub(crate) use crate::updates;\n"), [
    "engine -> updates (engine.rs:1)",
  ]);
});

await test("Tauri is found through a global path, another name or a command attribute", () => {
  const handle = (tauri: string) =>
    `pub fn run(app: &${tauri}::AppHandle) {}\n`;
  assert.deepEqual(problems(handle("::tauri")), [
    "engine -> tauri (engine.rs:1)",
  ]);
  for (const declaration of ["use tauri as t;", "extern crate tauri as t;"])
    assert.deepEqual(problems(`${declaration}\n${handle("t")}`), [
      "engine -> tauri (engine.rs:1, engine.rs:2)",
    ]);
  assert.deepEqual(problems(`#[tauri::command]\n${handle("::tauri")}`), [
    "engine -> tauri (engine.rs:1, engine.rs:2)",
  ]);
});

await test("a desktop path is found after self, a single colon or another crate name", () => {
  const imported = "engine -> updates (engine.rs:1)";
  const executables = (places: string) =>
    `engine -> updates::executable (${places})`;
  for (const [code, ...expected] of [
    [
      `use crate::updates;\n${run("self::updates::executable();", "updates::executable();")}`,
      imported,
      executables("engine.rs:3, engine.rs:4"),
    ],
    [
      `use crate::updates;\nuse self::updates::executable;\n${run("executable();", "updates::executable();")}`,
      imported,
      executables("engine.rs:2, engine.rs:5"),
    ],
    [
      run(
        'serde_json::json!({"path":crate::updates::executable()});',
        executable,
      ),
      executables("engine.rs:2, engine.rs:3"),
    ],
    [
      `extern crate self as orka;\n${run("orka::updates::executable();", executable)}`,
      executables("engine.rs:3, engine.rs:4"),
    ],
  ])
    assert.deepEqual(problems(code), expected, code);
});

await test("a glob of the crate root fails, but a glob of an engine module does not", () => {
  for (const code of [
    "use crate::*;\n",
    "pub(crate) use crate::*;\n",
    "use super::*;\n",
    "use self::super::*;\n",
  ])
    assert.deepEqual(problems(code), ["engine -> main::* (engine.rs:1)"], code);
  assert.deepEqual(
    problems(`use crate::*;\n${run("updates::executable();")}`),
    [
      "engine -> main::* (engine.rs:1)",
      "engine -> updates::executable (engine.rs:3)",
    ],
  );
  assert.deepEqual(problems("mod inner {\n    use super::*;\n}\n"), []);
  assert.deepEqual(
    problems("mod inner;\n", { "engine/inner.rs": "use super::*;\n" }),
    [],
  );
  assert.deepEqual(
    problems("#[cfg(test)]\nmod tests {\n    use super::*;\n}\n"),
    [],
  );
});

await test("a desktop path is found through an alias of the crate, which may not be re-exported", () => {
  assert.deepEqual(
    problems(`use crate as c;\n${run("c::updates::executable();")}`),
    ["engine -> updates::executable (engine.rs:3)"],
  );
  assert.deepEqual(
    problems(`pub(crate) use crate as c;\n${run("c::updates::executable();")}`),
    [
      "engine -> main (engine.rs:1)",
      "engine -> updates::executable (engine.rs:3)",
    ],
  );
  assert.deepEqual(problems("pub(crate) extern crate self as orka;\n"), [
    "engine -> main (engine.rs:1)",
  ]);
});

await test("test code is skipped, and only test code", () => {
  const helper = (cfg: string) =>
    `#[cfg(${cfg})]\nfn helper() {\n    ${executable}\n}\n`;
  for (const cfg of ["test", "all(test, unix)"])
    assert.deepEqual(problems(helper(cfg)), [], cfg);
  assert.deepEqual(problems(run("#[cfg(test)]", executable)), []);
  assert.deepEqual(
    problems('#[cfg(test)]\n#[path = "engine_tests.rs"]\nmod tests;\n', {
      "engine_tests.rs": `use crate::updates;\n${run(executable)}`,
    }),
    [],
  );
  for (const cfg of ["any(test, debug_assertions)", "not(test)"])
    assert.deepEqual(
      problems(helper(cfg)),
      ["engine -> updates::executable (engine.rs:3)"],
      cfg,
    );
  assert.deepEqual(problems(`${helper("test")}${run(executable)}`), [
    "engine -> updates::executable (engine.rs:6)",
  ]);
  assert.deepEqual(problems(run("#[cfg(test)]", "let _ = 1;", executable)), [
    "engine -> updates::executable (engine.rs:4)",
  ]);
});

await test("the crate root declares desktop modules only for the desktop build", () => {
  const ungated = [
    'profiles is a desktop module, so main.rs must declare it with #[cfg(feature = "desktop")].',
  ];
  for (const gate of [
    desktopGate,
    '#[cfg(all(feature = "desktop", unix))]\n',
    '#[cfg(all(unix, feature = "desktop"))]\n',
    '#[cfg(all(unix, all(target_os = "macos", feature = "desktop")))]\n',
    '#[allow(dead_code)]\n#[cfg(feature = "desktop")]\n',
  ])
    assert.deepEqual(problems("", { "main.rs": root(gate) }), [], gate);
  for (const gate of [
    "",
    '#[cfg(not(feature = "desktop"))]\n',
    '#[cfg(any(unix, feature = "desktop"))]\n',
    '#[cfg(all(unix, not(feature = "desktop")))]\n',
    '#[cfg(all(unix, any(windows, feature = "desktop")))]\n',
    '// #[cfg(feature = "desktop")]\n',
  ])
    assert.deepEqual(problems("", { "main.rs": root(gate) }), ungated, gate);
  assert.deepEqual(problems("", { "main.rs": root("") }, ["profiles"]), []);
});

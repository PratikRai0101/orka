import assert from "node:assert/strict";
import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  extract,
  extractFunction,
  mirrorProblems,
  mirrorReport,
  updateMirror,
} from "./cli-mirror.js";

const repository = fileURLToPath(new URL("..", import.meta.url));
const app = "apps/mac/src-tauri/src";
const invite = "components/projects/project-invite.ts";
// Rust files are under the native source, TypeScript under the interface's.
const folder = (file: string) => (file.endsWith(".ts") ? "apps/mac/src" : app);

// A scratch copy of the lock and the app files it names, never the app.
function scratch(t: { after: (done: () => void) => void }) {
  const root = mkdtempSync(join(tmpdir(), "orka-cli-mirror-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const lock = readFileSync(join(repository, "cli/mirror.lock"), "utf8");
  mkdirSync(join(root, "cli"));
  writeFileSync(join(root, "cli/mirror.lock"), lock);
  for (const line of lock.split("\n")) {
    if (!line || line.startsWith("#")) continue;
    const file = line.split(" ")[0];
    const path = join(folder(file), file);
    mkdirSync(dirname(join(root, path)), { recursive: true });
    cpSync(join(repository, path), join(root, path));
  }
  const edit = (file: string, change: (text: string) => string) => {
    const path = join(root, folder(file), file);
    writeFileSync(path, change(readFileSync(path, "utf8")));
  };
  return { root, edit };
}

void test("a changed app item fails the check until the lock is updated", (t) => {
  const { root, edit } = scratch(t);
  assert.deepEqual(mirrorProblems(root), []);

  // Reindenting isn't a change.
  edit("sources.rs", (text) => text.replaceAll("\n    ", "\n\t"));
  edit(invite, (text) => text.replaceAll("\n  ", "\n\t"));
  assert.deepEqual(mirrorProblems(root), []);

  edit("sources.rs", (text) =>
    text.replace(/(fn too_broad\([^{]*\{)/, '$1\n    let _ = "new";'),
  );
  edit("plans.rs", (text) => text.replace(/\bfn title\(/, "fn heading("));
  edit("plans.rs", (text) =>
    text.replace(/const MAX_SIZE: u64 = [\d_]+;/, "const MAX_SIZE: u64 = 1;"),
  );
  // A change after a function's return type counts too.
  edit(invite, (text) =>
    text.replace("input.length > 2048", "input.length > 4096"),
  );
  edit(invite, (text) =>
    text.replace(/function inviteExpiry\(/, "function inviteExpiresIn("),
  );
  const problems = mirrorProblems(root);
  assert.deepEqual(problems, [
    `${invite} inviteExpiry: not found in apps/mac/src/${invite}`,
    `${invite} parseProjectInvite`,
    "plans.rs MAX_SIZE",
    `plans.rs title: not found in ${app}/plans.rs`,
    "sources.rs too_broad",
  ]);
  assert.match(mirrorReport(problems), /bun scripts\/cli-mirror\.ts --update/);

  // A missing item can't be recorded; a changed one can.
  assert.throws(() => updateMirror(root), /inviteExpiry isn't in/);
  edit(invite, (text) =>
    text.replace(/function inviteExpiresIn\(/, "function inviteExpiry("),
  );
  assert.throws(() => updateMirror(root), /title isn't in/);
  edit("plans.rs", (text) => text.replace(/\bfn heading\(/, "fn title("));
  updateMirror(root);
  assert.deepEqual(mirrorProblems(root), []);
});

void test("items end where their definitions end", () => {
  const text = [
    'const LIMIT: [&str; 2] = ["a;", "}"];',
    "",
    "#[cfg(unix)]",
    "fn pick(bytes: [u8; 4]) -> char {",
    "    // A } in a comment, /* and here */",
    "    let quote = '\"';",
    "    let brace = '}';",
    '    let raw = r#"}"#;',
    '    let text = "\\"}";',
    "    let _: Vec<&'static str> = vec![];",
    "    if bytes[0] == 0 { quote } else { brace }",
    "}",
    "",
    "#[cfg(not(unix))]",
    "fn pick(_: [u8; 4]) -> char {",
    "    'x'",
    "}",
    "",
    "impl Thing {",
    "    pub(crate) fn pick(&self) {}",
    "}",
    "",
    "fn after() {}",
  ].join("\n");
  assert.deepEqual(extract(text, "LIMIT"), [
    'const LIMIT: [&str; 2] = ["a;", "}"];',
  ]);
  const pick = extract(text, "pick");
  assert.equal(pick.length, 3);
  assert.ok(
    pick[0].startsWith("#[cfg(unix)]\nfn pick(") &&
      pick[0].endsWith("brace }\n}"),
  );
  assert.ok(
    pick[1].startsWith("#[cfg(not(unix))]\n") && pick[1].endsWith("'x'\n}"),
  );
  assert.deepEqual(extract(text, "Thing::pick"), [
    "    pub(crate) fn pick(&self) {}",
  ]);
  assert.deepEqual(extract(text, "missing"), []);
});

void test("TypeScript functions end at their own closing line", () => {
  const text = [
    "export function parse(value: string): {",
    "  token: string;",
    "} {",
    "  const close = `}`;",
    "  if (value) {",
    "    return { token: close };",
    "  }",
    '  return { token: "" };',
    "}",
    "",
    "async function later() {}",
    "",
    "export function after() {",
    "  return 1;",
    "}",
  ].join("\n");
  assert.deepEqual(extractFunction(text, "parse"), [
    text.slice(0, text.indexOf("\n\nasync")),
  ]);
  assert.deepEqual(extractFunction(text, "later"), [
    "async function later() {}",
  ]);
  assert.deepEqual(extractFunction(text, "after"), [
    "export function after() {\n  return 1;\n}",
  ]);
  assert.deepEqual(extractFunction(text, "par"), []);
});

void test("a line that is only } in a template or comment doesn't end a function", () => {
  const render = [
    "export function render(name: string) {",
    "  // A ` in a comment, and a quote: don't.",
    '  const tick = "`";',
    "  const quoted = /[`'\"]/.test(name) ? 1 / 2 : 0;",
    "  const page = `",
    "}",
    "${name.replace(/}/g, () => `${tick}`)}",
    "}`;",
    "  /*",
    "}",
    "  */",
    "  return page + quoted;",
    "}",
  ].join("\n");
  const text = `${render}\n\nfunction after() {\n  return 1;\n}`;
  assert.deepEqual(extractFunction(text, "render"), [render]);
  assert.deepEqual(extractFunction(text, "after"), [
    "function after() {\n  return 1;\n}",
  ]);
});

void test("a / starts a regular expression only where one can", () => {
  // After a keyword such as return, a / starts a regular expression, whose
  // backtick opens no template.
  const quote = [
    "export function quote(s: string) {",
    "  if (s) return /`/.test(s);",
    "  return false;",
    "}",
  ].join("\n");
  // After a name, a ) or a ], a / divides, so the template after it can
  // hold a line that is only }.
  const halves = ["total", "(a)", "list[0]"].map((left) =>
    [
      "export function half() {",
      `  const t = ${left} / 2 + \``,
      "}",
      "`;",
      "  return t;",
      "}",
    ].join("\n"),
  );
  for (const [name, item] of [
    ["quote", quote],
    ...halves.map((half) => ["half", half]),
  ]) {
    const text = `${item}\n\nfunction after() {\n  return \`x\`;\n}`;
    assert.deepEqual(extractFunction(text, name), [item]);
  }
});

void test("CRLF line endings don't change an item", (t) => {
  const crlf = (text: string) => text.replaceAll("\n", "\r\n");
  assert.deepEqual(
    extractFunction(
      crlf("function a() {\n  return 1;\n}\n\nfunction b() {}\n"),
      "a",
    ),
    [crlf("function a() {\n  return 1;\n}")],
  );

  // As in a checkout that Git gave CRLF line endings.
  const { root, edit } = scratch(t);
  const lock = join(root, "cli/mirror.lock");
  const files = new Set(
    readFileSync(lock, "utf8")
      .split("\n")
      .filter((line) => line && !line.startsWith("#"))
      .map((line) => line.split(" ")[0]),
  );
  for (const file of files) edit(file, crlf);
  writeFileSync(lock, crlf(readFileSync(lock, "utf8")));
  assert.deepEqual(mirrorProblems(root), []);
});

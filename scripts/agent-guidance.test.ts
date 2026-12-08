import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, normalize } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { ESLint } from "eslint";
import ts from "typescript";

const root = fileURLToPath(new URL("..", import.meta.url));
const tracked = execFileSync("git", ["ls-files", "-z"], {
  cwd: root,
  encoding: "utf8",
})
  .split("\0")
  .filter(Boolean);
const read = (path: string) => readFileSync(join(root, path), "utf8");
const docs = tracked.filter(
  (path) => path.endsWith(".md") && !path.startsWith("server/"),
);
const stripCode = (text: string) => text.replace(/```[\s\S]*?```/g, "");

void test("relative Markdown links resolve", () => {
  const broken: string[] = [];
  for (const doc of docs) {
    for (const [, target] of stripCode(read(doc)).matchAll(
      /\]\(([^)\s]+)\)/g,
    )) {
      if (/^(?:[a-z][\w+.-]*:|#|\/\/)/i.test(target)) continue;
      const path = decodeURIComponent(target.split("#")[0]);
      if (!existsSync(join(root, normalize(join(dirname(doc), path)))))
        broken.push(`${doc} -> ${target}`);
    }
  }
  assert.deepEqual(broken, [], "Fix or remove links to missing files.");
});

void test("docs point at code by path, not by line number", () => {
  const lineLinks = docs.flatMap((doc) =>
    [
      ...read(doc).matchAll(
        /[\w./-]+\.(?:tsx?|jsx?|rs|css|swift|py|sh)(?:#L|:)\d+/g,
      ),
    ].map(([match]) => `${doc}: ${match}`),
  );
  assert.deepEqual(
    lineLinks,
    [],
    "Line numbers drift on the next edit. Name the file and symbol instead.",
  );
});

void test("repository paths named in contributor guidance exist", () => {
  const missing: string[] = [];
  for (const doc of ["AGENTS.md"]) {
    for (const [, path] of stripCode(read(doc)).matchAll(
      /`((?:apps|docs|plugins|scripts|server|tests|vendor)\/[^`*\s]+)`/g,
    ))
      if (!existsSync(join(root, path))) missing.push(`${doc}: ${path}`);
  }
  assert.deepEqual(missing, []);
});

void test("package scripts named in docs exist", () => {
  const scripts = new Set(
    tracked
      .filter((path) => path.endsWith("package.json"))
      .flatMap((path) => Object.keys(JSON.parse(read(path)).scripts ?? {})),
  );
  const missing = docs.flatMap((doc) =>
    [...read(doc).matchAll(/\b(?:npm|bun) run ([a-z][\w:-]*)/g)]
      .filter(([, name]) => !scripts.has(name))
      .map(([command]) => `${doc}: ${command}`),
  );
  assert.deepEqual(missing, []);
});

const eslint = new ESLint({ cwd: root });
const rendererFiles = tracked.filter(
  (path) =>
    /^apps\/mac\/src\/.*\.tsx?$/.test(path) && !/\.test\.tsx?$/.test(path),
);
const restrictedPaths = (config: { rules?: Record<string, unknown> }) =>
  (
    ((config.rules?.["no-restricted-imports"] as unknown[]) ?? [])[1] as
      { paths?: { name: string }[] } | undefined
  )?.paths?.map((entry) => entry.name) ?? [];

void test("every renderer file keeps the dialog and native bridge import limits", async () => {
  const lost: string[] = [];
  for (const file of rendererFiles) {
    const config = await eslint.calculateConfigForFile(file);
    const paths = restrictedPaths(config);
    const dialogOwner =
      file === "apps/mac/src/components/ui/modal.tsx" ||
      file.startsWith("apps/mac/src/components/onboarding/");
    const bridgeOwner = [
      "apps/mac/src/components/platform/product-command.ts",
      "apps/mac/src/components/platform/desktop-usage.tsx",
    ].includes(file);
    if (!dialogOwner && !paths.includes("@radix-ui/react-dialog"))
      lost.push(`${file}: @radix-ui/react-dialog`);
    if (!bridgeOwner && !paths.includes("@tauri-apps/api/core"))
      lost.push(`${file}: @tauri-apps/api/core`);
  }
  assert.deepEqual(
    lost,
    [],
    "A later config block replaced these files' no-restricted-imports options. Merge the paths into one block.",
  );
});

const allowlists = [
  "orka/no-error-text-match",
  "orka/no-direct-web-link",
  "orka/no-new-overlay-primitive",
  "orka/no-color-literal",
];

void test("lint allowlists only hold files that still need them", async () => {
  const strict = new ESLint({
    cwd: root,
    overrideConfig: [
      {
        files: ["apps/mac/src/**/*.{ts,tsx}"],
        rules: Object.fromEntries(allowlists.map((rule) => [rule, "error"])),
      },
    ],
    ruleFilter: ({ ruleId }) => allowlists.includes(ruleId),
  });
  const stale: string[] = [];
  for (const file of rendererFiles) {
    const config = await eslint.calculateConfigForFile(file);
    const exempt = allowlists.filter((rule) => {
      const setting = config.rules?.[rule] as unknown;
      return (Array.isArray(setting) ? setting[0] : setting) === 0;
    });
    if (!exempt.length) continue;
    const [result] = await strict.lintFiles([file]);
    const reported = new Set(result.messages.map((m) => m.ruleId));
    for (const rule of exempt)
      if (!reported.has(rule)) stale.push(`${file}: ${rule}`);
  }
  assert.deepEqual(
    stale,
    [],
    "Remove these files from the rule's allowlist in eslint.config.js.",
  );
});

void test("lint suppressions stay at their reviewed baseline", () => {
  const suppressions = tracked
    .filter(
      (path) =>
        /\.(?:[cm]?js|tsx?)$/.test(path) &&
        !path.startsWith("server/") &&
        path !== "scripts/agent-guidance.test.ts",
    )
    .flatMap((path) =>
      [...read(path).matchAll(/eslint-disable[\w-]*/g)].map(() => path),
    );
  assert.deepEqual(
    suppressions,
    ["apps/mac/src/components/skills/skill-review-overlay.tsx"],
    "Fix the reported code, or use the component or classifier the rule names, instead of disabling it.",
  );
});

const migration =
  "Existing installs find their data and sign-in by these names. Ship a migration with the change and update this test.";

function rustFunction(text: string, name: string) {
  const start = text.indexOf(`pub fn ${name}(`);
  assert.notEqual(start, -1, `profiles.rs no longer defines ${name}`);
  return text.slice(start, text.indexOf("\n}\n", start));
}

void test("app, data and Keychain identifiers stay stable", () => {
  assert.equal(
    JSON.parse(read("apps/mac/src-tauri/tauri.conf.json")).identifier,
    "com.relay.portable-workspace",
    migration,
  );
  const profiles = read("apps/mac/src-tauri/src/profiles.rs");
  for (const name of ["label", "credential_service"]) {
    const body = rustFunction(profiles, name);
    assert.match(body, /"com\.orka\.v1"\.into\(\)/, `${name}: ${migration}`);
    assert.match(
      body,
      /"com\.orka\.v1\.profile\.\{\}"/,
      `${name}: ${migration}`,
    );
  }
  assert.match(
    read("apps/mac/src-tauri/src/db.rs"),
    /\.join\("com\.orka\.v1"\)/,
    migration,
  );
  assert.match(
    read("apps/mac/src-tauri/src/auth.rs"),
    /keyring::Entry::new\(&crate::profiles::credential_service\(\)\?/,
    migration,
  );
});

const provenance =
  /^(?:\/\/\/?|\/\*)\s*(?:eslint-|@ts-|prettier-ignore|global\s|<reference)|@license|SPDX-License|Copyright|\badapted\b/i;
const sourceLink = /^(?:\/\/|\/\*)\s*https?:\/\/\S+\s*(?:\*\/)?$/;
const isProvenance = (comment: string) =>
  provenance.test(comment) || sourceLink.test(comment.trim());

function explanatoryComments(path: string, text: string) {
  if (path.endsWith(".css"))
    return [...text.matchAll(/\/\*[\s\S]*?\*\//g)]
      .map(([comment]) => comment)
      .filter((comment) => !isProvenance(comment));
  const file = ts.createSourceFile(
    path,
    text,
    ts.ScriptTarget.Latest,
    true,
    path.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
  );
  const found = new Map<number, string>();
  const visit = (node: ts.Node) => {
    for (const range of [
      ...(ts.getLeadingCommentRanges(text, node.pos) ?? []),
      ...(ts.getTrailingCommentRanges(text, node.end) ?? []),
    ])
      found.set(range.pos, text.slice(range.pos, range.end));
    node.getChildren(file).forEach(visit);
  };
  visit(file);
  return [...found.values()].filter((comment) => !isProvenance(comment));
}

void test("renderer code adds no explanatory comments", () => {
  const baseline = JSON.parse(
    read("tests/renderer-comments.baseline.json"),
  ) as Record<string, number>;
  const counts = Object.fromEntries(
    tracked
      .filter(
        (path) =>
          /^apps\/mac\/src\/.*\.(?:tsx?|css)$/.test(path) &&
          !/\.test\.tsx?$/.test(path),
      )
      .map((path) => [path, explanatoryComments(path, read(path)).length])
      .filter(([, count]) => count),
  );
  assert.deepEqual(
    counts,
    baseline,
    "Put the reason in a name, a test or the pull request. Comments are kept only for license or provenance notes, invariants a reader could break, and tool directives. Lower the baseline when you remove one.",
  );
});

void test("lint skips locally installed agent skills", async () => {
  for (const path of [
    ".claude/skills/example/scripts/tool.ts",
    ".agents/skills/example/scripts/tool.js",
  ])
    assert.ok(await eslint.isPathIgnored(path), path);
});

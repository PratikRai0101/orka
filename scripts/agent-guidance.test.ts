import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, matchesGlob, normalize } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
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

type LintConfig = {
  rules: Record<string, unknown>;
  overrides: { files: string[]; rules: Record<string, unknown> }[];
};
const lintConfig = JSON.parse(read(".oxlintrc.json")) as LintConfig;

/** A rule's setting for one file, applying overrides in order as bun lint does. */
function ruleFor(file: string, rule: string) {
  let setting = lintConfig.rules[rule];
  for (const override of lintConfig.overrides)
    if (
      override.files.some((glob) => matchesGlob(file, glob)) &&
      rule in override.rules
    )
      setting = override.rules[rule];
  return setting;
}

const rendererFiles = tracked.filter(
  (path) =>
    /^apps\/mac\/src\/.*\.tsx?$/.test(path) && !/\.test\.tsx?$/.test(path),
);
const restrictedPaths = (setting: unknown) =>
  (
    (Array.isArray(setting) ? setting[1] : undefined) as
      { paths?: { name: string }[] } | undefined
  )?.paths?.map((entry) => entry.name) ?? [];

void test("every renderer file keeps the dialog and native bridge import limits", () => {
  const lost: string[] = [];
  for (const file of rendererFiles) {
    const paths = restrictedPaths(ruleFor(file, "no-restricted-imports"));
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
    "A later override replaced these files' no-restricted-imports options. Merge the paths into one override.",
  );
});

const allowlists = [
  "orka/no-error-text-match",
  "orka/no-direct-web-link",
  "orka/no-new-overlay-primitive",
  "orka/no-color-literal",
];

/** Lints copies of files in a sandbox whose config turns every allowlisted rule back on. */
function lintWithoutAllowlists(files: string[]) {
  const sandbox = mkdtempSync(join(tmpdir(), "orka-allowlists-"));
  try {
    for (const entry of [
      "scripts",
      "node_modules",
      "tsconfig.json",
      "package.json",
    ])
      symlinkSync(join(root, entry), join(sandbox, entry));
    const strict = structuredClone(lintConfig);
    for (const override of strict.overrides)
      for (const rule of allowlists)
        if (override.rules[rule] === "off") override.rules[rule] = "error";
    writeFileSync(join(sandbox, ".oxlintrc.json"), JSON.stringify(strict));
    for (const file of files) {
      mkdirSync(dirname(join(sandbox, file)), { recursive: true });
      cpSync(join(root, file), join(sandbox, file));
    }
    const result = spawnSync(
      "bun",
      ["lint", "--no-script", "--no-type-aware", "--format", "json", ...files],
      { cwd: sandbox, encoding: "utf8" },
    );
    assert.ok(result.stdout.startsWith("{"), result.stdout + result.stderr);
    return (
      JSON.parse(result.stdout) as {
        diagnostics: { code: string; filename: string }[];
      }
    ).diagnostics;
  } finally {
    rmSync(sandbox, { recursive: true, force: true });
  }
}

void test("lint allowlists only hold files that still need them", () => {
  const exempt = rendererFiles.flatMap((file) =>
    allowlists
      .filter((rule) => ruleFor(file, rule) === "off")
      .map((rule) => ({ file, rule })),
  );
  const reported = new Set(
    lintWithoutAllowlists([...new Set(exempt.map(({ file }) => file))]).map(
      ({ code, filename }) => `${filename}: orka/${code.slice(5, -1)}`,
    ),
  );
  assert.deepEqual(
    exempt
      .map(({ file, rule }) => `${file}: ${rule}`)
      .filter((entry) => !reported.has(entry)),
    [],
    "Remove these files from the rule's allowlist in .oxlintrc.json.",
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
      [...read(path).matchAll(/(?:eslint|oxlint)-disable[\w-]*/g)].map(
        () => path,
      ),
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

void test("lint skips locally installed agent skills", () => {
  for (const [path, linted] of [
    [".claude/skills/example/scripts/tool.ts", 0],
    [".agents/skills/example/scripts/tool.js", 0],
    ["tests/zz-skills-control.ts", 1],
  ] as const) {
    const sandbox = mkdtempSync(join(tmpdir(), "orka-skills-lint-"));
    try {
      for (const entry of [
        ".oxlintrc.json",
        "scripts",
        "node_modules",
        "tsconfig.json",
        "package.json",
      ])
        symlinkSync(join(root, entry), join(sandbox, entry));
      mkdirSync(dirname(join(sandbox, path)), { recursive: true });
      writeFileSync(join(sandbox, path), "export const a = 1;\n");
      const { stdout } = spawnSync(
        "bun",
        ["lint", "--no-script", "--no-type-aware", "--format", "json", path],
        { cwd: sandbox, encoding: "utf8" },
      );
      const report = JSON.parse(stdout.slice(stdout.indexOf("{"))) as {
        number_of_files: number;
      };
      assert.equal(report.number_of_files, linted, path);
    } finally {
      rmSync(sandbox, { recursive: true, force: true });
    }
  }
});

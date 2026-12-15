import assert from "node:assert/strict";
import test from "node:test";
import {
  balance,
  changedLines,
  owner,
  plannedUnits,
  verify,
  select,
  type UiMap,
} from "../scripts/ui-plan.js";

const app = "apps/mac/src/components/x.tsx";

const map: UiMap = {
  version: 1,
  commit: "abc",
  functions: {
    [app]: [
      [0, 0],
      [10, 40],
      [20, 30],
    ],
  },
  tests: {
    "a.spec.ts › outer only": {
      file: "tests/ui/a.spec.ts",
      ms: 1000,
      ran: {
        [app]: [
          [0, 0],
          [10, 40],
        ],
      },
    },
    "a.spec.ts › inner too": {
      file: "tests/ui/a.spec.ts",
      ms: 1000,
      ran: {
        [app]: [
          [0, 0],
          [10, 40],
          [20, 30],
        ],
      },
    },
    "b.spec.ts › never loads it": {
      file: "tests/ui/b.spec.ts",
      ms: 1000,
      ran: {},
    },
  },
};

const pick = (diff: string, deps = new Map<string, Set<string>>()) => {
  const selection = select(map, changedLines(diff), deps);
  return selection.everything
    ? selection.reason
    : [...selection.tests, ...selection.files].sort();
};

const hunk = (file: string, header: string) =>
  `diff --git a/${file} b/${file}\n--- a/${file}\n+++ b/${file}\n${header}\n`;

await test("diff hunks become old-file line numbers, and an insertion marks both neighbours", () => {
  const lines = changedLines(
    hunk(app, "@@ -5,2 +5,3 @@") +
      hunk("b.ts", "@@ -7,0 +8,2 @@") +
      hunk("c.ts", "@@ -3 +3 @@"),
  );
  assert.ok(lines);
  assert.deepEqual([...lines.get(app)!], [5, 6]);
  assert.deepEqual([...lines.get("b.ts")!], [7, 8]);
  assert.deepEqual([...lines.get("c.ts")!], [3]);
});

await test("a Git-quoted path forces full coverage even beside a recognized path", () => {
  const quoted = String.raw`diff --git "a/apps/mac/src/\303\251preuve.ts" "b/apps/mac/src/\303\251preuve.ts"`;
  assert.equal(
    pick(hunk(app, "@@ -25 +25 @@") + `${quoted}\nnew file mode 100644\n`),
    "removed or unrecognized Git path",
  );
});

await test("removing a possible fixture input forces full coverage", () => {
  const config = "apps/mac/src-tauri/tauri.conf.json";
  assert.equal(
    pick(`diff --git a/${config} b/${config}\ndeleted file mode 100644\n`),
    "removed or unrecognized Git path",
  );
});

await test("a changed line belongs to the innermost function strictly around it", () => {
  const functions = map.functions[app];
  assert.deepEqual(owner(functions, 25), [20, 30]);
  assert.deepEqual(owner(functions, 20), [10, 40]);
  assert.deepEqual(owner(functions, 15), [10, 40]);
  assert.deepEqual(owner(functions, 5), [0, 0]);
});

await test("only tests that ran the changed function are selected", () => {
  assert.deepEqual(pick(hunk(app, "@@ -25 +25 @@")), ["a.spec.ts › inner too"]);
  assert.deepEqual(pick(hunk(app, "@@ -15 +15 @@")), [
    "a.spec.ts › inner too",
    "a.spec.ts › outer only",
  ]);
  assert.deepEqual(pick(hunk(app, "@@ -2 +2 @@")), [
    "a.spec.ts › inner too",
    "a.spec.ts › outer only",
  ]);
});

await test("a renamed or new file counts as changed at its top level", () => {
  assert.deepEqual(
    pick(`diff --git a/${app} b/${app}\nnew file mode 100644\n`),
    ["a.spec.ts › inner too", "a.spec.ts › outer only"],
  );
});

await test("a spec's own files rerun the whole spec", () => {
  const deps = new Map([
    [
      "tests/ui/b.spec.ts",
      new Set(["tests/ui/b.spec.ts", "tests/ui/fixtures/b.ts"]),
    ],
  ]);
  assert.deepEqual(pick(hunk("tests/ui/fixtures/b.ts", "@@ -1 +1 @@"), deps), [
    "tests/ui/b.spec.ts",
  ]);
});

await test("shared inputs and unknown paths rerun everything; native and server code reruns nothing", () => {
  for (const path of [
    "bun.lock",
    "apps/mac/index.html",
    "apps/mac/public/favicon.png",
    "tests/ui/support/test.ts",
    ".github/workflows/ci.yml",
  ])
    assert.equal(pick(hunk(path, "@@ -1 +1 @@")), path, path);
  assert.match(
    String(pick(hunk("brand-new/thing.ts", "@@ -1 +1 @@"))),
    /no known effect/,
  );
  assert.match(
    String(
      pick(hunk("apps/mac/src/components/not-recorded.tsx", "@@ -1 +1 @@")),
    ),
    /no known effect/,
  );
  for (const path of [
    "apps/mac/src-tauri/src/lib.rs",
    "server/go.mod",
    "tests/protocol.test.ts",
    "README.md",
    ".github/workflows/security.yml",
  ])
    assert.deepEqual(pick(hunk(path, "@@ -1 +1 @@")), [], path);
});

await test("balancing puts every unit on exactly one shard and evens out the time", () => {
  const units = Array.from({ length: 50 }, (_, index) => ({
    line: `t${index}`,
    ms: ((index * 7919) % 97) * 100,
  }));
  const shards = balance(units, 6);
  const placed = shards
    .flatMap((shard) => shard.units.map((unit) => unit.line))
    .sort();
  assert.deepEqual(placed, units.map((unit) => unit.line).sort());
  const loads = shards.map((shard) => shard.ms);
  assert.ok(
    Math.max(...loads) - Math.min(...loads) <=
      Math.max(...units.map((unit) => unit.ms)),
  );
});

await test("the shard check fails on a missing shard, a disagreeing plan or a planned test nobody ran", () => {
  const planned = ["a.spec.ts", "b.spec.ts › one"];
  assert.deepEqual(
    verify(
      [
        { planned, ran: ["a.spec.ts › x", "a.spec.ts › y"] },
        { planned, ran: ["b.spec.ts › one"] },
      ],
      2,
    ),
    [],
  );
  assert.deepEqual(verify([{ planned, ran: ["a.spec.ts › x"] }], 2), [
    "expected 2 shard reports, found 1",
    "planned but not run: b.spec.ts › one",
  ]);
  assert.deepEqual(
    verify(
      [
        { planned, ran: ["a.spec.ts › x"] },
        { planned: ["a.spec.ts"], ran: ["b.spec.ts › one"] },
      ],
      2,
    ),
    ["shard report 2 has a different plan"],
  );
  assert.deepEqual(
    verify([{ planned: ["tests/ui/a.spec.ts"], ran: ["a.spec.ts › x"] }], 1),
    ["planned but not run: tests/ui/a.spec.ts"],
  );
});

await test("full runs plan every listed test, and changed runs plan whole changed specs plus reached tests", () => {
  const listed = [
    "a.spec.ts › outer only",
    "a.spec.ts › inner too",
    "b.spec.ts › never loads it",
    "c.spec.ts › new",
  ];
  const ids = (selection: Parameters<typeof plannedUnits>[2]) =>
    plannedUnits(map, listed, selection)
      .map((unit) => unit.line)
      .sort();
  assert.deepEqual(ids({ everything: true, reason: "x" }), [...listed].sort());
  assert.deepEqual(
    ids({
      everything: false,
      tests: new Set(["a.spec.ts › inner too", "gone.spec.ts › old"]),
      files: new Set(["tests/ui/c.spec.ts"]),
    }),
    ["a.spec.ts › inner too", "c.spec.ts › new"],
  );
});

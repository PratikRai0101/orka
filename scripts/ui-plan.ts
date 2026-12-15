/**
 * Plans the Chromium UI shards.
 *
 *   bun scripts/ui-plan.ts --shards 6 --shard 2 --out list.txt [--map ui-map.json] [--changed]
 *
 * Without --changed it plans every test. With --changed it plans only the tests the diff from the
 * map's commit can reach: a test is reached when a changed line sits in a function it ran, or when
 * its spec, a fixture, or a file the spec reads changed. Shared inputs rerun everything.
 * Tests are balanced across shards by the durations main recorded in the map.
 */
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, normalize } from "node:path";

export type Range = [start: number, end: number];

export type UiMap = {
  version: 1;
  commit: string;
  /** Every function range Chromium saw in each app file, run or not. */
  functions: Record<string, Range[]>;
  tests: Record<
    string,
    { file: string; ms: number; ran: Record<string, Range[]> }
  >;
};

/** Paths whose change can affect any UI test. */
const EVERYTHING = [
  /^package\.json$/,
  /^bun\.lock$/,
  /^bunfig\.toml$/,
  /^\.node-version$/,
  /^tsconfig[^/]*\.json$/,
  /^playwright[^/]*\.config\.ts$/,
  /^vendor\//,
  /^apps\/mac\/(package\.json|index\.html|vite\.config\.js|postcss\.config\.cjs|tailwind\.config\.cjs)$/,
  /^apps\/mac\/public\//,
  /^tests\/ui\/support\//,
  /^scripts\/ui-plan\.ts$/,
  /^\.github\/(workflows\/ci\.yml|actions\/)/,
];

/** Paths no Chromium UI test loads, reads or runs. */
const NOTHING = [
  /^apps\/mac\/src-tauri\//,
  /^apps\/mac\/(installer|recovery)\//,
  /^server\//,
  /^plugins\//,
  /^docs\/(?!design-system\/)/,
  /^\.github\//,
  /^\.(agents|claude)\//,
  /^[^/]+\.md$/,
  /^tests\/[^/]+\.(test\.ts|json)$/,
  /^tests\/lint-sandbox\.ts$/,
  /^apps\/mac\/src\/.*\.test\.tsx?$/,
  /^scripts\/(?!ui-plan\.ts$)/,
  /^types\//,
  /^\.oxlintrc\.json$/,
  /^oxlint-suppressions\.json$/,
  /^\.prettierignore$/,
  /^hk\.pkl$/,
  /^\.gitignore$/,
  /^LICENSE/,
];

export function rerunsEverything(path: string) {
  return EVERYTHING.some((pattern) => pattern.test(path));
}

/** Old-file line numbers, or null when a removed or unrecognized path needs full coverage. */
export function changedLines(diff: string) {
  const files = new Map<string, Set<number>>();
  let lines: Set<number> | undefined;
  for (const line of diff.split("\n")) {
    const file = /^diff --git a\/(.+) b\/(.+)$/.exec(line);
    if (file) {
      lines = new Set();
      files.set(file[1], lines);
      if (file[2] !== file[1]) files.set(file[2], new Set([0]));
      continue;
    }
    if (line.startsWith("diff --git ") || line.startsWith("deleted file mode "))
      return null;
    const hunk = /^@@ -(\d+)(?:,(\d+))? \+\d+(?:,\d+)? @@/.exec(line);
    if (!hunk || !lines) continue;
    const start = Number(hunk[1]);
    const count = hunk[2] === undefined ? 1 : Number(hunk[2]);
    if (count === 0) {
      lines.add(start);
      lines.add(start + 1);
    } else for (let at = start; at < start + count; at++) lines.add(at);
  }
  for (const lines of files.values()) if (lines.size === 0) lines.add(0);
  return files;
}

/**
 * The function a changed line belongs to: the smallest range that holds it strictly inside.
 * A function's first and last lines belong to the code around it, so an edit that turns a
 * declaration into a call counts against the caller. [0, 0] is the module's top level.
 */
export function owner(functions: Range[], line: number): Range {
  let best: Range = [0, 0];
  for (const range of functions)
    if (
      range[0] < line &&
      line < range[1] &&
      (best[0] === 0 || range[1] - range[0] < best[1] - best[0])
    )
      best = range;
  return best;
}

const same = (a: Range, b: Range) => a[0] === b[0] && a[1] === b[1];

/** Repository files each spec depends on outside the browser: its imports, fixtures and the files it reads. */
export function specDependencies(root: string, specs: string[]) {
  const seen = new Map<string, Set<string>>();
  const scan = (file: string, into: Set<string>) => {
    if (into.has(file) || !existsSync(join(root, file))) return;
    into.add(file);
    if (!/\.(ts|tsx|js|mjs)$/.test(file)) return;
    const source = readFileSync(join(root, file), "utf8");
    for (const [, literal] of source.matchAll(
      /["'`]([^"'`\n$]+\.[a-z]+)["'`]/g,
    )) {
      for (const candidate of [
        normalize(join(dirname(file), literal)),
        normalize(literal),
      ]) {
        const resolved = [
          candidate,
          candidate.replace(/\.js$/, ".ts"),
          candidate.replace(/\.js$/, ".tsx"),
        ].find(
          (path) => !path.startsWith("..") && existsSync(join(root, path)),
        );
        if (resolved) {
          scan(resolved, into);
          break;
        }
      }
    }
  };
  for (const spec of specs) {
    const into = new Set<string>();
    scan(spec, into);
    seen.set(spec, into);
  }
  return seen;
}

export type Selection =
  | { everything: true; reason: string }
  | { everything: false; tests: Set<string>; files: Set<string> };

export function select(
  map: UiMap,
  changes: Map<string, Set<number>> | null,
  dependencies: Map<string, Set<string>>,
): Selection {
  if (!changes)
    return { everything: true, reason: "removed or unrecognized Git path" };
  const tests = new Set<string>();
  const files = new Set<string>();
  for (const [path, lines] of changes) {
    if (rerunsEverything(path)) return { everything: true, reason: path };
    let known = false;
    for (const [spec, deps] of dependencies)
      if (deps.has(path)) {
        files.add(spec);
        known = true;
      }
    const functions = map.functions[path];
    if (functions) {
      known = true;
      const owners = [...lines].map((line) => owner(functions, line));
      for (const [id, test] of Object.entries(map.tests)) {
        const ran = test.ran[path];
        if (ran && owners.some((range) => ran.some((r) => same(r, range))))
          tests.add(id);
      }
    }
    if (!known && !NOTHING.some((pattern) => pattern.test(path)))
      return {
        everything: true,
        reason: `${path} has no known effect on UI tests`,
      };
  }
  return { everything: false, tests, files };
}

export type Unit = { line: string; ms: number };

/** Longest first onto the least loaded shard. */
export function balance(units: Unit[], shards: number) {
  const loads = Array.from({ length: shards }, () => ({
    ms: 0,
    units: [] as Unit[],
  }));
  for (const unit of [...units].sort(
    (a, b) => b.ms - a.ms || a.line.localeCompare(b.line),
  )) {
    const shard = loads.reduce((low, load) => (load.ms < low.ms ? load : low));
    shard.ms += unit.ms;
    shard.units.push(unit);
  }
  return loads;
}

const testDir = "tests/ui/";

/** Tests as Playwright lists them: `file.spec.ts › describe › title`, relative to tests/ui. */
export function listTests(json: string) {
  type Suite = {
    title: string;
    file: string;
    specs?: { title: string }[];
    suites?: Suite[];
  };
  const ids: string[] = [];
  const walk = (suite: Suite, path: string[]) => {
    for (const spec of suite.specs ?? [])
      ids.push([...path, spec.title].join(" › "));
    for (const child of suite.suites ?? []) walk(child, [...path, child.title]);
  };
  for (const suite of (JSON.parse(json) as { suites: Suite[] }).suites)
    walk(suite, [suite.file]);
  return ids;
}

export function plannedUnits(
  map: UiMap | undefined,
  listed: string[],
  selection: Selection,
): Unit[] {
  const recorded = Object.entries(map?.tests ?? {});
  const fallback =
    recorded.map(([, test]) => test.ms).sort((a, b) => a - b)[
      Math.floor(recorded.length / 2)
    ] ?? 5000;
  const ms = (id: string) => map?.tests[id]?.ms ?? fallback;
  const fileOf = (id: string) => id.split(" › ")[0];
  if (selection.everything)
    return [...new Set(listed)].map((id) => ({ line: id, ms: ms(id) }));
  const whole = new Set(
    [...selection.files].map((file) => file.slice(testDir.length)),
  );
  const planned = new Set([
    ...listed.filter((id) => whole.has(fileOf(id))),
    ...listed.filter((id) => selection.tests.has(id)),
  ]);
  return [...planned].map((id) => ({ line: id, ms: ms(id) }));
}

/** Problems with a sharded run: shards that disagree on the plan, or planned tests nobody ran. */
export function verify(
  shards: { planned: string[]; ran: string[] }[],
  expected: number,
) {
  const problems: string[] = [];
  if (shards.length !== expected)
    problems.push(`expected ${expected} shard reports, found ${shards.length}`);
  const planned = shards[0]?.planned ?? [];
  for (const [index, shard] of shards.entries())
    if (JSON.stringify(shard.planned) !== JSON.stringify(planned))
      problems.push(`shard report ${index + 1} has a different plan`);
  const ran = new Set(shards.flatMap((shard) => shard.ran));
  const ranList = [...ran];
  for (const line of planned)
    if (!ran.has(line) && !ranList.some((id) => id.startsWith(`${line} › `)))
      problems.push(`planned but not run: ${line}`);
  return problems;
}

export function merge(
  commit: string,
  parts: Omit<UiMap, "version" | "commit">[],
): UiMap {
  const map: UiMap = { version: 1, commit, functions: {}, tests: {} };
  for (const part of parts) {
    Object.assign(map.tests, part.tests);
    for (const [path, ranges] of Object.entries(part.functions)) {
      const known = (map.functions[path] ??= []);
      for (const range of ranges)
        if (!known.some(([a, b]) => a === range[0] && b === range[1]))
          known.push(range);
    }
  }
  return map;
}

function git(...args: string[]) {
  const result = spawnSync("git", args, {
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
  if (result.status !== 0)
    throw new Error(`git ${args.join(" ")}: ${result.stderr}`);
  return result.stdout;
}

if (import.meta.main) {
  const args = new Map<string, string>();
  for (let index = 2; index < process.argv.length; index++) {
    const key = process.argv[index].replace(/^--/, "");
    const next = process.argv[index + 1];
    if (next === undefined || next.startsWith("--")) args.set(key, "true");
    else args.set(key, process.argv[++index]);
  }
  const shards = Number(args.get("shards") ?? 1);
  const reports = (dir: string, name: string) =>
    readdirSync(dir, { recursive: true, encoding: "utf8" })
      .filter((path) => path === name || path.endsWith(`/${name}`))
      .sort()
      .map((path) => JSON.parse(readFileSync(join(dir, path), "utf8")));
  if (args.has("merge")) {
    const map = merge(
      args.get("commit")!,
      reports(args.get("merge")!, "map-part.json"),
    );
    mkdirSync(dirname(args.get("out")!), { recursive: true });
    writeFileSync(args.get("out")!, JSON.stringify(map));
    console.error(
      `UI map: ${Object.keys(map.tests).length} tests, ${Object.keys(map.functions).length} files`,
    );
    process.exit(0);
  }
  if (args.has("verify")) {
    const dir = args.get("verify")!;
    const planned = reports(dir, "plan.json");
    const ran = reports(dir, "ran.json");
    const problems = verify(
      planned.map((plan, index) => ({
        planned: plan.planned,
        ran: ran[index] ?? [],
      })),
      shards,
    );
    if (ran.length !== planned.length)
      problems.push(
        `found ${planned.length} plans but ${ran.length} run reports`,
      );
    for (const problem of problems)
      console.log(`::error title=UI shards::${problem}`);
    console.error(
      `UI shards: ${planned[0]?.planned.length ?? 0} planned units, ${problems.length} problems`,
    );
    process.exit(problems.length === 0 ? 0 : 1);
  }
  const shard = Number(args.get("shard") ?? 1);
  const mapPath = args.get("map") ?? "artifacts/ui-map.json";
  const map: UiMap | undefined = existsSync(mapPath)
    ? JSON.parse(readFileSync(mapPath, "utf8"))
    : undefined;
  const specs = git("ls-files", `${testDir}*.spec.ts`)
    .split("\n")
    .filter(Boolean);
  const list = spawnSync(
    "bunx",
    ["playwright", "test", "--list", "--reporter=json"],
    {
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
    },
  );
  if (list.status !== 0)
    throw new Error(`playwright --list failed: ${list.stderr}`);
  const listed = listTests(list.stdout);
  let selection: Selection = { everything: true, reason: "full run" };
  if (args.has("changed")) {
    if (!map) selection = { everything: true, reason: `no map at ${mapPath}` };
    else {
      const diff = git(
        "diff",
        "-U0",
        "--no-color",
        "--no-renames",
        map.commit,
        "HEAD",
      );
      selection = select(
        map,
        changedLines(diff),
        specDependencies(process.cwd(), specs),
      );
    }
  }
  const plan = balance(plannedUnits(map, listed, selection), shards);
  const mine = plan[shard - 1];
  writeFileSync(
    args.get("out") ?? "/dev/stdout",
    mine.units.map((unit) => unit.line).join("\n") + "\n",
  );
  const summary = {
    selection: selection.everything
      ? `everything (${selection.reason})`
      : "changed",
    shard,
    shards: plan.map((load) => ({
      tests: load.units.length,
      seconds: Math.round(load.ms / 1000),
    })),
    planned: plan.flatMap((load) => load.units.map((unit) => unit.line)).sort(),
  };
  if (args.has("summary"))
    writeFileSync(args.get("summary")!, JSON.stringify(summary, null, 2));
  console.error(
    `UI plan: ${summary.selection}; shard ${shard} of ${shards} runs ${mine.units.length} units (~${Math.round(mine.ms / 1000)} s); all shards: ${summary.shards.map((s) => `${s.tests}/${s.seconds}s`).join(" ")}`,
  );
}

import { mkdirSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";
import type {
  FullConfig,
  Reporter,
  TestCase,
  TestResult,
} from "@playwright/test/reporter";

type Range = [number, number];

/**
 * Writes artifacts/ui-plan/ran.json, the tests this run finished, so CI can prove the shards
 * together ran every planned test. With ORKA_UI_MAP it also writes map-part.json: each test's
 * duration and the app functions it ran, which scripts/ui-plan.ts merges into the map.
 */
export default class PlanReporter implements Reporter {
  private root = "";
  private readonly ran: string[] = [];
  private readonly functions: Record<string, Range[]> = {};
  private readonly tests: Record<
    string,
    { file: string; ms: number; ran: Record<string, Range[]> }
  > = {};

  onBegin(config: FullConfig) {
    this.root = config.rootDir;
  }

  onTestEnd(test: TestCase, result: TestResult) {
    const file = relative(this.root, test.location.file);
    const titles: string[] = [];
    for (
      let suite = test.parent;
      suite.type === "describe";
      suite = suite.parent!
    )
      titles.unshift(suite.title);
    const id = [file, ...titles, test.title].join(" › ");
    this.ran.push(id);
    const attachment = result.attachments.find((a) => a.name === "sources");
    if (!attachment?.body) return;
    const { ran, functions } = JSON.parse(attachment.body.toString()) as {
      ran: Record<string, Range[]>;
      functions: Record<string, Range[]>;
    };
    for (const [path, ranges] of Object.entries(functions)) {
      const known = (this.functions[path] ??= []);
      for (const range of ranges)
        if (!known.some(([a, b]) => a === range[0] && b === range[1]))
          known.push(range);
    }
    this.tests[id] = {
      file: `tests/ui/${file}`,
      ms: Math.round(result.duration),
      ran,
    };
  }

  onEnd() {
    const dir = join(process.cwd(), "artifacts/ui-plan");
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "ran.json"), JSON.stringify(this.ran.sort()));
    if (process.env.ORKA_UI_MAP)
      writeFileSync(
        join(dir, "map-part.json"),
        JSON.stringify({ functions: this.functions, tests: this.tests }),
      );
  }
}

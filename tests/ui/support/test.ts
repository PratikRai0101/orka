import { test as base, type Page } from "@playwright/test";
import { SourceMapConsumer } from "source-map-js";

const root = process.cwd();

type Entry = Awaited<ReturnType<Page["coverage"]["stopJSCoverage"]>>[number];

const maps = new Map<string, SourceMapConsumer | null>();

function consumer(entry: Entry) {
  const key = `${entry.url}\0${entry.source?.length}`;
  if (!maps.has(key)) {
    const match = entry.source?.match(
      /\/\/# sourceMappingURL=data:application\/json;(?:charset=utf-8;)?base64,([A-Za-z0-9+/=]+)\s*$/,
    );
    maps.set(
      key,
      match
        ? new SourceMapConsumer(
            JSON.parse(Buffer.from(match[1], "base64").toString("utf8")),
          )
        : null,
    );
  }
  return maps.get(key)!;
}

function lineAt(source: string, offset: number) {
  let line = 1,
    column = 0;
  for (let index = 0; index < offset; index++)
    if (source.charCodeAt(index) === 10) {
      line++;
      column = 0;
    } else column++;
  return { line, column };
}

/**
 * For each app or fixture file a page loaded, the original line ranges of every function V8
 * reported (`functions`) and of the ones that ran (`ran`). [0, 0] is the module's top level.
 */
function ranFunctions(entries: Entry[]) {
  const files: Record<string, [number, number][]> = {};
  const functions: Record<string, [number, number][]> = {};
  for (const entry of entries) {
    const { pathname } = new URL(entry.url, "http://x");
    const file = pathname.startsWith("/src/")
      ? `apps/mac${pathname}`
      : pathname.startsWith(`/@fs${root}/`)
        ? pathname.slice(`/@fs${root}/`.length)
        : undefined;
    if (!file || !entry.source) continue;
    const ranges = (files[file] ??= []);
    const all = (functions[file] ??= []);
    const map = consumer(entry);
    for (const fn of entry.functions) {
      const range = fn.ranges[0];
      if (!range) continue;
      if (range.startOffset === 0) {
        if (range.count > 0) ranges.push([0, 0]);
        continue;
      }
      const start = lineAt(entry.source, range.startOffset);
      const end = lineAt(entry.source, range.endOffset);
      const from = map ? map.originalPositionFor(start).line : start.line;
      const to = map ? map.originalPositionFor(end).line : end.line;
      if (!from || !to) continue;
      if (!all.some(([a, b]) => a === from && b === to)) all.push([from, to]);
      if (range.count > 0) ranges.push([from, to]);
    }
  }
  return { ran: files, functions };
}

/** With ORKA_UI_MAP, records which app functions each test's pages ran, for test selection on pull requests. */
export const test = base.extend({
  context: async ({ context, browserName }, provide, testInfo) => {
    if (!process.env.ORKA_UI_MAP || browserName !== "chromium") {
      await provide(context);
      return;
    }
    const pages: Page[] = [];
    const started: Promise<void>[] = [];
    context.on("page", (opened) => {
      pages.push(opened);
      started.push(
        opened.coverage.startJSCoverage({ resetOnNavigation: false }),
      );
    });
    await provide(context);
    await Promise.all(started);
    const entries: Entry[] = [];
    for (const opened of pages)
      if (!opened.isClosed())
        entries.push(...(await opened.coverage.stopJSCoverage()));
    await testInfo.attach("sources", {
      body: JSON.stringify(ranFunctions(entries)),
      contentType: "application/json",
    });
  },
});

export { expect } from "@playwright/test";
export type { Locator, Page, TestInfo } from "@playwright/test";

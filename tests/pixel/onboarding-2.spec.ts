import { existsSync, mkdirSync } from "node:fs";
import { dirname } from "node:path";
import { expect, test } from "@playwright/test";
import {
  capturePath,
  listFrames,
  referencePath,
  sizes,
  type FrameSize,
} from "./frames.js";
import { states } from "./states.js";

const frames = listFrames();
const only = process.env.ORKA_PIXEL_ONLY;

test("every opener names a frame in the approved list", () => {
  const names = new Set(frames.map((frame) => frame.name));
  expect(Object.keys(states).filter((name) => !names.has(name))).toEqual([]);
});

for (const size of Object.keys(sizes) as FrameSize[]) {
  test.describe(size, () => {
    test.use({ viewport: sizes[size], deviceScaleFactor: 1 });
    for (const frame of frames) {
      if (only && !frame.slug.includes(only)) continue;
      test(frame.name, async ({ page }) => {
        const open = states[frame.name];
        test.skip(!open, "This state is not built yet.");
        await open(page);
        await page.addStyleTag({
          content:
            "[data-feedback-toolbar],[data-agentation-root],[data-agentation-toolbar],[data-agentation-portal]{display:none!important}",
        });
        await page.evaluate(async () => {
          document.documentElement.dataset.obStill = "";
          await document.fonts.ready;
          await Promise.all(
            [...document.images].map((image) => image.decode().catch(() => {})),
          );
        });
        const path = capturePath(size, frame.slug);
        mkdirSync(dirname(path), { recursive: true });
        const capture = await page.screenshot({
          path,
          animations: "disabled",
          caret: "initial",
          scale: "css",
        });
        test.skip(
          !existsSync(referencePath(size, frame.slug)),
          "No Figma export for this frame. Run scripts/onboarding-2-figma.ts.",
        );
        expect(capture).toMatchSnapshot([size, `${frame.slug}.png`]);
      });
    }
  });
}

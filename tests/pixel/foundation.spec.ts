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

/**
 * The shared pieces, checked before the steps that use them exist. The centred
 * block is compared whole with its frame; the others are measured in
 * tests/ui/onboarding-foundation.spec.ts.
 */
const frame = listFrames().find(
  ({ name }) => name === "00 Startup · 02 Could not start",
)!;

for (const size of Object.keys(sizes) as FrameSize[]) {
  test.describe(size, () => {
    test.use({ viewport: sizes[size], deviceScaleFactor: 1 });
    test("the centred block matches Startup · Could not start", async ({
      page,
    }) => {
      await page.goto("/onboarding-2-foundation.html?state=centred");
      await page.evaluate(async () => {
        document.documentElement.dataset.obStill = "";
        await document.fonts.ready;
      });
      const path = capturePath(size, `foundation-${frame.slug}`);
      mkdirSync(dirname(path), { recursive: true });
      const capture = await page.screenshot({ path, scale: "css" });
      test.skip(
        !existsSync(referencePath(size, frame.slug)),
        "No Figma export for this frame.",
      );
      expect(capture).toMatchSnapshot([size, `${frame.slug}.png`]);
    });
  });
}

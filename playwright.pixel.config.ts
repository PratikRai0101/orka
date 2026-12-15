import { defineConfig } from "@playwright/test";
import base from "./playwright.config.js";

/**
 * Compares each onboarding state in the running renderer with its Figma frame,
 * exported at 1x into artifacts/onboarding-2/figma. Text is antialiased
 * differently by Figma and by the browser, so a small share of pixels may
 * differ; anything larger is a real difference in position, size or colour.
 */
export default defineConfig({
  ...base,
  testDir: "./tests/pixel",
  outputDir: "artifacts/onboarding-2/results",
  snapshotPathTemplate: "artifacts/onboarding-2/figma/{arg}{ext}",
  updateSnapshots: "none",
  reporter: [
    ["list"],
    ["json", { outputFile: "artifacts/onboarding-2/report.json" }],
  ],
  expect: {
    toMatchSnapshot: {
      threshold: 0.2,
      maxDiffPixelRatio: Number(process.env.ORKA_PIXEL_RATIO ?? 0.002),
    },
  },
});

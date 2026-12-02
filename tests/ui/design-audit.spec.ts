import { readFileSync, writeFileSync } from "node:fs";
import { test, expect, type Page } from "@playwright/test";
import { settled, type Audit } from "./fixtures/design-measure.js";
import { listsIndexFixture } from "./fixtures/lists-index.js";
import { settingsFixture } from "./fixtures/settings.js";
import { skillsIndexFixture } from "./fixtures/skills-index.js";
import { syncAttentionFixture } from "./fixtures/sync-attention.js";

const baselinePath = new URL("design-audit.baseline.json", import.meta.url);
const readBaseline = () =>
  JSON.parse(readFileSync(baselinePath, "utf8")) as Record<string, Audit>;
const recording = process.env.ORKA_DESIGN_BASELINE === "write";

const scenes: Record<string, (page: Page) => Promise<void>> = {
  home: async (page) => {
    await listsIndexFixture(page);
  },
  memories: async (page) => {
    await listsIndexFixture(page);
    await page
      .getByRole("button", { name: "Memories 16", exact: true })
      .click();
    await expect(page.getByRole("searchbox")).toBeVisible();
  },
  skills: async (page) => {
    await skillsIndexFixture(page);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  },
  settings: async (page) => {
    await expect(await settingsFixture(page)).toBeVisible();
  },
  "sync-menu": async (page) => {
    await syncAttentionFixture(page);
    await page.goto("/");
    await page.getByRole("button", { name: /^Needs you/ }).click();
    await expect(page.getByRole("dialog")).toBeVisible();
  },
};
const sizes = {
  regular: { width: 1160, height: 800 },
  compact: { width: 900, height: 640 },
};

for (const [scene, open] of Object.entries(scenes))
  for (const [size, viewport] of Object.entries(sizes))
    test(`${scene} at ${size} size adds nothing outside the design system`, async ({
      page,
    }) => {
      await page.clock.setFixedTime(new Date("2026-11-20T10:30:00Z"));
      await page.setViewportSize(viewport);
      await open(page);
      await page.setViewportSize(viewport);
      await page.evaluate(() => document.fonts.ready);
      await page.mouse.move(0, 0);
      let audit = await settled(page);
      for (let attempt = 0; attempt < 8; attempt++) {
        const next = await settled(page);
        if (JSON.stringify(next) === JSON.stringify(audit)) break;
        audit = next;
      }
      const key = `${scene}@${size}`;
      if (recording) {
        writeFileSync(
          baselinePath,
          JSON.stringify({ ...readBaseline(), [key]: audit }, null, 2) + "\n",
        );
        return;
      }
      const known = readBaseline()[key] ?? {};
      const added = Object.entries(audit).flatMap(([category, values]) =>
        values
          .filter((value) => !(known[category] ?? []).includes(value))
          .map((value) => `${category}: ${value}`),
      );
      expect(
        added,
        "This screen now renders values that are not design-system tokens, glass, or new targets under 24px. Use a token or an existing component. See docs/design-system/design-gate.md.",
      ).toEqual([]);
    });

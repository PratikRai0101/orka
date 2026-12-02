import { readFileSync, writeFileSync } from "node:fs";
import { test, expect, type Locator, type Page } from "@playwright/test";
import { settled } from "./fixtures/design-measure.js";
import { listsIndexFixture, type ListsScene } from "./fixtures/lists-index.js";
import { resourceLibraryFixture } from "./fixtures/resource-library.js";
import {
  skillsIndexFixture,
  type SkillsScene,
} from "./fixtures/skills-index.js";
import { syncAttentionFixture } from "./fixtures/sync-attention.js";

type Kind = "dialog" | "empty" | "error" | "loading";
type State = {
  kind: Kind;
  open: (page: Page) => Promise<Locator>;
  opener?: (page: Page) => Locator;
  trapFocus?: boolean;
  errorHeading?: RegExp;
};

const baselinePath = new URL("state-gate.baseline.json", import.meta.url);
const readBaseline = () =>
  JSON.parse(readFileSync(baselinePath, "utf8")) as Record<string, string[]>;
const recording = process.env.ORKA_DESIGN_BASELINE === "write";

const collection = async (page: Page, label: string, scene: ListsScene) => {
  await listsIndexFixture(page, scene);
  await page.getByRole("button", { name: new RegExp(`^${label}`) }).click();
  return page.locator(".empty-state");
};
const skills = (page: Page, scene: SkillsScene = {}) =>
  skillsIndexFixture(page, scene);
const addSkills = (page: Page) =>
  page.getByRole("button", { name: "Add skills", exact: true });
const actions = (page: Page, name: string) =>
  page.getByRole("button", { name: `Actions for ${name}`, exact: true });
const syncStatus = (page: Page) =>
  page.getByRole("button", { name: /^Needs you/ });
const projectPicker = (page: Page) =>
  page.getByRole("combobox", { name: "Select project" });

const states: Record<string, State> = {
  "memories: empty": {
    kind: "empty",
    open: (page) => collection(page, "Memories", { empty: true }),
  },
  "memories: empty, folder not on this Mac": {
    kind: "empty",
    open: (page) =>
      collection(page, "Memories", { empty: true, disconnected: true }),
  },
  "memories: discovery failed": {
    kind: "error",
    errorHeading: /couldn.t load memories/i,
    open: (page) =>
      collection(page, "Memories", { empty: true, discovery: "failed" }),
  },
  "plans: discovery pending": {
    kind: "loading",
    open: async (page) => {
      await listsIndexFixture(page, { empty: true, discovery: "pending" });
      await page.getByRole("button", { name: /^Plans/ }).click();
      return page.getByRole("region", { name: /^plans$/i });
    },
  },
  "sessions: first load": {
    kind: "loading",
    open: async (page) => {
      await resourceLibraryFixture(page, { emptyShared: true, defer: true });
      await page.getByRole("button", { name: /^Sessions/ }).click();
      return page.getByRole("region", { name: /^sessions$/i });
    },
  },
  "skills: empty": {
    kind: "empty",
    open: async (page) => {
      await skills(page, { count: 0 });
      return page.locator(".empty-state");
    },
  },
  "share with team: preview": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) => actions(page, "Searchable notes folder overflow"),
    open: async (page) => {
      await listsIndexFixture(page);
      await page.getByRole("button", { name: /^Memories/ }).click();
      await actions(page, "Searchable notes folder overflow").click();
      await page.getByRole("menuitem", { name: "Share with team…" }).click();
      return page.getByRole("dialog", { name: "Share with team" });
    },
  },
  "add global skills: list": {
    kind: "dialog",
    opener: addSkills,
    open: async (page) => {
      await skills(page);
      await addSkills(page).click();
      return page.getByRole("dialog", { name: "Add global skills" });
    },
  },
  "add global skills: scan failed": {
    kind: "dialog",
    errorHeading: /couldn.t read your global skills/i,
    opener: addSkills,
    open: async (page) => {
      await skills(page, { scan: "error" });
      await addSkills(page).click();
      return page.getByRole("dialog", { name: "Add global skills" });
    },
  },
  "delete shared skill: confirm": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) => actions(page, "code-review"),
    open: async (page) => {
      await skills(page);
      await actions(page, "code-review").click();
      await page.getByRole("menuitem", { name: /Delete shared skill/ }).click();
      return page.getByRole("dialog");
    },
  },
  "sync menu: needs you": {
    kind: "dialog",
    opener: syncStatus,
    open: async (page) => {
      await syncAttentionFixture(page);
      await page.goto("/");
      await syncStatus(page).click();
      return page.getByRole("dialog", {
        name: "Sync status and notifications",
      });
    },
  },
  "project menu": {
    kind: "dialog",
    opener: projectPicker,
    open: async (page) => {
      await listsIndexFixture(page);
      await projectPicker(page).click();
      return page.getByRole("dialog", { name: "Project menu" });
    },
  },
};
const sizes = {
  regular: { width: 1160, height: 800 },
  compact: { width: 900, height: 640 },
};

async function behavior(page: Page, state: State, surface: Locator) {
  const found: string[] = [];
  const viewport = page.viewportSize() ?? sizes.regular;
  if (state.errorHeading) {
    await expect(
      surface.getByRole("heading", { name: state.errorHeading }),
    ).toBeVisible();
    await surface
      .getByRole("button", { name: "Try again", exact: true })
      .click({ trial: true });
  }
  if (state.kind === "dialog") {
    await expect(surface).toHaveAccessibleName(/\S/);
    const box = await surface.boundingBox();
    if (
      !box ||
      box.x < 0 ||
      box.y < 0 ||
      box.x + box.width > viewport.width + 1 ||
      box.y + box.height > viewport.height + 1
    )
      found.push("dialog does not fit inside the window");
    const hasFocus = () =>
      surface.evaluate((node) => node.contains(document.activeElement));
    if (!(await hasFocus())) found.push("focus is not inside the dialog");
    if (state.trapFocus) {
      const tabs = surface.locator(
        ':is(button, a[href], input, select, textarea, [tabindex]):not(:disabled, [tabindex="-1"]):visible',
      );
      await tabs.first().focus();
      await page.keyboard.press("Shift+Tab");
      if (!(await hasFocus())) found.push("Shift+Tab leaves the modal dialog");
      await tabs.last().focus();
      await page.keyboard.press("Tab");
      if (!(await hasFocus())) found.push("Tab leaves the modal dialog");
    }
    await page.keyboard.press("Escape");
    const closed = await surface
      .waitFor({ state: "hidden", timeout: 2000 })
      .then(() => true)
      .catch(() => false);
    if (!closed) found.push("Escape does not close the dialog");
    else if (state.opener) {
      const opener = state.opener(page);
      const returned = await expect
        .poll(
          () =>
            opener
              .evaluate((node) => node === document.activeElement)
              .catch(() => false),
          { timeout: 2000 },
        )
        .toBe(true)
        .then(() => true)
        .catch(() => false);
      if (!returned)
        found.push("focus does not return to what opened the dialog");
    }
  }
  if (state.kind === "empty" || state.kind === "error") {
    if (!(await surface.innerText()).trim()) found.push("state says nothing");
  }
  if (state.kind === "loading") {
    await expect(surface.locator(".collection-skeleton")).toBeVisible();
    await expect(surface.locator(".loading-region")).toHaveAttribute(
      "aria-busy",
      "true",
    );
    await page
      .getByRole("button", { name: "Home", exact: true })
      .first()
      .click({
        trial: true,
      });
  }
  return found;
}

for (const [name, state] of Object.entries(states))
  for (const [size, viewport] of Object.entries(sizes))
    test(`${name} at ${size} size holds`, async ({ page }) => {
      await page.clock.setFixedTime(new Date("2026-11-20T10:30:00Z"));
      await page.setViewportSize(viewport);
      const surface = await state.open(page);
      await page.setViewportSize(viewport);
      await expect(surface.first()).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      await page.mouse.move(0, 0);
      let audit = await settled(page);
      for (let attempt = 0; attempt < 8; attempt++) {
        const next = await settled(page);
        if (JSON.stringify(next) === JSON.stringify(audit)) break;
        audit = next;
      }
      const found = [
        ...Object.entries(audit).flatMap(([category, values]) =>
          values.map((value) => `${category}: ${value}`),
        ),
        ...(await behavior(page, state, surface.first())),
      ].sort();
      const key = `${name} @ ${size}`;
      if (recording) {
        writeFileSync(
          baselinePath,
          JSON.stringify({ ...readBaseline(), [key]: found }, null, 2) + "\n",
        );
        return;
      }
      const known = readBaseline()[key] ?? [];
      expect(
        found.filter((entry) => !known.includes(entry)),
        "This state regressed: it renders a value outside the design system or lost a behavior it had. See docs/design-system/design-gate.md.",
      ).toEqual([]);
    });

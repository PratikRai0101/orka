import { readFileSync } from "node:fs";
import {
  history,
  setOnboarding,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Locator, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const web = history.find(({ name }) => name === "acme-web")!;
const api = history.find(({ name }) => name === "acme-api")!;
const chosen = history
  .filter(({ name }) =>
    ["acme-web", "design-system", "mobile-app"].includes(name),
  )
  .map((project) => ({ ...project, projectId: project.name }));
const later = (
  at: "agents" | "prompt" | "invite" | "welcome",
  options: SignedOutOptions = {},
): SignedOutOptions => ({
  step: "syncing",
  ...options,
  draft: {
    setup: "team",
    at,
    reviewed: true,
    projects: chosen,
    selected: chosen.map(({ path }) => path),
    ...options.draft,
  },
});
const invites = [
  {
    projectId: "11111111-1111-4111-8111-111111111111",
    projectName: "acme-web",
    inviterName: "Maya",
    members: 4,
  },
];
const off = { on: false, to: "team" };

interface Screen {
  name: string;
  options: SignedOutOptions;
  title: string;
  back: boolean;
  gaps?: Record<string, number[]>;
}
const profile: Screen = {
  name: "Profile",
  options: { step: "profile" },
  title: "Who are you?",
  back: false,
  gaps: { ".ob-profile": [20], ".ob-profile__fields": [20, 20, 20] },
};
const setup: Screen = {
  name: "Setup choice",
  options: { step: "setup" },
  title: "How will you use Thencee?",
  back: true,
  gaps: { ".ob-setup": [12] },
};
const list: Screen = {
  name: "Pick a project · list",
  options: {
    step: "select",
    draft: { reviewed: true, projects: history, selected: [web.path] },
  },
  title: "Which projects do you want to add?",
  back: true,
};
const sharing: Screen = {
  name: "Select what to share",
  options: {
    step: "sharing",
    draft: { setup: "team", projects: history, selected: [web.path] },
  },
  title: "What should your team see?",
  back: true,
  gaps: { ".ob-share": [12] },
};
const agents: Screen = {
  name: "Connect agents · syncing",
  options: later("agents"),
  title: "Which agents should use your library?",
  back: true,
};
const synced: Screen = {
  ...agents,
  name: "Connect agents · synced",
  options: { ...later("agents"), step: "ready" },
};
const prompt: Screen = {
  name: "Try a prompt",
  options: later("prompt"),
  title: "Want to see it work?",
  back: true,
};
const invite: Screen = {
  name: "Invite team",
  options: later("invite", { team: { invited: ["kai@acme.com"] } }),
  title: "Who’s on your team?",
  back: true,
  gaps: { ".ob-invite": [24] },
};
const screens: Screen[] = [
  profile,
  setup,
  {
    name: "Setup choice with an invite",
    options: { step: "setup", invites },
    title: "Where do you want to start?",
    back: true,
    gaps: {
      ".ob-setup": [12],
      ".ob-setup__section:first-child": [20],
      ".ob-setup__section:last-child": [20],
      ".ob-setup__section:last-child .ob-setup__cards": [12],
    },
  },
  {
    name: "Pick a project · find",
    options: { step: "discover" },
    title: "Which projects do you want to add?",
    back: true,
  },
  list,
  sharing,
  {
    name: "Select what to share · nothing shared, returning account",
    options: {
      step: "sharing",
      draft: {
        setup: "team",
        projects: history,
        selected: [web.path, api.path],
        share: { session: off, skill: off, memory: off },
        catalog: [{ id: "p-web", name: "acme-web", role: "owner" }],
        matches: { [web.path]: { suggestedId: "p-web" } },
        choices: { [web.path]: "p-web", [api.path]: "new" },
      },
    },
    title: "What should your team see?",
    back: true,
    gaps: { ".ob-share": [12, 12, 12, 12] },
  },
  {
    name: "Select what to share · per project",
    options: {
      step: "sharing",
      draft: {
        setup: "team",
        projects: history,
        selected: [web.path, api.path],
        perProject: true,
      },
    },
    title: "What should your team see?",
    back: true,
    gaps: { ".ob-share": [12], ".ob-share__groups": [20] },
  },
  agents,
  synced,
  prompt,
  invite,
];

const box = async (locator: Locator) => (await locator.boundingBox())!;
const settle = (page: Page) =>
  page.evaluate(async () => {
    await document.fonts.ready;
    await new Promise(requestAnimationFrame);
    await Promise.race([
      Promise.allSettled(
        document
          .getAnimations()
          .filter(
            (animation) =>
              animation.effect?.getTiming().iterations !== Infinity,
          )
          .map((animation) => animation.finished),
      ),
      new Promise((resolve) => setTimeout(resolve, 2_000)),
    ]);
  });
async function open(page: Page, screen: Screen) {
  await signedOut(page, screen.options);
  await expect(
    page.getByRole("heading", { name: screen.title, level: 1 }),
  ).toBeVisible();
  await settle(page);
}
const gaps = (page: Page, selector: string) =>
  page.locator(selector).evaluate((node) => {
    const rows = [...node.children]
      .filter(
        (child) =>
          child.getBoundingClientRect().height > 0 &&
          getComputedStyle(child).position !== "absolute",
      )
      .map((child) => child.getBoundingClientRect());
    return rows.slice(1).map((rect, index) => rect.top - rows[index].bottom);
  });
const rects = (page: Page, selector: string) =>
  page.evaluate(
    (selector) =>
      [...document.querySelectorAll(selector)].map((node) => {
        const rect = node.getBoundingClientRect();
        return [rect.x, rect.y, rect.width, rect.height];
      }),
    selector,
  );
const places = async (page: Page, selector: string) => {
  await page.evaluate(() => {
    for (const node of document.querySelectorAll(".ob-shell__content *"))
      node.scrollTop = 0;
  });
  await settle(page);
  return (await rects(page, selector)).map(([x, y]) => [x, y]);
};

test("the window opens at 1160×800, split 660 for onboarding and 500 for the visual panel", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const [window] = JSON.parse(
    readFileSync("apps/mac/src-tauri/tauri.conf.json", "utf8"),
  ).app.windows;
  expect([window.width, window.height]).toEqual([1160, 800]);
  for (const screen of screens) {
    await open(page, screen);
    expect(await box(page.locator(".ob-shell__left")), screen.name).toEqual({
      x: 0,
      y: 0,
      width: 660,
      height: 800,
    });
    expect(await box(page.locator(".ob-shell__right")), screen.name).toEqual({
      x: 660,
      y: 0,
      width: 500,
      height: 800,
    });
    expect(await box(page.locator(".ob-shell__panel")), screen.name).toEqual({
      x: 660,
      y: 20,
      width: 480,
      height: 760,
    });
  }
});

for (const screen of screens)
  test(`${screen.name}: content starts 44px below the header, follows the heading at 16px, and its blocks keep their gaps`, async ({
    page,
  }) => {
    await open(page, screen);
    const header = await box(page.locator(".ob-shell__header"));
    const title = await box(page.locator(".ob-shell__title"));
    const block = await box(
      page.locator(".ob-shell__content > :not(.ob-shell__title)").first(),
    );
    expect(title.y - (header.y + header.height)).toBe(44);
    expect(block.y - (title.y + title.height)).toBe(16);
    for (const [selector, expected] of Object.entries(screen.gaps ?? {}))
      expect(await gaps(page, selector), selector).toEqual(expected);
  });

for (const size of [
  { width: 1160, height: 800, back: [40, 728], right: 620 },
  { width: 1440, height: 900, back: [40, 828], right: 690 },
])
  test(`the footer buttons stay in the same place on every step at ${size.width}×${size.height}`, async ({
    page,
  }) => {
    test.setTimeout(120_000);
    await page.setViewportSize(size);
    for (const screen of screens) {
      await open(page, screen);
      const main = await box(
        page.locator(".ob-shell__footer .ui-button--primary"),
      );
      expect([main.x + main.width, main.y, main.height], screen.name).toEqual([
        size.right,
        size.back[1],
        40,
      ]);
      if (screen.back)
        expect(
          await box(page.locator(".ob-shell__footer .ob-back")),
          screen.name,
        ).toEqual({ x: size.back[0], y: size.back[1], width: 40, height: 40 });
      else
        await expect(page.locator(".ob-shell__footer .ob-back")).toHaveCount(0);
    }
  });

test("Profile: typing and choosing a role and agents moves nothing", async ({
  page,
}) => {
  await open(page, profile);
  const watched = ".ob-shell__title, .ob-shell__content *";
  const before = await places(page, watched);
  await page.getByRole("textbox", { name: "Name" }).fill("Alex Levinson");
  for (const role of ["Developer", "Designer", "Founder"])
    await page
      .getByRole("group", { name: "Role" })
      .getByRole("button", { name: role, exact: true })
      .click();
  for (const agent of ["Claude Code", "Codex", "GitHub Copilot", "Zed"])
    await page
      .getByRole("group", { name: "Agents you use" })
      .getByRole("button", { name: agent, exact: true })
      .click();
  await page.getByRole("textbox", { name: "Company" }).fill("Acme Inc.");
  expect(await places(page, watched)).toEqual(before);
});

test("Pick a project: ticking and unticking rows moves nothing", async ({
  page,
}) => {
  await open(page, list);
  const watched =
    ".ob-shell__title, .ob-projects__header, .ob-projects__row, .ob-projects__name, .ob-shell__footer > button";
  const before = await places(page, watched);
  await page.getByRole("checkbox", { name: /design-system/ }).check();
  await page.getByRole("checkbox", { name: /infra/ }).check();
  await page.getByRole("checkbox", { name: /acme-web/ }).uncheck();
  await expect(page.getByText("2 of 7 selected")).toBeVisible();
  expect(await places(page, watched)).toEqual(before);
});

test("Select what to share: switches and places move nothing, and the warning for nothing shared pushes the list down by its height and 12px", async ({
  page,
}) => {
  await open(page, sharing);
  const watched = ".ob-shell__title, .ob-shell__content *";
  const before = await places(page, watched);
  await page.getByRole("switch", { name: "Share sessions" }).click();
  await page
    .getByRole("radiogroup", { name: "Where skills go" })
    .getByRole("radio", { name: "Private cloud" })
    .click();
  await page.getByRole("switch", { name: "Share sessions" }).click();
  expect(await places(page, watched)).toEqual(before);
  const types = await box(page.locator(".ob-share__list"));
  for (const name of ["sessions", "skills", "memories"])
    await page.getByRole("switch", { name: `Share ${name}` }).click();
  const warning = await box(page.locator(".ob-share__off"));
  expect(warning.y).toBe(types.y);
  expect((await box(page.locator(".ob-share__list"))).y).toBe(
    warning.y + warning.height + 12,
  );
  const mode = await box(page.locator(".ob-share__mode"));
  expect(mode.y + mode.height).toBeLessThanOrEqual(
    (await box(page.locator(".ob-shell__footer"))).y,
  );
});

test("Setup choice: a chosen card grows by the recorded 2px and only the card below moves", async ({
  page,
}) => {
  await open(page, setup);
  const footer = await rects(page, ".ob-shell__footer > button");
  const before = await rects(page, ".ob-setup > *");
  await page.getByRole("radio", { name: /With my team/ }).click();
  const team = await rects(page, ".ob-setup > *");
  expect(team[0][1]).toBe(before[0][1]);
  expect(team[0][3] - before[0][3]).toBe(2);
  expect(team[1][1] - before[1][1]).toBe(2);
  await page.getByRole("radio", { name: /Just for me/ }).click();
  const solo = await rects(page, ".ob-setup > *");
  expect(solo[0]).toEqual(before[0]);
  expect(solo[1][1] - before[1][1]).toBe(0);
  expect(solo[1][3] - before[1][3]).toBe(2);
  expect(await rects(page, ".ob-shell__footer > button")).toEqual(footer);
});

test("Connect agents: connecting a row moves nothing; only the recorded 12px header change moves the content when the sync pill hides", async ({
  page,
}) => {
  await open(page, agents);
  const watched =
    ".ob-shell__title, .ob-agents > header, .ob-agents__row, .ob-agents__name";
  const footer = ".ob-shell__footer > button";
  const before = await places(page, watched);
  const buttons = await places(page, footer);
  await page.getByRole("button", { name: "Connect Codex (local)" }).click();
  await expect(page.locator(".ob-agents__row").nth(1)).toContainText(
    "Connected",
  );
  expect(await places(page, watched)).toEqual(before);
  expect(await places(page, footer)).toEqual(buttons);
  await setOnboarding(page, { job: { step: "ready" } });
  await expect(page.locator(".ob-shell__status [role=status]")).toHaveCount(0, {
    timeout: 10_000,
  });
  const after = await places(page, watched);
  expect(
    new Set(
      after.map(
        ([x, y], index) => `${x - before[index][0]},${y - before[index][1]}`,
      ),
    ),
  ).toEqual(new Set(["0,-12"]));
  expect(await places(page, footer)).toEqual(buttons);
});

for (const size of [
  { width: 1160, height: 800 },
  { width: 1440, height: 900 },
])
  test(`Try a prompt: copying a prompt moves nothing and re-wraps no prompt at ${size.width}×${size.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(size);
    await open(page, prompt);
    const watched =
      ".ob-shell__title, .ob-agents > header, .ob-prompts__list > li, .ob-prompts__text, .ob-prompts__text > span:last-child, .ob-prompts__copy, .ob-shell__footer > button";
    const before = await rects(page, watched);
    const rows = await page.locator(".ob-prompts__list > li").all();
    for (const [index, row] of rows.entries()) {
      await page
        .getByRole("button", { name: `Copy prompt ${index + 1}` })
        .click();
      const copied = row.getByRole("status");
      await expect(copied).toHaveText("Copied");
      await settle(page);
      expect(await rects(page, watched)).toEqual(before);
      const slot = await box(row.locator(".ob-prompts__copy"));
      const pill = await box(copied);
      expect(pill.x + pill.width).toBe(slot.x + slot.width);
      const textEnd = await row
        .locator(".ob-prompts__text > span:last-child")
        .evaluate((node) => {
          const range = document.createRange();
          range.selectNodeContents(node);
          return Math.max(
            ...[...range.getClientRects()].map((line) => line.right),
          );
        });
      expect(textEnd).toBeLessThan(pill.x);
    }
  });

for (const size of [
  { width: 1160, height: 800 },
  { width: 1440, height: 900 },
])
  test(`Setup choice with three invites keeps every card above the footer and the footer buttons clickable at ${size.width}×${size.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(size);
    await open(page, {
      name: "Setup choice with three invites",
      options: {
        step: "setup",
        invites: ["acme-web", "design-system", "mobile-app"].map(
          (projectName, index) => ({
            ...invites[0],
            projectId: `${index + 1}1111111-1111-4111-8111-111111111111`,
            projectName,
          }),
        ),
      },
      title: "Where do you want to start?",
      back: true,
    });
    const footer = await box(page.locator(".ob-shell__footer"));
    const cards = await rects(page, ".ob-choice");
    expect(
      cards.filter(([, y, , height]) => y + height > footer.y),
      `footer at ${footer.y}`,
    ).toEqual([]);
    for (const control of [".ob-back", ".ui-button--primary"])
      expect(
        await page.locator(`.ob-shell__footer ${control}`).evaluate((node) => {
          const rect = node.getBoundingClientRect();
          return node.contains(
            document.elementFromPoint(
              rect.x + rect.width / 2,
              rect.y + rect.height / 2,
            ),
          );
        }),
        control,
      ).toBe(true);
  });

const scrolled = [
  {
    name: "the project list",
    screen: list,
    list: ".ob-projects__list",
    rows: ".ob-projects__list > li",
    fade: ".ob-projects__fade",
  },
  {
    name: "the agent list",
    screen: synced,
    list: ".ob-agents__list",
    rows: ".ob-agents__list > li",
    fade: ".ob-agents__fade",
  },
  {
    name: "the invited list",
    screen: {
      ...invite,
      options: later("invite", {
        team: {
          invited: ["kai", "noor", "priya", "lee", "maya", "sam"].map(
            (name) => `${name}@acme.com`,
          ),
        },
      }),
    },
    list: ".ob-invited__frame > ul",
    rows: ".ob-invited__frame > ul > li",
    fade: ".ob-invited__frame > i",
  },
];

for (const size of [
  { width: 1160, height: 800 },
  { width: 1440, height: 900 },
])
  for (const entry of scrolled)
    test(`${entry.name} scrolls inside its block, fades at the bottom, and leaves no row cut off outside the fade at ${size.width}×${size.height}`, async ({
      page,
    }) => {
      await page.setViewportSize(size);
      await open(page, entry.screen);
      const list = page.locator(entry.list);
      expect(
        await list.evaluate((node) => node.scrollHeight > node.clientHeight),
      ).toBe(true);
      await expect(page.locator(entry.fade)).toBeVisible();
      const frame = await list.evaluate((node) => {
        const rect = node.getBoundingClientRect();
        return { top: rect.top, bottom: rect.top + node.clientHeight };
      });
      const fade = await box(page.locator(entry.fade));
      const footer = await box(page.locator(".ob-shell__footer"));
      expect(frame.bottom).toBeLessThanOrEqual(footer.y);
      expect(fade.y + fade.height).toBeGreaterThanOrEqual(frame.bottom - 1);
      const rows = await rects(page, entry.rows);
      const cut = rows.filter(
        ([, y, , height]) => y < frame.bottom && y + height > frame.bottom,
      );
      for (const [, y, , height] of cut)
        expect(
          y >= fade.y || y + height - frame.bottom <= 1,
          JSON.stringify({ frame, fade, cut }),
        ).toBe(true);
      await list.evaluate((node) => {
        node.scrollTop = node.scrollHeight;
      });
      await settle(page);
      const last = await box(page.locator(entry.rows).last());
      expect(last.y + last.height).toBeLessThanOrEqual(frame.bottom + 0.5);
      expect(last.y).toBeGreaterThanOrEqual(frame.top);
    });

const full: Screen[] = [
  {
    name: "Sign in",
    options: {},
    title: "Sign in to Thencee",
    back: false,
  },
  {
    name: "Location",
    options: { location: true },
    title: "Move Thencee to Applications",
    back: false,
  },
  ...screens,
];

const layout = (page: Page) =>
  page.evaluate(() => {
    const rect = (node: Element | null) => {
      if (!node) return null;
      const { x, y, width, height } = node.getBoundingClientRect();
      return { x, y, width, height };
    };
    const panel = document.querySelector(".ob-shell__panel");
    const visual = rect(document.querySelector(".ob-shell__visual > *"));
    const at = rect(panel);
    return {
      left: rect(document.querySelector(".ob-shell__left")),
      panel: at,
      clipped: panel ? getComputedStyle(panel).overflow : null,
      visual:
        visual && at
          ? {
              x: visual.x - at.x,
              y: visual.y - at.y,
              width: visual.width,
              height: visual.height,
            }
          : null,
      content: rect(document.querySelector(".ob-shell__content")),
      centred: Boolean(document.querySelector(".ob-shell__content--centred")),
      header: rect(document.querySelector(".ob-shell__header")),
      title: rect(document.querySelector(".ob-shell__title")),
      footer: rect(document.querySelector(".ob-shell__footer")),
      blocks: [...document.querySelectorAll(".ob-shell__content > *")].map(
        (node) => node.getBoundingClientRect().bottom,
      ),
      scrolls:
        document.documentElement.scrollWidth >
          document.documentElement.clientWidth ||
        document.documentElement.scrollHeight >
          document.documentElement.clientHeight,
    };
  });

for (const screen of full)
  test(`${screen.name}: full screen at 1440×900 and 1728×1117 keeps the 1440 design without stretching, overlap or a cut-off panel`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await open(page, screen);
    const designed = await layout(page);
    for (const size of [
      { width: 1440, height: 900 },
      { width: 1728, height: 1117 },
    ]) {
      await page.setViewportSize(size);
      await settle(page);
      const placed = await layout(page);
      const at = `${size.width}×${size.height}`;
      expect(placed.scrolls, at).toBe(false);
      if (placed.panel) {
        expect(placed.left, at).toEqual({
          x: 0,
          y: 0,
          width: 730,
          height: size.height,
        });
        expect(placed.content!.width, at).toBe(730);
        expect(placed.panel, at).toEqual({
          x: 730,
          y: 20,
          width: size.width - 750,
          height: size.height - 40,
        });
        expect(placed.clipped, at).toBe("hidden");
        expect(
          placed.visual && [placed.visual.width, placed.visual.height],
          at,
        ).toEqual(
          designed.visual && [designed.visual.width, designed.visual.height],
        );
        if (size.width > 1440 && placed.visual) {
          expect(placed.visual.x, at).toBeGreaterThanOrEqual(0);
          expect(placed.visual.y, at).toBeGreaterThanOrEqual(0);
          expect(placed.visual.x + placed.visual.width, at).toBeLessThanOrEqual(
            placed.panel.width,
          );
          expect(
            placed.visual.y + placed.visual.height,
            at,
          ).toBeLessThanOrEqual(placed.panel.height);
        }
      } else
        expect(placed.left, at).toEqual({
          x: 0,
          y: 0,
          width: size.width,
          height: size.height,
        });
      if (placed.title && placed.header && !placed.centred) {
        expect(placed.title.y, at).toBe(
          placed.header.y + placed.header.height + 44,
        );
        expect(placed.title.x, at).toBe(40);
        expect(placed.title.width, at).toBe(650);
      }
      if (placed.footer) {
        expect(placed.footer.y + placed.footer.height, at).toBe(size.height);
        for (const bottom of placed.blocks)
          expect(bottom, at).toBeLessThanOrEqual(placed.footer.y);
      }
      for (const control of await page
        .locator(".ob-shell__footer button")
        .all())
        await expect(control).toBeInViewport({ ratio: 1 });
    }
  });

test("Sign in at 1440×900 places the visual where the 1440 frame draws it, bleeding off the panel edge as drawn", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, full[0]);
  expect((await layout(page)).visual).toEqual({
    x: 56,
    y: 221,
    width: 667,
    height: 660,
  });
});

test("Welcome: full screen at 1440×900 and 1728×1117 keeps the three sections and the buttons in view without overlap", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await signedOut(page, later("welcome"));
  await expect(page.getByRole("heading", { level: 1 })).toContainText(
    "Welcome to",
  );
  for (const size of [
    { width: 1160, height: 800 },
    { width: 1440, height: 900 },
    { width: 1728, height: 1117 },
  ]) {
    await page.setViewportSize(size);
    await settle(page);
    const at = `${size.width}×${size.height}`;
    expect(await box(page.locator(".ob-welcome")), at).toEqual({
      x: 0,
      y: 0,
      ...size,
    });
    const sections = await rects(page, ".ob-welcome__section");
    expect(sections, at).toHaveLength(3);
    const footer = await box(page.locator(".ob-welcome__footer"));
    for (const [index, [x, y, width, height]] of sections.entries()) {
      expect(x, at).toBeGreaterThanOrEqual(0);
      expect(x + width, at).toBeLessThanOrEqual(size.width);
      expect(y + height, at).toBeLessThanOrEqual(footer.y);
      if (index) {
        const [left, top, wide, tall] = sections[index - 1];
        expect(
          x >= left + wide || y >= top + tall,
          `${at} section ${index}`,
        ).toBe(true);
      }
    }
    for (const control of await page
      .locator(".ob-welcome__footer button")
      .all())
      await expect(control).toBeInViewport({ ratio: 1 });
  }
});

test("leaving full screen on Profile returns to the 1160×800 layout and keeps what was typed and chosen", async ({
  page,
}) => {
  await open(page, profile);
  const designed = await layout(page);
  const fields = await places(page, ".ob-shell__content *");
  await page.setViewportSize({ width: 1440, height: 900 });
  await settle(page);
  await page.getByRole("textbox", { name: "Name" }).fill("Alex Levinson");
  await page
    .getByRole("group", { name: "Role" })
    .getByRole("button", { name: "Designer", exact: true })
    .click();
  await page
    .getByRole("group", { name: "Agents you use" })
    .getByRole("button", { name: "Codex", exact: true })
    .click();
  await page.getByRole("textbox", { name: "Company" }).fill("Acme");
  await page.setViewportSize({ width: 1160, height: 800 });
  await settle(page);
  await expect(page.getByRole("textbox", { name: "Name" })).toHaveValue(
    "Alex Levinson",
  );
  await expect(
    page
      .getByRole("group", { name: "Role" })
      .getByRole("button", { name: "Designer", exact: true }),
  ).toHaveAttribute("aria-pressed", "true");
  await expect(
    page
      .getByRole("group", { name: "Agents you use" })
      .getByRole("button", { name: "Codex", exact: true }),
  ).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("textbox", { name: "Company" })).toHaveValue(
    "Acme",
  );
  expect(await layout(page)).toEqual(designed);
  expect(await places(page, ".ob-shell__content *")).toEqual(fields);
});

for (const [name, screen, act, check] of [
  [
    "ticks on Pick a project",
    list,
    async (page: Page) => {
      await page.getByRole("checkbox", { name: /design-system/ }).check();
      await page.getByRole("checkbox", { name: /infra/ }).check();
    },
    async (page: Page) => {
      await expect(page.getByText("3 of 7 selected")).toBeVisible();
      await expect(
        page.getByRole("checkbox", { name: /design-system/ }),
      ).toBeChecked();
    },
  ],
  [
    "switches and places on Select what to share",
    sharing,
    async (page: Page) => {
      await page.getByRole("switch", { name: "Share memories" }).click();
      await page
        .getByRole("radiogroup", { name: "Where skills go" })
        .getByRole("radio", { name: "Private cloud" })
        .click();
    },
    async (page: Page) => {
      await expect(
        page.getByRole("switch", { name: "Share memories" }),
      ).not.toBeChecked();
      await expect(
        page
          .getByRole("radiogroup", { name: "Where skills go" })
          .getByRole("radio", { name: "Private cloud" }),
      ).toBeChecked();
    },
  ],
  [
    "pills and typing on Invite team",
    invite,
    async (page: Page) => {
      await page
        .getByRole("textbox", { name: "Emails" })
        .fill("maya@acme.com, sam@acme,");
      await page
        .getByRole("textbox", { name: "Emails" })
        .pressSequentially("lee@ac");
    },
    async (page: Page) => {
      await expect(page.locator(".ob-invite__chip")).toHaveText([
        "maya@acme.com",
        "sam@acme",
      ]);
      await expect(page.getByRole("textbox", { name: "Emails" })).toHaveValue(
        "lee@ac",
      );
      await expect(page.locator(".ob-toast__message")).toHaveText(
        "sam@acme isn’t a full email address.",
      );
    },
  ],
  [
    "a connected agent on Connect agents",
    synced,
    async (page: Page) => {
      await page.getByRole("button", { name: "Connect Codex (local)" }).click();
    },
    async (page: Page) => {
      await expect(page.locator(".ob-agents__row").nth(1)).toContainText(
        "Connected",
      );
      await expect(
        page.getByRole("button", { name: "Try a prompt" }),
      ).toBeEnabled();
    },
  ],
] as const)
  test(`leaving full screen keeps ${name} and returns to the 1160×800 layout`, async ({
    page,
    context,
  }) => {
    const reference = await context.newPage();
    await open(reference, screen);
    await act(reference);
    await check(reference);
    const designed = await layout(reference);
    const content = await places(reference, ".ob-shell__content *");
    await reference.close();
    await page.setViewportSize({ width: 1440, height: 900 });
    await open(page, screen);
    await act(page);
    await check(page);
    await page.setViewportSize({ width: 1160, height: 800 });
    await settle(page);
    await check(page);
    expect(await layout(page)).toEqual(designed);
    expect(await places(page, ".ob-shell__content *")).toEqual(content);
  });

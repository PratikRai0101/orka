import { test, expect, type Locator, type Page } from "./support/test.js";
import { resourceLibraryFixture } from "./fixtures/resource-library.js";
import { detail, skillFixture } from "./fixtures/skill-detail.js";
import { skillsIndexFixture } from "./fixtures/skills-index.js";

// Highlights, dialogs, menus and action popovers take their timing from the motion scale in
// design-system.css: a highlight appears at once and fades out over 150ms, a dialog enters over
// 200ms, a menu or action popover appears at once and fades out over 50ms. Each value is read as
// the motion starts, so a slow test run cannot miss a short transition.

const ease = "cubic-bezier(0.165, 0.84, 0.44, 1)";

type Entry = {
  target: string;
  motion: string[];
  opacity: string;
  scale: number;
  shift: number;
};

/** Records how each dialog and backdrop enters: what animates for how long, and its first frame against its last. */
async function recordDialogEntries(page: Page) {
  await page.evaluate(() => {
    const entries: Entry[] = [];
    (window as unknown as { entries: Entry[] }).entries = entries;
    const overlay = '[role="dialog"], .overlay-backdrop';
    // Waits until the element's animations have all started, or ten frames for one that never animates.
    const record = (element: HTMLElement, frames = 0, seen = -1) => {
      const animations = element.getAnimations();
      if ((!animations.length || animations.length !== seen) && frames < 10) {
        requestAnimationFrame(() =>
          record(element, frames + 1, animations.length),
        );
        return;
      }
      for (const animation of animations) {
        animation.pause();
        animation.currentTime = 0;
      }
      const start = element.getBoundingClientRect();
      const opacity = getComputedStyle(element).opacity;
      for (const animation of animations) animation.finish();
      const end = element.getBoundingClientRect();
      const label =
        element.getAttribute("aria-label") ??
        document.getElementById(element.getAttribute("aria-labelledby") ?? "")
          ?.textContent;
      entries.push({
        target: element.matches('[role="dialog"]')
          ? (label ?? "dialog")
          : "backdrop",
        motion: animations
          .map((animation) => {
            const effect = animation.effect as KeyframeEffect;
            const property = Object.keys(effect.getKeyframes()[0]).find(
              (key) =>
                !["offset", "computedOffset", "easing", "composite"].includes(
                  key,
                ),
            );
            const duration = Number(effect.getComputedTiming().duration);
            return [property, `${duration}ms`, effect.getTiming().easing].join(
              " ",
            );
          })
          .sort(),
        opacity,
        scale: Math.round((start.width / end.width) * 100) / 100,
        shift: Math.round(
          Math.abs(start.x + start.width / 2 - end.x - end.width / 2) +
            Math.abs(start.y + start.height / 2 - end.y - end.height / 2),
        ),
      });
    };
    new MutationObserver((records) => {
      for (const { addedNodes } of records)
        for (const node of addedNodes)
          if (node instanceof HTMLElement)
            for (const element of [
              node,
              ...node.querySelectorAll<HTMLElement>(overlay),
            ])
              if (element.matches(overlay)) record(element);
    }).observe(document.body, { childList: true, subtree: true });
  });
}

const dialogEntries = (page: Page) =>
  page.evaluate(() => (window as unknown as { entries: Entry[] }).entries);

test.beforeEach(async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
});

test("menu item highlights appear at once, fade out over 150ms and never hold a closing menu open", async ({
  page,
}) => {
  await skillsIndexFixture(page);
  const row = page.getByRole("row").filter({
    has: page.getByRole("button", { name: "code-review", exact: true }),
  });
  await row.click({ button: "right", position: { x: 40, y: 20 } });
  const menu = page.getByRole("menu", { name: "skill actions", exact: true });
  await expect(menu).toBeVisible();
  await menu.evaluate((element) => {
    const runs: unknown[] = [];
    (window as unknown as { runs: unknown[] }).runs = runs;
    element.addEventListener("transitionrun", (event) => {
      const item = event.target as HTMLElement;
      const style = getComputedStyle(item);
      runs.push({
        item: item.textContent,
        property: (event as TransitionEvent).propertyName,
        duration: style.transitionDuration,
        easing: style.transitionTimingFunction,
      });
    });
  });
  const open = menu.getByRole("menuitem", { name: "Open", exact: true });
  const copy = menu.getByRole("menuitem", { name: "Copy link", exact: true });
  await open.hover();
  await expect(open).toBeFocused();
  await copy.hover();
  await expect(copy).toBeFocused();
  // Only the item losing the highlight fades; the item gaining it changes at once.
  await expect
    .poll(() =>
      page.evaluate(() => (window as unknown as { runs: unknown[] }).runs),
    )
    .toEqual([
      {
        item: "Open",
        property: "background-color",
        duration: "0.15s",
        easing: ease,
      },
    ]);

  // Make an item's fade outlast the timeout. It must not delay closing the live menu.
  await menu.evaluate((element) => {
    element.style.setProperty("--motion-duration-150", "3s");
  });
  await open.hover();
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0, { timeout: 1000 });
  await expect(
    row.getByRole("button", { name: "code-review", exact: true }),
  ).toBeFocused({ timeout: 1000 });
});

for (const motion of ["no-preference", "reduce"] as const)
  test(`list hover highlights appear at once and ${motion === "reduce" ? "leave at once with reduced motion" : "fade out over 150ms"}`, async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: motion });
    await skillsIndexFixture(page);
    const nav = page.getByRole("navigation", { name: "Sidebar navigation" });
    const highlight = nav.locator('[data-slot="fluid-hover-highlight"]');
    // The fixture leaves the pointer on the Skills item, so start from outside the list.
    await page.mouse.move(600, 400);
    await expect(highlight).toHaveCount(0);
    await nav.evaluate((element) => {
      const log: { opacity: string; exit: unknown } = {
        opacity: "",
        exit: null,
      };
      (window as unknown as { log: typeof log }).log = log;
      new MutationObserver((records) => {
        for (const record of records)
          for (const node of record.addedNodes)
            if (
              node instanceof HTMLElement &&
              node.dataset.slot === "fluid-hover-highlight"
            )
              requestAnimationFrame(() =>
                requestAnimationFrame(() => {
                  log.opacity = getComputedStyle(node).opacity;
                }),
              );
      }).observe(element, { childList: true, subtree: true });
      element.addEventListener("mouseleave", () => {
        const shown = element.querySelector(
          '[data-slot="fluid-hover-highlight"]',
        );
        const watch = () => {
          const [fade] = shown?.getAnimations() ?? [];
          if (fade)
            log.exit = {
              duration: fade.effect?.getComputedTiming().duration,
              easing: fade.effect?.getTiming().easing,
            };
          else if (shown?.isConnected) requestAnimationFrame(watch);
        };
        watch();
      });
    });
    const log = () =>
      page.evaluate(
        () =>
          (window as unknown as { log: { opacity: string; exit: unknown } })
            .log,
      );
    await nav.getByRole("button", { name: /^Memories/ }).hover();
    // Two frames after it appears, an 80ms fade-in would still be part way.
    await expect.poll(async () => (await log()).opacity).toBe("1");
    await page.mouse.move(600, 400);
    await expect(highlight).toHaveCount(0);
    // Reduced motion removes the fade as well as the travel between rows.
    expect((await log()).exit).toEqual(
      motion === "reduce" ? null : { duration: 150, easing: ease },
    );
  });

test("dialogs enter over 200ms from 97% scale around their own centre", async ({
  page,
}) => {
  await resourceLibraryFixture(page, { piSession: true });
  // The fixture asks for reduced motion; this test needs the full entry.
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("table")
    .locator("tbody tr")
    .filter({
      has: page.getByRole("button", {
        name: "Private Pi session",
        exact: true,
      }),
    })
    .click({ button: "right", position: { x: 8, y: 8 } });
  await recordDialogEntries(page);
  await page
    .getByRole("menuitem", { name: "Continue or fork in…", exact: true })
    .click();
  await expect(
    page.getByRole("dialog", { name: "Continue or fork session", exact: true }),
  ).toBeVisible();
  await expect.poll(async () => (await dialogEntries(page)).length).toBe(2);
  expect(await dialogEntries(page)).toEqual(
    expect.arrayContaining([
      {
        target: "backdrop",
        motion: [`opacity 200ms ${ease}`],
        opacity: "0",
        scale: 1,
        shift: 0,
      },
      {
        target: "Continue or fork session",
        motion: [`opacity 200ms ${ease}`, `transform 200ms ${ease}`],
        opacity: "0",
        scale: 0.97,
        shift: 0,
      },
    ]),
  );
});

type OverlayMotion = { overlay: string; motion: string[]; opacity?: string };
type OverlayLog = { entries: OverlayMotion[]; exits: OverlayMotion[] };

/**
 * Records each menu and popover as it mounts, with what animates on it and its opacity before any
 * frame, and each exit that animates: the inert copy a closed menu or popover leaves fading out,
 * read as the copy is added. Each gives its properties, duration and easing.
 */
async function recordOverlayMotion(page: Page) {
  await page.evaluate(() => {
    const log: OverlayLog = { entries: [], exits: [] };
    (window as unknown as { overlayLog: OverlayLog }).overlayLog = log;
    const overlay = '[role="menu"], [role="dialog"]';
    const motionOf = (element: Element) =>
      element.getAnimations().map((animation) => {
        const effect = animation.effect as KeyframeEffect;
        const properties = new Set(
          effect.getKeyframes().flatMap((keyframe) => Object.keys(keyframe)),
        );
        return [
          ...[...properties].filter(
            (key) =>
              !["offset", "computedOffset", "easing", "composite"].includes(
                key,
              ),
          ),
          `${Number(effect.getComputedTiming().duration)}ms`,
          getComputedStyle(element).animationTimingFunction,
        ].join(" ");
      });
    const exit = (element: Element) => {
      const motion = motionOf(element);
      if (motion.length)
        log.exits.push({
          overlay: element.getAttribute("aria-label") ?? "",
          motion,
        });
    };
    new MutationObserver((records) => {
      for (const { addedNodes } of records)
        for (const node of addedNodes)
          if (node instanceof Element)
            for (const element of [node, ...node.querySelectorAll(overlay)])
              if (!element.matches(overlay)) continue;
              else if (element.closest("[inert]")) exit(element);
              else
                log.entries.push({
                  overlay: element.getAttribute("aria-label") ?? "",
                  motion: motionOf(element),
                  opacity: getComputedStyle(element).opacity,
                });
    }).observe(document.body, { childList: true, subtree: true });
  });
}

const overlayLog = (page: Page) =>
  page.evaluate(
    () => (window as unknown as { overlayLog: OverlayLog }).overlayLog,
  );

const fadeOut = `opacity 50ms ${ease}`;

/** The Files popover of a skill in a window narrow enough to fold the file list into it. */
async function filesPopover(page: Page) {
  await page.setViewportSize({ width: 900, height: 640 });
  await skillFixture(page);
  return {
    trigger: detail(page).getByRole("button", {
      name: "Files, 4",
      exact: true,
    }),
    overlay: page.getByRole("dialog", { name: "Files", exact: true }),
  };
}

test("action popovers appear at once and fade out over 50ms however they open and close", async ({
  page,
}) => {
  const { trigger, overlay } = await filesPopover(page);
  await recordOverlayMotion(page);
  await trigger.click();
  await expect(overlay).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(overlay).toHaveCount(0);
  await trigger.press("Enter");
  await overlay.getByRole("button", { name: /SKILL\.md/ }).click();
  await expect(overlay).toHaveCount(0);
  const opened = { overlay: "Files", motion: [], opacity: "1" };
  const closed = { overlay: "Files", motion: [fadeOut] };
  await expect.poll(async () => (await overlayLog(page)).exits).toHaveLength(2);
  expect(await overlayLog(page)).toEqual({
    entries: [opened, opened],
    exits: [closed, closed],
  });
});

/** Slows the 50ms step of the scale so a test can act while an overlay is still fading out. */
const stretchFadeOut = (page: Page) =>
  page.addStyleTag({ content: ":root { --motion-duration-50: 3s; }" });

/** The overlay's opacity and the play state of each animation running on it. */
const motionState = (overlay: Locator) =>
  overlay.evaluate((element) => ({
    opacity: getComputedStyle(element).opacity,
    animations: element.getAnimations().map((animation) => animation.playState),
  }));

/**
 * Checks that an overlay still fading out is running its fade and that the pointer passes through
 * it, also where WebKit has no `inert` (macOS 12.0 to 12.3).
 */
async function expectFadingWithoutPointer(page: Page, fading: Locator) {
  expect(await motionState(fading)).toMatchObject({ animations: ["running"] });
  await expect(fading).toHaveCSS("pointer-events", "none");
  const box = (await fading.boundingBox())!;
  expect(
    await page.evaluate(
      ([x, y]) =>
        Boolean(
          document
            .elementFromPoint(x, y)
            ?.closest('[role="menu"], [role="dialog"]'),
        ),
      [box.x + box.width / 2, box.y + box.height / 2],
    ),
  ).toBe(false);
}

test("a fading action popover holds neither focus, the pointer nor the accessibility tree, and reopens fresh", async ({
  page,
}) => {
  const { trigger, overlay } = await filesPopover(page);
  await stretchFadeOut(page);
  await trigger.press("Enter");
  await expect(overlay.getByRole("button").first()).toBeFocused();
  await page.keyboard.press("Escape");
  // The popover leaves at once for focus and assistive technology while it is still fading out:
  // with the fade stretched to 3s, a popover that waited for it would still hold both.
  await expect(overlay).toHaveCount(0, { timeout: 1000 });
  await expect(trigger).toBeFocused({ timeout: 1000 });
  const fading = page.getByRole("dialog", { includeHidden: true });
  await expect(fading).toHaveCount(1);
  await expectFadingWithoutPointer(page, fading);
  // Opening it again during the fade gives a fresh popover: opaque and still.
  await trigger.click();
  await expect(overlay).toBeVisible();
  expect(await motionState(overlay)).toEqual({ opacity: "1", animations: [] });
});

test("fading popover buttons leave the tab order without inert support", async ({
  page,
}) => {
  await page.addInitScript(() => {
    Reflect.deleteProperty(HTMLElement.prototype, "inert");
  });
  const { trigger, overlay } = await filesPopover(page);
  await stretchFadeOut(page);
  await trigger.press("Enter");
  await expect(overlay.getByRole("button").first()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(trigger).toBeFocused({ timeout: 1000 });
  const fading = page.getByRole("dialog", { includeHidden: true });
  const buttons = fading.getByRole("button", { includeHidden: true });
  await expect(buttons.first()).toHaveAttribute("tabindex", "-1");
  expect(
    await buttons.evaluateAll((items) =>
      items.every((item) => item.getAttribute("tabindex") === "-1"),
    ),
  ).toBe(true);
  await expectFadingWithoutPointer(page, fading);
});

test("reduced motion closes menus and action popovers at once", async ({
  page,
}) => {
  const { trigger, overlay } = await filesPopover(page);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await stretchFadeOut(page);
  await recordOverlayMotion(page);
  await trigger.click();
  await expect(overlay).toBeVisible();
  await page.keyboard.press("Escape");
  // With the fade stretched to 3s, anything but an instant close would still be on the page.
  await expect(overlay).toHaveCount(0, { timeout: 1000 });
  await expect(trigger).toBeFocused();
  const more = detail(page).getByRole("button", {
    name: "More skill actions",
    exact: true,
  });
  await more.click();
  await expect(page.getByRole("menu")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu", { includeHidden: true })).toHaveCount(0, {
    timeout: 1000,
  });
  await expect(more).toBeFocused();
  expect(await overlayLog(page)).toEqual({
    entries: [
      { overlay: "Files", motion: [], opacity: "1" },
      { overlay: "More skill actions", motion: [], opacity: "1" },
    ],
    exits: [],
  });
});

const skillRow = (page: Page, name: string) =>
  page
    .getByRole("row")
    .filter({ has: page.getByRole("button", { name, exact: true }) });

test("menus appear at once and fade out over 50ms however they close", async ({
  page,
}) => {
  await skillsIndexFixture(page);
  await recordOverlayMotion(page);
  const row = skillRow(page, "code-review");
  const context = page.getByRole("menu", {
    name: "skill actions",
    exact: true,
  });
  const more = row.getByRole("button", {
    name: "Actions for code-review",
    exact: true,
  });
  const actions = page.getByRole("menu", {
    name: "Actions for code-review",
    exact: true,
  });
  await row.click({ button: "right", position: { x: 40, y: 20 } });
  await expect(context).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(context).toHaveCount(0);
  await expect(
    row.getByRole("button", { name: "code-review", exact: true }),
  ).toBeFocused();
  await more.press("Enter");
  await actions
    .getByRole("menuitem", { name: "Copy link", exact: true })
    .press("Enter");
  await expect(actions).toHaveCount(0);
  await more.click();
  await expect(actions).toBeVisible();
  await page.getByRole("heading", { name: "Skills", level: 1 }).click();
  await expect(actions).toHaveCount(0);
  const opened = (overlay: string) => ({ overlay, motion: [], opacity: "1" });
  const closed = (overlay: string) => ({ overlay, motion: [fadeOut] });
  await expect.poll(async () => (await overlayLog(page)).exits).toHaveLength(3);
  expect(await overlayLog(page)).toEqual({
    entries: [
      opened("skill actions"),
      opened("Actions for code-review"),
      opened("Actions for code-review"),
    ],
    exits: [
      closed("skill actions"),
      closed("Actions for code-review"),
      closed("Actions for code-review"),
    ],
  });
  // Nothing of a closed menu stays on the page once its fade has run.
  await expect(page.getByRole("menu", { includeHidden: true })).toHaveCount(0, {
    timeout: 1000,
  });
});

test("a fading menu holds neither focus, the pointer nor the accessibility tree, and reopens fresh", async ({
  page,
}) => {
  await skillsIndexFixture(page);
  await stretchFadeOut(page);
  const row = skillRow(page, "code-review");
  const opener = row.getByRole("button", { name: "code-review", exact: true });
  const menu = page.getByRole("menu", { name: "skill actions", exact: true });
  const fading = page.getByRole("menu", { includeHidden: true });
  await row.click({ button: "right", position: { x: 40, y: 20 } });
  await expect(menu).toBeVisible();
  await page.keyboard.press("c");
  await page.keyboard.press("Escape");
  // The menu leaves at once for focus and assistive technology while it is still fading out.
  await expect(page.getByRole("menu")).toHaveCount(0, { timeout: 1000 });
  await expect(opener).toBeFocused({ timeout: 1000 });
  await expect(fading).toHaveCount(1);
  await expectFadingWithoutPointer(page, fading);
  // Opening it again during the fade gives a fresh menu: opaque, still and with its own typeahead.
  await row.click({ button: "right", position: { x: 40, y: 20 } });
  await expect(menu).toBeVisible();
  expect(await motionState(menu)).toEqual({ opacity: "1", animations: [] });
  await page.keyboard.press("e");
  await expect(
    menu.getByRole("menuitem", { name: "Export ZIP…", exact: true }),
  ).toBeFocused();
  await page.keyboard.press("Escape");

  // A "…" menu opened again during its fade stays open.
  const more = row.getByRole("button", {
    name: "Actions for code-review",
    exact: true,
  });
  const actions = page.getByRole("menu", {
    name: "Actions for code-review",
    exact: true,
  });
  await more.click();
  await page.keyboard.press("Escape");
  await more.click();
  await expect(actions).toBeVisible();
  expect(await motionState(actions)).toEqual({ opacity: "1", animations: [] });
  // Its button still names the open menu as the one it controls, not the copy fading out.
  expect(
    await more.evaluate((button) => {
      const controlled = document.getElementById(
        button.getAttribute("aria-controls")!,
      );
      return controlled && controlled.closest("[aria-hidden]") === null;
    }),
  ).toBe(true);
});

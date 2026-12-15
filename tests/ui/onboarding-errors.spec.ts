import {
  drawnAt,
  history,
  openLink,
  setOnboarding,
  signedOut,
} from "./fixtures/onboarding-2.js";
import {
  blocked,
  box,
  button,
  emailField,
  emails,
  failures,
  invite,
  joinLink,
  later,
  longLink,
  longName,
  nameField,
  preview,
  serverField,
  shown,
  signIn,
  toast,
  web,
} from "./fixtures/onboarding-failures.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const redText = (page: Page) =>
  page.evaluate(() => {
    const probe = document.createElement("span");
    probe.style.color = "var(--red-text)";
    document.body.append(probe);
    const red = getComputedStyle(probe).color;
    probe.remove();
    return red;
  });

const redOutsideToast = (page: Page, allowed: string[]) =>
  page.evaluate((allowed) => {
    const probe = document.createElement("span");
    probe.style.color = "var(--red-text)";
    document.body.append(probe);
    const red = getComputedStyle(probe).color;
    probe.remove();
    const found: string[] = [];
    for (const element of document.querySelectorAll<HTMLElement>("body *")) {
      if (
        element.closest(".ob-toast") ||
        allowed.some((selector) => element.closest(selector))
      )
        continue;
      const text = [...element.childNodes]
        .filter((node) => node.nodeType === Node.TEXT_NODE)
        .map((node) => node.textContent?.trim())
        .join("");
      const rect = element.getBoundingClientRect();
      const style = getComputedStyle(element);
      if (
        text &&
        rect.width &&
        rect.height &&
        style.visibility !== "hidden" &&
        (style.color === red || style.webkitTextFillColor === red)
      )
        found.push(text);
    }
    return found;
  }, allowed);

const covered = (page: Page, scope: string) =>
  page.evaluate((scope) => {
    const placed = document.querySelector(".ob-toast")!.getBoundingClientRect();
    const root = document.querySelector(scope) ?? document.body;
    return [
      ...root.querySelectorAll<HTMLElement>(
        "button, input, a, ul, [role=switch], [role=radio], [role=checkbox], [role=group], [role=textbox], [role=menu]",
      ),
    ]
      .filter((element) => !element.closest(".ob-toast"))
      .filter((element) => {
        const rect = element.getBoundingClientRect();
        return (
          rect.width > 0 &&
          rect.height > 0 &&
          rect.left < placed.right &&
          placed.left < rect.right &&
          rect.top < placed.bottom &&
          placed.top < rect.bottom
        );
      })
      .map(
        (element) =>
          element.getAttribute("aria-label") ??
          (element.textContent?.trim() || element.tagName),
      );
  }, scope);

const footerPlacement = async (page: Page) => {
  const placed = await box(toast(page));
  const back = page.locator(".ob-shell__footer .ob-back");
  const main = await box(page.locator(".ob-shell__footer .ui-button--primary"));
  const next = await page
    .locator(".ob-shell__footer > button")
    .evaluateAll(
      (buttons, edge) =>
        Math.min(
          ...buttons
            .map((node) => node.getBoundingClientRect().left)
            .filter((left) => left > edge),
        ),
      placed.x,
    );
  return {
    placed,
    start: (await back.count()) ? (await box(back)).x + 40 + 12 : 40,
    middle: main.y + main.height / 2,
    next,
  };
};

for (const size of [
  { width: 1160, height: 800 },
  { width: 1440, height: 900 },
])
  test.describe(`${size.width}×${size.height}`, () => {
    // These tests measure where the toast ends up. A page counts
    // performance.now() from when the fixed clock was set, so Motion can
    // start a dialog's entry scale late, and a toast inside the dialog then
    // measures small. With reduced motion, dialogs open at full size.
    test.use({ viewport: size, reducedMotion: "reduce" });

    for (const failure of failures)
      test(`${failure.name}: a toast with a warning icon at the bottom left that covers no button, and no red text elsewhere`, async ({
        page,
      }) => {
        await page.clock.setFixedTime(drawnAt);
        await shown(page, failure);
        await expect(toast(page)).toHaveCount(1);
        const icon = toast(page).locator(".ob-toast__icon");
        await expect(icon).toHaveClass(/lucide-triangle-alert/);
        const red = await redText(page);
        await expect(icon).toHaveCSS("color", red);
        if (failure.action)
          await expect(
            toast(page).getByRole("button", { name: "Try again" }),
          ).toBeVisible();

        const placed = await box(toast(page));
        expect(placed.height).toBe(42);
        if (failure.layout === "footer") {
          await expect(
            page.locator(".ob-shell__footer .ob-toast"),
          ).toBeVisible();
          const { start, middle, next } = await footerPlacement(page);
          expect(placed.x).toBe(start);
          expect(placed.y + placed.height / 2).toBe(middle);
          expect(placed.x + placed.width).toBeLessThanOrEqual(next - 12);
        }
        if (failure.layout === "floating") {
          const panel = await box(page.locator(".ob-shell__left"));
          expect(placed.x).toBe(40);
          expect(placed.y + placed.height).toBe(panel.height - 96);
          expect(placed.x + placed.width).toBeLessThanOrEqual(panel.width - 40);
        }
        if (failure.layout === "footer" || failure.layout === "floating") {
          const panel = await box(page.locator(".ob-shell__left"));
          expect(placed.x + placed.width).toBeLessThanOrEqual(panel.width);
          expect(placed.y).toBeGreaterThan(size.height - 140);
        }
        if (failure.layout === "dialog") {
          const dialog = await box(page.getByRole("dialog"));
          const buttons = await box(
            page.getByRole("dialog").locator(".ob-modal__buttons"),
          );
          expect(placed.x).toBeGreaterThanOrEqual(dialog.x);
          expect(placed.x + placed.width).toBeLessThanOrEqual(
            dialog.x + dialog.width,
          );
          expect(placed.y + placed.height).toBeLessThanOrEqual(buttons.y);
        }
        if (failure.layout === "modal") {
          const canvas = await box(page.locator(".project-home"));
          expect(placed.x).toBe(canvas.x + 16);
          expect(placed.y + placed.height).toBe(size.height - 28);
        }
        expect(
          await covered(
            page,
            failure.layout === "footer" || failure.layout === "floating"
              ? "body"
              : "[role=dialog]",
          ),
        ).toEqual([]);
        expect(
          await redOutsideToast(page, [
            ".ob-invite__chip[data-problem]",
            ".ob-shell__right",
          ]),
        ).toEqual([]);
        if (failure.cue)
          expect(
            await failure.cue(page).evaluate((node) => {
              const style = getComputedStyle(node);
              return node instanceof HTMLInputElement
                ? style.borderTopColor
                : style.color;
            }),
          ).toBe(red);
      });
  });

for (const failure of failures.filter(({ stays }) => !stays))
  test(`${failure.name}: the toast ${failure.input ? "stays until the input is fixed" : "leaves after a few seconds"}`, async ({
    page,
  }) => {
    await page.clock.install({ time: drawnAt });
    await shown(page, failure);
    await page.clock.runFor(4_000);
    await expect(toast(page)).toBeVisible();
    if (failure.input) {
      await page.clock.runFor(30_000);
      await expect(toast(page)).toBeVisible();
      if (failure.fix) {
        await failure.fix(page);
        await expect(toast(page)).toHaveCount(0);
      }
    } else {
      await page.clock.runFor(2_000);
      await expect(toast(page)).toHaveCount(0);
    }
  });

for (const failure of failures.filter(({ stays }) => stays)) {
  const { works, change, again } = failure.stays!;
  const retry = async (page: Page) => {
    const before = await failure.calls!(page);
    await toast(page).getByRole("button", { name: "Try again" }).click();
    await again?.(page);
    await expect.poll(() => failure.calls!(page)).toBe(before + 1);
  };

  test(`${failure.name}: the toast stays until Try again works`, async ({
    page,
  }) => {
    await page.clock.install({ time: drawnAt });
    await shown(page, failure);
    await page.clock.runFor(34_000);
    await expect(toast(page)).toBeVisible();
    await retry(page);
    await expect(toast(page).locator(".ob-toast__message")).toHaveText(
      failure.message,
    );
    await page.clock.runFor(34_000);
    await expect(toast(page)).toBeVisible();
    await setOnboarding(page, works);
    await retry(page);
    await expect(toast(page)).toHaveCount(0);
  });

  test(`${failure.name}: the toast stays until something on the step changes`, async ({
    page,
  }) => {
    await page.clock.install({ time: drawnAt });
    await shown(page, failure);
    await page.clock.runFor(34_000);
    await expect(toast(page)).toBeVisible();
    await change(page);
    await expect(toast(page)).toHaveCount(0);
  });
}

for (const failure of failures.filter(({ name }) =>
  [
    "sign in · invalid email",
    "sign in · invalid server address",
    "profile · name missing",
  ].includes(name),
))
  test(`${failure.name}: the field has a red outline while the toast shows, and loses it when the field is edited`, async ({
    page,
  }) => {
    await shown(page, failure);
    const red = await redText(page);
    const field = failure.cue!(page);
    await expect(field).toHaveAttribute("aria-invalid", "true");
    await expect(field).toHaveCSS("border-top-color", red);
    await failure.fix!(page);
    await expect(toast(page)).toHaveCount(0);
    await expect(field).not.toHaveAttribute("aria-invalid", "true");
    await expect(field).not.toHaveCSS("border-top-color", red);
  });

test("Profile: the Name outline goes with its toast when another choice changes", async ({
  page,
}) => {
  const failure = failures.find(
    ({ name }) => name === "profile · name missing",
  )!;
  await shown(page, failure);
  await expect(nameField(page)).toHaveAttribute("aria-invalid", "true");
  await page
    .getByRole("group", { name: "Role" })
    .getByRole("button", { name: "Designer", exact: true })
    .click();
  await expect(toast(page)).toHaveCount(0);
  await expect(nameField(page)).not.toHaveAttribute("aria-invalid", "true");
});

test("Sign in: the server address outline goes with its toast when leaving the screen", async ({
  page,
}) => {
  const failure = failures.find(
    ({ name }) => name === "sign in · invalid server address",
  )!;
  await shown(page, failure);
  await expect(serverField(page)).toHaveAttribute("aria-invalid", "true");
  await button(page, "Back").click();
  await button(page, "Connect to your server").click();
  await expect(serverField(page)).toBeVisible();
  await expect(toast(page)).toHaveCount(0);
  await expect(serverField(page)).not.toHaveAttribute("aria-invalid", "true");
});

for (const failure of failures.filter(({ action }) => action))
  test(`${failure.name}: Try again is reached with Tab, and Enter makes the call again`, async ({
    page,
  }) => {
    await shown(page, failure);
    const before = await failure.calls!(page);
    const again = toast(page).getByRole("button", { name: "Try again" });
    for (let presses = 0; presses < 40; presses++) {
      if (await again.evaluate((node) => node === document.activeElement))
        break;
      await page.keyboard.press("Tab");
    }
    await expect(again).toBeFocused();
    await page.keyboard.press("Enter");
    if (failure.name === "projects · folder not made") {
      await expect(page.getByRole("textbox", { name: "Name" })).toHaveValue(
        "billing",
      );
      await button(page, "Create").click();
    }
    await expect.poll(() => failure.calls!(page)).toBe(before + 1);
  });

test("Space on Try again also tries again", async ({ page }) => {
  const failure = failures.find(({ name }) => name === "invite · not sent")!;
  await shown(page, failure);
  await toast(page).getByRole("button", { name: "Try again" }).focus();
  await page.keyboard.press("Space");
  await expect.poll(() => failure.calls!(page)).toBe(2);
});

test("a failed agent connection has no Try again in its toast; its row keeps Retry, which connects again", async ({
  page,
}) => {
  const failure = failures.find(
    ({ name }) => name === "agents · not connected",
  )!;
  await shown(page, failure);
  await expect(toast(page).getByRole("button")).toHaveCount(0);
  const retry = button(page, "Retry Codex (local)");
  await retry.focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => failure.calls!(page)).toBe(2);
});

for (const layout of ["footer", "floating", "dialog", "modal"] as const)
  test(`the ${layout} toast is announced by an assertive live region that is in place before the error`, async ({
    page,
  }) => {
    const failure = failures.find(
      (entry) => entry.layout === layout && entry.action,
    )!;
    await failure.open(page);
    const region = (
      layout === "dialog" || layout === "modal"
        ? page.getByRole("dialog")
        : page
    ).locator(".ob-toast-region");
    await expect(region).toHaveCount(1);
    await expect(region).toHaveAttribute("role", "alert");
    await expect(region).toHaveAttribute("aria-live", "assertive");
    await expect(region).toHaveAttribute("aria-atomic", "true");
    await expect(region).toBeEmpty();
    await failure.trigger(page);
    await expect(region.locator(".ob-toast")).toBeVisible();
    await expect(region).toContainText(failure.message);
    await expect(
      region.getByRole("button", { name: "Try again" }),
    ).toBeVisible();
  });

test("a second error replaces the first toast on Invite", async ({ page }) => {
  await later(page, "invite", { team: { link: null } });
  await emails(page, "maya@acme.com, sam@acme,");
  await expect(toast(page)).toHaveText("sam@acme isn’t a full email address.");
  await button(page, "Copy link").click();
  await expect(toast(page)).toHaveCount(1);
  await expect(toast(page).locator(".ob-toast__message")).toHaveText(
    "Couldn’t make the invite link.",
  );
});

test("a second error replaces the first toast on Pick a project", async ({
  page,
}) => {
  await signedOut(page, {
    step: "partial-access",
    draft: { reviewed: true, projects: blocked, selected: [web.path] },
    pick: history[2].path,
    access: "other",
    review: "other",
  });
  await button(page, "Give access to acme-api").click();
  await expect(toast(page)).toHaveText("Thencee still can’t read that folder.");
  await button(page, "Choose what to share").click();
  await expect(toast(page)).toHaveCount(1);
  await expect(toast(page).locator(".ob-toast__message")).toHaveText(
    "Couldn’t check your projects.",
  );
});

test("a second error replaces the first toast on Sign in", async ({ page }) => {
  await signIn(page, { configure: "other" });
  await emailField(page).fill("maya@acme");
  await button(page, "Continue with email").click();
  await expect(toast(page)).toHaveText("Enter a valid email address");
  await button(page, "Continue with GitHub").click();
  await expect(toast(page)).toHaveCount(1);
  await expect(toast(page).locator(".ob-toast__message")).toHaveText(
    "Couldn’t save your connection.",
  );
});

const positions = async (page: Page) =>
  page.evaluate(async () => {
    await document.fonts.ready;
    return Object.fromEntries(
      [
        ...document.querySelectorAll<HTMLElement>(
          ".ob-shell__footer > button, .ob-shell__title, .ob-shell__content > :not(h1), .ob-shell__content > :not(h1) > *",
        ),
      ].map((node, index) => {
        const rect = node.getBoundingClientRect();
        const footer = Boolean(node.closest(".ob-shell__footer"));
        return [
          `${footer ? "footer" : "content"} ${index} ${node.getAttribute("aria-label") ?? node.className}`,
          { x: rect.x, y: rect.y },
        ];
      }),
    );
  });

for (const failure of failures.filter(
  ({ layout, name }) => layout === "footer" && !name.startsWith("profile"),
))
  test(`${failure.name}: the toast sits between Back and the next button, and nothing moves more than the recorded pixel`, async ({
    page,
  }) => {
    await failure.open(page);
    const before = await positions(page);
    await failure.trigger(page);
    await expect(toast(page)).toBeVisible();
    const after = await positions(page);
    const back = await box(page.locator(".ob-shell__footer .ob-back"));
    const placed = await box(toast(page));
    const { next } = await footerPlacement(page);
    expect(placed.x).toBeGreaterThanOrEqual(back.x + back.width);
    expect(placed.x + placed.width).toBeLessThanOrEqual(next);
    const shifts = Object.entries(after)
      .filter(([key]) => before[key])
      .map(([key, rect]) => ({
        key,
        x: rect.x - before[key].x,
        y: rect.y - before[key].y,
      }))
      .filter(({ x, y }) => x || y);
    test.info().annotations.push({
      type: "moved",
      description: JSON.stringify(shifts),
    });
    for (const shift of shifts) {
      expect(shift.x, shift.key).toBe(0);
      expect(Math.abs(shift.y), shift.key).toBeLessThanOrEqual(
        shift.key.startsWith("footer") ? 1 : 0,
      );
    }
  });

for (const [name, open] of [
  [
    "Invite, a link that could not be copied",
    async (page: Page) => {
      await later(page, "invite", {
        team: { link: longLink },
        clipboard: false,
        draft: {},
      });
      await emails(page, "maya@acme.com, sam@acme.com,");
      await button(page, "Copy link").click();
    },
  ],
  [
    "Setup choice, an invite to a long project name",
    async (page: Page) => {
      await signedOut(page, {
        step: "setup",
        invites: invite(longName),
        accept: "other",
      });
      await page.getByRole("radio", { name: new RegExp(longName) }).click();
      await page.locator(".ob-shell__footer .ui-button--primary").click();
    },
  ],
  [
    "the join dialog, a long project name",
    async (page: Page) => {
      await signedOut(page, {
        step: "select",
        draft: { reviewed: true, projects: history, selected: [web.path] },
        preview: preview(longName),
        join: "fail",
      });
      await expect(page.getByText("1 of 7 selected")).toBeVisible();
      await openLink(page, joinLink);
      await page.getByRole("dialog").locator(".ui-button--primary").click();
    },
  ],
] as const)
  for (const size of [
    { width: 1160, height: 800 },
    { width: 1440, height: 900 },
  ])
    test(`${name}: a long message is shortened to one line at ${size.width}×${size.height}`, async ({
      page,
    }) => {
      await page.setViewportSize(size);
      await open(page);
      const message = toast(page).locator(".ob-toast__message");
      await expect(message).toBeVisible();
      expect((await box(toast(page))).height).toBe(42);
      await expect(message).toHaveCSS("white-space", "nowrap");
      await expect(message).toHaveCSS("text-overflow", "ellipsis");
      expect(
        await message.evaluate((node) => node.scrollWidth > node.clientWidth),
      ).toBe(true);
      expect(
        await covered(
          page,
          name.startsWith("the join") ? "[role=dialog]" : "body",
        ),
      ).toEqual([]);
    });

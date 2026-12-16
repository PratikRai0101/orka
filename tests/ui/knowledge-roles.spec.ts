import { test, expect, type Locator, type Page } from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";
import { settingsCalls, settingsFixture } from "./fixtures/settings.js";
import { resourceLibraryFixture } from "./fixtures/resource-library.js";

const button = (scope: Locator, name: string) =>
  scope.getByRole("button", { name, exact: true });
const governance = async (page: Page, action: string) =>
  (await settingsCalls(page))
    .filter(
      (call) =>
        call.command === "governance_command" && call.args.action === action,
    )
    .map((call) => call.args.input);
async function choose(scope: Locator, label: string, value: string) {
  await scope.getByRole("combobox", { name: label, exact: true }).click();
  await scope.page().getByRole("option", { name: value, exact: true }).click();
}
const reviewDialog = (page: Page) =>
  page.getByRole("dialog", { name: "Review roles", exact: true });
const roles = (settings: Locator) =>
  settings.getByRole("list", { name: "Roles", exact: true });
const seat = (settings: Locator, name: string) =>
  roles(settings).getByRole("listitem").filter({ hasText: name });
/** Records, as each page notice appears, whether a screen reader can hear
 * it. An open dialog hides the rest of the page. */
const recordNotices = (page: Page) =>
  page.evaluate(() => {
    const region = document.querySelector(".settings-page-status")!;
    const heard: boolean[] = [];
    (window as any).noticesHeard = heard;
    for (const name of ["appendChild", "insertBefore"] as const) {
      const original = Node.prototype[name] as (...args: unknown[]) => Node;
      (Node.prototype as any)[name] = function (
        this: Node,
        ...args: unknown[]
      ) {
        if (this === region)
          heard.push(!region.closest('[aria-hidden="true"]'));
        return original.apply(this, args);
      };
    }
  });
const noticesHeard = (page: Page) =>
  page.evaluate(() => (window as any).noticesHeard as boolean[]);

test("an older service keeps today’s permissions and invite", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { emailInvites: true });
  await button(settings, "Permissions").click();
  await expect(settings.getByRole("combobox")).toHaveCount(8);
  await expect(button(settings, "Save changes")).toHaveClass(
    /ui-button--primary/,
  );
  await expect(button(settings, "Review roles")).toHaveCount(0);
  await expect(
    settings.getByText(/Current permissions still apply/),
  ).toHaveCount(0);
  await button(settings, "Members").click();
  await button(settings, "Invite member").click();
  const dialog = page.getByRole("dialog", { name: "Invite member" });
  await dialog.getByLabel("Email address").fill("person@example.com");
  await expect(dialog.getByRole("combobox", { name: "Role" })).toHaveCount(0);
  await button(dialog, "Send invite").click();
  await expect(dialog.getByRole("status")).toContainText("Invite sent");
  const invites = (await settingsCalls(page)).filter(
    (call) => call.command === "cloud_action" && call.args.action === "invite",
  );
  expect(invites.map((call) => call.args.input)).toEqual([
    { projectId: "one", email: "person@example.com" },
  ]);
});

for (const [size, viewport] of [
  ["regular", { width: 1160, height: 800 }],
  ["compact", { width: 900, height: 640 }],
] as const)
  test(`the Owner reviews and confirms roles at ${size} size`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    const settings = await settingsFixture(page, {
      knowledgeRoles: "unconverted",
      long: true,
      manySeats: true,
      pendingInvites: [
        {
          email: "invited-without-a-role@example.com",
          expiresAt: "2026-11-14T12:00:00Z",
        },
        {
          email: "invited-contributor@example.com",
          expiresAt: "2026-11-15T12:00:00Z",
          knowledgeRole: "contributor",
        },
        { expiresAt: "2026-11-16T12:00:00Z" },
      ],
    });
    await button(settings, "Permissions").click();
    await expect(
      settings.getByText(
        "Current permissions still apply. Review roles to choose who can publish to the team.",
      ),
    ).toBeVisible();
    // Review roles is the one primary action while it's offered.
    await expect(button(settings, "Review roles")).toHaveClass(
      /ui-button--primary/,
    );
    await expect(button(settings, "Save changes")).toHaveClass(
      /ui-button--secondary/,
    );
    await button(settings, "Review roles").click();
    const dialog = reviewDialog(page);
    await expect(dialog).toBeVisible();
    await expect(
      dialog.getByText(
        "Both roles read every category, so read restrictions on categories end. Rules on single items still apply.",
      ),
    ).toBeVisible();

    const row = (name: string) =>
      dialog.getByRole("row").filter({ hasText: name });
    await expect(row("Alex Chen")).toContainText(
      "Publishes memories, skills, plans and sessions.",
    );
    await expect(row("Alex Chen")).toContainText(
      "Gains publishing for project instructions",
    );
    const jamie = row("Jamie Rivera");
    await expect(jamie).toContainText(
      "Suggests changes to project instructions.",
    );
    await expect(jamie.locator("[data-changed]")).toHaveText([
      "Will now read: Plans, Sessions",
      "Can no longer suggest changes",
      "Can no longer edit 1 item shared with them by a rule",
    ]);
    await expect(
      dialog.getByRole("combobox", { name: "Role for Jamie Rivera" }),
    ).toHaveText("Consumer");
    await choose(dialog, "Role for Jamie Rivera", "Contributor");
    await expect(jamie.locator("[data-changed]")).toHaveText([
      "Will now read: Plans, Sessions",
      "Gains publishing for project instructions, memories, skills, plans and sessions",
    ]);
    await expect(
      dialog.getByRole("combobox", { name: /^Role for / }),
    ).toHaveCount(16);

    const invites = dialog.getByRole("region", { name: "Pending invites" });
    await expect(invites.getByRole("listitem")).toHaveText([
      "invited-without-a-role@example.com · Joins as a consumer",
      "invited-contributor@example.com · Joins as a contributor",
      "Invite link · Joins as a consumer",
    ]);
    // A link invite has no one to invite again, so the role changes after joining.
    await expect(
      invites.getByText(
        "Invites sent without a role join as consumers. You can change their role after they join.",
      ),
    ).toBeVisible();
    await expect(
      dialog
        .getByRole("region", { name: "Pending access requests" })
        .getByRole("listitem"),
    ).toHaveText(["Jamie Rivera · Sessions access request"]);
    await expect(
      dialog
        .getByRole("region", { name: "Rules on items" })
        .getByRole("listitem"),
    ).toHaveText(["Jamie Rivera · orka · Read only"]);

    // The acknowledgement comes last, and the dialog keeps it reachable.
    const confirm = button(dialog, "Confirm roles");
    await expect(confirm).toBeDisabled();
    const ack = dialog.getByRole("checkbox", {
      name: "I reviewed the roles for every current Admin and Member.",
    });
    await ack.focus();
    await page.keyboard.press("Space");
    await expect(ack).toBeChecked();
    await expect(ack).toBeInViewport();
    expect(
      (await new AxeBuilder({ page }).include('[role="dialog"]').analyze())
        .violations,
    ).toEqual([]);
    // The page's notices sit under its heading, in a status mounted empty so
    // each notice that appears is announced.
    const status = page.locator(".settings-page-status");
    await expect(status).toHaveAttribute("role", "status");
    await expect(status).toBeEmpty();
    await recordNotices(page);
    await confirm.click();
    await expect(dialog).toHaveCount(0);
    await expect(status).toHaveText("This project now uses knowledge roles.");
    await expect(status).toBeInViewport({ ratio: 1 });
    // It appears once the dialog no longer hides the page.
    expect(await noticesHeard(page)).toEqual([true]);
    // Review roles is gone, so focus moves to the converted view.
    await expect(
      settings.getByRole("heading", { name: "Permissions", exact: true }),
    ).toBeFocused();

    const [submitted] = await governance(page, "knowledge-roles-confirm");
    expect(submitted).toMatchObject({
      projectId: "one",
      expectedPolicyRevision: 1,
      conversionHash: "11".repeat(32),
    });
    expect(submitted.operationId).toMatch(/^[0-9a-f-]{36}$/);
    expect(submitted.roles).toHaveLength(16);
    expect(submitted.roles.slice(0, 2)).toEqual([
      { userId: "admin", knowledgeRole: "contributor" },
      { userId: "member", knowledgeRole: "contributor" },
    ]);

    // The per-category controls give way to each person's role.
    await expect(
      settings.getByRole("combobox", { name: /default memory access/ }),
    ).toHaveCount(0);
    await expect(button(settings, "Save changes")).toHaveCount(0);
    await expect(button(settings, "Review roles")).toHaveCount(0);
    await expect(
      settings.getByText(
        "Contributors can publish to the team. Consumers read, and post in the Inbox.",
      ),
    ).toBeVisible();
    await expect(
      settings.getByRole("combobox", { name: "Role for Jamie Rivera" }),
    ).toHaveText("Contributor");
  });

test("a name stays on one line beside long access notes", async ({ page }) => {
  await page.setViewportSize({ width: 1160, height: 800 });
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await choose(dialog, "Role for Jamie Rivera", "Contributor");
  const jamie = dialog.getByRole("row").filter({ hasText: "Jamie Rivera" });
  await expect(jamie.locator("[data-changed]").last()).toHaveText(
    "Gains publishing for project instructions, memories, skills, plans and sessions",
  );
  const lines = await jamie
    .getByText("Jamie Rivera", { exact: true })
    .evaluate((node) => {
      const range = document.createRange();
      range.selectNodeContents(node);
      return new Set(
        [...range.getClientRects()].map((rect) => Math.round(rect.top)),
      ).size;
    });
  expect(lines).toBe(1);
});

test("a join before the confirmation reloads the review and keeps the Owner’s choices", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    policyFailure: "conflict",
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await choose(dialog, "Role for Jamie Rivera", "Contributor");
  const ack = dialog.getByRole("checkbox");
  await ack.check();
  await button(dialog, "Confirm roles").click();
  const changed = dialog.getByRole("alert").first();
  await expect(changed).toHaveText(
    "Members or permissions changed. Your choices are kept. Review the roles again, then confirm.",
  );
  // The Owner confirmed from the end of the list, so the message stays in view.
  await expect(changed).toBeInViewport();
  await expect(
    dialog.getByRole("combobox", { name: "Role for Riley Park" }),
  ).toHaveText("Consumer");
  await expect(
    dialog.getByRole("combobox", { name: "Role for Jamie Rivera" }),
  ).toHaveText("Contributor");
  await expect(ack).not.toBeChecked();
  await expect(button(dialog, "Confirm roles")).toBeDisabled();
  await ack.check();
  await button(dialog, "Confirm roles").click();
  await expect(dialog).toHaveCount(0);
  const attempts = await governance(page, "knowledge-roles-confirm");
  expect(attempts).toHaveLength(2);
  expect(attempts[0].operationId).not.toBe(attempts[1].operationId);
  expect(attempts[1]).toMatchObject({
    expectedPolicyRevision: 2,
    roles: [
      { userId: "admin", knowledgeRole: "contributor" },
      { userId: "member", knowledgeRole: "contributor" },
      { userId: "riley", knowledgeRole: "consumer" },
    ],
  });
  await expect(seat(settings, "Riley Park")).toContainText("Consumer");
});

test("a confirmation whose response is lost checks what the service committed", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    policyFailure: "drop",
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await dialog.getByRole("checkbox").check();
  await button(dialog, "Confirm roles").click();
  await expect(dialog).toHaveCount(0);
  await expect(
    settings.getByText("This project now uses knowledge roles."),
  ).toBeVisible();
  await expect(page.getByText(/local work stays queued/)).toHaveCount(0);
  const [confirmed] = await governance(page, "knowledge-roles-confirm");
  expect(await governance(page, "policy-operation")).toEqual([
    { projectId: "one", operationId: confirmed.operationId },
  ]);
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
});

test("confirming again keeps the operation until the choices change", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    policyFailure: "offline",
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await dialog.getByRole("checkbox").check();
  const confirm = button(dialog, "Confirm roles");
  await confirm.click();
  // Nothing was committed, so the Owner can safely confirm again.
  await expect(dialog.getByRole("alert")).toHaveText(
    "The service has no record of these roles. Confirm roles again to finish.",
  );
  await confirm.click();
  await expect(dialog.getByRole("alert")).toBeVisible();
  await choose(dialog, "Role for Jamie Rivera", "Contributor");
  await confirm.click();
  await expect(dialog.getByRole("alert")).toBeVisible();
  await page.evaluate(() => {
    (window as any).settingsControls.policyFailure = "";
  });
  await confirm.click();
  await expect(dialog).toHaveCount(0);
  const attempts = (await governance(page, "knowledge-roles-confirm")).map(
    (attempt) => attempt.operationId,
  );
  expect(attempts).toHaveLength(4);
  expect(attempts[1]).toBe(attempts[0]);
  expect(attempts[2]).not.toBe(attempts[1]);
  expect(attempts[3]).toBe(attempts[2]);
  await expect(seat(settings, "Jamie Rivera")).toContainText("Contributor");
});

test("after a lost confirmation the choices wait until the service answers", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    policyFailure: "drop",
    operationCheck: "offline",
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await dialog.getByRole("checkbox").check();
  const confirm = button(dialog, "Confirm roles");
  await confirm.click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "Couldn’t check whether the roles were confirmed, so the choices stay as they were sent. Check your connection, then confirm roles again.",
  );
  await expect(
    dialog.getByRole("combobox", {
      name: "Role for Jamie Rivera",
      exact: true,
    }),
  ).toBeDisabled();
  await confirm.click();
  await expect(dialog).toHaveCount(0);
  const attempts = (await governance(page, "knowledge-roles-confirm")).map(
    (attempt) => attempt.operationId,
  );
  expect(attempts).toEqual([attempts[0], attempts[0]]);
  await expect(
    settings.getByText("This project now uses knowledge roles.", {
      exact: true,
    }),
  ).toBeVisible();
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
});

test("a confirmation that finds an earlier one applied shows the roles it kept", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    policyFailure: "drop",
    operationCheck: "not_found",
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await dialog.getByRole("checkbox").check();
  const confirm = button(dialog, "Confirm roles");
  await confirm.click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "The service has no record of these roles. Confirm roles again to finish.",
  );
  // The lost confirmation arrives after the check, so the changed choices come too late.
  await choose(dialog, "Role for Jamie Rivera", "Contributor");
  await confirm.click();
  await expect(dialog).toHaveCount(0);
  await expect(
    settings.getByText(
      "This project now uses knowledge roles. Your earlier confirmation went through, so the role for Jamie Rivera differs from your last choice.",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
  const [first, second] = await governance(page, "knowledge-roles-confirm");
  expect(second.operationId).not.toBe(first.operationId);
  expect(await governance(page, "policy-operation")).toEqual([
    { projectId: "one", operationId: first.operationId },
    { projectId: "one", operationId: first.operationId },
  ]);
});

test("a conversion whose earlier confirmation can’t be checked asks the Owner to review the roles", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    policyFailure: "drop",
    operationCheck: "not_found",
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await dialog.getByRole("checkbox").check();
  const confirm = button(dialog, "Confirm roles");
  await confirm.click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "The service has no record of these roles. Confirm roles again to finish.",
  );
  await choose(dialog, "Role for Jamie Rivera", "Contributor");
  await page.evaluate(() => {
    (window as any).settingsControls.operationChecksOffline = true;
  });
  await confirm.click();
  await expect(dialog).toHaveCount(0);
  await expect(
    settings.getByText(
      "This project now uses knowledge roles, but Thencee couldn’t confirm which of your choices were applied. Check each person’s role.",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
  const [first, second] = await governance(page, "knowledge-roles-confirm");
  expect(second.operationId).not.toBe(first.operationId);
  expect(await governance(page, "knowledge-roles-preview")).toHaveLength(2);
  expect(await governance(page, "policy-operation")).toEqual([
    { projectId: "one", operationId: first.operationId },
    { projectId: "one", operationId: first.operationId },
  ]);
});

const convertElsewhere = (page: Page) =>
  page.evaluate(() => {
    (window as any).settingsControls.convertedElsewhere = true;
  });

test("a save refused because another Mac converted the project shows the roles", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
  });
  await button(settings, "Permissions").click();
  await choose(settings, "Member default memory access", "No access");
  await convertElsewhere(page);
  await button(settings, "Save changes").click();
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
  await expect(button(settings, "Save changes")).toHaveCount(0);
  await expect(settings.getByText(/Update Thencee/)).toHaveCount(0);
});

test("reviewing access changes after another Mac converted the project shows the roles", async ({
  page,
}) => {
  // This Mac last saw no knowledge roles, so it still offers the old review.
  const settings = await settingsFixture(page, { legacy: true });
  await button(settings, "Permissions").click();
  await convertElsewhere(page);
  await button(settings, "Review access changes").click();
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
  await expect(button(settings, "Review access changes")).toHaveCount(0);
  await expect(settings.getByText(/Update Thencee/)).toHaveCount(0);
});

test("a review refused because another Mac converted the project says so", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
  });
  await button(settings, "Permissions").click();
  await convertElsewhere(page);
  await button(settings, "Review roles").click();
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
  await expect(
    settings.getByText("This project now uses knowledge roles.", {
      exact: true,
    }),
  ).toBeVisible();
  await expect(reviewDialog(page)).toHaveCount(0);
  await expect(button(settings, "Review roles")).toHaveCount(0);
  await expect(
    settings.getByRole("heading", { name: "Permissions", exact: true }),
  ).toBeFocused();
});

for (const [size, viewport] of [
  ["regular", { width: 1160, height: 800 }],
  ["compact", { width: 900, height: 640 }],
] as const)
  test(`an Owner who loses the role while confirming reads why at ${size} size`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    const settings = await settingsFixture(page, {
      knowledgeRoles: "unconverted",
      long: true,
      manySeats: true,
    });
    await button(settings, "Permissions").click();
    await button(settings, "Review roles").click();
    const dialog = reviewDialog(page);
    await dialog.getByRole("checkbox").check();
    await page.evaluate(() => {
      (window as any).settingsCatalog.role = "admin";
    });
    await recordNotices(page);
    await button(dialog, "Confirm roles").click();
    await expect(dialog).toHaveCount(0);
    const status = settings.locator(".settings-page-status");
    await expect(status).toHaveText(
      "Your editing access changed. Permissions are read-only.",
    );
    await expect(status).toBeInViewport({ ratio: 1 });
    expect(await noticesHeard(page)).toEqual([true]);
    await expect(button(settings, "Review roles")).toHaveCount(0);
    await expect(
      settings.getByRole("heading", { name: "Permissions", exact: true }),
    ).toBeFocused();
  });

test("an Owner who loses the role before an earlier confirmation is checked reads why", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    policyFailure: "drop",
    operationCheck: "not_found",
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await dialog.getByRole("checkbox").check();
  const confirm = button(dialog, "Confirm roles");
  await confirm.click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "The service has no record of these roles. Confirm roles again to finish.",
  );
  await choose(dialog, "Role for Jamie Rivera", "Contributor");
  await page.evaluate(() => {
    (window as any).settingsControls.operationChecksForbidden = true;
  });
  await confirm.click();
  await expect(dialog).toHaveCount(0);
  await expect(settings.locator(".settings-page-status")).toHaveText(
    "This project now uses knowledge roles. Your editing access changed. Permissions are read-only.",
  );
});

test("a conversion whose roles can’t load says so instead of pointing at them", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    policyFailure: "drop",
    operationCheck: "not_found",
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await dialog.getByRole("checkbox").check();
  const confirm = button(dialog, "Confirm roles");
  await confirm.click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "The service has no record of these roles. Confirm roles again to finish.",
  );
  await choose(dialog, "Role for Jamie Rivera", "Contributor");
  await page.evaluate(() => {
    const controls = (window as any).settingsControls;
    controls.operationChecksOffline = true;
    controls.failRefresh = true;
  });
  await confirm.click();
  await expect(dialog).toHaveCount(0);
  const status = settings.locator(".settings-page-status");
  await expect(status).toHaveText(
    "This project now uses knowledge roles, but Thencee couldn’t load the roles. Retry, then check each person’s role.",
  );
  // The roles review it already did isn't offered again.
  await expect(button(settings, "Review roles")).toHaveCount(0);
  await page.evaluate(() => {
    (window as any).settingsControls.failRefresh = false;
  });
  await button(settings, "Retry").click();
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
  await expect(status).toHaveText(
    "This project now uses knowledge roles, but Thencee couldn’t confirm which of your choices were applied. Check each person’s role.",
  );
});

test("an unconverted legacy project offers only the roles review", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    legacy: true,
  });
  await button(settings, "Permissions").click();
  await expect(button(settings, "Review roles")).toHaveClass(
    /ui-button--primary/,
  );
  await expect(button(settings, "Review access changes")).toHaveCount(0);
  await expect(
    settings.getByText(/Existing access rules are still active/),
  ).toHaveCount(0);
});

test("an unconfirmed save goes once another Mac converts the project", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    policyFailure: "offline",
  });
  await button(settings, "Permissions").click();
  await choose(settings, "Member default memory access", "No access");
  await button(settings, "Save changes").click();
  await expect(button(settings, "Check save outcome")).toBeVisible();
  await convertElsewhere(page);
  await button(settings, "Members").click();
  await button(
    page.getByRole("dialog", { name: "Save your changes?" }),
    "Leave and check later",
  ).click();
  await button(settings, "Permissions").click();
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
  await expect(button(settings, "Check save outcome")).toHaveCount(0);
});

test("an unconverted project tells everyone else that current permissions apply", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    role: "admin",
  });
  await button(settings, "Permissions").click();
  await expect(
    settings.getByText(
      "Current permissions still apply until the Owner reviews roles.",
    ),
  ).toBeVisible();
  await expect(button(settings, "Review roles")).toHaveCount(0);
  await expect(settings.locator(".settings-page-status")).toBeEmpty();
});

for (const knowledgeRoles of ["unconverted", "converted"] as const)
  for (const role of ["admin", "member"] as const)
    test(`only an Owner who lost the role reads that editing access changed, not ${role === "admin" ? "an Admin" : "a member"} in ${knowledgeRoles === "converted" ? "a converted" : "an unconverted"} project`, async ({
      page,
    }) => {
      const settings = await settingsFixture(page, { knowledgeRoles, role });
      await button(settings, "Permissions").click();
      if (knowledgeRoles === "converted")
        await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
      else
        await expect(
          settings.getByText(
            "Current permissions still apply until the Owner reviews roles.",
          ),
        ).toBeVisible();
      await expect(settings.locator(".settings-page-status")).toBeEmpty();
      await expect(settings.getByText(/Permissions are read-only/)).toHaveCount(
        0,
      );
    });

test("unsaved permission edits wait before the review, and offline stops it", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
  });
  await button(settings, "Permissions").click();
  await choose(settings, "Member default memory access", "No access");
  await expect(
    settings.getByText("Save or discard your changes before you review roles."),
  ).toBeVisible();
  await expect(button(settings, "Review roles")).toBeDisabled();
  await choose(settings, "Member default memory access", "Reader");
  await expect(button(settings, "Review roles")).toBeEnabled();
  await expect(settings.getByText(/You’re offline/)).toHaveCount(0);
  await page.evaluate(() => {
    (window as any).settingsState.sync.online = false;
  });
  await expect(button(settings, "Review roles")).toBeDisabled({
    timeout: 10000,
  });
  await expect(
    settings.getByText("You’re offline. Reconnect to review roles."),
  ).toBeVisible();
});

test("the review says why Confirm roles waits while offline", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    long: true,
    manySeats: true,
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await dialog.getByRole("checkbox").check();
  const confirm = button(dialog, "Confirm roles");
  const offline = dialog
    .locator(".ui-modal-footer")
    .getByRole("status")
    .filter({ hasText: "You’re offline. Reconnect to confirm roles." });
  await expect(confirm).toBeEnabled();
  await expect(offline).toHaveCount(0);
  const layout = async () => ({
    dialog: await dialog.boundingBox(),
    confirm: await confirm.boundingBox(),
  });
  const online = await layout();
  const setOnline = (online: boolean) =>
    page.evaluate((online) => {
      (window as any).settingsState.sync.online = online;
    }, online);
  await setOnline(false);
  await expect(offline).toBeInViewport({ ratio: 1, timeout: 10000 });
  // A footer note uses the dialog's note size.
  await expect(offline).toHaveCSS("font-size", "12px");
  await expect(offline).toHaveCSS("line-height", "18px");
  await expect(confirm).toBeDisabled();
  expect(await layout()).toEqual(online);
  await setOnline(true);
  await expect(offline).toHaveCount(0, { timeout: 10000 });
  await expect(confirm).toBeEnabled();
});

test("a review closed while offline moves focus to the Permissions heading", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review roles").click();
  const dialog = reviewDialog(page);
  await page.evaluate(() => {
    (window as any).settingsState.sync.online = false;
  });
  await expect(
    dialog.getByText("You’re offline. Reconnect to confirm roles."),
  ).toBeVisible({ timeout: 10000 });
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(button(settings, "Review roles")).toBeDisabled();
  await expect(
    settings.getByRole("heading", { name: "Permissions", exact: true }),
  ).toBeFocused();
});

test("a review that loads slowly returns focus to Review roles when it closes", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
  });
  await button(settings, "Permissions").click();
  await page.evaluate(() => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (
          command: string,
          args?: { action?: string },
        ) => Promise<unknown>;
      };
    };
    const invoke = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (args?.action === "knowledge-roles-preview")
        await new Promise((resolve) => setTimeout(resolve, 300));
      return invoke(command, args);
    };
  });
  await button(settings, "Review roles").click();
  await expect(reviewDialog(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(reviewDialog(page)).toBeHidden();
  await expect(button(settings, "Review roles")).toBeFocused();
});

test("the Owner changes any role but their own", async ({ page }) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "converted",
    long: true,
  });
  await button(settings, "Permissions").click();
  const owner = seat(settings, "Morgan Taylor");
  await expect(owner).toContainText("Owner");
  await expect(owner).toContainText("Contributor");
  await expect(owner.locator(".settings-fixed-access")).toHaveText(
    "Contributor",
  );
  await expect(owner.getByRole("combobox")).toHaveCount(0);
  await expect(
    settings.getByRole("combobox", { name: "Role for Alex Chen" }),
  ).toHaveText("Contributor");
  await expect(
    settings.getByRole("combobox", { name: "Role for Jamie Rivera" }),
  ).toHaveText("Consumer");
  await choose(settings, "Role for Jamie Rivera", "Contributor");
  await expect(settings.getByRole("status")).toHaveText(
    "Jamie Rivera is now a contributor.",
  );
  await expect(
    settings.getByRole("combobox", { name: "Role for Jamie Rivera" }),
  ).toHaveText("Contributor");
  await choose(settings, "Role for Alex Chen", "Consumer");
  await expect(settings.getByRole("status")).toHaveText(
    "Alex Chen is now a consumer.",
  );
  expect(await governance(page, "knowledge-role")).toEqual([
    {
      projectId: "one",
      userId: "member",
      knowledgeRole: "contributor",
      expectedPolicyRevision: 1,
    },
    {
      projectId: "one",
      userId: "admin",
      knowledgeRole: "consumer",
      expectedPolicyRevision: 2,
    },
  ]);
  expect(
    (await new AxeBuilder({ page }).include(".settings-panel").analyze())
      .violations,
  ).toEqual([]);
});

test("a converted project keeps Only me saving and the rules on single items", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "converted",
    oneSpace: true,
    resourceRules: [
      { resourceId: "source-one", userId: "member", rule: { mode: "read" } },
    ],
  });
  await button(settings, "Permissions").click();
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
  await expect(
    settings.getByRole("region", { name: "Member permissions" }),
  ).toHaveCount(0);
  await expect(
    settings.getByRole("switch", { name: "Allow Only me saves" }),
  ).toBeChecked();
  await settings
    .getByText("Retained file and source restrictions (1)", { exact: true })
    .click();
  const rule = settings.locator(".settings-restrictions li");
  await expect(rule).toContainText("orka");
  await expect(rule).toContainText("Jamie Rivera");
  await expect(rule).toContainText("Read only");
});

test("an Admin changes only Members’ roles, and a Member reads everyone’s", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "converted",
    role: "admin",
  });
  await button(settings, "Permissions").click();
  await expect(seat(settings, "Alex Chen")).toContainText("Contributor");
  await expect(seat(settings, "Alex Chen").getByRole("combobox")).toHaveCount(
    0,
  );
  await expect(
    seat(settings, "Morgan Taylor").getByRole("combobox"),
  ).toHaveCount(0);
  await choose(settings, "Role for Jamie Rivera", "Contributor");
  await expect(settings.getByRole("status")).toHaveText(
    "Jamie Rivera is now a contributor.",
  );

  const member = await settingsFixture(page, {
    knowledgeRoles: "converted",
    role: "member",
  });
  await button(member, "Permissions").click();
  await expect(seat(member, "Jamie Rivera")).toContainText("Consumer");
  await expect(roles(member).getByRole("combobox")).toHaveCount(0);
  await expect(member.getByText(/offline/)).toHaveCount(0);
});

test("a role change that crosses another doesn't claim roles it couldn’t load", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "converted",
    policyFailure: "conflict",
  });
  await button(settings, "Permissions").click();
  await expect(seat(settings, "Jamie Rivera")).toContainText("Consumer");
  await page.evaluate(() => {
    (window as any).settingsControls.failRefresh = true;
  });
  await choose(settings, "Role for Jamie Rivera", "Contributor");
  const alerts = settings.getByRole("alert");
  await expect(alerts).toHaveText([
    "Couldn’t refresh permissions. Retry",
    "Members or permissions changed.",
  ]);
  await page.evaluate(() => {
    (window as any).settingsControls.failRefresh = false;
  });
  await button(settings, "Retry").click();
  await expect(
    settings.getByRole("combobox", { name: "Role for Jamie Rivera" }),
  ).toHaveText("Contributor");
});

test("a role change that crosses another shows the latest roles", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "converted",
    policyFailure: "conflict",
  });
  await button(settings, "Permissions").click();
  await choose(settings, "Role for Jamie Rivera", "Contributor");
  await expect(settings.getByRole("alert")).toHaveText(
    "Members or permissions changed. The latest roles are shown.",
  );
  await expect(
    settings.getByRole("combobox", { name: "Role for Jamie Rivera" }),
  ).toHaveText("Contributor");
  await choose(settings, "Role for Alex Chen", "Consumer");
  await expect(settings.getByRole("status")).toHaveText(
    "Alex Chen is now a consumer.",
  );
  expect(
    (await governance(page, "knowledge-role")).map(
      (input) => input.expectedPolicyRevision,
    ),
  ).toEqual([1, 2]);
});

test("offline role selects wait for the connection", async ({ page }) => {
  const settings = await settingsFixture(page, { knowledgeRoles: "converted" });
  await button(settings, "Permissions").click();
  const jamie = settings.getByRole("combobox", {
    name: "Role for Jamie Rivera",
  });
  await expect(jamie).toBeEnabled();
  await page.evaluate(() => {
    (window as any).settingsState.sync.online = false;
  });
  await expect(jamie).toBeDisabled({ timeout: 10000 });
  await expect(
    settings.getByText("You’re offline. Reconnect to change roles."),
  ).toBeVisible();
});

test("an invite needs a role, and a link carries the role it was made with", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    emailInvites: true,
  });
  await button(settings, "Members").click();
  await button(settings, "Invite member").click();
  const dialog = page.getByRole("dialog", { name: "Invite member" });
  const address = dialog.getByLabel("Email address");
  const role = dialog.getByRole("combobox", { name: "Role", exact: true });
  await expect(address).toBeFocused();
  await expect(role).toHaveText("Choose a role");
  await address.fill("person@example.com");
  await expect(button(dialog, "Send invite")).toBeDisabled();
  // The role follows the address in the keyboard order.
  await page.keyboard.press("Tab");
  await expect(role).toBeFocused();
  await page.keyboard.press("Space");
  await expect(page.getByRole("option")).toHaveText([
    "Contributor: can publish to the team",
    "Consumer: reads, and posts in the Inbox",
  ]);
  await page
    .getByRole("option", { name: "Consumer: reads, and posts in the Inbox" })
    .click();
  expect(
    (await new AxeBuilder({ page }).include('[role="dialog"]').analyze())
      .violations,
  ).toEqual([]);
  await button(dialog, "Send invite").click();
  await expect(dialog.getByRole("status")).toContainText(
    "Invite sent to person@example.com",
  );
  // Each invite asks again.
  await expect(role).toHaveText("Choose a role");

  await dialog
    .getByRole("group", { name: "Invite method", exact: true })
    .getByRole("button", { name: "Link", exact: true })
    .click();
  await expect(button(dialog, "Copy invite link")).toBeDisabled();
  await choose(dialog, "Role", "Contributor: can publish to the team");
  await button(dialog, "Copy invite link").click();
  await expect(dialog.getByLabel("Invite link")).toHaveValue(
    "https://test.orka/join/join-once",
  );
  await choose(dialog, "Role", "Consumer: reads, and posts in the Inbox");
  await expect(dialog.getByLabel("Invite link")).toHaveCount(0);
  await button(dialog, "Copy invite link").click();
  await expect(dialog.getByLabel("Invite link")).toBeVisible();

  const invites = (await settingsCalls(page)).filter(
    (call) => call.command === "cloud_action" && call.args.action === "invite",
  );
  expect(invites.map((call) => call.args.input)).toEqual([
    {
      projectId: "one",
      email: "person@example.com",
      knowledgeRole: "consumer",
    },
    { projectId: "one", knowledgeRole: "contributor" },
    { projectId: "one", knowledgeRole: "consumer" },
  ]);
});

test("a converted project still asks for a role when invite options can’t load", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "converted",
    emailInvites: true,
    failInviteCapabilities: true,
  });
  await button(settings, "Members").click();
  await button(settings, "Invite member").click();
  const dialog = page.getByRole("dialog", { name: "Invite member" });
  await expect(dialog.getByRole("alert")).toHaveText(
    "Couldn’t check email delivery. You can still create an invite link.",
  );
  await expect(button(dialog, "Copy invite link")).toBeDisabled();
  await choose(dialog, "Role", "Contributor: can publish to the team");
  await button(dialog, "Copy invite link").click();
  await expect(dialog.getByLabel("Invite link")).toBeVisible();
  const invites = (await settingsCalls(page)).filter(
    (call) => call.command === "cloud_action" && call.args.action === "invite",
  );
  expect(invites.map((call) => call.args.input)).toEqual([
    { projectId: "one", knowledgeRole: "contributor" },
  ]);
});

test("an open invite asks for a role once the project converts", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    emailInvites: true,
    failInviteCapabilities: true,
  });
  await button(settings, "Members").click();
  await button(settings, "Invite member").click();
  const dialog = page.getByRole("dialog", { name: "Invite member" });
  await expect(dialog.getByRole("alert")).toHaveText(
    "Couldn’t check email delivery. You can still create an invite link.",
  );
  const role = dialog.getByRole("combobox", { name: "Role", exact: true });
  await expect(role).toHaveCount(0);
  // Another Mac converts the project, and this Mac's next refresh learns it.
  await convertElsewhere(page);
  await page.evaluate(() => {
    Object.assign((window as any).settingsState.projects[0], {
      knowledgeRoles: true,
      policyRevision: 2,
    });
  });
  await expect(role).toBeVisible({ timeout: 10000 });
  await expect(button(dialog, "Copy invite link")).toBeDisabled();
});

test("Members show each person’s role and each invite’s role, and Resend keeps it", async ({
  page,
}) => {
  const email = "teammate@example.com";
  const settings = await settingsFixture(page, {
    knowledgeRoles: "converted",
    emailInvites: true,
    pendingInvites: [
      {
        email,
        expiresAt: "2026-11-14T12:00:00Z",
        knowledgeRole: "contributor",
      },
    ],
  });
  await button(settings, "Members").click();
  const members = settings
    .getByRole("list")
    .filter({ hasText: "Jamie Rivera" });
  await expect(
    members.getByRole("listitem").filter({ hasText: "Jamie Rivera" }),
  ).toContainText("Consumer");
  await expect(
    members.getByRole("listitem").filter({ hasText: "Alex Chen" }),
  ).toContainText("Contributor");
  const pending = settings.getByRole("region", {
    name: "Pending invites",
    exact: true,
  });
  await expect(pending.getByText("Contributor", { exact: true })).toBeVisible();
  await expect(pending.getByText("Member", { exact: true })).toHaveCount(0);
  await page
    .getByRole("button", { name: `Actions for invite to ${email}` })
    .click();
  await page.getByRole("menuitem", { name: "Resend", exact: true }).click();
  await expect(settings.getByRole("status")).toHaveText(
    `Invite sent again to ${email}.`,
  );
  const sends = (await settingsCalls(page)).filter(
    (call) => call.command === "cloud_action" && call.args.action === "invite",
  );
  expect(sends.map((call) => call.args.input)).toEqual([
    { projectId: "one", email, knowledgeRole: "contributor" },
  ]);
});

test("a consumer’s sharing settings say nothing is shared from this Mac", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "converted",
    role: "member",
  });
  await expect(
    settings.getByText(
      "While you’re a consumer in this project, nothing is shared from this Mac. These choices apply again if you become a contributor.",
    ),
  ).toBeVisible();
  await expect(
    settings.getByRole("group", { name: "Share from this Mac" }),
  ).toBeVisible();

  const contributor = await settingsFixture(page, {
    knowledgeRoles: "converted",
  });
  await expect(
    contributor.getByRole("group", { name: "Share from this Mac" }),
  ).toBeVisible();
  await expect(contributor.getByText(/While you’re a consumer/)).toHaveCount(0);
});

const openMenu = async (page: Page, collection: RegExp, title: string) => {
  await page.getByRole("button", { name: collection }).click();
  await page
    .getByRole("table")
    .locator("tbody tr")
    .filter({ has: page.getByRole("button", { name: title, exact: true }) })
    .click({ button: "right", position: { x: 8, y: 8 } });
  await expect(page.getByRole("menu")).toBeVisible();
};

test("a consumer can’t share with the team but can still save as Only me", async ({
  page,
}) => {
  await resourceLibraryFixture(page, {
    knowledgeRole: "consumer",
    privateCloud: true,
  });
  await openMenu(page, /^Sessions/, "Private session notes");
  await expect(
    page.getByRole("menuitem", { name: "Share with team…" }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("menuitem", { name: "Save as Only me…" }),
  ).toBeEnabled();
  await page.keyboard.press("Escape");

  await resourceLibraryFixture(page, {
    knowledgeRole: "contributor",
    privateCloud: true,
  });
  await openMenu(page, /^Sessions/, "Private session notes");
  await expect(
    page.getByRole("menuitem", { name: "Share with team…" }),
  ).toBeVisible();
});

test("a consumer can’t create a copy of a team session", async ({ page }) => {
  await resourceLibraryFixture(page, { knowledgeRole: "consumer" });
  await openMenu(page, /^Sessions/, "Mira's session");
  await expect(
    page.getByRole("menuitem", { name: "Copy link", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("menuitem", { name: "Create copy", exact: true }),
  ).toHaveCount(0);
  await page.keyboard.press("Escape");

  await resourceLibraryFixture(page, { knowledgeRole: "contributor" });
  await openMenu(page, /^Sessions/, "Mira's session");
  await expect(
    page.getByRole("menuitem", { name: "Create copy", exact: true }),
  ).toBeVisible();
});

test("a share refused because the role changed says why", async ({ page }) => {
  await resourceLibraryFixture(page, { knowledgeRole: "contributor" });
  await openMenu(page, /^Sessions/, "Private session notes");
  await page.getByRole("menuitem", { name: "Share with team…" }).click();
  const dialog = page.getByRole("dialog");
  await page.evaluate(() => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (
          command: string,
          args?: { action?: string },
        ) => Promise<unknown>;
      };
    };
    const invoke = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === "resource_command" && args?.action === "share")
        throw new Error(
          "403: knowledge_role_consumer: Publishing requires permission; save a draft or submit a suggestion",
        );
      return invoke(command, args);
    };
  });
  await dialog.getByRole("button", { name: "Share with team" }).click();
  await expect(dialog).toContainText(
    "You’re a consumer in this project. You can read and post in the Inbox, but not publish.",
  );
  await expect(dialog).not.toContainText("save a draft or submit a suggestion");
});

test("the service's role decides the access notice before this Mac catches up", async ({
  page,
}) => {
  await resourceLibraryFixture(page, {
    knowledgeRole: "contributor",
    catalogKnowledgeRole: "consumer",
  });
  await page.getByRole("button", { name: /^Plans/ }).click();
  await expect(
    page.getByText(
      "You’re a consumer in this project. You can read and post in the Inbox, but not publish.",
    ),
  ).toBeVisible();
});

test("a consumer reads why they can’t request access", async ({ page }) => {
  await resourceLibraryFixture(page, { knowledgeRole: "consumer" });
  await page.getByRole("button", { name: /^Plans/ }).click();
  await expect(
    page.getByText(
      "You’re a consumer in this project. You can read and post in the Inbox, but not publish.",
    ),
  ).toBeVisible();
  await expect(
    page.getByText("The project Owner manages access for your role."),
  ).toHaveCount(0);
});

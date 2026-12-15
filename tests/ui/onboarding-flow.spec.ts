import {
  confirmConnection,
  history,
  onboardingCalls,
  release,
  setOnboarding,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const web = history.find(({ name }) => name === "acme-web")!;
const api = history.find(({ name }) => name === "acme-api")!;
const chosen = [web, api];

const choose = (page: Page) =>
  page.getByRole("button", { name: "Choose what to share", exact: true });
const connectAgents = (page: Page) =>
  page.getByRole("button", { name: "Connect agents", exact: true });
const sharingHeading = (page: Page) =>
  page.getByRole("heading", { name: "What should your team see?" });
const agentsHeading = (page: Page) =>
  page.getByRole("heading", { name: "Which agents should use your library?" });
const teamHeading = (page: Page) =>
  page.getByRole("heading", { name: "Who’s on your team?" });
const shareSwitch = (page: Page, kind: "sessions" | "skills" | "memories") =>
  page.getByRole("switch", { name: `Share ${kind}`, exact: true });
const syncPill = (page: Page) =>
  page.locator(".ob-shell__status [role=status]");
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);
const lastSaved = async (page: Page) =>
  (await actions(page, "checkpoint")).at(-1);

/** On the project list with acme-web and acme-api ticked. */
const projects = (page: Page, options: SignedOutOptions = {}) =>
  signedOut(page, {
    step: "select",
    discover: chosen,
    ...options,
    draft: {
      projects: chosen,
      selected: chosen.map(({ path }) => path),
      ...options.draft,
    },
  });
/** Through sharing and agents to Welcome, then into Thencee. */
async function finish(page: Page) {
  await page.getByRole("button", { name: "Skip", exact: true }).click();
  await expect(teamHeading(page)).toBeVisible();
  await page.getByRole("button", { name: "Finish setup", exact: true }).click();
  await page.getByRole("button", { name: "Open Thencee", exact: true }).click();
  await expect(teamHeading(page)).toHaveCount(0);
}

async function watchButtonDisabling(page: Page) {
  await page.evaluate(() => {
    const disabled: string[] = [];
    new MutationObserver((records) => {
      for (const record of records) {
        const button = record.target as HTMLButtonElement;
        if (button.matches("button") && button.disabled)
          disabled.push(button.textContent ?? "");
      }
    }).observe(document.body, {
      subtree: true,
      attributes: true,
      attributeFilter: ["disabled"],
    });
    Object.assign(window, { disabledButtons: disabled });
  });
}

test("sharing toggles do not flash buttons and unsaved choices cannot start sync", async ({
  page,
}) => {
  await signedOut(page, {
    step: "sharing",
    draft: { projects: history, selected: [web.path] },
    hold: ["checkpoint"],
  });
  await expect(sharingHeading(page)).toBeVisible();
  await watchButtonDisabling(page);
  await shareSwitch(page, "sessions").click();
  await shareSwitch(page, "memories").click();
  await shareSwitch(page, "sessions").click();
  await expect(shareSwitch(page, "sessions")).toBeChecked();
  await expect(shareSwitch(page, "memories")).not.toBeChecked();
  // A type that is off cannot change its place; nothing else may disable.
  expect(
    await page.evaluate(
      () =>
        (window as unknown as { disabledButtons: string[] }).disabledButtons,
    ),
  ).toEqual(["Private cloud", "Team shared", "Private cloud", "Team shared"]);
  await connectAgents(page).click();
  expect(await actions(page, "batch-sync")).toEqual([]);
  await setOnboarding(page, { checkpoint: "other" });
  await release(page);
  await expect(page.getByRole("alert")).toContainText(
    "Couldn’t save your choices",
  );
  await expect(connectAgents(page)).toBeEnabled();
  expect(await actions(page, "batch-sync")).toEqual([]);
  await setOnboarding(page, { checkpoint: "" });
  await connectAgents(page).click();
  await expect(agentsHeading(page)).toBeVisible();
  const saved = await lastSaved(page);
  expect(saved?.share).toEqual({
    session: { on: true, to: "private" },
    skill: { on: true, to: "team" },
    memory: { on: false, to: "team" },
  });
  expect(saved?.sharing).not.toHaveProperty("env");
});

test("pending memories keep owner review available after setup without claiming publication", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await signedOut(page, {
    home: {
      draft: { backgroundAsked: true },
      drafts: [
        {
          id: "draft-acme-web",
          projectId: "acme-web",
          status: "local",
          createdAt: "2026-11-13T10:00:00Z",
          resource: {
            resourceId: "memory-acme-web",
            projectId: "acme-web",
            kind: "memory",
            source: "shared",
            logicalPath: "instructions/AGENTS.md",
            title: "Project instructions",
            files: [],
            revision: 0,
            owner: "alex",
            updatedBy: "alex",
            updatedAt: "2026-11-13T10:00:00Z",
            deleted: false,
          },
        },
      ],
    },
  });
  const chip = page.locator(".workspace-header .sync-status");
  await expect(chip).toHaveAttribute("aria-label", "Needs you, 1 item");
  await chip.click();
  const row = page
    .getByRole("dialog", { name: "Sync status and notifications" })
    .locator(".sync-needs-row");
  await expect(row).toHaveCount(1);
  await expect(row).toContainText("Local changes ready to share");
  await row.getByRole("button", { name: /^Review / }).click();
  const local = page
    .getByRole("region", { name: "Reviews", exact: true })
    .getByRole("region", { name: /^On this Mac \d+$/ });
  await expect(
    local.getByRole("button", { name: "Project instructions", exact: true }),
  ).toBeVisible();
  await expect(
    local.getByRole("row", { name: /Project instructions/ }),
  ).toContainText("Local edits");
  expect(
    (await onboardingCalls(page, "governance_command")).filter((args) =>
      ["publish", "submit-draft"].includes(String(args.action)),
    ),
  ).toEqual([]);
});

test("sync keeps running while onboarding moves on to invites and into Thencee", async ({
  page,
}) => {
  await projects(page);
  await choose(page).click();
  await connectAgents(page).click();
  await expect(agentsHeading(page)).toBeVisible();
  await expect(syncPill(page)).toHaveText("Syncing");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByRole("progressbar")).toHaveCount(0);
  await finish(page);
  await expect(agentsHeading(page)).toHaveCount(0);
  expect(await actions(page, "batch-sync")).toHaveLength(1);
  expect(await actions(page, "complete")).toHaveLength(1);
});

test("onboarding records one confirmed folder attachment after leaving onboarding", async ({
  page,
}) => {
  await projects(page);
  await choose(page).click();
  await connectAgents(page).click();
  await expect(agentsHeading(page)).toBeVisible();
  await finish(page);
  const features = async () =>
    (await onboardingCalls(page, "record_desktop_usage")).flatMap((args) =>
      (args.events as string[]).filter(
        (event) => event === "source_connected" || event.startsWith("feature:"),
      ),
    );
  expect(await features()).toEqual([]);
  await expect
    .poll(
      async () => (await onboardingCalls(page, "record_desktop_usage")).length,
    )
    .toBeGreaterThan(0);
  await confirmConnection(page);
  await confirmConnection(page);
  await expect.poll(features).toEqual(["source_connected"]);
});

test("profile, projects, sync, agents and the invite step reach the workspace", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const connected = chosen.map((project) => ({
    ...project,
    projectId: `p-${project.name}`,
    status: "synced",
  }));
  await projects(page, {
    catalog: [
      {
        id: "unconnected",
        name: "Unconnected project",
        role: "owner",
        sources: [],
      },
      ...connected.map(({ projectId, name, path }) => ({
        id: projectId,
        name,
        role: "owner",
        sources: [{ id: `${projectId}-source`, name, path }],
      })),
    ],
    sync: { step: "ready", projects: connected },
    hold: ["batch-sync"],
  });
  await choose(page).click();
  await shareSwitch(page, "sessions").click();
  await connectAgents(page).click();
  await expect(agentsHeading(page)).toBeVisible();
  // Read what was agreed before the finished sync is merged into the draft.
  const consent = (await actions(page, "checkpoint")).find(
    (input) => input.step === "syncing",
  );
  expect(consent?.reviewed).toBe(true);
  expect(consent?.share).toMatchObject({ session: { on: false } });
  expect(consent?.sharing).not.toHaveProperty("env");
  await release(page);
  await expect(syncPill(page)).toHaveText("Synced");
  await page.getByRole("button", { name: "Skip", exact: true }).click();
  await expect(teamHeading(page)).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(await onboardingCalls(page, "background_agent")).toEqual([]);
  expect(await actions(page, "background")).toEqual([]);
  await page.getByRole("button", { name: "Finish setup", exact: true }).click();
  await page.getByRole("button", { name: "Open Thencee", exact: true }).click();
  await page
    .getByRole("dialog", { name: "Always have the latest from your team?" })
    .getByRole("button", { name: "Not now" })
    .click();
  await expect(
    page.getByRole("button", { name: "Settings", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("combobox", { name: "Select project", exact: true }),
  ).toContainText("acme-web");
  await expect(
    page.getByRole("heading", { name: "Connect this Mac", exact: true }),
  ).toHaveCount(0);
  expect(await actions(page, "complete")).toHaveLength(1);
});

test("an uninstalled app explains the manual move and checks again without copying or relaunching", async ({
  page,
}) => {
  await signedOut(page, { location: true });
  await expect(
    page.getByRole("heading", { name: "Move Thencee to Applications" }),
  ).toBeFocused();
  await expect(
    page.getByText("Quit Thencee, drag it into Applications, then reopen it."),
  ).toBeVisible();
  await expect(page.getByText("~/Applications")).toBeVisible();
  await page.getByRole("button", { name: "Check again" }).click();
  await expect(page.getByRole("alert")).toHaveText(
    "Open the copy in Applications, then check again.",
  );
  expect(
    (await onboardingCalls(page, "onboarding_command")).filter(({ action }) =>
      /move|relaunch|open-installed/.test(String(action)),
    ),
  ).toEqual([]);
});

test("ambiguous cloud matches go to a new project unless another is chosen, and the choice survives Back", async ({
  page,
}) => {
  const candidates = [
    { id: "existing-1", name: "Personal acme-web", role: "owner" },
    { id: "existing-2", name: "Team acme-web", role: "member" },
  ];
  const lastChoice = async () =>
    ((await lastSaved(page))?.choices as Record<string, string> | undefined)?.[
      web.path
    ];
  await projects(page, {
    reviewed: {
      catalog: candidates,
      matches: { [web.path]: { projects: candidates } },
    },
  });
  await choose(page).click();
  await expect(connectAgents(page)).toBeEnabled();
  expect(await lastChoice()).toBe("new");
  await page
    .getByRole("button", { name: "acme-web goes to New project", exact: true })
    .click();
  await page
    .getByRole("menuitemradio", {
      name: "Team acme-web · Teammate",
      exact: true,
    })
    .click();
  await expect(connectAgents(page)).toBeEnabled();
  await shareSwitch(page, "sessions").click();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await choose(page).click();
  await expect(
    page.getByRole("button", {
      name: "acme-web goes to Team acme-web",
      exact: true,
    }),
  ).toBeVisible();
  await expect(shareSwitch(page, "sessions")).not.toBeChecked();
  await expect(connectAgents(page)).toBeEnabled();
  expect(await lastChoice()).toBe("existing-2");
  expect(await actions(page, "batch-sync")).toEqual([]);
});

test("a suggested destination is used without asking and sync starts", async ({
  page,
}) => {
  await signedOut(page, {
    step: "discover",
    discover: history.slice(0, 3),
    reviewed: {
      catalog: [{ id: "existing-1", name: "Personal acme-web", role: "owner" }],
      matches: { [web.path]: { suggestedId: "existing-1" } },
    },
  });
  await page.getByRole("button", { name: "Find projects" }).click();
  await expect(page.getByText("0 of 3 selected")).toBeVisible();
  await page.getByRole("checkbox", { name: /^acme-web/ }).check();
  await expect(page.getByText("1 of 3 selected")).toBeVisible();
  await choose(page).click();
  await expect(connectAgents(page)).toBeEnabled();
  await expect(page.getByText("~/Developer/acme-web")).toBeVisible();
  await expect(
    page.getByRole("button", {
      name: "acme-web goes to Personal acme-web",
      exact: true,
    }),
  ).toBeEnabled();
  expect(await lastSaved(page)).toMatchObject({
    step: "sharing",
    choices: { [web.path]: "existing-1" },
  });
  expect(await actions(page, "batch-sync")).toEqual([]);
  await connectAgents(page).click();
  await expect
    .poll(async () => (await actions(page, "batch-sync")).length)
    .toBe(1);
  expect(await lastSaved(page)).toMatchObject({
    step: "syncing",
    choices: { [web.path]: "existing-1" },
  });
});

test("a folder already connected to a project keeps that destination on the sharing step", async ({
  page,
}) => {
  await projects(page, {
    discover: [web],
    draft: { projects: [web], selected: [web.path] },
    reviewed: {
      catalog: [{ id: "existing-1", name: "Team acme-web", role: "owner" }],
      matches: {
        [web.path]: {
          connectedId: "existing-1",
          connectedName: "Team acme-web",
        },
      },
    },
  });
  await choose(page).click();
  await expect(sharingHeading(page)).toBeVisible();
  await expect(
    page.getByRole("button", {
      name: "acme-web goes to Team acme-web",
      exact: true,
    }),
  ).toBeDisabled();
  await expect(connectAgents(page)).toBeEnabled();
  expect(await lastSaved(page)).toMatchObject({
    step: "sharing",
    choices: { [web.path]: "existing-1" },
  });
});

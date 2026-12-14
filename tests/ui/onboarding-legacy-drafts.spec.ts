import {
  drawnAt,
  history,
  onboardingCalls,
  signedOut,
  type ProjectRow,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const web = history.find(({ name }) => name === "acme-web")!;
const orka = history.find(({ name }) => name === "Orka Public")!;
const api = history.find(({ name }) => name === "acme-api")!;
/** What builds before the new onboarding saved for the four sharing types. */
const sharing = {
  memory: true,
  session: true,
  plan: true,
  skill: true,
  env: false,
};

const rows = (page: Page) => page.locator(".ob-projects__row");
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);

/** Reopens setup on a draft an older build saved at this step. */
async function reopen(
  page: Page,
  step: SignedOutOptions["step"],
  draft: Record<string, unknown>,
) {
  await page.clock.setFixedTime(drawnAt);
  await signedOut(page, { step, draft: { sharing, ...draft } });
}
/** An older review, which reopens on Select what to share. */
async function review(page: Page, draft: Record<string, unknown>) {
  await reopen(page, "review", draft);
  await expect(
    page.getByRole("heading", { name: "What should your team see?" }),
  ).toBeVisible();
}

for (const [step, where, title] of [
  ["finish-setup", "invites", "Who’s on your team?"],
  ["claude", "the agents", "Which agents should use your library?"],
  ["codex", "the agents", "Which agents should use your library?"],
] as const)
  test(`saved ${step} continues to ${where} without tool setup`, async ({
    page,
  }) => {
    await reopen(page, step, {
      reviewed: true,
      projects: [{ ...web, projectId: "acme-web", status: "synced" }],
      selected: [web.path],
    });
    const heading = page.getByRole("heading", { name: title });
    await expect(heading).toBeVisible();
    expect(await actions(page, "setup-status")).toEqual([]);
    await page.reload();
    await expect(heading).toBeVisible();
  });

test("returning from a saved review sorts rows by activity and preserves choices", async ({
  page,
}) => {
  await review(page, {
    projects: [{ ...web, lastActiveAt: 1 }, orka, api],
    selected: [web.path, api.path],
    sharing: { ...sharing, session: false },
  });
  await expect(
    page.getByRole("switch", { name: "Share sessions" }),
  ).not.toBeChecked();
  for (const kind of ["skills", "memories"]) {
    await expect(
      page.getByRole("switch", { name: `Share ${kind}` }),
    ).toBeChecked();
    await expect(
      page
        .getByRole("radiogroup", { name: `Where ${kind} go` })
        .getByRole("radio", { name: "Team shared" }),
    ).toBeChecked();
  }
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(rows(page).locator(".ob-projects__name")).toHaveText([
    "Orka Public",
    "acme-api",
    "acme-web",
  ]);
  await expect(rows(page).first().getByRole("checkbox")).not.toBeChecked();
  await expect(rows(page).last().getByRole("checkbox")).toBeChecked();
});

test("a saved review with legacy activity distinguishes absent counts from unverified counts", async ({
  page,
}) => {
  const bare = ({ path, displayPath, name, sources }: ProjectRow) => ({
    path,
    displayPath,
    name,
    sources,
  });
  await review(page, {
    projects: [
      { ...bare(web), relevance: 2 },
      { ...bare(api), relevance: 1, sessions: 9 },
    ],
    selected: [web.path, api.path],
  });
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(rows(page).locator(".ob-projects__name")).toHaveText([
    "acme-web",
    "acme-api",
  ]);
  await expect(rows(page).first().locator(".ob-projects__meta")).toHaveText(
    "~/Developer/acme-web",
  );
  await expect(rows(page).first().getByRole("checkbox")).toBeChecked();
  await expect(rows(page).last().locator(".ob-projects__meta")).toHaveText(
    "~/Developer/acme-api · 9+ sessions",
  );
});

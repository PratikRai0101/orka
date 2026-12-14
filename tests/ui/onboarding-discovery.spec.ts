import {
  drawnAt,
  heldCalls,
  history,
  onboardingCalls,
  release,
  savedDraft,
  setOnboarding,
  signedOut,
  type ProjectRow,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

/** The history scan, newest first, as a saved list keeps it. */
const ranked = [...history].sort((a, b) => b.lastActiveAt! - a.lastActiveAt!);
const web = ranked[0];
const api = ranked[2];
const t3 = (name: string) => `/Users/alex/.t3/worktrees/acme-web/${name}`;
/** A saved row for a folder the latest scan may no longer list. */
const folder = (path: string, extra: Partial<ProjectRow> = {}): ProjectRow => ({
  path,
  displayPath: path,
  name: path.split("/").pop()!,
  sources: ["claude"],
  readable: true,
  lastActiveAt: 1,
  ...extra,
});
/** A folder an older build saved as picked, before picks were marked. */
const legacyPick = (path: string) =>
  folder(path, { sources: [], lastActiveAt: 0, sessions: 0 });
const paths = (rows: ProjectRow[]) => rows.map(({ path }) => path);

const proceed = (page: Page) =>
  page.getByRole("button", { name: "Choose what to share", exact: true });
const selected = (page: Page, text: string) =>
  page.getByText(text, { exact: true });
const rows = (page: Page) => page.locator(".ob-projects__row");
/** The list row for the project folder at this full path. */
const projectRow = (page: Page, path: string) =>
  page.locator(".ob-projects__row", {
    has: page.locator(`.ob-projects__meta[title="${path}"]`),
  });
const sharingHeading = (page: Page) =>
  page.getByRole("heading", { name: "What should your team see?" });
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);
const lastSaved = async (page: Page) =>
  (await actions(page, "checkpoint")).at(-1);
const checked = async (page: Page, path: string) =>
  (await actions(page, "check-discovered-folders")).some((input) =>
    (input.paths as string[]).includes(path),
  );
const settle = (page: Page) =>
  page.evaluate(() => new Promise((resolve) => setTimeout(resolve, 200)));

async function open(page: Page, options: SignedOutOptions) {
  await page.clock.setFixedTime(drawnAt);
  await signedOut(page, { checks: {}, ...options });
  await expect(
    page.getByRole("heading", { name: "Which projects do you want to add?" }),
  ).toBeVisible();
}
/** A list saved earlier, then scanned again in the background on reopening. */
const restore = (
  page: Page,
  saved: ProjectRow[],
  chosen: string[],
  options: SignedOutOptions = {},
) =>
  open(page, {
    step: "select",
    discover: ranked.filter(({ path }) =>
      saved.some((row) => row.path === path),
    ),
    ...options,
    draft: { projects: saved, selected: chosen, ...options.draft },
  });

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
const disabledButtons = (page: Page) =>
  page.evaluate(
    () => (window as unknown as { disabledButtons: string[] }).disabledButtons,
  );

test("project toggles stay responsive without flashing disabled buttons while choices save", async ({
  page,
}) => {
  await restore(page, ranked, paths(ranked), {
    keep: true,
    hold: ["checkpoint"],
  });
  await watchButtonDisabling(page);
  await rows(page).nth(0).getByRole("checkbox").uncheck();
  await rows(page).nth(1).getByRole("checkbox").uncheck();
  await expect(selected(page, "5 of 7 selected")).toBeVisible();
  expect(await disabledButtons(page)).toEqual([]);
  await expect(proceed(page)).toBeEnabled();
  await proceed(page).click();
  expect(await actions(page, "review")).toEqual([]);
  await release(page);
  await expect(sharingHeading(page)).toBeVisible();
  const reviewed = (await actions(page, "review"))[0].paths;
  expect(reviewed).toHaveLength(5);
  expect(reviewed).not.toContain(ranked[0].path);
  expect(reviewed).not.toContain(ranked[1].path);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(selected(page, "5 of 7 selected")).toBeVisible();
  await page.reload();
  await expect(selected(page, "5 of 7 selected")).toBeVisible();
});

for (const width of [1440, 1160])
  test(`discovery selection stays accurate and uses native commands at ${width}px`, async ({
    page,
    context,
  }) => {
    const viewport = { width, height: width === 1160 ? 800 : 900 };
    await page.setViewportSize(viewport);
    await open(page, { step: "discover", discover: history, keep: true });
    await page
      .getByRole("button", { name: "Find projects", exact: true })
      .click();
    await expect(selected(page, "0 of 7 selected")).toBeVisible();
    await expect(proceed(page)).toBeDisabled();
    const checkboxes = page.getByRole("checkbox");
    await expect(checkboxes).toHaveCount(7);
    for (const checkbox of await checkboxes.all()) await checkbox.check();
    await expect(selected(page, "7 of 7 selected")).toBeVisible();
    await rows(page).last().scrollIntoViewIfNeeded();
    await expect(rows(page).last()).toBeInViewport();
    await rows(page).first().scrollIntoViewIfNeeded();
    for (const checkbox of await checkboxes.all()) await checkbox.uncheck();
    await expect(selected(page, "0 of 7 selected")).toBeVisible();
    await expect(proceed(page)).toBeDisabled();
    await checkboxes.first().check();
    await expect(selected(page, "1 of 7 selected")).toBeVisible();
    expect(await onboardingCalls(page, "cloud_action")).toEqual([]);
    expect(await actions(page, "batch-sync")).toEqual([]);
    await proceed(page).click();
    await expect(sharingHeading(page)).toBeVisible();
    await expect(page.getByRole("switch")).toHaveCount(3);
    await expect(
      page.getByRole("button", { name: "Connect agents", exact: true }),
    ).toBeEnabled();
    await expect(page.getByRole("switch", { name: /env/i })).toHaveCount(0);
    await page.getByRole("switch", { name: "Share sessions" }).click();
    await page.getByRole("button", { name: "Back", exact: true }).click();
    await expect(selected(page, "1 of 7 selected")).toBeVisible();
    await page.reload();
    await expect(selected(page, "1 of 7 selected")).toBeVisible();

    for (const count of [1, 2]) {
      const short = await context.newPage();
      await short.setViewportSize(viewport);
      const list = ranked.slice(0, count);
      await restore(short, list, paths(list));
      await expect(
        selected(short, `${count} of ${count} selected`),
      ).toBeVisible();
      for (const checkbox of await short.getByRole("checkbox").all())
        await checkbox.uncheck();
      await expect(selected(short, `0 of ${count} selected`)).toBeVisible();
      await expect(proceed(short)).toBeDisabled();
      await short.getByRole("checkbox").first().check();
      await expect(proceed(short)).toBeEnabled();
      await short.close();
    }
  });

test("folder access uses the native picker and leaves the readable selections intact", async ({
  page,
}) => {
  await open(page, {
    step: "discover",
    discover: ranked
      .slice(0, 3)
      .map((row) => (row === api ? { ...row, readable: false } : row)),
    pick: api.path,
  });
  await page
    .getByRole("button", { name: "Find projects", exact: true })
    .click();
  const row = projectRow(page, api.path);
  await expect(row.locator(".ob-projects__meta")).toHaveText(
    "~/Developer/acme-api · Needs access",
  );
  await expect(row.getByRole("checkbox")).toBeDisabled();
  const readable = page.getByRole("checkbox", { name: /^acme-web/ });
  await readable.check();
  await expect(selected(page, "1 of 3 selected")).toBeVisible();
  await page
    .getByRole("button", { name: "Give access to acme-api", exact: true })
    .click();
  await expect(row.getByRole("checkbox")).toBeEnabled();
  await expect(row.getByRole("checkbox")).not.toBeChecked();
  await expect(page.getByText(/Needs access/)).toHaveCount(0);
  await expect(readable).toBeChecked();
  await expect(selected(page, "1 of 3 selected")).toBeVisible();
  const [picker] = await onboardingCalls(page, "plugin:dialog|open");
  expect(picker.options).toMatchObject({
    directory: true,
    defaultPath: api.path,
  });
  expect(await actions(page, "folder-access")).toEqual([
    { path: api.path, expectedPath: api.path },
  ]);
  expect(await actions(page, "batch-sync")).toEqual([]);
});

test("a restored list drops projects whose folder no longer exists", async ({
  page,
}) => {
  const removed = t3("removed");
  const gone = "/Users/alex/Developer/gone";
  const saved = [
    ...ranked,
    folder(removed),
    folder(gone, { folderPick: true }),
  ];
  await restore(page, saved, paths(saved), {
    checks: { [removed]: null, [gone]: null },
  });
  await expect(selected(page, "7 of 7 selected")).toBeVisible();
  await expect(projectRow(page, gone)).toHaveCount(0);
  await expect(projectRow(page, removed)).toHaveCount(0);
});

test("a verified live worktree moves its selection to its main repository", async ({
  page,
}) => {
  const checkout = t3("feature");
  const scan = [
    { ...web, worktreePaths: [checkout], linkedWorktreePaths: [checkout] },
    api,
  ];
  await restore(page, [...scan, folder(checkout)], [api.path, checkout], {
    discover: scan,
  });
  await expect(selected(page, "2 of 2 selected")).toBeVisible();
  await expect(projectRow(page, web.path).getByRole("checkbox")).toBeChecked();
});

test("a live worktree stays selected when its main repository is unreadable", async ({
  page,
}) => {
  const checkout = t3("feature");
  const scan = [
    api,
    ranked[3],
    {
      ...web,
      readable: false,
      worktreePaths: [checkout],
      linkedWorktreePaths: [checkout],
    },
  ];
  await restore(page, [...scan, folder(checkout)], [checkout], {
    discover: scan,
  });
  await expect.poll(() => checked(page, checkout)).toBe(true);
  await expect(selected(page, "1 of 4 selected")).toBeVisible();
  await expect(projectRow(page, checkout).getByRole("checkbox")).toBeChecked();
});

test("a restored T3 pick stays visible without selecting a same-named repo", async ({
  page,
}) => {
  const path = t3("feature");
  await restore(page, [web, folder(path)], [path], {
    keep: true,
    checks: { [path]: false },
  });
  for (const reload of [false, true]) {
    if (reload) await page.reload();
    await expect(
      projectRow(page, path).locator(".ob-projects__meta"),
    ).toHaveText(`${path} · Needs access`);
  }
  await expect(
    projectRow(page, web.path).getByRole("checkbox"),
  ).not.toBeChecked();
});

test("a saved T3 selection survives temporary loss of access and historical attribution", async ({
  page,
}) => {
  const checkout = t3("feature-with-a-long-checkout-name");
  const scan = [{ ...web, worktreePaths: [checkout] }];
  const reopen = (checks: SignedOutOptions["checks"]) =>
    restore(page, [...scan, folder(checkout)], [checkout], {
      discover: scan,
      keep: true,
      checks,
    });
  await reopen({ [checkout]: false });
  await expect(
    projectRow(page, checkout).locator(".ob-projects__meta"),
  ).toHaveText(`${checkout} · Needs access`);
  await expect
    .poll(async () => (await lastSaved(page))?.selected)
    .toEqual([checkout]);
  await expect(proceed(page)).toBeDisabled();

  await reopen({});
  await expect(selected(page, "1 of 2 selected")).toBeVisible();
  await expect(projectRow(page, checkout).getByRole("checkbox")).toBeChecked();
  await expect(
    projectRow(page, web.path).getByRole("checkbox"),
  ).not.toBeChecked();
});

test("review and sync use only readable choices while the discovery draft retains unavailable folders", async ({
  page,
}) => {
  const unavailable = "/Volumes/Offline/project";
  await restore(
    page,
    [web, folder(unavailable, { folderPick: true })],
    [web.path, unavailable],
    { checks: { [unavailable]: false } },
  );
  await expect(selected(page, "1 of 2 selected")).toBeVisible();
  await expect(
    projectRow(page, unavailable).locator(".ob-projects__meta"),
  ).toHaveText(`${unavailable} · Needs access`);
  await proceed(page).click();
  const start = page.getByRole("button", {
    name: "Connect agents",
    exact: true,
  });
  await expect(start).toBeEnabled();
  expect((await actions(page, "review")).at(-1)?.paths).toEqual([web.path]);
  expect((await lastSaved(page))?.selected).toEqual([web.path, unavailable]);
  await start.click();
  await expect
    .poll(() => lastSaved(page))
    .toMatchObject({ step: "syncing", selected: [web.path] });
});

for (const complete of [true, false])
  test(`a confirmed missing T3 checkout ${complete ? "can fold with complete attribution" : "does not fold with truncated attribution"}`, async ({
    page,
  }) => {
    const checkout = t3("deleted");
    const scan = [{ ...web, worktreePaths: [checkout] }];
    await restore(page, [...scan, folder(checkout)], [checkout], {
      discover: scan,
      checks: { [checkout]: null },
      partial: complete ? undefined : "truncated",
    });
    await expect(projectRow(page, checkout)).toHaveCount(0);
    const repository = page.getByRole("checkbox");
    if (complete) await expect(repository).toBeChecked();
    else await expect(repository).not.toBeChecked();
    await expect.poll(() => checked(page, checkout)).toBe(true);
  });

test("a background scan keeps a saved checkout selected during the scan", async ({
  page,
}) => {
  const checkout = t3("feature");
  await restore(page, [web, folder(checkout)], [], { hold: ["discover"] });
  await expect.poll(() => heldCalls(page)).toBe(1);
  const checkbox = projectRow(page, checkout).getByRole("checkbox");
  await checkbox.check();
  await expect
    .poll(async () => (await lastSaved(page))?.selected)
    .toEqual([checkout]);

  await release(page);
  await expect(checkbox).toBeChecked();
  await proceed(page).click();
  await expect
    .poll(async () => (await actions(page, "review"))[0]?.paths)
    .toEqual([checkout]);
});

test("a restored readable T3 worktree keeps its own selection", async ({
  page,
}) => {
  const path = t3("feature");
  const stale = "/Users/alex/Developer/stale";
  await restore(page, [web, folder(path), folder(stale)], [path, stale]);
  await expect(projectRow(page, stale)).toHaveCount(0);
  await expect(selected(page, "1 of 2 selected")).toBeVisible();
  await expect(projectRow(page, path).getByRole("checkbox")).toBeChecked();
  await expect(
    projectRow(page, web.path).getByRole("checkbox"),
  ).not.toBeChecked();
});

test("adding a folder works when coding history is unreadable", async ({
  page,
}) => {
  const atlas = "/Users/alex/Elsewhere/atlas";
  const beacon = "/Users/alex/Elsewhere/beacon";
  await open(page, {
    step: "access-error",
    discover: null,
    pick: atlas,
    folders: { [atlas]: [folder(atlas)], [beacon]: [folder(beacon)] },
  });
  await expect(
    page.getByRole("heading", {
      name: "Can’t read your coding history",
      exact: true,
    }),
  ).toBeVisible();
  await page
    .locator(".ob-projects__state")
    .getByRole("button", { name: "Add a folder", exact: true })
    .click();
  await expect(selected(page, "1 of 1 selected")).toBeVisible();
  await setOnboarding(page, { pick: beacon });
  await page.getByRole("button", { name: "Add a folder", exact: true }).click();
  await expect(selected(page, "2 of 2 selected")).toBeVisible();
  await expect(projectRow(page, beacon)).toBeVisible();
});

test("adding a folder keeps saved history rows when history became unreadable", async ({
  page,
}) => {
  const atlas = "/Users/alex/Elsewhere/atlas";
  await restore(page, ranked, paths(ranked), {
    discover: null,
    pick: atlas,
    folders: { [atlas]: [folder(atlas)] },
  });
  await page.getByRole("button", { name: "Add a folder", exact: true }).click();
  await expect(selected(page, "8 of 8 selected")).toBeVisible();
});

test("a background rescan never overwrites folders added while it ran", async ({
  page,
}) => {
  const atlas = "/Users/alex/Elsewhere/atlas";
  const saved = [
    ...ranked,
    folder("/Users/alex/Elsewhere/kept", { folderPick: true }),
  ];
  await restore(page, saved, paths(saved), {
    pick: atlas,
    folders: { [atlas]: [folder(atlas)] },
    hold: ["check-discovered-folders"],
  });
  await expect.poll(() => heldCalls(page)).toBe(1);
  await page.getByRole("button", { name: "Add a folder", exact: true }).click();
  await expect(selected(page, "9 of 9 selected")).toBeVisible();
  await release(page);
  await settle(page);
  await expect(selected(page, "9 of 9 selected")).toBeVisible();
  await expect(projectRow(page, atlas)).toBeVisible();
});

test("a restored list from an older version keeps its picked folders", async ({
  page,
}) => {
  const legacy = "/Users/alex/Elsewhere/legacy";
  const saved = [...ranked, legacyPick(legacy)];
  await restore(page, saved, paths(saved), { draft: { folder: legacy } });
  await expect.poll(() => checked(page, legacy)).toBe(true);
  await settle(page);
  await expect(selected(page, "8 of 8 selected")).toBeVisible();
  await expect(projectRow(page, legacy)).toBeVisible();
});

for (const multiFolder of [false, true])
  test(`v0.3.15 ${multiFolder ? "multi-folder picks" : "parent folder picks"} keep their repo selections after a complete rescan`, async ({
    page,
  }) => {
    const parent = "/Users/alex/Elsewhere/workspace";
    const child = `${parent}/atlas`;
    const second = multiFolder
      ? "/Users/alex/OtherWorkspace/beacon"
      : `${parent}/beacon`;
    const stale = `${parent}-old/removed`;
    const saved = [
      web,
      ...(multiFolder ? [child, second] : [child]).map(legacyPick),
      ...(multiFolder ? [stale] : [second, stale]).map((path) => folder(path)),
    ];
    await restore(page, saved, [child, second, stale], {
      draft: { folder: parent },
    });
    await expect(projectRow(page, stale)).toHaveCount(0);
    await expect(selected(page, "2 of 3 selected")).toBeVisible();
    for (const path of [child, second])
      await expect(projectRow(page, path).getByRole("checkbox")).toBeChecked();
    await expect
      .poll(async () =>
        ((await lastSaved(page))?.projects as ProjectRow[] | undefined)
          ?.filter((row) => row.folderPick)
          .map((row) => row.path)
          .sort(),
      )
      .toEqual([child, second].sort());
  });

for (const marked of [false, true])
  test(`a restored ${marked ? "marked" : "legacy"} pick does not keep stale history`, async ({
    page,
  }) => {
    const picked = "/Users/alex/Elsewhere/picked";
    const stale = "/Users/alex/Developer/stale";
    await restore(
      page,
      [
        web,
        marked ? folder(picked, { folderPick: true }) : legacyPick(picked),
        folder(stale),
      ],
      [web.path, picked, stale],
      { draft: { folder: picked } },
    );
    await expect(selected(page, "2 of 2 selected")).toBeVisible();
    await expect(projectRow(page, picked)).toBeVisible();
    await expect(projectRow(page, stale)).toHaveCount(0);
  });

test("a restored list that empties moves to the empty step", async ({
  page,
}) => {
  await restore(page, ranked, paths(ranked), { discover: [] });
  await expect(
    page.getByRole("heading", { name: "No projects found", exact: true }),
  ).toBeVisible();
});

test("a restored list saves folders that became readable", async ({ page }) => {
  const saved = ranked.map((row) =>
    row === api ? { ...row, readable: false } : row,
  );
  await restore(page, saved, paths(saved), {
    step: "partial-access",
    discover: ranked,
  });
  await expect(selected(page, "7 of 7 selected")).toBeVisible();
  await expect(page.getByText(/Needs access/)).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Give access/ })).toHaveCount(
    0,
  );
});

test("selected Claude and Codex worktrees move to their main repository", async ({
  page,
}) => {
  const codex = "/Users/alex/.codex/worktrees/a1b2/acme-api";
  const claude =
    "/Users/alex/Developer/design-system/.claude/worktrees/fix-menu";
  const scan = [
    web,
    { ...api, worktreePaths: [codex] },
    { ...ranked[3], worktreePaths: [claude] },
  ];
  await restore(page, scan, [web.path, codex, claude], { discover: scan });
  for (const path of [api.path, ranked[3].path])
    await expect(projectRow(page, path).getByRole("checkbox")).toBeChecked();
});

test("a restored empty draft shows projects found by the background scan", async ({
  page,
}) => {
  await open(page, { step: "empty", discover: [web, api] });
  await expect(selected(page, "0 of 2 selected")).toBeVisible();
  await expect.poll(async () => (await lastSaved(page))?.step).toBe("select");
});

for (const append of [false, true])
  test(`a folder shared by picks and history keeps its pick after ${append ? "adding a folder" : "restore"}`, async ({
    page,
  }) => {
    const extra = "/Users/alex/Developer/extra";
    const stale = "/Users/alex/Developer/stale";
    const saved = [
      { ...web, folderPick: true },
      api,
      folder("/Users/alex/Elsewhere/another", { folderPick: true }),
      ...(append ? [] : [folder(stale)]),
    ];
    const reopen = (options: SignedOutOptions) =>
      restore(page, saved, paths(saved), {
        keep: true,
        pick: extra,
        folders: { [extra]: [folder(extra)] },
        ...options,
      });
    await reopen({
      discover: [web, api],
      hold: append ? ["discover", "discover"] : [],
    });
    if (append) {
      await page
        .getByRole("button", { name: "Add a folder", exact: true })
        .click();
      await expect.poll(() => heldCalls(page)).toBe(2);
      await release(page);
      await expect(projectRow(page, extra)).toBeVisible();
    }
    await expect
      .poll(
        async () =>
          ((await lastSaved(page))?.projects as ProjectRow[] | undefined)?.find(
            (row) => row.path === web.path,
          )?.folderPick,
      )
      .toBe(true);

    await reopen({ discover: [api] });
    await expect.poll(() => checked(page, web.path)).toBe(true);
    await expect(projectRow(page, web.path)).toBeVisible();
  });

test("a rescan write and a user's next checkbox edit persist in order", async ({
  page,
}) => {
  const saved = [web, api, folder("/Users/alex/Developer/stale")];
  await restore(page, saved, paths(saved), {
    keep: true,
    hold: ["checkpoint"],
  });
  await expect.poll(() => heldCalls(page)).toBe(1);
  const checkbox = projectRow(page, web.path).getByRole("checkbox");
  await checkbox.uncheck();
  await release(page);
  await expect
    .poll(async () => (await savedDraft(page))?.selected)
    .toEqual([api.path]);
  await expect(checkbox).not.toBeChecked();
  await expect(selected(page, "1 of 2 selected")).toBeVisible();
});

test("a stale Codex worktree does not select an unverified same-named repo", async ({
  page,
}) => {
  const codex = "/Users/alex/.codex/worktrees/a1b2/acme-api";
  await restore(page, [api, folder(codex)], [codex]);
  await expect(selected(page, "0 of 1 selected")).toBeVisible();
  await expect(page.getByRole("checkbox")).not.toBeChecked();
});

test("a restored pick with unavailable access stays in folder recovery", async ({
  page,
}) => {
  const path = "/Volumes/Offline/project";
  await restore(
    page,
    [web, folder(path, { folderPick: true })],
    [web.path, path],
    { checks: { [path]: false } },
  );
  await expect(projectRow(page, path).locator(".ob-projects__meta")).toHaveText(
    `${path} · Needs access`,
  );
  await expect(projectRow(page, path).getByRole("checkbox")).toBeDisabled();
  await expect(
    page.getByRole("button", { name: "Give access to project", exact: true }),
  ).toBeEnabled();
});

test("an incomplete history rescan keeps confirmed folders and removes missing ones", async ({
  page,
}) => {
  const existing = "/Users/alex/Developer/still-here";
  const deleted = "/Users/alex/Developer/deleted";
  const saved = [
    { ...web, readable: false },
    folder(existing),
    folder(deleted),
  ];
  await restore(page, saved, paths(saved), {
    step: "partial-access",
    checks: { [deleted]: null },
    partial: "incomplete",
  });
  await expect(selected(page, "2 of 2 selected")).toBeVisible();
  await expect(projectRow(page, existing)).toBeVisible();
  await expect(projectRow(page, deleted)).toHaveCount(0);
});

test("an incomplete rescan keeps a readable saved worktree instead of folding its selection", async ({
  page,
}) => {
  const path = t3("feature");
  const repository = { ...web, worktreePaths: [path] };
  await restore(
    page,
    [{ ...repository, readable: false }, folder(path)],
    [path],
    {
      step: "partial-access",
      discover: [repository],
      partial: "incomplete",
    },
  );
  await expect(selected(page, "1 of 2 selected")).toBeVisible();
  await expect(projectRow(page, path).getByRole("checkbox")).toBeChecked();
});

test("an incomplete rescan excludes saved loose chats and retains manual picks", async ({
  page,
}) => {
  const looseChat = "/Users/alex/Documents/Codex/loose-chat";
  const pickedChat = "/Users/alex/Documents/Codex/manual-pick";
  const saved = [
    { ...web, readable: false },
    folder(looseChat),
    folder(pickedChat, { folderPick: true }),
  ];
  await restore(page, saved, paths(saved), {
    step: "partial-access",
    checks: { [looseChat]: "history", [pickedChat]: "history" },
    partial: "incomplete",
  });
  await expect(projectRow(page, looseChat)).toHaveCount(0);
  await expect(projectRow(page, pickedChat)).toBeVisible();
  await expect(selected(page, "2 of 2 selected")).toBeVisible();
  await expect(page.getByText(/Needs access/)).toHaveCount(0);
});

test("an acknowledged access issue stays on the restored selection step", async ({
  page,
}) => {
  const saved = ranked
    .slice(0, 3)
    .map((row) => (row === api ? { ...row, readable: false } : row));
  await restore(page, saved, paths(saved), { discover: saved });
  await expect(selected(page, "2 of 3 selected")).toBeVisible();
  await expect(
    projectRow(page, api.path).locator(".ob-projects__meta"),
  ).toHaveText("~/Developer/acme-api · Needs access");
  await expect(page.getByRole("checkbox").nth(2)).toBeDisabled();
});

test("finding projects lists them newest first with their activity", async ({
  page,
}) => {
  const hour = 3_600_000;
  await open(page, {
    step: "discover",
    // The most relevant project is the one used longest ago.
    discover: ranked.map((row, index) => ({
      ...row,
      lastActiveAt: drawnAt.getTime() - (1 + 24 * index) * hour,
      sessions: 48 - 5 * index,
      relevance: index,
      ...(row === web && { repository: "acme/acme-web" }),
    })),
  });
  await page
    .getByRole("button", { name: "Find projects", exact: true })
    .click();
  const names = rows(page).locator(".ob-projects__name");
  await expect(names.first()).toHaveText("acme-web");
  await expect(names.last()).toHaveText("docs-site");
  const lines = rows(page).locator(".ob-projects__meta");
  await expect(lines.first()).toHaveText(
    "~/Developer/acme-web · 48 sessions · 1h ago",
  );
  await expect(lines.nth(1)).toHaveText(
    "~/Developer/orka-public · 43 sessions · Yesterday",
  );
  await expect(lines.nth(2)).toHaveText(
    "~/Developer/acme-api · 38 sessions · 2d ago",
  );
  await expect(lines.first()).toHaveAttribute("title", web.path);
});

test("an invalid activity date leaves the project selectable after dated rows", async ({
  page,
}) => {
  await open(page, {
    step: "discover",
    discover: ranked
      .slice(0, 3)
      .map((row) =>
        row === web ? { ...row, lastActiveAt: 1_795_000_000_000_000_000 } : row,
      ),
  });
  await page.getByRole("button", { name: "Find projects" }).click();
  await expect(rows(page).locator(".ob-projects__name")).toHaveText([
    "Orka Public",
    "acme-api",
    "acme-web",
  ]);
  const undated = rows(page).last();
  await expect(undated.locator(".ob-projects__meta")).toHaveText(
    "~/Developer/acme-web · 48 sessions",
  );
  await undated.getByRole("checkbox").check();
  await expect(proceed(page)).toBeEnabled();
});

test("bounded session counts are labeled as lower bounds", async ({ page }) => {
  await open(page, {
    step: "discover",
    partial: "truncated",
    discover: ranked.slice(0, 3).map((row) =>
      row === web
        ? {
            ...row,
            sessions: 1000,
            sessionsPartial: true,
            lastActiveAt: undefined,
          }
        : row,
    ),
  });
  await page.getByRole("button", { name: "Find projects" }).click();
  await expect(
    projectRow(page, web.path).locator(".ob-projects__meta"),
  ).toHaveText("~/Developer/acme-web · 1000+ sessions");
});

for (const width of [1160, 1440])
  test(`long project names leave room for agent logos at ${width}px`, async ({
    page,
  }) => {
    const long =
      "payments-infrastructure-documentation-management-portal-service-for-the-whole-company-and-every-team-in-it";
    await page.setViewportSize({ width, height: width === 1160 ? 800 : 900 });
    const scan = [{ ...web, name: long }, api];
    await restore(page, scan, paths(scan), { discover: scan });
    const row = rows(page).first();
    const name = row.locator(".ob-projects__name");
    await expect(name).toHaveText(long);
    await page.evaluate(() => document.fonts.ready);
    expect(
      await name.evaluate((node) => ({
        overflow: getComputedStyle(node).overflowX,
        textOverflow: getComputedStyle(node).textOverflow,
        truncated: node.scrollWidth > node.clientWidth,
      })),
    ).toEqual({
      overflow: "hidden",
      textOverflow: "ellipsis",
      truncated: true,
    });
    const bounds = await name.boundingBox();
    const logos = await row.locator(".ob-projects__agents").boundingBox();
    expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(logos!.x);
    await expect(row.locator(".ob-projects__agents img")).toHaveCount(2);
    await expect(row.locator(".ob-projects__agents")).toBeInViewport({
      ratio: 1,
    });
  });

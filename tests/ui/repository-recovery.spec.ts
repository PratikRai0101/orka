import { expect, test } from "./support/test.js";
import {
  coveringSource,
  duplicateSourceRows,
  settingsCalls,
  settingsFixture,
} from "./fixtures/settings.js";

const desktop = {
  id: "desktop",
  name: "desktop",
  path: "/Projects/desktop",
  folderState: "repository-conflict",
  remoteKey: "a".repeat(64),
} as const;

test("covered local folders are unavailable before connecting the remaining folders", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    sourceRows: [coveringSource],
    repositoryRecovery: "folder-overlap",
  });
  await settings.getByRole("button", { name: "Add local folders" }).click();
  const dialog = page.getByRole("dialog", { name: "Connect local folders" });
  await dialog.getByRole("button", { name: "Scan parent folder" }).click();
  const covered = dialog.getByRole("checkbox", { name: /^notes-app/ });
  const connect = dialog.getByRole("button", { name: "Connect folders" });
  await covered.click();
  await expect(covered).toBeDisabled();
  await expect(covered).toBeFocused();
  await covered.press("Space");
  await expect(covered).not.toBeChecked();
  await expect(connect).toBeDisabled();
  await expect(
    dialog.getByText("A connected source folder already covers this location"),
  ).toBeVisible();

  await dialog.getByRole("checkbox", { name: /^docs/ }).check();
  await expect(dialog.getByText("New source", { exact: true })).toBeVisible();
  await connect.click();
  await expect(dialog.getByText("Connected", { exact: true })).toBeVisible();
  await expect(
    dialog.getByRole("switch", { name: "Allow separate sources" }),
  ).toHaveCount(0);
  expect(
    (await settingsCalls(page))
      .filter(({ args }) => args.action === "connect-source-folder")
      .map(({ args }) => args.input.path),
  ).toEqual(["/Projects/docs"]);
});

test("a failed recheck keeps known covered folders unavailable", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    sourceRows: [coveringSource],
    repositoryRecovery: "folder-overlap",
    failFolderReviewAfterFirst: true,
  });
  await settings.getByRole("button", { name: "Add local folders" }).click();
  const dialog = page.getByRole("dialog", { name: "Connect local folders" });
  await dialog.getByRole("button", { name: "Scan parent folder" }).click();
  const covered = dialog.getByRole("checkbox", { name: /^notes-app/ });
  await covered.click();
  await expect(covered).toBeDisabled();
  await dialog.getByRole("checkbox", { name: /^docs/ }).check();
  await expect(
    dialog.getByRole("button", { name: "Connect folders" }),
  ).toBeEnabled();
  await expect(covered).toBeDisabled();
  await expect(covered).not.toBeChecked();
  await expect(
    dialog.getByText("A connected source folder already covers this location"),
  ).toBeVisible();
});

test("a folder that becomes covered after review does not offer a separate connection", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    repositoryRecovery: "folder-overlap-after-review",
  });
  await settings.getByRole("button", { name: "Add local folders" }).click();
  const dialog = page.getByRole("dialog", { name: "Connect local folders" });
  await dialog.getByRole("button", { name: "Scan parent folder" }).click();
  const covered = dialog.getByRole("checkbox", { name: /^notes-app/ });
  await covered.check();
  await expect(dialog.getByText("New source", { exact: true })).toBeVisible();
  const connect = dialog.getByRole("button", { name: "Connect folders" });
  await connect.click();
  await expect(covered).toBeDisabled();
  await expect(covered).not.toBeChecked();
  await expect(connect).toBeDisabled();
  await expect(
    dialog.getByRole("switch", { name: "Allow separate sources" }),
  ).toHaveCount(0);
});

test("adding local folders keeps the folders that connect when one needs attention", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  const settings = await settingsFixture(page, {
    sourceRows: [desktop],
    repositoryRecovery: "folder-selection",
  });
  await settings.getByRole("button", { name: "Add local folders" }).click();
  const dialog = page.getByRole("dialog", { name: "Connect local folders" });
  await dialog.getByRole("button", { name: "Scan parent folder" }).click();
  await expect(dialog.getByText("2 repositories found.")).toHaveAttribute(
    "role",
    "status",
  );
  await dialog.getByRole("checkbox", { name: /^desktop/ }).check();
  await dialog.getByRole("checkbox", { name: /^docs/ }).check();
  await expect(
    dialog.getByText("Needs checking", { exact: true }),
  ).toBeVisible();
  await expect(dialog.getByText("New source", { exact: true })).toBeVisible();
  const link = dialog.getByRole("switch", {
    name: "Link GitHub repositories",
  });
  await expect(link).not.toBeChecked();
  const connect = dialog.getByRole("button", {
    name: "Connect folders",
  });
  await connect.click();
  const folders = dialog.getByRole("group", { name: "Folders" });
  await expect(folders.getByRole("status").nth(0)).toHaveText(
    "Choose the checkout that matches the saved repository.",
  );
  await expect(folders.getByRole("status").nth(1)).toHaveText("Connected");
  await link.check();
  const separate = dialog.getByRole("switch", {
    name: "Allow separate sources",
  });
  await expect(separate).not.toBeChecked();
  await separate.check();
  await connect.click();
  await expect(folders.getByRole("status").nth(0)).toHaveText("Connected");
  await expect(connect).toBeDisabled();
  const attempts = (await settingsCalls(page))
    .filter(({ args }) => args.action === "connect-source-folder")
    .map(({ args }) => [
      args.input.path,
      args.input.rememberGitHub,
      args.input.separateOnUnavailable,
    ]);
  expect(attempts).toEqual([
    ["/Projects/desktop", undefined, undefined],
    ["/Projects/docs", undefined, undefined],
    ["/Projects/desktop", true, true],
  ]);
});

test("an owner can retry verification and repair the existing source with queued work", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  const settings = await settingsFixture(page, {
    sourceRows: [desktop],
    queued: true,
    repositoryRecovery: "retry",
  });
  await settings
    .getByRole("button", { name: "Repair connection for desktop" })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Connect repository folder",
  });
  await dialog.getByRole("button", { name: "Change folder" }).click();
  await expect(dialog.getByRole("status")).toContainText("Couldn’t verify");
  await expect(
    dialog.getByText("/Projects/website", { exact: true }),
  ).toBeVisible();
  await dialog.getByRole("button", { name: "Retry", exact: true }).click();
  const original = dialog.getByRole("textbox", {
    name: "Original GitHub repository",
  });
  await expect(original).toBeVisible();
  await original.fill("previous/desktop");
  await dialog.getByRole("button", { name: "Check folder" }).click();
  await expect(
    dialog.getByText(/previous\/desktop.*example\/desktop/),
  ).toBeVisible();
  await expect(dialog.getByRole("status")).toContainText(
    "keeps shared history",
  );
  const frame = await dialog.boundingBox();
  const later = await dialog
    .getByRole("button", { name: "Later", exact: true })
    .boundingBox();
  expect(later!.x).toBeGreaterThan(frame!.x);
  expect(later!.x + later!.width).toBeLessThan(frame!.x + frame!.width);
  expect(
    (await settingsCalls(page)).filter(
      ({ args }) => args.action === "repair-source-folder",
    ),
  ).toHaveLength(0);
  await dialog.getByRole("button", { name: "Repair and connect" }).click();
  await expect(dialog).toHaveCount(0);
  expect(
    (await settingsCalls(page))
      .filter(({ args }) => args.action === "repair-source-folder")
      .map(({ args }) => args.input),
  ).toEqual([
    {
      projectId: "one",
      sourceId: "desktop",
      path: "/Projects/website",
      previousRemote: "previous/desktop",
      expectedRemoteKey: "a".repeat(64),
      expectedRevision: 0,
      expectedRepositoryId: "1234",
    },
  ]);
});

test("a member can attach a folder to the source it matches", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    sourceRows: [
      desktop,
      {
        id: "public",
        name: "public desktop",
        path: null,
        folderState: "locate",
      },
    ],
    role: "member",
    repositoryRecovery: "matching-source",
  });
  await settings
    .getByRole("button", { name: "Repair connection for desktop" })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Connect repository folder",
  });
  await dialog.getByRole("button", { name: "Change folder" }).click();
  await expect(dialog.getByRole("status")).toContainText(
    "Matches public desktop",
  );
  await dialog.getByRole("button", { name: "Connect matching source" }).click();
  await expect(dialog).toHaveCount(0);
  expect(
    (await settingsCalls(page)).find(
      ({ args }) => args.action === "connect-source-folder",
    )?.args.input,
  ).toEqual({
    projectId: "one",
    sourceId: "public",
    path: "/Projects/website",
  });
});

test("a member can copy an owner request, recheck, or choose a matching folder", async ({
  page,
}) => {
  await page.addInitScript(() => {
    let writes = 0;
    Object.defineProperty(navigator, "clipboard", {
      value: {
        writeText: async (value: string) => {
          if (++writes === 1) throw new Error("Clipboard unavailable");
          document.documentElement.dataset.clipboard = value;
        },
      },
    });
  });
  const settings = await settingsFixture(page, {
    sourceRows: [desktop],
    role: "member",
    repositoryRecovery: "owner-verification",
  });
  await settings
    .getByRole("button", { name: "Repair connection for desktop" })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Connect repository folder",
  });
  await dialog
    .getByRole("button", { name: "Check folder", exact: true })
    .click();
  await expect(dialog.getByRole("status")).toContainText(
    "Ask a project owner to verify this repository.",
  );
  await expect(
    dialog.getByRole("textbox", { name: "Original GitHub repository" }),
  ).toHaveCount(0);
  const copy = dialog.getByRole("button", { name: "Copy request for owner" });
  await copy.press("Enter");
  await expect(dialog.getByRole("alert")).toContainText(
    "Couldn’t copy the request",
  );
  await expect(copy).toBeFocused();
  await copy.click();
  await expect(dialog.getByRole("status")).toContainText("Request copied.");
  await expect(page.locator("html")).toHaveAttribute(
    "data-clipboard",
    /“desktop”.*“Orka”.*example\/desktop.*Settings → General.*Source folders.*Repair connection/s,
  );
  const repositoryWrites = async () =>
    (await settingsCalls(page)).filter(({ args }) =>
      ["connect-source-folder", "repair-source-folder"].includes(args.action),
    );
  await dialog.getByRole("button", { name: "Check again" }).click();
  await expect(copy).toBeEnabled();
  expect(await repositoryWrites()).toHaveLength(0);
  expect(
    (await settingsCalls(page))
      .filter(({ args }) => args.action === "verify-source-folder")
      .map(({ args }) => args.input.path),
  ).toEqual(["/Projects/desktop", "/Projects/desktop"]);
  await dialog.getByRole("button", { name: "Change folder" }).click();
  await expect(dialog.getByRole("status")).toHaveText("Repository matches.");
  await dialog
    .getByRole("button", { name: "Connect folder", exact: true })
    .click();
  await expect(dialog).toHaveCount(0);
  expect(
    (await repositoryWrites()).map(({ args }) => [
      args.action,
      args.input.path,
    ]),
  ).toEqual([["connect-source-folder", "/Projects/website"]]);
});

for (const role of ["owner", "member"] as const) {
  test(`repository repair from an already connected legacy source for a project ${role}`, async ({
    page,
  }) => {
    const settings = await settingsFixture(page, {
      sourceRows: [{ ...desktop, folderState: "connected" }],
      role,
      repositoryRecovery: "repair",
    });
    const options = settings.getByRole("button", {
      name: "Options for desktop",
      exact: true,
    });
    await options.press("Enter");
    const repair = page.getByRole("menuitem", { name: "Repair connection" });
    if (role === "member") {
      await expect(repair).toHaveCount(0);
      return;
    }
    await repair.press("Enter");
    const dialog = page.getByRole("dialog", {
      name: "Connect repository folder",
    });
    await expect(dialog).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(options).toBeFocused();
    await options.press("Enter");
    await repair.press("Enter");
    await dialog
      .getByRole("button", { name: "Check folder", exact: true })
      .click();
    await dialog
      .getByRole("textbox", { name: "Original GitHub repository" })
      .fill("previous/desktop");
    await dialog
      .getByRole("button", { name: "Check folder", exact: true })
      .click();
    await dialog.getByRole("button", { name: "Repair and connect" }).click();
    await expect(dialog).toHaveCount(0);
    expect(
      (await settingsCalls(page)).find(
        ({ args }) => args.action === "repair-source-folder",
      )?.args.input,
    ).toMatchObject({
      sourceId: desktop.id,
      previousRemote: "previous/desktop",
    });
  });
}

test("checking the stale folder shows the already-connected checkout without prompting", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    sourceRows: [...duplicateSourceRows],
    repositoryRecovery: "reuse-default-connection",
  });
  await settings
    .getByRole("button", { name: "Repair connection for desktop" })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Connect repository folder",
  });
  await expect(
    dialog.getByText("/Projects/desktop", { exact: true }),
  ).toBeVisible();
  await dialog.getByRole("button", { name: "Check folder" }).click();
  await expect(dialog.getByRole("status")).toHaveText(
    "Already connected as public desktop.",
  );
  await expect(
    dialog.getByText("/Projects/website", { exact: true }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("textbox", { name: "Original GitHub repository" }),
  ).toHaveCount(0);
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(dialog).toHaveCount(0);
  expect(
    (await settingsCalls(page)).filter(({ args }) =>
      ["connect-source-folder", "repair-source-folder"].includes(args.action),
    ),
  ).toEqual([]);
});

test("reuses the connected checkout even after an original remote was entered", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    sourceRows: [...duplicateSourceRows],
    repositoryRecovery: "already-connected",
  });
  await settings
    .getByRole("button", { name: "Repair connection for desktop" })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Connect repository folder",
  });
  await dialog.getByRole("button", { name: "Check folder" }).click();
  await dialog
    .getByRole("textbox", { name: "Original GitHub repository" })
    .fill("former/desktop");
  await dialog.getByRole("button", { name: "Change folder" }).click();
  await expect(dialog.getByRole("status")).toHaveText(
    "Already connected as public desktop.",
  );
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(dialog).toHaveCount(0);
  const calls = await settingsCalls(page);
  expect(
    calls.find(({ args }) => args.input?.path === "/Projects/website")?.args
      .input,
  ).toMatchObject({ previousRemote: "former/desktop" });
  expect(
    calls.filter(({ args }) =>
      [
        "connect-source-folder",
        "repair-source-folder",
        "merge-source",
      ].includes(args.action),
    ),
  ).toEqual([]);
});

test("an owner can confirm a merge into the linked source", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    sourceRows: [...duplicateSourceRows],
    repositoryRecovery: "already-connected",
    sourceMerge: true,
    queued: true,
  });
  await settings
    .getByRole("button", { name: "Options for desktop", exact: true })
    .click();
  await page.getByRole("menuitem", { name: "Merge source…" }).click();
  const dialog = page.getByRole("dialog", { name: "Merge source folders?" });
  await expect(dialog).toContainText(
    "History from desktop will appear under public desktop.",
  );
  await expect(dialog).toContainText("Existing access stays the same.");
  expect(
    (await settingsCalls(page)).some(
      ({ args }) => args.action === "merge-source",
    ),
  ).toBe(false);
  await dialog.getByRole("button", { name: "Merge source folders" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(
    settings.getByRole("button", { name: "Options for desktop", exact: true }),
  ).toHaveCount(0);
  await expect(
    settings.getByRole("button", { name: "Options for public desktop" }),
  ).toBeVisible();
  expect(
    (await settingsCalls(page)).find(
      ({ args }) => args.action === "merge-source",
    )?.args.input,
  ).toEqual({
    projectId: "one",
    sourceId: "desktop",
    targetSourceId: "public",
  });
});

for (const role of ["owner", "member"] as const)
  test(`the merge action stays hidden for ${role === "owner" ? "older services" : "members"}`, async ({
    page,
  }) => {
    const settings = await settingsFixture(page, {
      sourceRows: [...duplicateSourceRows],
      repositoryRecovery: "already-connected",
      sourceMerge: role === "member",
      role,
    });
    await settings
      .getByRole("button", { name: "Options for desktop", exact: true })
      .click();
    await expect(
      page.getByRole("menu", { name: "Options for desktop" }),
    ).toBeVisible();
    await expect(
      page.getByRole("menuitem", { name: "Merge source…" }),
    ).toHaveCount(0);
  });

test("a member can connect a folder with a different Git remote with a warning", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    role: "member",
    sourceRows: [{ ...desktop, path: null, folderState: "locate" }],
    repositoryRecovery: "remote-mismatch",
  });
  await settings
    .getByRole("button", { name: "Locate Folder for desktop" })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Connect repository folder",
  });
  await dialog.getByRole("button", { name: "Choose folder" }).click();
  await expect(dialog.getByText("member/fork")).toBeVisible();
  await expect(dialog.getByRole("status")).toContainText(
    "This folder’s Git remote doesn’t match the team’s repository.",
  );
  await dialog.getByRole("button", { name: "Connect anyway" }).click();
  await expect(dialog).toBeHidden();
  await expect(
    settings.getByText("Git remote mismatch (member/fork)"),
  ).toBeVisible();
  expect(
    (await settingsCalls(page))
      .filter(({ args }) => args.action === "connect-source-folder")
      .map(({ args }) => args.input),
  ).toEqual([
    {
      projectId: "one",
      sourceId: "desktop",
      path: "/Projects/website",
      allowRemoteMismatch: true,
    },
  ]);
});

test("owners and admins see a member's Git remote mismatch warning in Members while other members do not", async ({
  page,
}) => {
  const adminSettings = await settingsFixture(page, {
    role: "admin",
    memberRemoteMismatches: true,
  });
  await adminSettings.getByRole("button", { name: "Members" }).click();
  await expect(
    adminSettings.getByText("Git remote mismatch (desktop)"),
  ).toBeVisible();

  const memberSettings = await settingsFixture(page, {
    role: "member",
    memberRemoteMismatches: true,
  });
  await memberSettings.getByRole("button", { name: "Members" }).click();
  await expect(
    memberSettings.getByText("Git remote mismatch (desktop)"),
  ).toBeVisible();
});

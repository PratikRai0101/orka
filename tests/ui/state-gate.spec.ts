import { readFileSync, writeFileSync } from "node:fs";
import { test, expect, type Locator, type Page } from "./support/test.js";
import { settled } from "./fixtures/design-measure.js";
import {
  inboxAgents,
  inboxFixture,
  type InboxFixture,
} from "./fixtures/inbox.js";
import { listsIndexFixture, type ListsScene } from "./fixtures/lists-index.js";
import {
  failHomeSessionTitle,
  metadataLoadingFixture,
} from "./fixtures/metadata-loading.js";
import { resourceLibraryFixture } from "./fixtures/resource-library.js";
import { repositoryConnectionsFixture } from "./fixtures/repository-connections.js";
import { duplicateSourceRows, settingsFixture } from "./fixtures/settings.js";
import {
  skillsIndexFixture,
  type SkillsScene,
} from "./fixtures/skills-index.js";
import { syncAttentionFixture } from "./fixtures/sync-attention.js";

type Kind = "dialog" | "empty" | "error" | "loading" | "menu";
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
const repositoryPanel = (page: Page) =>
  page.getByRole("region", { name: "Project repositories" });
const repositoryDialog = (page: Page) =>
  page.getByRole("dialog", { name: "Connect repository", exact: true });

const connectorConsent = async (page: Page) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await settingsFixture(page, {
    openSettings: false,
    pluginRequestId: "fixture-request",
    pluginFirstConnection: true,
  });
  const dialog = page.getByRole("dialog", { name: "Connect to Orka" });
  await expect(
    dialog.getByRole("button", { name: "Advanced permissions" }),
  ).toBeVisible();
  return dialog;
};

test("automatic sharing waits for the upgraded account to acknowledge file paths", async ({
  page,
}) => {
  await settingsFixture(page, {
    openSettings: false,
    pendingSessionFilesNotice: true,
  });
  const dialog = page.getByRole("dialog", {
    name: "File paths in automatic sharing",
  });
  await expect(dialog.getByText(/project-relative file paths/)).toBeVisible();
  await dialog.getByRole("button", { name: "Later" }).click();
  await expect(dialog).toHaveCount(0);
  const noticePending = () =>
    page.evaluate(
      () =>
        (
          window as Window & {
            settingsState?: { sessionFilesNoticePending: boolean };
          }
        ).settingsState?.sessionFilesNoticePending,
    );
  expect(await noticePending()).toBe(true);
  await page.reload();
  await dialog.getByRole("button", { name: "Got it" }).click();
  await expect(dialog).toHaveCount(0);
  expect(await noticePending()).toBe(false);
});

const states: Record<string, State> = {
  "automatic sharing: session file paths": {
    kind: "dialog",
    trapFocus: true,
    open: async (page) => {
      await settingsFixture(page, {
        openSettings: false,
        pendingSessionFilesNotice: true,
      });
      return page.getByRole("dialog", {
        name: "File paths in automatic sharing",
      });
    },
  },
  "automatic sharing: session file paths save failure": {
    kind: "dialog",
    trapFocus: true,
    open: async (page) => {
      await settingsFixture(page, {
        openSettings: false,
        pendingSessionFilesNotice: true,
        failSessionFilesNotice: true,
      });
      const dialog = page.getByRole("dialog", {
        name: "File paths in automatic sharing",
      });
      await dialog.getByRole("button", { name: "Got it" }).click();
      await expect(dialog.getByRole("alert")).toContainText(
        "Couldn’t save your acknowledgment",
      );
      return dialog;
    },
  },
  "connector: approval": {
    kind: "dialog",
    trapFocus: true,
    open: connectorConsent,
  },
  "connector: light approval": {
    kind: "dialog",
    trapFocus: true,
    open: async (page) => {
      const dialog = await connectorConsent(page);
      await page.emulateMedia({ colorScheme: "light" });
      return dialog;
    },
  },
  "connector: advanced permissions": {
    kind: "dialog",
    opener: (page) =>
      page.getByRole("button", { name: "Advanced permissions" }),
    open: async (page) => {
      const dialog = await connectorConsent(page);
      await dialog
        .getByRole("button", { name: "Advanced permissions" })
        .click();
      return dialog.getByRole("dialog", { name: "Advanced permissions" });
    },
  },
  "inbox: new message": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) => page.getByRole("button", { name: "New message" }),
    open: async (page) => {
      await inboxFixture(page);
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      await page.getByRole("button", { name: "New message" }).click();
      return page.getByRole("dialog", { name: "New message" });
    },
  },
  "inbox: optional message details": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) => page.getByRole("button", { name: "New message" }),
    open: async (page) => {
      await inboxFixture(page);
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      await page.getByRole("button", { name: "New message" }).click();
      const dialog = page.getByRole("dialog", { name: "New message" });
      await dialog.getByText("Author and metadata", { exact: true }).click();
      return dialog;
    },
  },
  "inbox: assign to agent": {
    kind: "menu",
    opener: (page) => page.getByRole("button", { name: "Assign to agent" }),
    open: async (page) => {
      await inboxFixture(page, { assignableAgents: inboxAgents });
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      await page
        .getByRole("button", { name: /^Review the onboarding copy/ })
        .click();
      const picker = page.getByRole("button", { name: "Assign to agent" });
      await picker.focus();
      await picker.press("Enter");
      return page.getByRole("menu", { name: "Assign to agent" });
    },
  },
  "inbox: agent disconnected during assignment": {
    kind: "error",
    open: async (page) => {
      await inboxFixture(page, { assignableAgents: inboxAgents });
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      await page
        .getByRole("button", { name: /^Review the onboarding copy/ })
        .click();
      const picker = page.getByRole("button", { name: "Assign to agent" });
      await picker.click();
      await page.evaluate(() => {
        (
          window as unknown as InboxFixture
        ).inboxState.assignableAgents?.shift();
      });
      await page.getByRole("menuitem", { name: inboxAgents[0].name }).click();
      const error = page
        .getByRole("alert")
        .filter({ hasText: "That agent is no longer available." });
      await expect(error).toBeVisible();
      await picker.click({ trial: true });
      return error;
    },
  },
  "inbox: empty": {
    kind: "empty",
    open: async (page) => {
      await inboxFixture(page, { scene: "empty" });
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      return page.locator(".inbox-content .empty-state");
    },
  },
  "inbox: failed load": {
    kind: "error",
    errorHeading: /Couldn’t load Inbox/,
    open: async (page) => {
      await inboxFixture(page, { scene: "error" });
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      return page.locator(".inbox-content");
    },
  },
  "inbox: loading": {
    kind: "loading",
    open: async (page) => {
      await inboxFixture(page, { scene: "loading" });
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      return page.locator(".inbox-content");
    },
  },
  "inbox: empty thread": {
    kind: "empty",
    open: async (page) => {
      await inboxFixture(page);
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      await page
        .getByRole("button", { name: /^Review the onboarding copy/ })
        .click();
      return page.getByRole("region", { name: "Replies" });
    },
  },
  "inbox: replies loading": {
    kind: "loading",
    open: async (page) => {
      await inboxFixture(page, { replyRead: "loading" });
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      await page
        .getByRole("button", { name: /^Review the onboarding copy/ })
        .click();
      return page.getByRole("region", { name: "Replies" });
    },
  },
  "inbox: replies failed read": {
    kind: "error",
    errorHeading: /^Replies$/,
    open: async (page) => {
      await inboxFixture(page, { replyRead: "error" });
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      await page
        .getByRole("button", { name: /^Review the onboarding copy/ })
        .click();
      return page.getByRole("region", { name: "Replies" });
    },
  },
  "settings: connect local folders": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) => page.getByRole("button", { name: "Add local folders" }),
    open: async (page) => {
      await settingsFixture(page, { repositoryRecovery: "folder-selection" });
      await page.getByRole("button", { name: "Add local folders" }).click();
      return page.getByRole("dialog", { name: "Connect local folders" });
    },
  },
  "settings: repair repository connection": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) =>
      page.getByRole("button", { name: "Repair connection for desktop" }),
    open: async (page) => {
      await settingsFixture(page, {
        repositoryRecovery: "repair",
        sourceRows: [
          {
            id: "desktop",
            name: "desktop",
            path: "/Projects/desktop",
            folderState: "repository-conflict",
            remoteKey: "a".repeat(64),
          },
        ],
      });
      await page
        .getByRole("button", { name: "Repair connection for desktop" })
        .click();
      return page.getByRole("dialog", { name: "Connect repository folder" });
    },
  },
  "settings: reuse an existing repository connection": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) =>
      page.getByRole("button", { name: "Repair connection for desktop" }),
    open: async (page) => {
      await settingsFixture(page, {
        sourceRows: [...duplicateSourceRows],
        repositoryRecovery: "already-connected",
      });
      await page
        .getByRole("button", { name: "Repair connection for desktop" })
        .click();
      const dialog = page.getByRole("dialog", {
        name: "Connect repository folder",
      });
      await dialog.getByRole("button", { name: "Change folder" }).click();
      await expect(dialog.getByRole("status")).toHaveText(
        "Already connected as public desktop.",
      );
      return dialog;
    },
  },
  "settings: merge source folders": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) =>
      page.getByRole("button", { name: "Options for desktop", exact: true }),
    open: async (page) => {
      await settingsFixture(page, {
        sourceRows: [...duplicateSourceRows],
        repositoryRecovery: "already-connected",
        sourceMerge: true,
      });
      await page
        .getByRole("button", { name: "Options for desktop", exact: true })
        .click();
      await page.getByRole("menuitem", { name: "Merge source…" }).click();
      return page.getByRole("dialog", { name: "Merge source folders?" });
    },
  },
  "connect repository: GitHub authorization": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) =>
      repositoryPanel(page).getByRole("button", {
        name: "Connect GitHub",
        exact: true,
      }),
    open: async (page) => {
      await repositoryConnectionsFixture(page, { github: false });
      await repositoryPanel(page)
        .getByRole("button", { name: "Connect GitHub", exact: true })
        .click();
      const dialog = repositoryDialog(page);
      await dialog
        .getByRole("button", { name: "Connect GitHub", exact: true })
        .click();
      await expect(
        dialog.getByText("ABCD-EFGH", { exact: true }),
      ).toBeVisible();
      return dialog;
    },
  },
  "connect repository: workspace location": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) =>
      repositoryPanel(page).getByRole("button", {
        name: "Connect",
        exact: true,
      }),
    open: async (page) => {
      await repositoryConnectionsFixture(page, {
        folderSelections: [`/Projects/${"long-workspace-".repeat(8)}`],
      });
      await repositoryPanel(page)
        .getByRole("button", { name: "Connect", exact: true })
        .click();
      const dialog = repositoryDialog(page);
      await dialog.getByText("Change location", { exact: true }).click();
      await dialog
        .getByRole("button", { name: "Choose folder", exact: true })
        .click();
      await expect(
        dialog.getByText("Clone to", { exact: false }),
      ).toContainText("long-workspace-");
      return dialog;
    },
  },
  "startup: browser needs desktop": {
    kind: "error",
    open: async (page) => {
      await page.goto("/");
      const surface = page.getByRole("main");
      await expect(surface.getByRole("alert")).toContainText(
        "On macOS, run bun run dev:profile",
      );
      await expect(
        surface.getByRole("button", { name: "Try again" }),
      ).toHaveCount(0);
      await expect(
        surface.getByRole("link", { name: "Open the onboarding preview" }),
      ).toHaveAttribute("href", "/onboarding-preview.html");
      return surface;
    },
  },
  "settings: plugin install failed": {
    kind: "error",
    open: async (page) => {
      const settings = await settingsFixture(page, {
        pluginUpdates: {
          status: {
            bundledVersion: "0.3.3",
            hosts: [
              {
                host: "claude",
                status: "not_installed",
                installedVersion: null,
              },
            ],
          },
          installError: true,
        },
      });
      await settings
        .getByRole("button", { name: "Connections", exact: true })
        .click();
      const surface = page.getByRole("region", {
        name: "Orka plugin",
        exact: true,
      });
      await surface
        .getByRole("button", { name: /^Install Orka plugin for/ })
        .click();
      await expect(surface.getByRole("alert")).toHaveText("Couldn’t install");
      await surface
        .getByRole("button", { name: /^Retry install for/ })
        .click({ trial: true });
      return surface;
    },
  },
  "home: session titles unavailable": {
    kind: "error",
    open: async (page) => {
      await metadataLoadingFixture(page);
      await failHomeSessionTitle(page);
      const updates = page.getByRole("region", { name: "Recent Updates" });
      await expect(updates.getByRole("status")).toHaveText(
        "Some session titles are unavailable.",
      );
      const status = updates.locator(".home-updates-status");
      const list = updates.getByRole("list", {
        name: "Recently updated resources",
      });
      await expect(status).toBeVisible();
      await expect(list).toBeVisible();
      await expect(status).not.toHaveCSS(
        "background-color",
        "rgba(0, 0, 0, 0)",
      );
      await expect(status).not.toHaveCSS(
        "background-color",
        await list.evaluate(
          (element) => getComputedStyle(element).backgroundColor,
        ),
      );
      const statusBox = await status.boundingBox();
      const listBox = await list.boundingBox();
      expect(
        listBox!.y - statusBox!.y - statusBox!.height,
      ).toBeGreaterThanOrEqual(12);
      await status
        .getByRole("button", { name: "Retry", exact: true })
        .click({ trial: true });
      return status;
    },
  },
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
  if (state.kind === "dialog" || state.kind === "menu") {
    const kind = state.kind;
    await expect(surface).toHaveAccessibleName(/\S/);
    const box = await surface.boundingBox();
    if (
      !box ||
      box.x < 0 ||
      box.y < 0 ||
      box.x + box.width > viewport.width + 1 ||
      box.y + box.height > viewport.height + 1
    )
      found.push(`${kind} does not fit inside the window`);
    const hasFocus = () =>
      surface.evaluate((node) => node.contains(document.activeElement));
    if (!(await hasFocus())) found.push(`focus is not inside the ${kind}`);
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
    if (!closed) found.push(`Escape does not close the ${kind}`);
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
        found.push(`focus does not return to what opened the ${kind}`);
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

test.beforeEach(async ({ page }) => {
  // The development annotation toolbar can move its shadow-DOM controls into a dialog.
  await page.route("**/src/components/dev/annotation-tools.tsx*", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: "export default function AnnotationTools() {return null}",
    }),
  );
});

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
        "This state regressed: it renders a value outside the design system or lost a behavior it had.",
      ).toEqual([]);
    });

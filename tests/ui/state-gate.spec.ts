import { readFileSync, writeFileSync } from "node:fs";
import { test, expect, type Locator, type Page } from "./support/test.js";
import { settled } from "./fixtures/design-measure.js";
import { detailGalleryFixture } from "./fixtures/detail-gallery.js";
import {
  inboxAgents,
  inboxChart,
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
import { open as reviewsScene } from "./fixtures/reviews-scene.js";
import {
  coveringSource,
  duplicateSourceRows,
  settingsFixture,
} from "./fixtures/settings.js";
import {
  skillFixture,
  type SkillFixtureOptions,
} from "./fixtures/skill-detail.js";
import {
  skillsIndexFixture,
  type SkillsScene,
} from "./fixtures/skills-index.js";
import { syncAttentionFixture } from "./fixtures/sync-attention.js";
import {
  connectionRevertFixture,
  revertScene,
  type RevertService,
} from "./fixtures/connection-reverts.js";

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
const handoffSession = (page: Page) =>
  page.getByRole("button", { name: "Private session notes", exact: true });
const syncStatus = (page: Page) =>
  page.getByRole("button", { name: /^Needs you/ });
const projectPicker = (page: Page) =>
  page.getByRole("combobox", { name: "Select project" });
const repositoryPanel = (page: Page) =>
  page.getByRole("region", { name: "Project repositories" });
const reviewRoles = (page: Page) =>
  page.getByRole("button", { name: "Review roles", exact: true });
const inviteMember = (page: Page) =>
  page.getByRole("button", { name: "Invite member", exact: true });
const repositoryDialog = (page: Page) =>
  page.getByRole("dialog", { name: "Connect repository", exact: true });
const consumerNotice =
  "You’re a consumer in this project. You can read and post in the Inbox, but not publish.";

const reviewLocalEdits = (page: Page) =>
  page.getByRole("button", { name: "Review local edits", exact: true });
const instructionUpdate = (page: Page) =>
  page.getByRole("button", { name: "AGENTS.md", exact: true });
async function openInstructionUpdate(page: Page, state: "pending" | "failed") {
  await reviewsScene(page, { instructionUpdate: state });
  await page.getByRole("button", { name: "Reviews", exact: true }).click();
  await instructionUpdate(page).click();
  return page.getByRole("dialog", { name: "Review local update" });
}
const skillReview = async (page: Page, options: SkillFixtureOptions) => {
  await skillFixture(page, {
    role: "member",
    installation: "modified",
    draft: "local",
    ...options,
  });
  await reviewLocalEdits(page).click();
  const dialog = page.getByRole("dialog", { name: "Review local edits" });
  await expect(dialog.locator(".review-footer")).toBeVisible();
  // The diff draws after "Loading changes…" goes, once highlighting loads.
  // Its height brings in the scroll fade, so audits wait for it.
  await expect(
    dialog.locator("diffs-container [data-diff]").first(),
  ).toBeVisible();
  await expect(dialog.getByText("Loading changes…")).toHaveCount(0);
  return dialog;
};
const refusedSkillReview = async (page: Page) => {
  const dialog = await skillReview(page, {
    access: "suggest",
    submitFailure: "consumer",
  });
  await dialog.getByRole("button", { name: "Send for approval" }).click();
  await expect(dialog.locator(".review-footer").getByRole("status")).toHaveText(
    consumerNotice,
  );
  return dialog;
};

const queuedUploads = {
  plan: { title: "Release checklist", text: "Queued milestone" },
  memory: { title: "Release notes", text: "rollback steps" },
};
const queuedUpload = (resourceId: keyof typeof queuedUploads) => (page: Page) =>
  page.locator(`button[data-resource-id="${resourceId}"]`);
async function reviewQueuedUpload(
  page: Page,
  resourceId: keyof typeof queuedUploads,
  { consumer = false, failed = false } = {},
) {
  await syncAttentionFixture(
    page,
    resourceId === "plan"
      ? { planUploadReview: true, consumer }
      : { memoryUploadReview: "held", consumer },
  );
  await page.goto("/");
  if (failed)
    await page.evaluate(() => {
      window.attentionFixture.failUploadPreview = true;
    });
  await page.locator(".workspace-header .sync-status").click();
  const { title, text } = queuedUploads[resourceId];
  await page
    .getByRole("dialog", { name: "Sync status and notifications" })
    .getByRole("button", { name: `Review ${title}`, exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Review queued upload",
    exact: true,
  });
  if (failed)
    await expect(dialog.getByRole("alert")).toContainText(
      "A sync or project operation is in progress.",
    );
  else await expect(dialog).toContainText(text);
  return dialog;
}

async function conflictPanel(
  page: Page,
  kind: "memory" | "session",
  consumer = false,
) {
  const view = await detailGalleryFixture(page, {
    kind,
    conflict: true,
    consumer,
  });
  const panel = view.locator(".conflict");
  await expect(panel).toBeVisible();
  if (consumer) await expect(panel).toContainText(consumerNotice);
  return panel;
}

const openInboxChart = async (page: Page, imageRead?: "error" | "loading") => {
  await inboxFixture(page, { sampleImage: true, imageRead });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();
};
const viewInboxChart = (page: Page) =>
  page.getByRole("button", { name: `Preview image: ${inboxChart.name}` });
const inboxChartPreview = async (page: Page) => {
  await openInboxChart(page);
  await viewInboxChart(page).click();
  return page.getByRole("dialog", { name: inboxChart.name });
};

const connectionChanges = (page: Page) =>
  page.getByRole("region", {
    name: "Changes from cloud connections",
    exact: true,
  });
const revertCursor = (page: Page) =>
  connectionChanges(page)
    .getByRole("listitem")
    .filter({ hasText: "Orka, Website" })
    .getByRole("button", { name: "Revert changes…" });
const connectionReview = (page: Page) =>
  page.getByRole("dialog", { name: "Revert connection changes" });
async function openConnectionChanges(
  page: Page,
  service: RevertService,
  section: "Connections" | "Members" = "Connections",
) {
  await connectionRevertFixture(page, service);
  const settings = await settingsFixture(page);
  await settings.getByRole("button", { name: section, exact: true }).click();
  return connectionChanges(page);
}
async function reviewConnectionChanges(page: Page, service = revertScene()) {
  await openConnectionChanges(page, service);
  await revertCursor(page).click();
  const dialog = connectionReview(page);
  await expect(dialog.getByRole("status")).toContainText("can be reverted");
  return dialog;
}
/** The same Settings page on a service without connection reverts. */
async function settingsWithoutReverts(
  page: Page,
  section: "Connections" | "Members" = "Connections",
) {
  const settings = await settingsFixture(page);
  await settings.getByRole("button", { name: section, exact: true }).click();
  await expect(
    section === "Connections"
      ? settings.getByRole("heading", { name: "Connect or reconnect" })
      : settings.getByText("Jamie Rivera").first(),
  ).toBeVisible();
  return settings;
}
async function confirmConnectionRevert(page: Page, service = revertScene()) {
  const dialog = await reviewConnectionChanges(page, service);
  await dialog.getByRole("button", { name: "Revert 5 changes…" }).click();
  await expect(
    dialog.getByRole("heading", { name: "Confirm revert" }),
  ).toBeFocused();
  return dialog;
}

const connectorConsent = async (page: Page) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await settingsFixture(page, {
    openSettings: false,
    pluginRequestId: "fixture-request",
    pluginFirstConnection: true,
  });
  const dialog = page.getByRole("dialog", { name: "Connect to Thencee" });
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
  "browser handoff: service needs an update": {
    kind: "error",
    open: async (page) => {
      await resourceLibraryFixture(page, {
        browserHandoffs: true,
        antigravitySession: true,
      });
      await page.evaluate(() => {
        const host = window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (
              command: string,
              args?: Record<string, unknown>,
            ) => Promise<unknown>;
          };
        };
        const original = host.__TAURI_INTERNALS__.invoke;
        host.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
          if (command === "handoff_candidates")
            return {
              session: {
                id: args.sessionId,
                title: "Fixture conversation",
                source: "antigravity",
                messageCount: 2,
                toolCallCount: 0,
              },
              sessionSnapshot: {
                snapshotHash: "candidate-hash",
                title: "Fixture conversation",
              },
              memories: [],
            };
          if (command === "create_handoff")
            throw {
              kind: "general",
              message:
                "This Thencee service doesn’t support browser handoffs from Antigravity sessions yet. Update the service and try again.",
              preserveRequestId: false,
            };
          return original(command, args);
        };
      });
      await page.getByRole("button", { name: /^Sessions/ }).click();
      await page
        .getByRole("table")
        .locator("tbody tr")
        .filter({
          has: page.getByRole("button", {
            name: "Fixture conversation",
            exact: true,
          }),
        })
        .click({ button: "right", position: { x: 8, y: 8 } });
      await page
        .getByRole("menuitem", { name: "Share handoff link…", exact: true })
        .click();
      const dialog = page.getByRole("dialog", { name: "Share handoff link" });
      await dialog.getByRole("button", { name: "Create handoff link" }).click();
      await expect(dialog.getByRole("alert")).toContainText(
        "Update the service and try again.",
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
  "connector: connection approved": {
    kind: "dialog",
    trapFocus: true,
    open: async (page) => {
      const dialog = await connectorConsent(page);
      await dialog.getByRole("button", { name: "Allow connection" }).click();
      const confirmation = page.getByRole("dialog", {
        name: "Connection approved",
      });
      await expect(
        confirmation.getByRole("button", { name: "Done" }),
      ).toBeFocused();
      return confirmation;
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
  "inbox: reply send failure": {
    kind: "error",
    open: async (page) => {
      await inboxFixture(page, { failReplyOnce: true });
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      await page
        .getByRole("button", { name: /^Review the onboarding copy/ })
        .click();
      const input = page.getByRole("textbox", { name: "Write a reply" });
      await expect(input).toBeEditable();
      await input.fill("The first pass is ready.");
      await input.press("Enter");
      const form = page.locator(".inbox-reply-form");
      await expect(form.getByRole("alert")).toBeVisible();
      await expect(input).toBeFocused();
      await form
        .getByRole("button", { name: "Retry reply" })
        .click({ trial: true });
      return form;
    },
  },
  "inbox: fitted image preview": {
    kind: "dialog",
    opener: viewInboxChart,
    trapFocus: true,
    open: inboxChartPreview,
  },
  "inbox: actual-size image preview": {
    kind: "dialog",
    opener: viewInboxChart,
    trapFocus: true,
    open: async (page) => {
      const preview = await inboxChartPreview(page);
      await preview.getByRole("button", { name: "Actual size" }).click();
      return preview;
    },
  },
  "inbox: image loading": {
    kind: "loading",
    open: async (page) => {
      await openInboxChart(page, "loading");
      return page.getByRole("list", { name: "Image attachments" });
    },
  },
  "inbox: image unavailable": {
    kind: "error",
    open: async (page) => {
      await openInboxChart(page, "error");
      return page.getByText(`Image unavailable: ${inboxChart.name}`);
    },
  },
  "inbox: image exceeds upload limit": {
    kind: "error",
    open: async (page) => {
      await inboxFixture(page, { imagesSupported: true });
      await page.getByRole("button", { name: "Inbox", exact: true }).click();
      await page.getByRole("button", { name: "New message" }).click();
      const composer = page.getByRole("dialog", { name: "New message" });
      await composer.locator('input[type="file"]').setInputFiles({
        name: "too-big.png",
        mimeType: "image/png",
        buffer: Buffer.alloc(768 * 1024 + 1),
      });
      await expect(
        composer.getByRole("button", { name: "Attach images" }),
      ).toBeEnabled();
      return composer.getByRole("alert");
    },
  },
  "settings: connect local folders": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) => page.getByRole("button", { name: "Add local folders" }),
    open: async (page) => {
      await settingsFixture(page, {
        repositoryRecovery: "folder-overlap",
        sourceRows: [coveringSource],
      });
      await page.getByRole("button", { name: "Add local folders" }).click();
      const dialog = page.getByRole("dialog", {
        name: "Connect local folders",
      });
      await dialog.getByRole("button", { name: "Scan parent folder" }).click();
      await dialog.getByRole("checkbox", { name: /^notes-app/ }).click();
      await expect(
        dialog.getByRole("checkbox", { name: /^notes-app/ }),
      ).toBeDisabled();
      return dialog;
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
  "settings: a repository needs an owner to verify it": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) =>
      page.getByRole("button", { name: "Repair connection for desktop" }),
    open: async (page) => {
      const settings = await settingsFixture(page, {
        repositoryRecovery: "owner-verification",
        role: "member",
        sourceRows: [duplicateSourceRows[0]],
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
      await expect(
        dialog.getByRole("button", { name: "Copy request for owner" }),
      ).toBeEnabled();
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
  "settings: review knowledge roles": {
    kind: "dialog",
    trapFocus: true,
    opener: reviewRoles,
    open: async (page) => {
      const settings = await settingsFixture(page, {
        knowledgeRoles: "unconverted",
        long: true,
        manySeats: true,
        pendingInvites: [
          {
            email: "invited-without-a-role@example.com",
            expiresAt: "2026-11-14T12:00:00Z",
          },
        ],
      });
      await settings
        .getByRole("button", { name: "Permissions", exact: true })
        .click();
      await reviewRoles(page).click();
      return page.getByRole("dialog", { name: "Review roles" });
    },
  },
  "settings: review knowledge roles after a change": {
    kind: "dialog",
    trapFocus: true,
    opener: reviewRoles,
    open: async (page) => {
      const settings = await settingsFixture(page, {
        knowledgeRoles: "unconverted",
        policyFailure: "conflict",
      });
      await settings
        .getByRole("button", { name: "Permissions", exact: true })
        .click();
      await reviewRoles(page).click();
      const dialog = page.getByRole("dialog", { name: "Review roles" });
      await dialog.getByRole("checkbox").check();
      await dialog.getByRole("button", { name: "Confirm roles" }).click();
      await expect(dialog.getByRole("alert")).toContainText(
        "Members or permissions changed.",
      );
      return dialog;
    },
  },
  "settings: review knowledge roles after a lost confirmation": {
    kind: "dialog",
    trapFocus: true,
    opener: reviewRoles,
    open: async (page) => {
      const settings = await settingsFixture(page, {
        knowledgeRoles: "unconverted",
        policyFailure: "drop",
        operationCheck: "offline",
      });
      await settings
        .getByRole("button", { name: "Permissions", exact: true })
        .click();
      await reviewRoles(page).click();
      const dialog = page.getByRole("dialog", { name: "Review roles" });
      await dialog.getByRole("checkbox").check();
      await dialog.getByRole("button", { name: "Confirm roles" }).click();
      await expect(
        dialog.getByRole("combobox", { name: "Role for Jamie Rivera" }),
      ).toBeDisabled();
      return dialog;
    },
  },
  "settings: review knowledge roles offline": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) =>
      page.getByRole("heading", { name: "Permissions", exact: true }),
    open: async (page) => {
      const settings = await settingsFixture(page, {
        knowledgeRoles: "unconverted",
        long: true,
        manySeats: true,
      });
      await settings
        .getByRole("button", { name: "Permissions", exact: true })
        .click();
      await reviewRoles(page).click();
      const dialog = page.getByRole("dialog", { name: "Review roles" });
      await dialog.getByRole("checkbox").check();
      await page.evaluate(() => {
        (
          window as unknown as { settingsState: { sync: { online: boolean } } }
        ).settingsState.sync.online = false;
      });
      await expect(
        dialog.getByText("You’re offline. Reconnect to confirm roles."),
      ).toBeVisible({ timeout: 10000 });
      return dialog;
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
        name: "Thencee plugin",
        exact: true,
      });
      await surface
        .getByRole("button", { name: /^Install Thencee plugin for/ })
        .click();
      await expect(surface.getByRole("alert")).toHaveText("Couldn’t install");
      await surface
        .getByRole("button", { name: /^Retry install for/ })
        .click({ trial: true });
      return surface;
    },
  },
  "settings: OpenCode install failed with a reason": {
    kind: "error",
    open: async (page) => {
      const message =
        "Couldn’t create the folder ~/.config/opencode/skills/orka-share-selected. Check that you can change ~/.config/opencode/skills, then try again.";
      const settings = await settingsFixture(page, {
        pluginUpdates: {
          status: {
            bundledVersion: "0.3.3",
            hosts: [
              {
                host: "opencode",
                status: "not_installed",
                installedVersion: null,
              },
            ],
          },
          installError: { message },
        },
      });
      await settings
        .getByRole("button", { name: "Connections", exact: true })
        .click();
      const surface = page.getByRole("region", {
        name: "Thencee plugin",
        exact: true,
      });
      await surface
        .getByRole("button", {
          name: "Install Thencee plugin for OpenCode",
          exact: true,
        })
        .click();
      await expect(surface.getByRole("alert")).toHaveText(message);
      await surface
        .getByRole("button", {
          name: "Retry install for OpenCode",
          exact: true,
        })
        .click({ trial: true });
      return surface;
    },
  },
  "settings: plugin removal failed": {
    kind: "error",
    open: async (page) => {
      const settings = await settingsFixture(page, {
        pluginUpdates: {
          status: {
            bundledVersion: "0.3.3",
            hosts: [
              {
                host: "opencode",
                status: "up_to_date",
                installedVersion: "0.3.3",
                removable: true,
              },
            ],
          },
          removeError: true,
        },
      });
      await settings
        .getByRole("button", { name: "Connections", exact: true })
        .click();
      const surface = page.getByRole("region", {
        name: "Thencee plugin",
        exact: true,
      });
      const remove = surface.getByRole("button", {
        name: "Remove Thencee plugin from OpenCode",
        exact: true,
      });
      await remove.click();
      await expect(surface.getByRole("alert")).toHaveText(
        "Couldn’t remove the Thencee plugin from OpenCode.",
      );
      await remove.click({ trial: true });
      return surface;
    },
  },
  "settings: assistant sign-out failed": {
    kind: "error",
    open: async (page) => {
      const settings = await settingsFixture(page, {
        pluginUpdates: {
          status: {
            bundledVersion: "0.3.3",
            hosts: [
              {
                host: "codex",
                status: "up_to_date",
                installedVersion: "0.3.3",
                transport: "hosted",
              },
              {
                host: "antigravity",
                status: "up_to_date",
                installedVersion: "0.3.3",
                transport: "hosted",
              },
            ],
            signOuts: ["codex", "antigravity"],
          },
        },
      });
      await settings
        .getByRole("button", { name: "Connections", exact: true })
        .click();
      const surface = page.getByRole("region", {
        name: "Thencee plugin",
        exact: true,
      });
      await expect(surface.getByRole("status")).toHaveText([
        "Couldn’t sign Codex out of Thencee. Sign out with codex mcp logout orka.",
        "Sign out of Thencee in Antigravity from MCP Servers → Sign Out.",
      ]);
      await surface
        .getByRole("button", {
          name: "Done signing Codex out of Thencee",
          exact: true,
        })
        .click({ trial: true });
      return surface;
    },
  },
  "settings: no hosted connections": {
    kind: "empty",
    open: async (page) => {
      const settings = await settingsFixture(page, { hostedConnections: {} });
      await settings
        .getByRole("button", { name: "Connections", exact: true })
        .click();
      const surface = page.getByRole("region", {
        name: "Hosted connections for morgan@example.com",
        exact: true,
      });
      await expect(surface).toContainText("No assistants have signed in yet.");
      return surface;
    },
  },
  "settings: hosted connections check failed": {
    kind: "error",
    open: async (page) => {
      const settings = await settingsFixture(page, {
        hostedConnections: { error: "Service unavailable. Try again." },
      });
      await settings
        .getByRole("button", { name: "Connections", exact: true })
        .click();
      const surface = page.getByRole("region", {
        name: "Hosted connections for morgan@example.com",
        exact: true,
      });
      await expect(surface.getByRole("alert")).toHaveText(
        "Couldn’t check hosted connections: Service unavailable. Try again. Retry",
      );
      await surface
        .getByRole("button", { name: "Retry", exact: true })
        .click({ trial: true });
      return surface;
    },
  },
  "settings: Antigravity install failed with a reason": {
    kind: "error",
    open: async (page) => {
      const message =
        "Antigravity already has a plugin at ~/.gemini/config/plugins/orka that Thencee didn’t install. Move it away, then try again.";
      const settings = await settingsFixture(page, {
        pluginUpdates: {
          status: {
            bundledVersion: "0.3.3",
            hosts: [
              {
                host: "antigravity",
                status: "not_installed",
                installedVersion: null,
              },
            ],
          },
          installError: { message },
        },
      });
      await settings
        .getByRole("button", { name: "Connections", exact: true })
        .click();
      const surface = page.getByRole("region", {
        name: "Thencee plugin",
        exact: true,
      });
      await surface
        .getByRole("button", {
          name: "Install Thencee plugin for Antigravity",
          exact: true,
        })
        .click();
      await expect(surface.getByRole("alert")).toHaveText(message);
      await surface
        .getByRole("button", {
          name: "Retry install for Antigravity",
          exact: true,
        })
        .click({ trial: true });
      return surface;
    },
  },
  "settings: Antigravity removal failed with a reason": {
    kind: "error",
    open: async (page) => {
      const reason =
        "Thencee won’t delete files in ~/.gemini/config/plugins/orka/skills, because it’s a link or a file, not a folder. Move it away, then try again.";
      const settings = await settingsFixture(page, {
        pluginUpdates: {
          status: {
            bundledVersion: "0.3.3",
            hosts: [
              {
                host: "antigravity",
                status: "not_found",
                installedVersion: "0.3.3",
                removable: true,
              },
            ],
          },
          removeError: reason,
        },
      });
      await settings
        .getByRole("button", { name: "Connections", exact: true })
        .click();
      const surface = page.getByRole("region", {
        name: "Thencee plugin",
        exact: true,
      });
      const remove = surface.getByRole("button", {
        name: "Remove Thencee plugin from Antigravity",
        exact: true,
      });
      await remove.click();
      await expect(surface.getByRole("alert")).toHaveText(reason);
      await remove.click({ trial: true });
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
  "save as Only me: preview": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) => actions(page, "Private session notes"),
    open: async (page) => {
      await resourceLibraryFixture(page, { privateCloud: true });
      await page.getByRole("button", { name: /^Sessions/ }).click();
      await actions(page, "Private session notes").click();
      await page.getByRole("menuitem", { name: "Save as Only me…" }).click();
      const dialog = page.getByRole("dialog", { name: "Save as Only me" });
      await expect(dialog.getByText(/before compression/)).toBeVisible();
      return dialog;
    },
  },
  "save as Only me: OpenCode session": {
    kind: "dialog",
    trapFocus: true,
    opener: (page) => actions(page, "Private OpenCode session"),
    open: async (page) => {
      await resourceLibraryFixture(page, {
        privateCloud: true,
        openCodeSession: true,
      });
      await page.getByRole("button", { name: /^Sessions/ }).click();
      await actions(page, "Private OpenCode session").click();
      await page
        .getByRole("menuitem", { name: "Save as Only me…", exact: true })
        .click();
      const dialog = page.getByRole("dialog", { name: "Save as Only me" });
      await expect(
        dialog.getByText(
          "Copies don’t include tool calls from OpenCode sessions.",
        ),
      ).toBeVisible();
      return dialog;
    },
  },
  "save as Only me: service needs an update": {
    kind: "error",
    open: async (page) => {
      await resourceLibraryFixture(page, {
        privateCloud: true,
        privateCloudOutdated: true,
        openCodeSession: true,
      });
      await page.getByRole("button", { name: /^Sessions/ }).click();
      await actions(page, "Private OpenCode session").click();
      await page
        .getByRole("menuitem", { name: "Save as Only me…", exact: true })
        .click();
      const dialog = page.getByRole("dialog", { name: "Save as Only me" });
      await expect(dialog.getByRole("alert")).toContainText(
        "Update the service and try again.",
      );
      return dialog;
    },
  },
  "save as Only me: save failed": {
    kind: "error",
    open: async (page) => {
      await resourceLibraryFixture(page, {
        privateCloud: true,
        privateCloudSaveFails: true,
      });
      await page.getByRole("button", { name: /^Sessions/ }).click();
      await actions(page, "Private session notes").click();
      await page
        .getByRole("menuitem", { name: "Save as Only me…", exact: true })
        .click();
      const dialog = page.getByRole("dialog", { name: "Save as Only me" });
      await dialog
        .getByRole("button", { name: "Save as Only me", exact: true })
        .click();
      await expect(dialog.getByRole("alert")).toContainText(
        "Review the updated copy before saving.",
      );
      return dialog;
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
  "add global skills: empty scan": {
    kind: "dialog",
    opener: addSkills,
    open: async (page) => {
      await skills(page, { scan: "empty" });
      await addSkills(page).click();
      const dialog = page.getByRole("dialog", { name: "Add global skills" });
      await expect(
        dialog.getByText("No global skills found on this Mac."),
      ).toBeVisible();
      return dialog;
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
      await page.evaluate(() => {
        const fixture = window.attentionFixture;
        fixture.state = {
          ...fixture.state,
          errors: [
            ...fixture.state.errors,
            {
              source:
                "one:only-me-skill:6f1c2b9e-8d4a-5e3f-9b7c-2a1d0e4f5c6b:deploy-notarized-release-builds-and-publish-the-changelog",
              error: "Thencee couldn’t install this Only me skill on this Mac.",
            },
          ],
          onlyMeHeld: [
            {
              projectId: "one",
              id: "0b8e7c3a-5d2f-5a41-8c6e-9f3b1d7a2e4c",
              title:
                "staple-notarization-tickets-before-uploading-release-builds",
              installed: false,
            },
          ],
        };
      });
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

function disableAnnotationTools(page: Page) {
  // The development annotation toolbar can move its shadow-DOM controls into a dialog.
  return page.route("**/src/components/dev/annotation-tools.tsx*", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: "export default function AnnotationTools() {return null}",
    }),
  );
}

test.beforeEach(({ page }) => disableAnnotationTools(page));

async function openBrowserHandoff(
  page: Page,
  supportsProjects: boolean,
  knowledgeRole?: "consumer",
) {
  await resourceLibraryFixture(page, {
    browserHandoffs: true,
    browserHandoffProjects: supportsProjects,
    knowledgeRole,
  });
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("row")
    .filter({ has: handoffSession(page) })
    .click({ button: "right", position: { x: 8, y: 8 } });
  await page
    .getByRole("menuitem", { name: "Share handoff link…", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Share handoff link" });
  await expect(
    dialog.getByRole("button", { name: "Create handoff link" }),
  ).toBeEnabled();
  return dialog;
}

const restrictHandoff = (dialog: Locator) =>
  dialog.getByRole("switch", { name: "Restrict to project members" });
const projectHandoffState: State = {
  kind: "dialog",
  trapFocus: true,
  opener: handoffSession,
  open: async (page) => {
    const dialog = await openBrowserHandoff(page, true);
    const restriction = restrictHandoff(dialog);
    await restriction.focus();
    await page.keyboard.press("Space");
    await expect(restriction).toBeChecked();
    await expect(
      dialog.getByText(/This handoff requires project membership/),
    ).toBeInViewport();
    return dialog;
  },
};

async function settledAudit(page: Page) {
  await page.evaluate(() => document.fonts.ready);
  await page.mouse.move(0, 0);
  return settled(page);
}

const consumerHandoffState: State = {
  kind: "dialog",
  trapFocus: true,
  opener: handoffSession,
  open: async (page) => {
    const dialog = await openBrowserHandoff(page, true, "consumer");
    await expect(restrictHandoff(dialog)).toBeDisabled();
    return dialog;
  },
};
const consumerHandoffRefusal =
  "You’re a consumer in this project. You can share an unlisted link, but not add a handoff to the project.";
// The person became a consumer after the dialog opened, so the service
// refuses the project handoff.
const refusedHandoffState: State = {
  kind: "dialog",
  trapFocus: true,
  opener: handoffSession,
  open: async (page) => {
    const dialog = await projectHandoffState.open(page);
    await page.evaluate((message) => {
      const host = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (command: string, args?: unknown) => Promise<unknown>;
        };
      };
      const invoke = host.__TAURI_INTERNALS__.invoke;
      host.__TAURI_INTERNALS__.invoke = async (command, args) => {
        if (command === "create_handoff")
          throw { kind: "general", message, preserveRequestId: false };
        return invoke(command, args);
      };
    }, consumerHandoffRefusal);
    await dialog.getByRole("button", { name: "Create handoff link" }).click();
    await expect(dialog.getByRole("alert")).toHaveText(consumerHandoffRefusal);
    await expect(restrictHandoff(dialog)).toBeDisabled();
    await expect(restrictHandoff(dialog)).not.toBeChecked();
    return dialog;
  },
};

async function openInvite(page: Page, knowledgeRoles: boolean) {
  const settings = await settingsFixture(page, {
    emailInvites: true,
    ...(knowledgeRoles && { knowledgeRoles: "converted" as const }),
  });
  await settings.getByRole("button", { name: "Members", exact: true }).click();
  await inviteMember(page).click();
  const dialog = page.getByRole("dialog", { name: "Invite member" });
  await expect(dialog.getByLabel("Email address")).toBeFocused();
  return dialog;
}
const inviteRoleState: State = {
  kind: "dialog",
  trapFocus: true,
  opener: inviteMember,
  open: async (page) => {
    const dialog = await openInvite(page, true);
    await expect(
      dialog.getByRole("combobox", { name: "Role", exact: true }),
    ).toHaveText("Choose a role");
    return dialog;
  },
};

// These states add to a dialog that predates the state gate, so they may not
// render anything the same dialog doesn't render today.
/** Permissions after this Owner confirms roles for 16 people. */
const confirmRoles = async (
  page: Page,
  options: Parameters<typeof settingsFixture>[1] = {},
  before?: (page: Page) => Promise<unknown>,
) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles: "unconverted",
    long: true,
    manySeats: true,
    ...options,
  });
  await settings
    .getByRole("button", { name: "Permissions", exact: true })
    .click();
  await reviewRoles(page).click();
  const dialog = page.getByRole("dialog", { name: "Review roles" });
  await dialog.getByRole("checkbox").check();
  await before?.(page);
  await dialog.getByRole("button", { name: "Confirm roles" }).click();
  await expect(dialog).toHaveCount(0);
  const notice = settings.locator(".settings-page-status");
  await expect(notice).not.toBeEmpty();
  return notice;
};
const permissionsPage = async (
  page: Page,
  knowledgeRoles: "unconverted" | "converted",
) => {
  const settings = await settingsFixture(page, {
    knowledgeRoles,
    long: true,
    manySeats: true,
  });
  await settings
    .getByRole("button", { name: "Permissions", exact: true })
    .click();
  return settings;
};

const reviewSavedLearning = (page: Page) =>
  page.getByRole("button", { name: "Saved learning", exact: true });
async function openSavedLearningReview(page: Page, canPublish = false) {
  const { draft, open } = await import("./fixtures/reviews-scene.js");
  await open(page, {
    role: "member",
    canPublish,
    drafts: [draft("d1", "Saved learning", "local")],
  });
  await page.getByRole("button", { name: "Reviews", exact: true }).click();
  await reviewSavedLearning(page).click();
  return page.getByRole("dialog", { name: "Review changes", exact: true });
}

const recentUploads = async (page: Page, receipts: "recent" | "empty") => {
  await syncAttentionFixture(page, { receipts });
  await page.goto("/");
  await syncStatus(page).click();
  const dialog = page.getByRole("dialog", {
    name: "Sync status and notifications",
  });
  await dialog.getByRole("tab", { name: "Recent", exact: true }).click();
  return dialog;
};

const sessionLauncher = (page: Page) =>
  page.getByRole("button", { name: "Choose how to open session" });
async function openSessionLauncher(page: Page, failed = false) {
  await detailGalleryFixture(page, {
    kind: "session",
    launch: failed ? "error" : undefined,
  });
  await sessionLauncher(page).click();
  const menu = page.getByRole("menu", { name: "Open session" });
  await expect(menu.locator(".session-launcher-skeleton")).toHaveCount(0);
  return menu;
}

const referencedStates: [string, (page: Page) => Promise<Locator>, State][] = [
  [
    "instruction update: preparing the review",
    async (page) => {
      const dialog = await openInstructionUpdate(page, "failed");
      await expect(dialog.getByRole("alert")).toContainText(
        "Could not prepare the comparison",
      );
      return dialog;
    },
    {
      kind: "dialog",
      trapFocus: true,
      opener: instructionUpdate,
      open: async (page) => {
        const dialog = await openInstructionUpdate(page, "pending");
        await expect(dialog.getByRole("status")).toHaveText("Loading update…");
        const loading = dialog.locator(".loading-region");
        await expect(loading).toHaveAttribute("aria-busy", "true");
        const bar = loading.locator("[skullet-rect]").first();
        await expect(bar).toBeVisible();
        expect(
          await bar.evaluate((element) => element.getAnimations()),
        ).toEqual([]);
        await expect(
          dialog.getByRole("button", { name: "Cancel" }),
        ).toBeEnabled();
        return dialog;
      },
    },
  ],
  [
    "session launcher: app discovery failed",
    (page) => openSessionLauncher(page),
    {
      kind: "menu",
      opener: sessionLauncher,
      open: async (page) => {
        const menu = await openSessionLauncher(page, true);
        await expect(menu.getByRole("alert")).toHaveText(
          "Couldn’t check compatible apps.",
        );
        await page.keyboard.press("Home");
        await expect(
          menu.getByRole("menuitem", { name: "Retry checking apps" }),
        ).toBeFocused();
        return menu;
      },
    },
  ],
  [
    "sessions: partial discovery",
    async (page) => {
      await listsIndexFixture(page, { sessions: 3 });
      await page.getByRole("button", { name: /^Sessions/ }).click();
      const table = page.getByRole("table");
      await expect(table).toBeVisible();
      return table;
    },
    {
      kind: "error",
      open: async (page) => {
        await listsIndexFixture(page, { sessions: 3, discovery: "failed" });
        await page.getByRole("button", { name: /^Sessions/ }).click();
        const banner = page.locator(".resource-discovery-status");
        await expect(banner.getByRole("alert")).toHaveText(
          "Some local sessions couldn’t be read",
        );
        const details = banner.getByText("Details", { exact: true });
        await details.focus();
        await expect(details).toBeFocused();
        return banner;
      },
    },
  ],
  [
    "settings: connection changes preview",
    (page) => settingsWithoutReverts(page),
    {
      kind: "dialog",
      trapFocus: true,
      opener: revertCursor,
      open: (page) => reviewConnectionChanges(page),
    },
  ],
  [
    "settings: connection changes confirm",
    (page) => settingsWithoutReverts(page),
    {
      kind: "dialog",
      trapFocus: true,
      opener: revertCursor,
      open: (page) => confirmConnectionRevert(page),
    },
  ],
  [
    "settings: connection changes revert unconfirmed",
    (page) => settingsWithoutReverts(page),
    {
      kind: "dialog",
      trapFocus: true,
      opener: revertCursor,
      open: async (page) => {
        const dialog = await confirmConnectionRevert(
          page,
          revertScene({ loseFirstApply: true }),
        );
        await dialog
          .getByRole("button", { name: "Revert 5 changes", exact: true })
          .click();
        await expect(dialog.getByRole("alert")).toContainText(
          "Couldn’t confirm the revert",
        );
        return dialog;
      },
    },
  ],
  [
    "settings: connection changes preview failed",
    (page) => settingsWithoutReverts(page),
    {
      kind: "dialog",
      trapFocus: true,
      opener: revertCursor,
      open: async (page) => {
        await openConnectionChanges(
          page,
          revertScene({ previewError: "503: Service unavailable" }),
        );
        await revertCursor(page).click();
        const dialog = connectionReview(page);
        await expect(dialog.getByRole("alert")).toContainText(
          "Couldn’t check the changes",
        );
        return dialog;
      },
    },
  ],
  [
    "settings: no connection changes",
    (page) => settingsWithoutReverts(page),
    {
      kind: "empty",
      open: async (page) => {
        const section = await openConnectionChanges(
          page,
          revertScene({ connections: {} }),
        );
        await expect(section).toContainText(
          "No cloud connections changed Team items in your projects.",
        );
        return section;
      },
    },
  ],
  [
    "settings: connection changes check failed",
    (page) => settingsWithoutReverts(page),
    {
      kind: "error",
      open: async (page) => {
        const section = await openConnectionChanges(
          page,
          revertScene({ listError: "Service unavailable" }),
        );
        await expect(section.getByRole("alert")).toContainText(
          "Couldn’t check cloud connections",
        );
        return section;
      },
    },
  ],
  [
    "settings: no member connection changes",
    (page) => settingsWithoutReverts(page, "Members"),
    {
      kind: "empty",
      open: async (page) => {
        const section = await openConnectionChanges(
          page,
          revertScene({ connections: {} }),
          "Members",
        );
        await expect(section).toContainText(
          "No cloud connections changed Team items in this project.",
        );
        return section;
      },
    },
  ],
  [
    "sync menu: recent uploads",
    (page) => states["sync menu: needs you"].open(page),
    {
      kind: "dialog",
      opener: syncStatus,
      open: async (page) => {
        const dialog = await recentUploads(page, "recent");
        await expect(
          dialog.getByRole("list", { name: "Recent uploads" }),
        ).toBeVisible();
        return dialog;
      },
    },
  ],
  [
    "sync menu: no recent uploads",
    (page) => states["sync menu: needs you"].open(page),
    {
      kind: "empty",
      open: async (page) =>
        (await recentUploads(page, "empty")).getByRole("tabpanel"),
    },
  ],
  [
    "browser handoff: project members selected",
    async (page) => {
      const existing = await openBrowserHandoff(page, false);
      await expect(restrictHandoff(existing)).toHaveCount(0);
      return existing;
    },
    projectHandoffState,
  ],
  [
    "browser handoff: a consumer shares an unlisted link",
    (page) => openBrowserHandoff(page, false),
    consumerHandoffState,
  ],
  [
    "browser handoff: a refused project handoff",
    (page) => projectHandoffState.open(page),
    refusedHandoffState,
  ],
  [
    "settings: invite with a role",
    (page) => openInvite(page, false),
    inviteRoleState,
  ],
  [
    "memory: a consumer reads a conflict",
    (page) => conflictPanel(page, "memory"),
    { kind: "error", open: (page) => conflictPanel(page, "memory", true) },
  ],
  [
    "session: a consumer reads a conflict",
    (page) => conflictPanel(page, "session"),
    { kind: "error", open: (page) => conflictPanel(page, "session", true) },
  ],
  [
    "review queued upload: a consumer reads a queued plan",
    (page) => reviewQueuedUpload(page, "plan"),
    {
      kind: "dialog",
      trapFocus: true,
      opener: queuedUpload("plan"),
      open: (page) => reviewQueuedUpload(page, "plan", { consumer: true }),
    },
  ],
  [
    "review queued upload: a consumer reads a queued memory",
    (page) => reviewQueuedUpload(page, "memory"),
    {
      kind: "dialog",
      trapFocus: true,
      opener: queuedUpload("memory"),
      open: (page) => reviewQueuedUpload(page, "memory", { consumer: true }),
    },
  ],
  [
    "review queued upload: a consumer’s review fails to load",
    (page) => reviewQueuedUpload(page, "memory", { failed: true }),
    {
      kind: "dialog",
      trapFocus: true,
      opener: queuedUpload("memory"),
      open: (page) =>
        reviewQueuedUpload(page, "memory", { consumer: true, failed: true }),
    },
  ],
  [
    "skill review: a consumer reviews local edits",
    (page) => skillReview(page, { access: "suggest" }),
    {
      kind: "dialog",
      trapFocus: true,
      opener: reviewLocalEdits,
      open: async (page) => {
        const dialog = await skillReview(page, {
          access: "read",
          knowledgeRole: "consumer",
        });
        await expect(
          dialog.locator(".review-footer").getByRole("status"),
        ).toHaveText(consumerNotice);
        return dialog;
      },
    },
  ],
  [
    "settings: a conversion notice under the Permissions heading",
    (page) => permissionsPage(page, "converted"),
    { kind: "error", open: (page) => confirmRoles(page) },
  ],
  [
    "settings: an Owner who lost the role while confirming reads why",
    (page) => permissionsPage(page, "unconverted"),
    {
      kind: "error",
      open: (page) =>
        confirmRoles(page, {}, (page) =>
          page.evaluate(() => {
            (
              window as unknown as { settingsCatalog: { role: string } }
            ).settingsCatalog.role = "admin";
          }),
        ),
    },
  ],
  [
    "settings: a conversion whose roles couldn’t load says so",
    (page) => permissionsPage(page, "unconverted"),
    {
      kind: "error",
      open: async (page) => {
        const settings = await settingsFixture(page, {
          knowledgeRoles: "unconverted",
          long: true,
          manySeats: true,
          policyFailure: "drop",
          operationCheck: "not_found",
        });
        await settings
          .getByRole("button", { name: "Permissions", exact: true })
          .click();
        await reviewRoles(page).click();
        const dialog = page.getByRole("dialog", { name: "Review roles" });
        await dialog.getByRole("checkbox").check();
        const confirm = dialog.getByRole("button", { name: "Confirm roles" });
        await confirm.click();
        await expect(dialog.getByRole("alert")).toBeVisible();
        await dialog
          .getByRole("combobox", { name: "Role for Jamie Rivera" })
          .click();
        await page.getByRole("option", { name: "Contributor" }).click();
        await page.evaluate(() => {
          const { settingsControls } = window as unknown as {
            settingsControls: Record<string, boolean>;
          };
          settingsControls.operationChecksOffline = true;
          settingsControls.failRefresh = true;
        });
        await confirm.click();
        await expect(dialog).toHaveCount(0);
        const notice = settings.locator(".settings-page-status");
        await expect(notice).toContainText("couldn’t load the roles");
        return notice;
      },
    },
  ],
  [
    "skill review: a submission refused because the role changed",
    (page) => skillReview(page, { access: "suggest" }),
    {
      kind: "dialog",
      trapFocus: true,
      opener: reviewLocalEdits,
      open: refusedSkillReview,
    },
  ],
  [
    "reviews: request review of a local update",
    (page) => openSavedLearningReview(page, true),
    {
      kind: "dialog",
      trapFocus: true,
      opener: reviewSavedLearning,
      open: openSavedLearningReview,
    },
  ],
];

for (const [name, openReference, state] of referencedStates)
  for (const [size, viewport] of Object.entries(sizes))
    test(`${name} at ${size} size holds`, async ({ page, context }) => {
      const reference = await context.newPage();
      await disableAnnotationTools(reference);
      for (const tab of [reference, page]) {
        await tab.clock.setFixedTime(new Date("2026-11-20T10:30:00Z"));
        await tab.setViewportSize(viewport);
      }

      // Both tabs open at once. The fixed clock is the context's, and a page
      // opened later counts performance.now() from when the clock was set.
      // Motion starts animations from performance.now(), so a page opened
      // after the reference's audit would start its entry animations late,
      // and its audit would measure a dialog still growing in.
      const [, surface] = await Promise.all([
        openReference(reference),
        state.open(page),
      ]);
      const referenceAudit = await settledAudit(reference);
      const audit = await settledAudit(page);
      for (const [category, values] of Object.entries(audit)) {
        expect(
          values.filter((value) => !referenceAudit[category]?.includes(value)),
          category,
        ).toEqual([]);
      }
      expect(await behavior(page, state, surface)).toEqual([]);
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

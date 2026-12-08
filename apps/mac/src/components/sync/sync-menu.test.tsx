// @vitest-environment jsdom
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Snapshot, SyncQueueEntry } from "../../types.js";
import { SyncMenu } from "./sync-menu.js";

const state: Snapshot = {
  user: "user",
  config: { apiUrl: "https://test.local", syncMinutes: 15 },
  projects: [
    { id: "one", name: "Orka", role: "owner" },
    { id: "two", name: "Docs", role: "member" },
    { id: "three", name: "Site", role: "owner" },
  ],
  resources: [],
  bindings: [],
  conflicts: [],
  activity: [],
  outbox: [],
  errors: [],
  sync: {
    online: true,
    lastSync: new Date(Date.now() - 5 * 60_000).toISOString(),
  },
  daemon: { running: true },
  devices: [],
  deviceId: "device",
  background: true,
};

const entry = (
  projectId: string,
  extra: Partial<SyncQueueEntry> = {},
): SyncQueueEntry => ({
  projectId,
  state: "queued",
  reason: "timer",
  attempts: 0,
  notBefore: null,
  ...extra,
});

const uploading: Snapshot = {
  ...state,
  syncProgress: {
    projectId: "one",
    label: "Uploading changes",
    detail: "Orka · AGENTS.md",
    completed: 2,
    total: 8,
    direction: "upload",
  },
};

const failedUpload: Snapshot = {
  ...state,
  resources: [
    {
      resourceId: "guide",
      projectId: "two",
      kind: "skill",
      title: "Writing guide",
      source: "shared",
      logicalPath: "writing-guide",
      files: [],
      deleted: false,
      owner: "user",
      updatedBy: "user",
      updatedAt: "2026-11-19T00:00:00Z",
      hash: "hash",
      revision: 1,
    },
  ],
  outbox: [
    {
      id: "up",
      project: "two",
      resourceId: "guide",
      error: "503: Service unavailable",
    },
  ],
};

function menu(
  snapshot: Snapshot,
  queue: SyncQueueEntry[] = [],
  onAction: (action: unknown) => unknown = vi.fn(),
  busy = false,
) {
  return (
    <SyncMenu
      state={snapshot}
      projectId="one"
      queue={queue}
      busy={busy}
      open
      onAction={onAction}
      onSettings={vi.fn()}
    />
  );
}

const nowBlock = () => screen.getByRole("region", { name: "Current sync" });

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

test("an idle workspace is one Now block with Sync now and nothing else", () => {
  const onAction = vi.fn();
  render(menu(state, [], onAction));
  expect(nowBlock().textContent).toContain("Up to date");
  expect(nowBlock().textContent).toContain("Synced 5 min ago · 3 projects");
  expect(screen.queryByRole("tablist")).toBeNull();
  expect(screen.queryByRole("progressbar")).toBeNull();
  expect(screen.queryByText("All projects")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Sync now" }));
  expect(onAction).toHaveBeenCalledExactlyOnceWith({ kind: "syncNow" });
  expect(
    screen.getAllByRole("button", { name: "Up to date" })[0].textContent,
  ).toBe("Up to date");
});

test("a transfer shows its count, item, progress line and Stop for its project", () => {
  const onAction = vi.fn();
  render(
    menu(
      uploading,
      [entry("one", { state: "running" }), entry("two")],
      onAction,
    ),
  );
  expect(nowBlock().textContent).toContain("Uploading changes");
  expect(nowBlock().textContent).toContain("Orka · 2 of 8 changes · AGENTS.md");
  const bar = screen.getByRole("progressbar", { name: "Uploading changes" });
  expect(bar.getAttribute("aria-valuenow")).toBe("2");
  expect(bar.getAttribute("aria-valuemax")).toBe("8");
  fireEvent.click(
    within(nowBlock()).getByRole("button", { name: "Stop sync for Orka" }),
  );
  expect(onAction).toHaveBeenCalledExactlyOnceWith({
    kind: "cancel",
    projectId: "one",
  });
  const upNext = screen.getByRole("tab", { name: /Up next/ });
  expect(upNext.getAttribute("aria-selected")).toBe("true");
  const rows = screen.getAllByRole("listitem");
  expect(rows.map((row) => row.textContent)).toEqual(["DocsQueued"]);
});

test("stopping disables Stop until the worker settles", () => {
  render(
    menu(uploading, [
      entry("one", { state: "running", cancelRequested: true }),
    ]),
  );
  expect(nowBlock().textContent).toContain("Stopping…");
  expect(nowBlock().textContent).toContain("Finishing AGENTS.md");
  expect(screen.queryByRole("progressbar")).toBeNull();
  expect(
    within(nowBlock())
      .getByRole("button", { name: "Stop sync for Orka" })
      .hasAttribute("disabled"),
  ).toBe(true);
});

test("the pressed action reads Working… while the workspace is busy", () => {
  let finish = () => {};
  const onAction = vi.fn(
    () => new Promise<void>((resolve) => (finish = resolve)),
  );
  const view = render(menu(state, [], onAction));
  fireEvent.click(screen.getByRole("button", { name: "Sync now" }));
  view.rerender(menu(state, [], onAction, true));
  const working = within(nowBlock()).getByRole("button", { name: "Working…" });
  expect(working.hasAttribute("disabled")).toBe(true);
  act(() => finish());
});

test("Needs you opens first, rows act once, and arrow keys switch tabs", () => {
  const onAction = vi.fn();
  render(menu(failedUpload, [entry("three")], onAction));
  const needsYou = screen.getByRole("tab", { name: /Needs you/ });
  expect(needsYou.getAttribute("aria-selected")).toBe("true");
  expect(needsYou.textContent).toBe("Needs you1");
  const panel = screen.getByRole("tabpanel");
  expect(panel.textContent).toContain("Writing guide");
  expect(panel.textContent).toContain(
    "Upload failed · 503: Service unavailable",
  );
  fireEvent.click(
    within(panel).getByRole("button", {
      name: "Retry project uploads for Docs",
    }),
  );
  expect(onAction).toHaveBeenCalledExactlyOnceWith({
    kind: "retryUploads",
    projectId: "two",
  });
  fireEvent.keyDown(needsYou, { key: "ArrowRight" });
  const upNext = screen.getByRole("tab", { name: /Up next/ });
  expect(upNext.getAttribute("aria-selected")).toBe("true");
  expect(document.activeElement).toBe(upNext);
  expect(screen.getByRole("tabpanel").textContent).toContain("Site");
  fireEvent.keyDown(upNext, { key: "Home" });
  expect(needsYou.getAttribute("aria-selected")).toBe("true");
});

test("an empty tab is a quiet empty state", () => {
  render(menu(failedUpload));
  fireEvent.click(screen.getByRole("tab", { name: /Up next/ }));
  expect(screen.getByRole("tabpanel").textContent).toBe("Nothing queued");
});

test("Cancel targets its project and focus moves on when the row leaves", () => {
  const onAction = vi.fn();
  const queue = [
    entry("two"),
    entry("three", {
      state: "waiting",
      notBefore: new Date(Date.now() + 120_000).toISOString(),
    }),
  ];
  const view = render(menu(state, queue, onAction));
  expect(screen.getByRole("tabpanel").textContent).toContain("Retry in 2 min");
  const cancel = screen.getByRole("button", { name: "Cancel sync for Docs" });
  cancel.focus();
  fireEvent.click(cancel);
  expect(onAction).toHaveBeenCalledExactlyOnceWith({
    kind: "cancel",
    projectId: "two",
  });
  view.rerender(menu(state, queue.slice(1), onAction));
  expect(document.activeElement).toBe(
    screen.getByRole("button", { name: "Cancel sync for Site" }),
  );
});

test("a busy action hands focus back to its control once the workspace settles", () => {
  const queue = [entry("two"), entry("three")];
  const view = render(menu(state, queue));
  const cancel = screen.getByRole("button", { name: "Cancel sync for Site" });
  cancel.focus();
  view.rerender(menu(state, queue, vi.fn(), true));
  cancel.blur();
  view.rerender(menu(state, queue, vi.fn(), false));
  expect(document.activeElement).toBe(cancel);
});

test("Stop that stays disabled moves focus to Close, never to another project's ×", () => {
  const onAction = vi.fn();
  const queue = [entry("one", { state: "running" }), entry("two")];
  const view = render(menu(uploading, queue, onAction));
  expect(
    screen.getByRole("tab", { name: /Up next/ }).getAttribute("aria-selected"),
  ).toBe("true");
  const stop = within(nowBlock()).getByRole("button", {
    name: "Stop sync for Orka",
  });
  stop.focus();
  fireEvent.click(stop);
  expect(onAction).toHaveBeenCalledExactlyOnceWith({
    kind: "cancel",
    projectId: "one",
  });
  view.rerender(menu(uploading, queue, onAction, true));
  const stopping = [{ ...queue[0], cancelRequested: true }, queue[1]];
  view.rerender(menu(uploading, stopping, onAction, false));
  expect(nowBlock().textContent).toContain("Stopping…");
  expect(document.activeElement).toBe(
    screen.getByRole("button", { name: "Close sync status" }),
  );
});

test("signed out shows only Sign in", () => {
  const onAction = vi.fn();
  render(
    menu(
      {
        ...failedUpload,
        sync: { online: false, error: "Sign in required", reason: "signedOut" },
      },
      [entry("two")],
      onAction,
    ),
  );
  expect(nowBlock().textContent).toContain("Sign in to sync your projects");
  expect(screen.queryByRole("tablist")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  expect(onAction).toHaveBeenCalledExactlyOnceWith({ kind: "signIn" });
});

test("the chip mirrors the Now block and caps its Needs you badge", () => {
  const errors = Array.from({ length: 120 }, (_, i) => ({
    source: `one:file-${i}`,
    error: `File ${i} needs review`,
  }));
  render(menu({ ...state, errors }));
  const chip = document.querySelector(".sync-status")!;
  expect(chip.getAttribute("aria-label")).toBe("Needs you, 120 items");
  expect(chip.textContent).toBe("Needs you99+");
});

test("the closed chip reuses attention across progress polls and updates after a catalog refresh", () => {
  let reads = 0;
  const resource = {
    ...failedUpload.resources[0],
    get resourceId() {
      reads++;
      return "guide";
    },
  };
  const snapshot = { ...state, resources: [resource] };
  const props = {
    projectId: "one",
    busy: false,
    open: false,
    onAction: vi.fn(),
    onSettings: vi.fn(),
  };
  const view = render(<SyncMenu {...props} state={snapshot} />);
  expect(reads).toBeGreaterThan(0);
  const initialReads = reads;
  view.rerender(
    <SyncMenu
      {...props}
      state={{ ...snapshot, syncProgress: uploading.syncProgress }}
    />,
  );
  expect(screen.getByRole("button", { name: "Syncing" })).toBeTruthy();
  expect(reads).toBe(initialReads);
  view.rerender(
    <SyncMenu
      {...props}
      state={{
        ...snapshot,
        errors: [{ source: "guide", error: "Read failed" }],
      }}
    />,
  );
  expect(
    screen.getByRole("button", { name: "Needs you, 1 item" }),
  ).toBeTruthy();
  expect(reads).toBeGreaterThan(initialReads);
});

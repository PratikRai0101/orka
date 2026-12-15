// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import React from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import type { ProjectResource } from "../../types.js";
import { ToastProvider } from "../ui/toasts.js";
import { PrivateCloudDialog } from "./private-cloud-dialog.js";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const session = (source: string) =>
  ({
    resourceId: "11111111-1111-4111-8111-111111111111",
    projectId: "project-1",
    kind: "session",
    source,
    logicalPath: `${source}/session-1`,
    title: "Fix the login form",
    files: [],
    deleted: false,
    hash: "h1",
    revision: 0,
    local: true,
    owner: "alice",
  }) as unknown as ProjectResource;

const inputs = (action: string) =>
  vi
    .mocked(invoke)
    .mock.calls.filter(
      ([command, args]) =>
        command === "resource_command" &&
        (args as { action: string }).action === action,
    )
    .map(([, args]) => (args as { input: Record<string, unknown> }).input);

function open(source: string) {
  render(
    <ToastProvider scope="test">
      <PrivateCloudDialog
        resource={session(source)}
        accountId="alice"
        serviceOrigin="https://api.example"
        stale={false}
        savingOff={false}
        onRefresh={vi.fn()}
        onClose={vi.fn()}
        onCloseAutoFocus={vi.fn()}
      />
    </ToastProvider>,
  );
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    const action = (args as { action?: string } | undefined)?.action;
    if (action === "cloud-session-preferences")
      return { includeToolCalls: true };
    if (action === "preview-private-cloud")
      return {
        title: "Fix the login form",
        snapshotHash: "snapshot",
        expectedRevision: 0,
        saved: false,
        bytes: 800,
        files: [],
      };
    if (action === "save-private-cloud") return { revision: 1 };
    return {};
  });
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

test.each([
  ["opencode", "OpenCode"],
  ["antigravity", "Antigravity"],
])(
  "saves an %s session without offering or consenting to tool calls",
  async (source, name) => {
    open(source);

    expect(
      await screen.findByText(
        `Copies don’t include tool calls from ${name} sessions.`,
      ),
    ).toBeTruthy();
    expect(screen.queryByRole("switch")).toBeNull();
    const save = (await screen.findByRole("button", {
      name: "Save as Only me",
    })) as HTMLButtonElement;
    await waitFor(() => expect(save.disabled).toBe(false));
    fireEvent.click(save);
    await waitFor(() => expect(inputs("save-private-cloud")).toHaveLength(1));

    expect(
      vi
        .mocked(invoke)
        .mock.calls.some(
          ([, args]) =>
            (args as { action?: string }).action ===
            "cloud-session-preferences",
        ),
    ).toBe(false);
    for (const input of [
      ...inputs("preview-private-cloud"),
      ...inputs("save-private-cloud"),
    ])
      expect(input.includeToolCalls).toBe(false);
  },
);

test.each(["claude", "codex", "pi"])(
  "keeps the tool choice for a %s session",
  async (source) => {
    open(source);

    const tools = (await screen.findByRole("switch", {
      name: "Include tool calls and results",
    })) as HTMLInputElement;
    expect(tools.checked).toBe(true);
    expect(screen.queryByText(/Copies don’t include tool calls/)).toBeNull();
    await waitFor(() =>
      expect(inputs("preview-private-cloud")).toEqual([
        expect.objectContaining({ includeToolCalls: true }),
      ]),
    );
  },
);

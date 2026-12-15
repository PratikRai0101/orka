// @vitest-environment jsdom
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Snapshot } from "../../types.js";
import { DesktopUsageProvider } from "../platform/desktop-usage.js";
import { SettingsPluginUpdates } from "./settings-plugin-updates.js";

const native = vi.hoisted(() => ({
  invoke: vi.fn(),
  isTauri: vi.fn(() => true),
}));
vi.mock("@tauri-apps/api/core", () => native);

const alice = {
  user: "alice",
  config: { apiUrl: "https://api.tryorka.ai", syncMinutes: 5, mode: "cloud" },
} satisfies Pick<Snapshot, "user" | "config">;

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  vi.spyOn(document, "hidden", "get").mockReturnValue(false);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  native.invoke.mockReset();
});

const events = () =>
  native.invoke.mock.calls
    .filter(([command]) => command === "record_desktop_usage")
    .flatMap(([, args]) => (args as { events: string[] }).events);

async function settle() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(2_000);
  });
}

test("records each plugin install and update with its assistant and outcome", async () => {
  const check = {
    bundledVersion: "0.4.0",
    hosts: [
      { host: "codex", status: "update_available", installedVersion: "0.3.0" },
      { host: "claude", status: "not_installed", installedVersion: null },
    ],
  };
  native.invoke.mockImplementation(async (command: string) => {
    if (command === "plugin_update_status") return check;
    if (command === "update_orka_plugins")
      return {
        ...check,
        hosts: [
          { host: "codex", status: "updated", installedVersion: "0.4.0" },
          check.hosts[1],
        ],
      };
    if (command === "install_orka_plugin")
      return {
        host: "claude",
        status: "host_update_required",
        installedVersion: null,
      };
  });
  render(
    <DesktopUsageProvider state={alice}>
      <SettingsPluginUpdates />
    </DesktopUsageProvider>,
  );
  await settle();
  expect(events()).toEqual([]);

  fireEvent.click(screen.getByRole("button", { name: "Update Orka Plugin" }));
  await settle();
  fireEvent.click(
    screen.getByRole("button", { name: "Install Orka plugin for Claude Code" }),
  );
  await settle();

  expect(events()).toEqual([
    "plugin_install_finished:codex:update:done",
    "plugin_install_finished:claude:install:blocked",
  ]);
});

test.each([
  ["throws", undefined],
  ["leaves the old version", "update_available"],
])("records a failed update when it %s", async (_, after) => {
  const check = {
    bundledVersion: "0.4.0",
    hosts: [
      { host: "codex", status: "error", installedVersion: "0.3.0" },
      { host: "claude", status: "up_to_date", installedVersion: "0.4.0" },
    ],
  };
  native.invoke.mockImplementation(async (command: string) => {
    if (command === "plugin_update_status") return check;
    if (command === "update_orka_plugins") {
      if (!after) throw new Error("busy");
      return {
        ...check,
        hosts: [{ ...check.hosts[0], status: after }, check.hosts[1]],
      };
    }
  });
  render(
    <DesktopUsageProvider state={alice}>
      <SettingsPluginUpdates />
    </DesktopUsageProvider>,
  );
  await settle();
  fireEvent.click(screen.getByRole("button", { name: "Retry plugin update" }));
  await settle();

  expect(events()).toEqual(["plugin_install_finished:codex:update:failed"]);
});

test.each([
  ["done", null],
  ["failed", "Pi is busy"],
])("records a plugin removal that is %s", async (outcome, error) => {
  const check = {
    bundledVersion: "0.4.0",
    hosts: [
      {
        host: "pi",
        status: "up_to_date",
        installedVersion: "0.4.0",
        removable: true,
      },
    ],
  };
  native.invoke.mockImplementation(async (command: string) => {
    if (command === "plugin_update_status") return check;
    if (command === "remove_orka_plugin") {
      if (error) throw error;
      return { host: "pi", status: "not_installed", installedVersion: null };
    }
  });
  render(
    <DesktopUsageProvider state={alice}>
      <SettingsPluginUpdates />
    </DesktopUsageProvider>,
  );
  await settle();
  fireEvent.click(
    screen.getByRole("button", { name: "Remove Orka plugin from Pi" }),
  );
  await settle();

  expect(events()).toEqual([`plugin_install_finished:pi:remove:${outcome}`]);
});

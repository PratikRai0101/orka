// @vitest-environment jsdom
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type { Snapshot } from "../../types.js";
import { DesktopUsageProvider } from "../platform/desktop-usage.js";
import { LoadingProvider } from "../ui/loading-region.js";
import {
  SettingsPluginUpdates,
  type PluginUpdateStatus,
} from "./settings-plugin-updates.js";

const native = vi.hoisted(() => ({
  invoke: vi.fn(),
  isTauri: vi.fn(() => true),
}));
vi.mock("@tauri-apps/api/core", () => native);

afterEach(cleanup);

type Host = PluginUpdateStatus["hosts"][number];

// The card keeps its last report between mounts, as Settings does, so each
// test uses its own version.
const report = (
  version: string,
  ...hosts: (Partial<Host> & Pick<Host, "host" | "status">)[]
): PluginUpdateStatus => ({
  bundledVersion: version,
  hosts: hosts.map((host) => ({ installedVersion: version, ...host })),
});

async function mount(check: PluginUpdateStatus, update?: PluginUpdateStatus) {
  native.invoke.mockImplementation(async (command: string) => {
    if (command === "plugin_update_status") return check;
    if (command === "update_orka_plugins" && update) return update;
    throw new Error(`Unexpected command ${command}`);
  });
  render(
    <LoadingProvider scope="plugin-updates">
      <SettingsPluginUpdates />
    </LoadingProvider>,
  );
  // Until this test's check returns, the card shows the earlier report.
  await screen.findByText(`Bundled version ${check.bundledVersion}`);
}

const row = async (assistant: string) =>
  (await screen.findByText(assistant, { selector: "dt" })).parentElement!;

test("each assistant set up for Hosted MCP says how to sign in", async () => {
  await mount(
    report(
      "0.4.1",
      { host: "codex", status: "up_to_date", transport: "hosted" },
      { host: "claude", status: "up_to_date", transport: "hosted" },
      { host: "opencode", status: "up_to_date", transport: "hosted" },
      { host: "pi", status: "up_to_date", transport: "hosted" },
      { host: "antigravity", status: "up_to_date", transport: "hosted" },
    ),
  );
  for (const [assistant, signIn] of [
    ["Codex", "Hosted MCP · Sign in with codex mcp login orka"],
    ["Claude Code", "Hosted MCP · Sign in with /mcp"],
    ["OpenCode", "Hosted MCP · Sign in with opencode mcp auth orka"],
    ["Pi", "Hosted MCP · Sign in with pi mcp login orka"],
    ["Antigravity", "Hosted MCP · Sign in from MCP Servers → Authenticate"],
  ])
    expect(
      within(await row(assistant)).getByText(
        (_, element) =>
          element?.classList.contains("connector-plugin-mode") === true &&
          element.textContent === signIn,
      ),
    ).toBeTruthy();
  expect(
    within(await row("Codex")).getByText("codex mcp login orka").tagName,
  ).toBe("CODE");
});

test("the local connector, and setups that don't match yet, show no sign-in", async () => {
  await mount(
    report(
      "0.4.2",
      { host: "codex", status: "up_to_date", transport: "local" },
      // Without the service, Orka can't tell.
      { host: "claude", status: "unavailable", installedVersion: null },
      // The service's transport, while OpenCode keeps its local connector
      // until the update.
      { host: "opencode", status: "update_available", transport: "hosted" },
      { host: "pi", status: "not_found", transport: "local" },
      { host: "antigravity", status: "not_installed", transport: "local" },
    ),
  );
  expect((await row("Codex")).textContent).toContain(
    "Local connector · Approve its request here",
  );
  expect((await row("OpenCode")).querySelector("dd")?.textContent).toBe(
    "0.4.2 · Update available",
  );
  for (const assistant of ["Claude Code", "OpenCode", "Pi", "Antigravity"])
    expect(
      (await row(assistant)).querySelector(".connector-plugin-mode"),
    ).toBeNull();
});

test("connection modes wait for the check of a newly chosen service", async () => {
  const later = Promise.withResolvers<PluginUpdateStatus>();
  const held = (transport: "hosted" | "local") =>
    ({
      host: "claude",
      status: "app_location_required",
      transport,
      switchHeld: true,
    }) as const;
  const checks = [
    report(
      "0.4.6",
      { host: "codex", status: "up_to_date", transport: "hosted" },
      held("hosted"),
    ),
    later.promise,
  ];
  native.invoke.mockImplementation(async (command: string) => {
    if (command === "plugin_update_status") return checks.shift();
    throw new Error(`Unexpected command ${command}`);
  });
  const card = (service: string) => (
    <LoadingProvider scope="plugin-updates">
      <SettingsPluginUpdates service={service} />
    </LoadingProvider>
  );
  const label = async (assistant: string) =>
    (await row(assistant)).querySelector("dd")?.textContent;
  const view = render(card("https://one.example.test"));
  await screen.findByText("Bundled version 0.4.6");
  expect((await row("Codex")).textContent).toContain("Hosted MCP");
  view.rerender(card("https://two.example.test"));
  expect(
    (await row("Codex")).querySelector(".connector-plugin-mode"),
  ).toBeNull();
  expect(await label("Claude Code")).toBe(
    "0.4.6 · Move Thencee to Applications and reopen it",
  );
  later.resolve(
    report(
      "0.4.6",
      { host: "codex", status: "up_to_date", transport: "local" },
      held("local"),
    ),
  );
  expect(
    await within(await row("Codex")).findByText(
      "Local connector · Approve its request here",
    ),
  ).toBeTruthy();
  expect(await label("Claude Code")).toBe(
    "0.4.6 · Move Thencee to Applications and reopen it to switch to the local connector",
  );
});

test("moving Thencee to Applications says what it unblocks", async () => {
  await mount(
    report(
      "0.4.5",
      {
        host: "codex",
        status: "app_location_required",
        transport: "hosted",
        switchHeld: true,
      },
      {
        host: "claude",
        status: "app_location_required",
        installedVersion: "0.4.4",
        transport: "local",
        switchHeld: true,
      },
      // Set up for another copy of Orka, at this version.
      {
        host: "opencode",
        status: "app_location_required",
        transport: "local",
      },
      {
        host: "antigravity",
        status: "app_location_required",
        installedVersion: "0.4.4",
        transport: "local",
      },
      {
        host: "pi",
        status: "app_location_required",
        installedVersion: null,
        transport: "local",
      },
    ),
  );
  const labels = {
    Codex:
      "0.4.5 · Move Thencee to Applications and reopen it to switch to Hosted MCP",
    "Claude Code":
      "0.4.4 · Move Thencee to Applications and reopen it to switch to the local connector",
    OpenCode: "0.4.5 · Move Thencee to Applications and reopen it to update",
    Antigravity: "0.4.4 · Move Thencee to Applications and reopen it to update",
    Pi: "Move Thencee to Applications and reopen it to install",
  };
  const shown: Record<string, string | undefined> = {};
  for (const assistant of Object.keys(labels))
    shown[assistant] = (await row(assistant)).querySelector("dd")?.textContent;
  expect(shown).toEqual(labels);
});

test("a switch from another service's report doesn't carry over", async () => {
  const later = Promise.withResolvers<PluginUpdateStatus>();
  const checks = [
    report("0.4.7", {
      host: "codex",
      status: "update_available",
      transport: "hosted",
    }),
    later.promise,
  ];
  native.invoke.mockImplementation(async (command: string) => {
    if (command === "plugin_update_status") return checks.shift();
    if (command === "update_orka_plugins")
      return report("0.4.7", {
        host: "codex",
        status: "updated",
        transport: "hosted",
        transportChanged: true,
      });
    throw new Error(`Unexpected command ${command}`);
  });
  const card = (service: string) => (
    <LoadingProvider scope="plugin-updates">
      <SettingsPluginUpdates service={service} />
    </LoadingProvider>
  );
  const view = render(card("https://one.example.test"));
  await screen.findByText("Bundled version 0.4.7");
  fireEvent.click(screen.getByRole("button", { name: "Update plugin" }));
  await screen.findByText(/^Codex now connects to Thencee directly/);
  view.rerender(card("https://two.example.test"));
  later.resolve(
    report("0.4.7", {
      host: "codex",
      status: "up_to_date",
      transport: "local",
    }),
  );
  expect(
    await within(await row("Codex")).findByText(
      "Local connector · Approve its request here",
    ),
  ).toBeTruthy();
  expect((await row("Codex")).textContent).toContain("Up to date");
  expect(screen.queryByText(/now connects/)).toBeNull();
});

test("a check at the same version keeps the update's guidance and shows the current mode", async () => {
  const checks = [
    report("0.5.0", {
      host: "opencode",
      status: "update_available",
      transport: "hosted",
    }),
    report("0.5.0", {
      host: "opencode",
      status: "up_to_date",
      transport: "local",
    }),
  ];
  native.invoke.mockImplementation(async (command: string) => {
    if (command === "plugin_update_status") return checks.shift();
    if (command === "update_orka_plugins")
      return report("0.5.0", {
        host: "opencode",
        status: "updated",
        transport: "hosted",
        transportChanged: true,
      });
    throw new Error(`Unexpected command ${command}`);
  });
  const card = () => (
    <LoadingProvider scope="plugin-updates">
      <SettingsPluginUpdates />
    </LoadingProvider>
  );
  const view = render(card());
  await screen.findByText("Bundled version 0.5.0");
  fireEvent.click(screen.getByRole("button", { name: "Update plugin" }));
  await screen.findByText(/^OpenCode now connects to Thencee directly/);
  // Settings checks again each time it opens.
  view.unmount();
  render(card());
  expect(
    await within(await row("OpenCode")).findByText(
      "Local connector · Approve its request here",
    ),
  ).toBeTruthy();
  expect(screen.getByText("Reopen OpenCode to use the update.")).toBeTruthy();
  expect(screen.queryByText(/now connects/)).toBeNull();
});

test("an update that moves assistants to Hosted MCP says what to do next", async () => {
  await mount(
    report(
      "0.4.3",
      { host: "codex", status: "update_available", transport: "hosted" },
      { host: "claude", status: "update_available", transport: "hosted" },
      { host: "opencode", status: "update_available", transport: "local" },
    ),
    report(
      "0.4.3",
      {
        host: "codex",
        status: "updated",
        transport: "hosted",
        transportChanged: true,
      },
      {
        host: "claude",
        status: "updated",
        transport: "hosted",
        transportChanged: true,
      },
      // A newer plugin alone changes nothing about signing in.
      { host: "opencode", status: "updated", transport: "local" },
    ),
  );
  fireEvent.click(await screen.findByRole("button", { name: "Update plugin" }));
  expect(
    await screen.findByText(
      "Codex and Claude Code now connect to Thencee directly. Sign in once from each. Choose the projects they can use. Actions that only work on this Mac stay in the Thencee app.",
    ),
  ).toBeTruthy();
  expect(
    screen.getByText(
      "Reopen Codex, Claude Code, and OpenCode to use the update.",
    ),
  ).toBeTruthy();
  expect(screen.queryByText(/OpenCode now connects/)).toBeNull();
});

test("each direction of a switch has its own next step", async () => {
  await mount(
    report(
      "0.4.4",
      { host: "codex", status: "update_available", transport: "local" },
      { host: "pi", status: "update_available", transport: "hosted" },
    ),
    report(
      "0.4.4",
      {
        host: "codex",
        status: "updated",
        transport: "local",
        transportChanged: true,
      },
      {
        host: "pi",
        status: "updated",
        transport: "hosted",
        transportChanged: true,
      },
    ),
  );
  fireEvent.click(await screen.findByRole("button", { name: "Update plugin" }));
  expect(
    await screen.findByText(
      "Pi now connects to Thencee directly. Sign in once from Pi. Choose the projects it can use. Actions that only work on this Mac stay in the Thencee app.",
    ),
  ).toBeTruthy();
  expect(
    screen.getByText(
      "Codex now connects through the Thencee app on this Mac. Approve its request here when it connects.",
    ),
  ).toBeTruthy();
  expect(
    (await row("Pi")).querySelector(".connector-plugin-mode")?.textContent,
  ).toBe("Hosted MCP · Sign in with pi mcp login orka");
});

test("an assistant Orka couldn't sign out asks the person to, until they're done", async () => {
  const check = {
    ...report(
      "0.4.7",
      { host: "codex", status: "up_to_date", transport: "hosted" },
      { host: "claude", status: "up_to_date", transport: "hosted" },
      { host: "opencode", status: "up_to_date", transport: "hosted" },
      { host: "pi", status: "up_to_date", transport: "hosted" },
      { host: "antigravity", status: "up_to_date", transport: "hosted" },
    ),
    signOuts: ["claude", "opencode", "pi", "antigravity"],
  } satisfies PluginUpdateStatus;
  await mount(check);
  const notices = screen
    .getAllByRole("status")
    .map((notice) => notice.textContent);
  expect(notices).toEqual([
    "Couldn’t sign Claude Code out of Thencee. Sign out with claude mcp logout plugin:orka:orka.",
    "Couldn’t sign OpenCode out of Thencee. Sign out with opencode mcp logout orka.",
    "Couldn’t sign Pi out of Thencee. Sign out with pi mcp logout orka.",
    // Antigravity has no command that signs it out.
    "Sign out of Thencee in Antigravity from MCP Servers → Sign Out.",
  ]);
  // They stay until the person is done, so opening the card doesn't
  // interrupt with them again.
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByText("claude mcp logout plugin:orka:orka").tagName).toBe(
    "CODE",
  );

  native.invoke.mockImplementation(async (command: string, args) => {
    if (command === "dismiss_assistant_sign_out") return null;
    throw new Error(`Unexpected command ${command} ${JSON.stringify(args)}`);
  });
  fireEvent.click(
    screen.getByRole("button", {
      name: "Done signing Antigravity out of Thencee",
    }),
  );
  await act(async () => {});
  expect(native.invoke).toHaveBeenLastCalledWith("dismiss_assistant_sign_out", {
    host: "antigravity",
  });
  expect(screen.queryByText(/in Antigravity from MCP Servers/)).toBeNull();
  expect(screen.getAllByRole("status")).toHaveLength(3);
});

test("a notice whose Done fails stays, and says so under it", async () => {
  await mount({
    ...report(
      "0.4.8",
      { host: "codex", status: "up_to_date" },
      { host: "pi", status: "up_to_date" },
    ),
    signOuts: ["codex", "pi"],
  });
  const done = screen.getByRole("button", {
    name: "Done signing Codex out of Thencee",
  });
  native.invoke.mockRejectedValueOnce("Couldn’t save that. Try again.");
  fireEvent.click(done);
  await act(async () => {});
  const [codex, pi] = screen
    .getAllByRole("status")
    .map((notice) => notice.closest(".connector-card-section"));
  expect(codex?.textContent).toContain("Couldn’t sign Codex out of Thencee.");
  const failed = codex?.nextElementSibling;
  expect(failed?.querySelector("[role=alert]")?.textContent).toBe(
    "Couldn’t save that Codex is signed out. Try again.",
  );
  expect(failed?.nextElementSibling).toBe(pi);

  native.invoke.mockResolvedValueOnce(null);
  fireEvent.click(done);
  await act(async () => {});
  expect(screen.queryByRole("alert")).toBeNull();
  expect(
    screen.getAllByRole("status").map((notice) => notice.textContent),
  ).toEqual([
    "Couldn’t sign Pi out of Thencee. Sign out with pi mcp logout orka.",
  ]);
});

test("a notice dismissed while an install runs stays dismissed", async () => {
  await mount({
    ...report(
      "0.4.10",
      { host: "codex", status: "up_to_date" },
      { host: "opencode", status: "not_installed", installedVersion: null },
    ),
    signOuts: ["antigravity"],
  });
  const installed = Promise.withResolvers<Host>();
  native.invoke.mockImplementation(async (command: string) => {
    if (command === "install_orka_plugin") return installed.promise;
    if (command === "dismiss_assistant_sign_out") return null;
    throw new Error(`Unexpected command ${command}`);
  });
  fireEvent.click(
    screen.getByRole("button", { name: "Install Thencee plugin for OpenCode" }),
  );
  fireEvent.click(
    screen.getByRole("button", {
      name: "Done signing Antigravity out of Thencee",
    }),
  );
  await act(async () => {});
  expect(screen.queryByText(/in Antigravity from MCP Servers/)).toBeNull();
  await act(async () =>
    installed.resolve({
      host: "opencode",
      status: "installed",
      installedVersion: "0.4.10",
    }),
  );
  expect(
    await screen.findByText("Reopen OpenCode to use the plugin."),
  ).toBeTruthy();
  expect(screen.queryByText(/in Antigravity from MCP Servers/)).toBeNull();
});

test("without assistants to sign out, the card shows no sign-out notice", async () => {
  await mount(report("0.4.9", { host: "codex", status: "up_to_date" }));
  expect(screen.queryByRole("status")).toBeNull();
  expect(screen.queryByRole("button", { name: /^Done/ })).toBeNull();
});

// Usage events run on fake timers, so they keep their own setup.
describe("usage events", () => {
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
        {
          host: "codex",
          status: "update_available",
          installedVersion: "0.3.0",
        },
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

    fireEvent.click(screen.getByRole("button", { name: "Update plugin" }));
    await settle();
    fireEvent.click(
      screen.getByRole("button", {
        name: "Install Thencee plugin for Claude Code",
      }),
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
    fireEvent.click(
      screen.getByRole("button", { name: "Retry plugin update" }),
    );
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
      screen.getByRole("button", { name: "Remove Thencee plugin from Pi" }),
    );
    await settle();

    expect(events()).toEqual([`plugin_install_finished:pi:remove:${outcome}`]);
  });

  // An install, an update that moves the assistant between connectors or
  // waits for Orka to leave the disk image, and a removal, as for the other
  // assistants.
  test.each([
    ["pi", "Pi", "install", "installed", "done", "0.5.1"],
    ["pi", "Pi", "update", "updated", "done", "0.5.2"],
    ["pi", "Pi", "update", "app_location_required", "blocked", "0.5.3"],
    ["antigravity", "Antigravity", "install", "installed", "done", "0.5.4"],
    ["antigravity", "Antigravity", "update", "updated", "done", "0.5.5"],
    [
      "antigravity",
      "Antigravity",
      "update",
      "app_location_required",
      "blocked",
      "0.5.6",
    ],
    ["antigravity", "Antigravity", "remove", "not_installed", "done", "0.5.7"],
  ] as const)(
    "records %s's %s that ends %s",
    async (host, name, action, status, outcome, version) => {
      const before = report(version, {
        host,
        status: (
          {
            install: "not_installed",
            update: "update_available",
            remove: "up_to_date",
          } as const
        )[action],
        installedVersion: action === "install" ? null : "0.4.0",
        transport: "local",
        removable: action === "remove",
      });
      const after = {
        host,
        status,
        installedVersion:
          status === "app_location_required" ? "0.4.0" : version,
        transport: "hosted",
        transportChanged: status === "updated",
        switchHeld: status === "app_location_required",
      };
      native.invoke.mockImplementation(async (command: string) => {
        if (command === "plugin_update_status") return before;
        if (command === "install_orka_plugin") return after;
        if (command === "update_orka_plugins")
          return { ...before, hosts: [after] };
        if (command === "remove_orka_plugin")
          return { host, status, installedVersion: null };
      });
      render(
        <DesktopUsageProvider state={alice}>
          <SettingsPluginUpdates />
        </DesktopUsageProvider>,
      );
      await settle();
      fireEvent.click(
        screen.getByRole("button", {
          name: {
            install: `Install Thencee plugin for ${name}`,
            update: "Update plugin",
            remove: `Remove Thencee plugin from ${name}`,
          }[action],
        }),
      );
      await settle();

      expect(events()).toEqual([
        `plugin_install_finished:${host}:${action}:${outcome}`,
      ]);
    },
  );

  test("records an update that loses its assistant as failed after a change of service", async () => {
    const first = Promise.withResolvers<PluginUpdateStatus>();
    const updates = [
      first.promise,
      report("0.4.9", {
        host: "codex",
        status: "unavailable",
        installedVersion: null,
      }),
    ];
    native.invoke.mockImplementation(async (command: string) => {
      if (command === "plugin_update_status")
        return report("0.4.9", {
          host: "codex",
          status: "update_available",
          installedVersion: "0.4.8",
        });
      if (command === "update_orka_plugins") return updates.shift();
    });
    const card = (service: string) => (
      <DesktopUsageProvider state={alice}>
        <SettingsPluginUpdates service={service} />
      </DesktopUsageProvider>
    );
    const view = render(card("https://one.example.test"));
    await settle();
    fireEvent.click(screen.getByRole("button", { name: "Update plugin" }));
    await settle();
    // While the update runs, the card skips the new service's check and keeps
    // the first service's report.
    view.rerender(card("https://two.example.test"));
    first.resolve(
      report("0.4.9", {
        host: "codex",
        status: "error",
        installedVersion: "0.4.8",
      }),
    );
    await settle();
    fireEvent.click(
      screen.getByRole("button", { name: "Retry plugin update" }),
    );
    await settle();

    expect(events()).toEqual([
      "plugin_install_finished:codex:update:failed",
      "plugin_install_finished:codex:update:failed",
    ]);
    expect(
      screen.getByRole("button", { name: "Retry plugin update" }),
    ).toBeTruthy();
  });
});

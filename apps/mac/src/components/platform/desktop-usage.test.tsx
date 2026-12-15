// @vitest-environment jsdom
import { useLayoutEffect, type ReactNode } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  renderHook,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Snapshot, WorkspaceResource } from "../../types.js";
import {
  DesktopUsageProvider,
  DesktopUsageScreen,
  productAction,
  type DesktopScreen,
} from "./desktop-usage.js";
import { useResourceActions } from "../library/use-resource-actions.js";
import { useConnectProject } from "../projects/use-project-setup.js";

const native = vi.hoisted(() => ({
  invoke: vi.fn(),
  isTauri: vi.fn(),
  open: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => native);
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: native.open }));

const origin = "https://api.tryorka.ai";
const alice = {
  user: "alice",
  config: { apiUrl: origin, syncMinutes: 5, mode: "cloud" },
} satisfies Pick<Snapshot, "user" | "config">;
let focused = true;

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-01-15T12:00:00Z"));
  vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
  vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  focused = true;
  native.isTauri.mockReturnValue(true);
  native.invoke.mockImplementation(async () => {});
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  native.invoke.mockReset();
  native.isTauri.mockReset();
  native.open.mockReset();
});

async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

function page(
  screen: DesktopScreen,
  state: Pick<Snapshot, "user" | "config"> = alice,
) {
  return (
    <DesktopUsageProvider state={state}>
      <DesktopUsageScreen screen={screen} />
    </DesktopUsageProvider>
  );
}

function batches() {
  return native.invoke.mock.calls
    .filter(([command]) => command === "record_desktop_usage")
    .map(([, args]) => args);
}

test("keeps meaningful foreground screen transitions and suppresses rapid or repeated visits", async () => {
  const app = render(page("screen:projects"));
  await advance(1_000);
  app.rerender(page("screen:projects"));
  await advance(2_000);
  app.rerender(page("screen:settings"));
  await advance(300);
  app.rerender(page("screen:sessions"));
  await advance(1_000);
  app.rerender(page("screen:projects"));
  await advance(3_000);

  expect(batches().flatMap(({ events }) => events)).toEqual([
    "screen:projects",
    "screen:sessions",
    "screen:projects",
  ]);
});

test("restarts dwell when foreground focus returns and discards a batch on account change", async () => {
  const app = render(page("screen:projects"));
  await advance(400);
  focused = false;
  fireEvent.blur(window);
  await advance(2_000);
  expect(batches()).toEqual([]);

  focused = true;
  fireEvent.focus(window);
  await advance(750);
  app.rerender(page("screen:members", { ...alice, user: "bob" }));
  await advance(2_500);

  expect(batches()).toEqual([
    { accountId: "bob", serviceOrigin: origin, events: ["screen:members"] },
  ]);
});

test("collects no usage for browser sessions or explicit self-hosted configurations", async () => {
  native.isTauri.mockReturnValue(false);
  const browser = render(page("screen:projects"));
  await advance(2_500);
  browser.unmount();

  native.isTauri.mockReturnValue(true);
  render(
    page("screen:projects", {
      ...alice,
      config: { ...alice.config, mode: "self-hosted" },
    }),
  );
  await advance(2_500);
  expect(batches()).toEqual([]);
});

test("keeps a single bounded batch and drops completed actions from an old account", async () => {
  const app = render(
    <DesktopUsageProvider state={alice}>{null}</DesktopUsageProvider>,
  );
  const actions = Array.from({ length: 50 }, () => productAction());
  expect(actions.filter((record) => record("skill_imported"))).toHaveLength(16);
  await advance(1_000);
  expect(batches()).toEqual([]);
  await advance(1_000);
  expect(batches()).toEqual([
    {
      accountId: "alice",
      serviceOrigin: origin,
      events: Array.from({ length: 16 }, () => "skill_imported"),
    },
  ]);

  const old = productAction();
  app.unmount();
  expect(old("memory_shared")).toBe(false);
  await advance(3_000);
  expect(batches()).toHaveLength(1);
});

test("limits an account to 180 events across sign-outs and resets at UTC midnight", async () => {
  vi.setSystemTime(new Date("2030-06-15T12:00:00Z"));
  const state = { ...alice, user: "metered" };
  const trackAccount = () =>
    render(<DesktopUsageProvider state={state}>{null}</DesktopUsageProvider>);
  const app = trackAccount();
  for (let batch = 0; batch < 12; batch += 1) {
    for (let event = 0; event < 16; event += 1)
      productAction()("skill_imported");
    await advance(1_250);
  }
  expect(batches().map(({ events }) => events.length)).toEqual([
    ...Array(11).fill(16),
    4,
  ]);
  app.unmount();

  trackAccount();
  productAction()("memory_shared");
  await advance(1_250);
  expect(batches()).toHaveLength(12);

  vi.setSystemTime(new Date("2030-06-16T00:00:00Z"));
  productAction()("memory_shared");
  await advance(1_250);
  expect(batches().at(-1)?.events).toEqual(["memory_shared"]);
});

test("reserves room for successful actions after an account reaches its screen limit", async () => {
  const state = { ...alice, user: "frequent-navigation" };
  function Visit({ screen }: { screen: DesktopScreen }) {
    return (
      <>
        <DesktopUsageScreen screen={screen} />
        <button
          type="button"
          onClick={() => productAction()("settings_profile_saved")}
        >
          Save
        </button>
      </>
    );
  }
  const visit = (screen: DesktopScreen) => (
    <DesktopUsageProvider state={state}>
      <Visit screen={screen} />
    </DesktopUsageProvider>
  );
  const app = render(visit("screen:logs"));
  await advance(3_000);
  for (let i = 1; i < 50; i += 1) {
    app.rerender(visit(i % 2 ? "screen:reviews" : "screen:logs"));
    await advance(3_000);
  }
  fireEvent.click(app.getByRole("button", { name: "Save" }));
  await advance(1_250);
  const events = batches().flatMap(({ events }) => events);
  expect(events).toHaveLength(46);
  expect(events.at(-1)).toBe("settings_profile_saved");
});

test("reports a source connection only after native confirms a new local binding", async () => {
  const app = renderHook(() => useConnectProject(), {
    wrapper: ({ children }: { children: ReactNode }) => (
      <DesktopUsageProvider state={alice}>{children}</DesktopUsageProvider>
    ),
  });
  native.open.mockResolvedValueOnce(null);
  expect(await app.result.current("private-project")).toBe(false);
  expect(native.invoke).not.toHaveBeenCalled();

  native.open.mockResolvedValue("/private/folder");
  native.invoke
    .mockResolvedValueOnce(false)
    .mockRejectedValueOnce(new Error("Rejected source path"))
    .mockResolvedValueOnce(true);
  expect(await app.result.current("private-project")).toBe(true);
  await expect(app.result.current("private-project")).rejects.toThrow(
    "Rejected source path",
  );
  expect(await app.result.current("private-project")).toBe(true);
  await advance(1_250);
  expect(batches()).toEqual([
    {
      accountId: "alice",
      serviceOrigin: origin,
      events: [...Array(4).fill("source_picker_opened"), "source_connected"],
    },
  ]);
});

const resource = {
  kind: "session",
  resourceId: "private-session",
  source: "codex",
  owner: "alice",
  title: "Private title",
  revision: 1,
  hash: "private-hash",
} as WorkspaceResource;

test("records a confirmed launch when the reader changes before it finishes", async () => {
  let finish = () => {};
  const launched = new Promise((resolve) => {
    finish = () => resolve({ opened: true });
  });
  native.invoke.mockImplementation(async (command) => {
    if (command === "resume_session") return launched;
  });
  const onNotice = vi.fn();
  const actions = renderHook(
    ({ revision }) =>
      useResourceActions({
        act: async (action) => {
          await action();
        },
        resource: { ...resource, revision },
        user: "alice",
        onNotice,
        scope: "private-project",
      }),
    {
      initialProps: { revision: 1 },
      wrapper: ({ children }: { children: ReactNode }) => (
        <DesktopUsageProvider state={alice}>{children}</DesktopUsageProvider>
      ),
    },
  );
  let resume = Promise.resolve();
  act(() => {
    resume = actions.result.current.resume({
      tool: "claude",
      destination: "desktop",
    });
  });
  actions.rerender({ revision: 2 });
  await act(async () => {
    finish();
    await resume;
  });
  await advance(1_250);
  expect(onNotice).not.toHaveBeenCalled();
  expect(batches().flatMap(({ events }) => events)).toEqual([
    "session_resume_started",
    "session_resumed:claude:desktop",
  ]);
});

test.each([
  [{ opened: true }, "terminal", false, "session_resumed:codex:terminal"],
  [{ opened: false, manualCommand: "private command" }, "warp", false, false],
  [{ opened: true, handoff: "private path" }, "terminal", false, false],
  [{ opened: true }, "iterm2", false, false],
  [{ opened: true }, "terminal", true, false],
  [
    { opened: true, forked: true },
    "iterm2",
    true,
    "session_forked:codex:iterm2",
  ],
  [
    { opened: true, forked: true },
    "desktop",
    false,
    "session_resumed:codex:desktop",
  ],
] as const)(
  "only reports a confirmed session resume or explicit fork from the foreground",
  async (reply, destination, fork, reported) => {
    native.invoke.mockImplementation(async (command) => {
      if (command === "resume_session") {
        focused = false;
        return reply;
      }
    });
    const actions = renderHook(
      () =>
        useResourceActions({
          act: async (action) => {
            await action();
          },
          resource,
          user: "alice",
          onNotice: () => {},
          scope: "private-project",
        }),
      {
        wrapper: ({ children }: { children: ReactNode }) => (
          <DesktopUsageProvider state={alice}>{children}</DesktopUsageProvider>
        ),
      },
    );
    await act(async () => {
      await actions.result.current.resume({ tool: "codex", destination }, fork);
    });
    await advance(2_000);
    expect(batches()).toEqual([
      {
        accountId: "alice",
        serviceOrigin: origin,
        events: [
          fork ? "session_fork_started" : "session_resume_started",
          ...("handoff" in reply ? ["session_handoff_prepared"] : []),
          ...(reported ? [reported] : []),
        ],
      },
    ]);
  },
);

test("ignores a retained source connection action after the account changes", async () => {
  native.open.mockResolvedValue("/tmp/example");
  native.invoke.mockResolvedValue(true);
  const action =
    vi.fn<(connect: ReturnType<typeof useConnectProject>) => void>();
  function Probe() {
    const connect = useConnectProject();
    useLayoutEffect(() => {
      action(connect);
    }, [connect]);
    return null;
  }
  const withAccount = (user: string) => (
    <DesktopUsageProvider state={{ ...alice, user }}>
      <Probe />
    </DesktopUsageProvider>
  );
  const app = render(withAccount("alice"));
  const [stale] = action.mock.calls[0];
  app.rerender(withAccount("bob"));
  await stale("project");
  await advance(1_250);
  expect(batches()).toEqual([]);

  const [current] = action.mock.calls[1];
  await current("project");
  await advance(1_250);
  expect(batches()).toEqual([
    {
      accountId: "bob",
      serviceOrigin: origin,
      events: ["source_picker_opened", "source_connected"],
    },
  ]);
});

test.each([
  ["keep", "conflict-1", false, "conflict_resolved:session:keep"],
  ["override", "conflict-1", true, "conflict_resolved:session:override"],
  ["copy", "conflict-1", true, "conflict_resolved:session:copy"],
  ["copy", null, false, undefined],
] as const)(
  "records a queued %s conflict choice once the native side accepts it",
  async (action, conflictId, recovery, reported) => {
    const actions = renderHook(
      () =>
        useResourceActions({
          act: async (run) => {
            await run();
          },
          resource,
          user: "alice",
          onNotice: () => {},
          scope: "private-project",
        }),
      {
        wrapper: ({ children }: { children: ReactNode }) => (
          <DesktopUsageProvider state={alice}>{children}</DesktopUsageProvider>
        ),
      },
    );
    await act(async () => {
      await actions.result.current.sessionAction(
        action,
        conflictId,
        "candidate",
        recovery,
      );
    });
    await advance(2_000);
    expect(native.invoke).toHaveBeenCalledWith(
      recovery ? "resolve_session_recovery" : "session_action",
      expect.anything(),
    );
    expect(batches().flatMap(({ events }) => events)).toEqual(
      reported ? [reported] : [],
    );
  },
);

test("does not record a conflict choice the native side refused", async () => {
  native.invoke.mockImplementation(async (command) => {
    if (command === "session_action") throw new Error("offline");
  });
  const actions = renderHook(
    () =>
      useResourceActions({
        act: async (run) => {
          await run().catch(() => {});
        },
        resource,
        user: "alice",
        onNotice: () => {},
        scope: "private-project",
      }),
    {
      wrapper: ({ children }: { children: ReactNode }) => (
        <DesktopUsageProvider state={alice}>{children}</DesktopUsageProvider>
      ),
    },
  );
  await act(async () => {
    await actions.result.current.sessionAction("keep", "conflict-1", "current");
  });
  await advance(2_000);
  expect(batches()).toEqual([]);
});

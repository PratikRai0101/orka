// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { App } from "./app.js";
import type { Snapshot } from "./types.js";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  isTauri: vi.fn(() => false),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
  vi.unstubAllEnvs();
  vi.unstubAllGlobals();
});

function launch() {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  let resolve!: (value: Snapshot) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<Snapshot>((resolveSnapshot, rejectSnapshot) => {
    resolve = resolveSnapshot;
    reject = rejectSnapshot;
  });
  vi.mocked(invoke).mockImplementation((command) =>
    command === "snapshot" ? promise : Promise.resolve(null),
  );
  render(<App />);
  return { resolve, reject };
}
const signedOut: Snapshot = {
  user: null,
  config: null,
  projects: [],
  resources: [],
  bindings: [],
  conflicts: [],
  activity: [],
  outbox: [],
  errors: [],
  sync: null,
  daemon: null,
  devices: [],
  deviceId: "",
  background: null,
};
const signIn = () =>
  screen.queryByRole("heading", { name: "Sign in to Thencee" });

test("a signed-in launch never shows sign-in before the snapshot resolves", async () => {
  const snapshot = launch();
  expect(signIn()).toBeNull();
  expect(screen.getByRole("status").textContent).toBe("Opening Thencee");
  await act(async () =>
    snapshot.resolve({ ...signedOut, user: "user@example.com" }),
  );
  expect(signIn()).toBeNull();
  expect(screen.queryByText("Opening Thencee")).toBeNull();
});

test("a signed-out snapshot shows the sign-in form", async () => {
  const snapshot = launch();
  await act(async () => snapshot.resolve(signedOut));
  expect(signIn()).toBeTruthy();
});

test("a failed first snapshot shows an error and can recover on retry", async () => {
  vi.mocked(isTauri).mockReturnValue(true);
  const snapshot = launch();
  await act(async () => snapshot.reject(new Error("Database unavailable")));
  expect(screen.getByRole("alert").textContent).toContain(
    "Database unavailable",
  );
  expect(signIn()).toBeNull();
  vi.mocked(invoke).mockResolvedValue(signedOut);
  await act(async () =>
    screen.getByRole("button", { name: "Try again" }).click(),
  );
  expect(signIn()).toBeTruthy();
});

test("a browser without the desktop app explains how to open Thencee", async () => {
  const snapshot = launch();
  await act(async () =>
    snapshot.reject(
      new TypeError("Cannot read properties of undefined (reading 'invoke')"),
    ),
  );
  const alert = screen.getByRole("alert").textContent;
  expect(alert).toContain("On macOS, run bun run dev:profile");
  expect(alert).not.toContain("invoke");
  expect(
    screen
      .getByRole("link", { name: "Open the onboarding preview" })
      .getAttribute("href"),
  ).toBe("/onboarding-preview.html");
  expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
});

test("a production browser shows only the desktop app requirement", async () => {
  vi.stubEnv("DEV", false);
  const snapshot = launch();
  await act(async () => snapshot.reject(new Error("No desktop bridge")));
  expect(screen.getByRole("alert").textContent).toBe(
    "Thencee loads your workspace in the desktop app.",
  );
  expect(screen.queryByRole("link")).toBeNull();
});

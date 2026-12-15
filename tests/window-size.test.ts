import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import test from "node:test";

await test("every platform's main window opens at 1160 × 800 and cannot be made smaller", () => {
  const folder = new URL("../apps/mac/src-tauri/", import.meta.url);
  const configs = readdirSync(folder).filter((name) =>
    /^tauri(\.[a-z]+)?\.conf\.json$/.test(name),
  );
  const windows = configs.flatMap((name) => {
    const config = JSON.parse(readFileSync(new URL(name, folder), "utf8")) as {
      app?: {
        windows?: {
          width?: number;
          height?: number;
          minWidth?: number;
          minHeight?: number;
        }[];
      };
    };
    return (config.app?.windows ?? []).map((window) => ({ name, ...window }));
  });
  assert.deepEqual(windows.map((window) => window.name).sort(), [
    "tauri.conf.json",
    "tauri.linux.conf.json",
    "tauri.windows.conf.json",
  ]);
  for (const window of windows)
    assert.deepEqual(
      [window.width, window.height, window.minWidth, window.minHeight],
      [1160, 800, 1160, 800],
      window.name,
    );
});

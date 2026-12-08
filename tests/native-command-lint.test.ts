import assert from "node:assert/strict";
import test from "node:test";
import { lintRuleIds } from "./lint-sandbox.js";

await test("renderer lint keeps Tauri invoke on the typed bridge", async () => {
  const filePath = "apps/mac/src/components/workspace/zz-lint-sample.ts";
  const cases = [
    [
      'import { invoke as raw } from "@tauri-apps/api/core"; void raw("snapshott");',
      "no-restricted-imports",
    ],
    [
      'import { core } from "@tauri-apps/api"; void core.invoke("snapshott");',
      "no-restricted-imports",
    ],
    [
      'import * as tauri from "@tauri-apps/api"; void tauri.core.invoke("snapshott");',
      "no-restricted-imports",
    ],
    [
      'void import("@tauri-apps/api/core").then(({ invoke }) => invoke("snapshott"));',
      "no-restricted-syntax",
    ],
    [
      'void import(`@tauri-apps/api`).then(({ core }) => core.invoke("snapshott"));',
      "no-restricted-syntax",
    ],
    [
      'void import("@tauri-apps/api/" + "core").then(({ invoke }) => invoke("snapshott"));',
      "no-restricted-syntax",
    ],
    [
      'void import("@tauri-apps/api/core" as const).then(({ invoke }) => invoke("snapshott"));',
      "no-restricted-syntax",
    ],
    ['import { isTauri } from "@tauri-apps/api/core"; void isTauri();', null],
    [
      'import { invoke } from "./product-command.js"; void invoke("snapshot");',
      null,
    ],
    ['void import("@tauri-apps/api/event");', null],
    ["void import(`@tauri-apps/api/event`);", null],
  ] as const;

  const results = await Promise.all(
    cases.map(([source]) => lintRuleIds(source, filePath)),
  );
  cases.forEach(([source, restrictedBy], index) =>
    assert.deepEqual(
      results[index]
        .filter((rule) =>
          /^eslint\(no-restricted-(imports|syntax)\)$/.test(rule),
        )
        .map((rule) => rule.slice(7, -1)),
      restrictedBy ? [restrictedBy] : [],
      source,
    ),
  );
});

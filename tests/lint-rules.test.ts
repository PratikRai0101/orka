import assert from "node:assert/strict";
import test from "node:test";
import { lintRuleIds } from "./lint-sandbox.js";

async function rules(code: string, file = "ui/zz-lint-sample.tsx") {
  return rendererRules(code, `components/${file}`);
}

async function rendererRules(code: string, file: string) {
  return (await lintRuleIds(code, `apps/mac/src/${file}`))
    .filter((rule) => rule.startsWith("orka("))
    .map((rule) => `orka/${rule.slice(5, -1)}`);
}

async function restrictedRules(code: string, file: string) {
  return (await lintRuleIds(code, `apps/mac/src/components/${file}`))
    .filter((rule) => /^eslint\(no-restricted-(imports|syntax)\)$/.test(rule))
    .map((rule) => rule.slice(7, -1));
}

await test("error wording is classified, not matched on screen", async () => {
  for (const code of [
    "export const a = (error: string) => /keychain/i.test(error);",
    "export const a = (message: string) => /^4\\d\\d:/.exec(message);",
    "const stale = /stale/i; export const a = (message: string) => stale.test(message);",
    "const stale = /stale/i; export const a = (message: string) => stale.exec(message);",
    'export const a = (error: unknown) => String(error).includes("403:");',
    'export const a = (error: unknown) => String(error).trim().toLowerCase().includes("403:");',
    'export const a = (q: { error?: string }) => q.error?.includes("x");',
    'export const a = (message: string) => message.startsWith("This invite");',
  ])
    assert.deepEqual(await rules(code), ["orka/no-error-text-match"], code);
  for (const code of [
    'export const a = (error: { source: string }) => error.source.startsWith("history:");',
    "export const a = (name: string) => /^[a-z]+$/.test(name);",
    "export const a = (error: unknown) => String(error);",
    "const pattern = /x/; export const source = pattern.source;\n" +
      "export const a = (message: string, pattern: { test(input: string): boolean }) => pattern.test(message);",
  ])
    assert.deepEqual(await rules(code), [], code);
  assert.deepEqual(
    await rules(
      "export const a = (error: string) => /symlink/i.test(error);",
      "sync/sync-issues.ts",
    ),
    [],
  );
});

await test("links leave Orka through a native handoff", async () => {
  for (const code of [
    'export const A = () => <a href="https://x.test" target="_blank">x</a>;',
    'export const A = () => <a href="http://x.test">x</a>;',
    'export const A = () => <a href={"https://x.test"}>x</a>;',
    'export const A = () => <a href="//x.test">x</a>;',
    'const url = "https://x.test"; export const A = () => <a href={url}>x</a>;',
    'export const A = () => <a href={"https://x.test/" + "docs"}>x</a>;',
    'export const a = () => window.open("https://x.test");',
  ])
    assert.deepEqual(await rules(code), ["orka/no-direct-web-link"], code);
  for (const code of [
    'export const A = () => <a href="#top">x</a>;',
    'export const A = () => <a href="#top" target="_self">x</a>;',
    'const target = "_SELF"; export const A = () => <a href="#top" target={target}>x</a>;',
    "const Panel = ({ target }: { target: string }) => <div>{target}</div>;\n" +
      'export const A = () => <Panel target="_blank" />;',
  ])
    assert.deepEqual(await rules(code), [], code);
});

await test("menus, popovers and selects come from existing components", async () => {
  for (const name of ["popover", "dropdown-menu", "context-menu", "select"])
    assert.deepEqual(
      await rules(
        `import * as P from "@radix-ui/react-${name}";\nexport default P;`,
      ),
      ["orka/no-new-overlay-primitive"],
    );
  for (const code of [
    'export { Root } from "@radix-ui/react-popover";',
    'export * from "@radix-ui/react-select";',
    'export const load = () => import("@radix-ui/react-dropdown-menu");',
    "export const load = () => import(`@radix-ui/react-context-menu`);",
  ])
    assert.deepEqual(
      await rules(code),
      ["orka/no-new-overlay-primitive"],
      code,
    );
  assert.deepEqual(
    await rules(
      'import type { PopoverProps } from "@radix-ui/react-popover";\nexport type Props = PopoverProps;',
    ),
    [],
  );
  assert.deepEqual(
    await rules(
      'import * as P from "@radix-ui/react-popover";\nexport default P;',
      "sync/sync-menu.tsx",
    ),
    [],
  );
});

await test("colors come from design-system tokens", async () => {
  for (const code of [
    'export const a = "#1a1a1a";',
    'export const a = { color: "rgba(0, 0, 0, 0.4)" };',
    "export const a = (n: number) => `hsl(${n} 50% 50%)`;",
    'export const A = () => <div style={{ border: "1px solid #1a1a1a" }} />;',
    'export const a = { color: "var(--text-color, #123456)" };',
    'export const A = () => <div className="bg-[#123456]" />;',
    'export const A = () => <path fill="url(#face) #123456" />;',
  ])
    assert.deepEqual(await rules(code), ["orka/no-color-literal"], code);
  for (const code of [
    'export const a = "var(--surface-1)";',
    'export const a = "PR #205 fixed it";',
    'export const a = "See issue #123456 for details";',
    'export const A = () => <a href="#feed">Feed</a>;',
    'export const A = () => <a href={"#feed"}>Feed</a>;',
    'export const A = () => <path fill="url(#face)" />;',
    'export const A = () => <div style={{ filter: "url(#fade)" }} />;',
  ])
    assert.deepEqual(await rules(code), [], code);
});

await test("folders import only what their boundary allows", async () => {
  const boundary = ["orka/feature-boundaries"];
  assert.deepEqual(
    await rules(
      'import { a } from "../skills/skill-state.js";\nexport default a;',
      "ui/zz-lint-sample.tsx",
    ),
    boundary,
  );
  assert.deepEqual(
    await rules(
      'export { a } from "../library/index-pages.js";',
      "connectors/zz-lint-sample.tsx",
    ),
    boundary,
  );
  assert.deepEqual(
    await rules(
      'export const a = () => import("../sharing/share-dialog.js");',
      "platform/zz-lint-sample.ts",
    ),
    boundary,
  );
  for (const [code, file] of [
    [
      'import { a } from "../platform/desktop-usage.js";\nexport default a;',
      "ui/zz-lint-sample.tsx",
    ],
    [
      'import { a } from "./button.js";\nexport default a;',
      "ui/zz-lint-sample.tsx",
    ],
    [
      'import { a } from "../projects/project-sources.js";\nexport default a;',
      "account/zz-lint-sample.tsx",
    ],
    [
      'import { a } from "../../types.js";\nexport default a;',
      "connectors/zz-lint-sample.tsx",
    ],
    ['import { a } from "react";\nexport default a;', "ui/zz-lint-sample.tsx"],
  ])
    assert.deepEqual(await rules(code, file), [], code);
});

await test("only the loading region may import the Settings draft helper", async () => {
  const draftHelper =
    'export * from "../settings/settings-permission-model.js";';
  assert.deepEqual(await rules(draftHelper, "ui/loading-region.tsx"), []);
  assert.deepEqual(await rules(draftHelper, "ui/button.tsx"), [
    "orka/feature-boundaries",
  ]);
  assert.deepEqual(
    await rules(
      'export * from "../settings/settings-modal.js";',
      "ui/loading-region.tsx",
    ),
    ["orka/feature-boundaries"],
  );
});

await test("component files must live in configured folders", async () => {
  for (const file of [
    "zz-lint-sample.tsx",
    "notifications/zz-lint-sample.tsx",
    "app/zz-lint-sample.tsx",
  ]) {
    assert.deepEqual(await rules("export {};", file), [
      "orka/feature-boundaries",
    ]);
  }
  assert.deepEqual(
    await rendererRules(
      'export * from "./components/notifications/zz-lint-sample.js";',
      "app.tsx",
    ),
    ["orka/feature-boundaries"],
  );
});

await test("entry points compose features without exposing an upward dependency", async () => {
  const feature =
    'export * from "./components/connectors/plugin-authorization.js";';
  assert.deepEqual(await rendererRules(feature, "app.tsx"), []);
  assert.deepEqual(await rendererRules(feature, "app.ts"), [
    "orka/feature-boundaries",
  ]);
  assert.deepEqual(await rendererRules(feature, "zz-lint-sample.ts"), [
    "orka/feature-boundaries",
  ]);
  assert.deepEqual(
    await rules(
      'export { App } from "../../app.js";',
      "connectors/zz-lint-sample.ts",
    ),
    ["orka/feature-boundaries"],
  );
  assert.deepEqual(
    await rules(
      'export { default as source } from "../../app.tsx?raw";',
      "connectors/zz-lint-sample.ts",
    ),
    ["orka/feature-boundaries"],
  );
});

await test("static template and type-query imports obey the boundary", async () => {
  assert.deepEqual(
    await rules(
      "export const load = () => import(`../skills/skill-state.js`);",
    ),
    ["orka/feature-boundaries"],
  );
  assert.deepEqual(
    await rules(
      'export type Skill = typeof import("../skills/skill-state.js");',
    ),
    ["orka/feature-boundaries"],
  );
  assert.deepEqual(
    await rules(
      "export const load = () => import(`../platform/product-command.js`);",
    ),
    [],
  );
});

await test("snapshot types can reference the onboarding model without importing runtime code", async () => {
  assert.deepEqual(
    await rendererRules(
      'export type Info = import("./components/onboarding/model.js").OnboardingInfo;',
      "types.ts",
    ),
    [],
  );
  assert.deepEqual(
    await rendererRules(
      'export { rankedProjects } from "./components/onboarding/model.js";',
      "types.ts",
    ),
    ["orka/feature-boundaries"],
  );
});

await test("renderer code runs on the macOS 12.0 WebKit", async () => {
  for (const code of [
    "export const a = (o: object, k: string) => Object.hasOwn(o, k);",
    'export const a = (o: object, k: string) => Object["hasOwn"](o, k);',
    "export const a = (l: string[]) => l.at(-1);",
    'export const a = (l: string[]) => l["at"](-1);',
    'export const a = (p: string) => p.split("/").at(-1);',
    "export const a = <T,>(v: T) => structuredClone(v);",
    "export const a = <T,>(v: T) => globalThis.structuredClone(v);",
    "export const a = (l: number[]) => l.findLast((n) => n > 1);",
    "export const a = (l: number[]) => l.toSorted();",
    "export const a = () => Promise.withResolvers();",
    "export const a = () => crypto.randomUUID();",
    'export const a = () => window.crypto["randomUUID"]();',
    'export const a = () => globalThis["Object"].groupBy;',
  ])
    assert.deepEqual(await rules(code), ["orka/webkit-baseline"], code);
  for (const code of [
    "export const a = (o: object, k: string) => Object.prototype.hasOwnProperty.call(o, k);",
    "export const a = (l: string[]) => l[l.length - 1];",
    'export const a = (p: string) => p.split("/").pop();',
    'export const a = () => typeof structuredClone === "function";',
    'export const a = () => typeof Object.hasOwn === "function";',
    'export const a = () => typeof globalThis["structuredClone"] === "function";',
    "export const a = (crypto: { randomUUID: () => string }) => crypto.randomUUID();",
    "export const a = (o: object) => Object.keys(o);",
    "export const a = (l: number[]) => [...l].sort();",
  ])
    assert.deepEqual(await rules(code), [], code);
});

await test("dialogs and native commands go through their owners", async () => {
  const dialog =
    'import * as D from "@radix-ui/react-dialog";\nexport default D;';
  const invoke =
    'import { invoke } from "@tauri-apps/api/core";\nexport default invoke;';
  const dynamic = "export const load = (m: string) => import(m);";
  for (const code of [
    dialog,
    invoke,
    'import { core } from "@tauri-apps/api";\nexport default core;',
  ])
    assert.deepEqual(
      await restrictedRules(code, "ui/zz-lint-sample.tsx"),
      ["no-restricted-imports"],
      code,
    );
  for (const code of [
    dynamic,
    'export const load = () => import("@tauri-apps/api/core");',
    "export const load = () => import(`@tauri-apps/api/core`);",
  ])
    assert.deepEqual(
      await restrictedRules(code, "ui/zz-lint-sample.tsx"),
      ["no-restricted-syntax"],
      code,
    );
  assert.deepEqual(await restrictedRules(dialog, "ui/modal.tsx"), []);
  assert.deepEqual(await restrictedRules(invoke, "ui/modal.tsx"), [
    "no-restricted-imports",
  ]);
  assert.deepEqual(
    await restrictedRules(invoke, "platform/product-command.ts"),
    [],
  );
  assert.deepEqual(
    await restrictedRules(dynamic, "platform/product-command.ts"),
    [],
  );
  assert.deepEqual(
    await restrictedRules(dialog, "platform/product-command.ts"),
    ["no-restricted-imports"],
  );
  assert.deepEqual(
    await restrictedRules(dialog, "onboarding/zz-lint-sample.tsx"),
    [],
  );
  assert.deepEqual(
    await restrictedRules(invoke, "onboarding/zz-lint-sample.tsx"),
    ["no-restricted-imports"],
  );
  assert.deepEqual(
    await restrictedRules(
      `${dialog}\n${invoke.replace("export default invoke;", "export { invoke };")}`,
      "onboarding/zz-lint-sample.test.tsx",
    ),
    [],
  );
});

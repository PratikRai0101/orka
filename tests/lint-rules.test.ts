import assert from "node:assert/strict";
import test from "node:test";
import { lintRuleIds } from "./lint-sandbox.js";

type Check = readonly [Promise<string[]>, readonly string[], string?];

async function expectAll(checks: readonly Check[]) {
  const results = await Promise.all(checks.map(([result]) => result));
  checks.forEach(([, expected, message], index) =>
    assert.deepEqual(results[index], expected, message),
  );
}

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
  await expectAll([
    ...[
      "export const a = (error: string) => /keychain/i.test(error);",
      "export const a = (message: string) => /^4\\d\\d:/.exec(message);",
      "const stale = /stale/i; export const a = (message: string) => stale.test(message);",
      "const stale = /stale/i; export const a = (message: string) => stale.exec(message);",
      'export const a = (error: unknown) => String(error).includes("403:");',
      'export const a = (error: unknown) => String(error).trim().toLowerCase().includes("403:");',
      'export const a = (q: { error?: string }) => q.error?.includes("x");',
      'export const a = (message: string) => message.startsWith("This invite");',
    ].map((code): Check => [rules(code), ["orka/no-error-text-match"], code]),
    ...[
      'export const a = (error: { source: string }) => error.source.startsWith("history:");',
      "export const a = (name: string) => /^[a-z]+$/.test(name);",
      "export const a = (error: unknown) => String(error);",
      "const pattern = /x/; export const source = pattern.source;\n" +
        "export const a = (message: string, pattern: { test(input: string): boolean }) => pattern.test(message);",
    ].map((code): Check => [rules(code), [], code]),
    [
      rules(
        "export const a = (error: string) => /symlink/i.test(error);",
        "sync/sync-issues.ts",
      ),
      [],
    ],
  ]);
});

await test("links leave Orka through a native handoff", async () => {
  await expectAll([
    ...[
      'export const A = () => <a href="https://x.test" target="_blank">x</a>;',
      'export const A = () => <a href="http://x.test">x</a>;',
      'export const A = () => <a href={"https://x.test"}>x</a>;',
      'export const A = () => <a href="//x.test">x</a>;',
      'const url = "https://x.test"; export const A = () => <a href={url}>x</a>;',
      'export const A = () => <a href={"https://x.test/" + "docs"}>x</a>;',
      'export const a = () => window.open("https://x.test");',
    ].map((code): Check => [rules(code), ["orka/no-direct-web-link"], code]),
    ...[
      'export const A = () => <a href="#top">x</a>;',
      'export const A = () => <a href="#top" target="_self">x</a>;',
      'const target = "_SELF"; export const A = () => <a href="#top" target={target}>x</a>;',
      "const Panel = ({ target }: { target: string }) => <div>{target}</div>;\n" +
        'export const A = () => <Panel target="_blank" />;',
    ].map((code): Check => [rules(code), [], code]),
  ]);
});

await test("menus, popovers and selects come from existing components", async () => {
  await expectAll([
    ...["popover", "dropdown-menu", "context-menu", "select"].map(
      (name): Check => [
        rules(
          `import * as P from "@radix-ui/react-${name}";\nexport default P;`,
        ),
        ["orka/no-new-overlay-primitive"],
        name,
      ],
    ),
    ...[
      'export { Root } from "@radix-ui/react-popover";',
      'export * from "@radix-ui/react-select";',
      'export const load = () => import("@radix-ui/react-dropdown-menu");',
      "export const load = () => import(`@radix-ui/react-context-menu`);",
    ].map((code): Check => [
      rules(code),
      ["orka/no-new-overlay-primitive"],
      code,
    ]),
    [
      rules(
        'import type { PopoverProps } from "@radix-ui/react-popover";\nexport type Props = PopoverProps;',
      ),
      [],
    ],
    [
      rules(
        'import * as P from "@radix-ui/react-popover";\nexport default P;',
        "sync/sync-menu.tsx",
      ),
      [],
    ],
  ]);
});

await test("colors come from design-system tokens", async () => {
  await expectAll([
    ...[
      'export const a = "#1a1a1a";',
      'export const a = { color: "rgba(0, 0, 0, 0.4)" };',
      "export const a = (n: number) => `hsl(${n} 50% 50%)`;",
      'export const A = () => <div style={{ border: "1px solid #1a1a1a" }} />;',
      'export const a = { color: "var(--text-color, #123456)" };',
      'export const A = () => <div className="bg-[#123456]" />;',
      'export const A = () => <path fill="url(#face) #123456" />;',
    ].map((code): Check => [rules(code), ["orka/no-color-literal"], code]),
    ...[
      'export const a = "var(--surface-1)";',
      'export const a = "PR #205 fixed it";',
      'export const a = "See issue #123456 for details";',
      'export const A = () => <a href="#feed">Feed</a>;',
      'export const A = () => <a href={"#feed"}>Feed</a>;',
      'export const A = () => <path fill="url(#face)" />;',
      'export const A = () => <div style={{ filter: "url(#fade)" }} />;',
    ].map((code): Check => [rules(code), [], code]),
  ]);
});

await test("folders import only what their boundary allows", async () => {
  const boundary = ["orka/feature-boundaries"];
  await expectAll([
    ...(
      [
        [
          'import { a } from "../skills/skill-state.js";\nexport default a;',
          "ui/zz-lint-sample.tsx",
        ],
        [
          'export { a } from "../library/index-pages.js";',
          "connectors/zz-lint-sample.tsx",
        ],
        [
          'export const a = () => import("../sharing/share-dialog.js");',
          "platform/zz-lint-sample.ts",
        ],
      ] as const
    ).map(([code, file]): Check => [rules(code, file), boundary, code]),
    ...(
      [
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
        [
          'import { a } from "react";\nexport default a;',
          "ui/zz-lint-sample.tsx",
        ],
      ] as const
    ).map(([code, file]): Check => [rules(code, file), [], code]),
  ]);
});

await test("only the loading region may import the Settings draft helper", async () => {
  const draftHelper =
    'export * from "../settings/settings-permission-model.js";';
  await expectAll([
    [rules(draftHelper, "ui/loading-region.tsx"), []],
    [rules(draftHelper, "ui/button.tsx"), ["orka/feature-boundaries"]],
    [
      rules(
        'export * from "../settings/settings-modal.js";',
        "ui/loading-region.tsx",
      ),
      ["orka/feature-boundaries"],
    ],
  ]);
});

await test("component files must live in configured folders", async () => {
  await expectAll([
    ...[
      "zz-lint-sample.tsx",
      "notifications/zz-lint-sample.tsx",
      "app/zz-lint-sample.tsx",
    ].map((file): Check => [
      rules("export {};", file),
      ["orka/feature-boundaries"],
      file,
    ]),
    [
      rendererRules(
        'export * from "./components/notifications/zz-lint-sample.js";',
        "app.tsx",
      ),
      ["orka/feature-boundaries"],
    ],
  ]);
});

await test("entry points compose features without exposing an upward dependency", async () => {
  const feature =
    'export * from "./components/connectors/plugin-authorization.js";';
  await expectAll([
    [rendererRules(feature, "app.tsx"), []],
    [rendererRules(feature, "app.ts"), ["orka/feature-boundaries"]],
    [rendererRules(feature, "zz-lint-sample.ts"), ["orka/feature-boundaries"]],
    [
      rules(
        'export { App } from "../../app.js";',
        "connectors/zz-lint-sample.ts",
      ),
      ["orka/feature-boundaries"],
    ],
    [
      rules(
        'export { default as source } from "../../app.tsx?raw";',
        "connectors/zz-lint-sample.ts",
      ),
      ["orka/feature-boundaries"],
    ],
  ]);
});

await test("static template and type-query imports obey the boundary", async () => {
  await expectAll([
    [
      rules("export const load = () => import(`../skills/skill-state.js`);"),
      ["orka/feature-boundaries"],
    ],
    [
      rules('export type Skill = typeof import("../skills/skill-state.js");'),
      ["orka/feature-boundaries"],
    ],
    [
      rules(
        "export const load = () => import(`../platform/product-command.js`);",
      ),
      [],
    ],
  ]);
});

await test("snapshot types can reference the onboarding model without importing runtime code", async () => {
  await expectAll([
    [
      rendererRules(
        'export type Info = import("./components/onboarding/model.js").OnboardingInfo;',
        "types.ts",
      ),
      [],
    ],
    [
      rendererRules(
        'export { rankedProjects } from "./components/onboarding/model.js";',
        "types.ts",
      ),
      ["orka/feature-boundaries"],
    ],
  ]);
});

await test("renderer code runs on the macOS 12.0 WebKit", async () => {
  await expectAll([
    ...[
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
    ].map((code): Check => [rules(code), ["orka/webkit-baseline"], code]),
    ...[
      "export const a = (o: object, k: string) => Object.prototype.hasOwnProperty.call(o, k);",
      "export const a = (l: string[]) => l[l.length - 1];",
      'export const a = (p: string) => p.split("/").pop();',
      'export const a = () => typeof structuredClone === "function";',
      'export const a = () => typeof Object.hasOwn === "function";',
      'export const a = () => typeof globalThis["structuredClone"] === "function";',
      "export const a = (crypto: { randomUUID: () => string }) => crypto.randomUUID();",
      "export const a = (o: object) => Object.keys(o);",
      "export const a = (l: number[]) => [...l].sort();",
    ].map((code): Check => [rules(code), [], code]),
  ]);
});

await test("dialogs and native commands go through their owners", async () => {
  const dialog =
    'import * as D from "@radix-ui/react-dialog";\nexport default D;';
  const invoke =
    'import { invoke } from "@tauri-apps/api/core";\nexport default invoke;';
  const dynamic = "export const load = (m: string) => import(m);";
  await expectAll([
    ...[
      dialog,
      invoke,
      'import { core } from "@tauri-apps/api";\nexport default core;',
    ].map((code): Check => [
      restrictedRules(code, "ui/zz-lint-sample.tsx"),
      ["no-restricted-imports"],
      code,
    ]),
    ...[
      dynamic,
      'export const load = () => import("@tauri-apps/api/core");',
      "export const load = () => import(`@tauri-apps/api/core`);",
    ].map((code): Check => [
      restrictedRules(code, "ui/zz-lint-sample.tsx"),
      ["no-restricted-syntax"],
      code,
    ]),
    [restrictedRules(dialog, "ui/modal.tsx"), []],
    [restrictedRules(invoke, "ui/modal.tsx"), ["no-restricted-imports"]],
    [restrictedRules(invoke, "platform/product-command.ts"), []],
    [restrictedRules(dynamic, "platform/product-command.ts"), []],
    [
      restrictedRules(dialog, "platform/product-command.ts"),
      ["no-restricted-imports"],
    ],
    [restrictedRules(dialog, "onboarding/zz-lint-sample.tsx"), []],
    [
      restrictedRules(invoke, "onboarding/zz-lint-sample.tsx"),
      ["no-restricted-imports"],
    ],
    [
      restrictedRules(
        `${dialog}\n${invoke.replace("export default invoke;", "export { invoke };")}`,
        "onboarding/zz-lint-sample.test.tsx",
      ),
      [],
    ],
  ]);
});

import js from "@eslint/js";
import { defineConfig } from "eslint/config";
import globals from "globals";
import tseslint from "typescript-eslint";
import reactHooks from "eslint-plugin-react-hooks";
import orka from "./scripts/lint-rules.js";

const dialogOwners = [
  "apps/mac/src/components/ui/modal.tsx",
  "apps/mac/src/components/onboarding/**",
];
const dialogImport = {
  name: "@radix-ui/react-dialog",
  message:
    "Use Modal or Drawer from components/ui/modal.js so every dialog shares one frame.",
};
const bridgeOwners = [
  "apps/mac/src/components/platform/product-command.ts",
  "apps/mac/src/components/platform/desktop-usage.tsx",
  "apps/mac/src/**/*.test.{ts,tsx}",
];
const bridgeMessage =
  "Use invoke from components/platform/product-command.js so command names are checked and outcomes are recorded once.";
const bridgeImports = [
  {
    name: "@tauri-apps/api/core",
    importNames: ["invoke"],
    message: bridgeMessage,
  },
  { name: "@tauri-apps/api", importNames: ["core"], message: bridgeMessage },
];
const bridgeDynamicImports = [
  {
    selector:
      'ImportExpression:not([source.type="Literal"]):not([source.type="TemplateLiteral"][source.expressions.length=0])',
    message:
      "Use a string literal for dynamic renderer imports so ESLint can enforce the native command bridge.",
  },
  ...bridgeImports.map(({ name }) => ({
    selector: `ImportExpression:matches([source.value="${name}"], [source.expressions.length=0][source.quasis.0.value.cooked="${name}"])`,
    message: bridgeMessage,
  })),
];

const component = (...names) =>
  names.map((name) => `apps/mac/src/components/${name}`);
const errorClassifiers = component(
  "projects/project-invite.ts",
  "skills/skill-status.ts",
  "sync/sync-issues.ts",
  "sync/sync-panel-model.ts",
  "ui/toast-copy.ts",
);
const unclassifiedErrors = component(
  "access/governance-dialog.tsx",
  "onboarding/recovery-step.tsx",
  "onboarding/use-onboarding.ts",
  "settings/settings-danger.tsx",
  "settings/settings-members.tsx",
  "settings/settings-modal.tsx",
  "settings/settings-permissions.tsx",
  "account/sign-in-form.tsx",
  "sharing/reviews-page.tsx",
  "skills/skill-review-overlay.tsx",
  "projects/use-repositories.ts",
);
const webLinkOwners = component(
  "updates/desktop-updates.tsx",
  "account/onboarding-auth-layout.tsx",
  "reader/resource-content.tsx",
);
const overlayOwners = component(
  "updates/desktop-updates.tsx",
  "skills/global-skill-import.tsx",
  "library/index-access.tsx",
  "library/index-menus.tsx",
  "ui/item-menu.tsx",
  "access/permission-select.tsx",
  "workspace/project-navigation.tsx",
  "projects/repository-filter.tsx",
  "library/resource-actions.tsx",
  "sync/sync-menu.tsx",
);

const shared = ["root", "hooks", "lib", "platform", "ui"];
const featureDependencies = {
  root: [],
  lib: ["root"],
  hooks: ["root", "lib"],
  platform: ["root", "lib"],
  ui: ["root", "hooks", "lib", "platform"],
  connectors: shared,
  dev: shared,
  "menu-bar": shared,
  inbox: [...shared, "library"],
  updates: shared,
  account: [...shared, "projects"],
  access: [...shared, "library", "projects", "reader", "sharing", "workspace"],
  env: [...shared, "access", "library", "projects"],
  library: [
    ...shared,
    "access",
    "projects",
    "reader",
    "sessions",
    "sharing",
    "skills",
    "sync",
  ],
  onboarding: [...shared, "access", "account", "projects", "sync"],
  projects: [...shared, "access", "library", "sync", "workspace"],
  reader: [
    ...shared,
    "access",
    "library",
    "projects",
    "sessions",
    "skills",
    "sync",
  ],
  sessions: [...shared, "access", "library", "projects", "reader", "skills"],
  settings: [
    ...shared,
    "access",
    "account",
    "connectors",
    "library",
    "onboarding",
    "projects",
    "sharing",
    "sync",
    "updates",
    "workspace",
  ],
  sharing: [
    ...shared,
    "access",
    "library",
    "projects",
    "reader",
    "skills",
    "sync",
  ],
  skills: [
    ...shared,
    "access",
    "library",
    "projects",
    "reader",
    "sharing",
    "sync",
  ],
  sync: [...shared, "access", "library", "projects", "workspace"],
  workspace: [...shared, "access", "library", "sessions", "skills", "sync"],
};
const appDependencies = Object.keys(featureDependencies);
const featureImportExceptions = {
  "components/ui/loading-region.tsx": [
    "components/settings/settings-permission-model.js",
  ],
};
const featureTypeImportExceptions = {
  "types.ts": ["components/onboarding/model.js"],
};

export default defineConfig(
  {
    ignores: [
      "**/node_modules/**",
      "**/dist/**",
      "**/target/**",
      "**/gen/**",
      "artifacts/**",
      ".runtime/**",
      "server/**",
      ".agents/skills/fluid-functionalism/**",
      ".claude/skills/fluid-functionalism/**",
    ],
  },
  {
    files: ["**/*.{js,mjs,cjs,ts,tsx}"],
    extends: [js.configs.recommended],
    languageOptions: { globals: globals.node },
  },
  {
    files: ["**/*.{ts,tsx}"],
    extends: [tseslint.configs.recommended],
    languageOptions: {
      parserOptions: {
        projectService: true,
        tsconfigRootDir: import.meta.dirname,
      },
    },
    rules: {
      "@typescript-eslint/no-floating-promises": "error",
      "@typescript-eslint/no-misused-promises": "error",
    },
  },
  {
    files: ["apps/mac/src/**/*.{ts,tsx}"],
    languageOptions: { globals: globals.browser },
    plugins: { "react-hooks": reactHooks },
    rules: {
      "react-hooks/rules-of-hooks": "error",
      "react-hooks/exhaustive-deps": "error",
    },
  },
  {
    files: ["apps/mac/src/**/*.{ts,tsx}"],
    ignores: [...dialogOwners, ...bridgeOwners],
    rules: {
      "no-restricted-imports": [
        "error",
        { paths: [dialogImport, ...bridgeImports] },
      ],
    },
  },
  {
    files: dialogOwners,
    ignores: bridgeOwners,
    rules: { "no-restricted-imports": ["error", { paths: bridgeImports }] },
  },
  {
    files: ["apps/mac/src/**/*.{ts,tsx}"],
    ignores: bridgeOwners,
    rules: { "no-restricted-syntax": ["error", ...bridgeDynamicImports] },
  },
  {
    files: bridgeOwners,
    ignores: dialogOwners,
    rules: { "no-restricted-imports": ["error", { paths: [dialogImport] }] },
  },
  {
    files: ["apps/mac/src/**/*.{ts,tsx}"],
    ignores: ["apps/mac/src/**/*.test.{ts,tsx}"],
    plugins: { orka },
    rules: {
      "orka/no-error-text-match": "error",
      "orka/no-direct-web-link": "error",
      "orka/no-new-overlay-primitive": "error",
      "orka/no-color-literal": "error",
      "orka/feature-boundaries": [
        "error",
        { ...featureDependencies, app: appDependencies },
        featureImportExceptions,
        featureTypeImportExceptions,
      ],
      "orka/webkit-baseline": "error",
    },
  },
  {
    files: [...errorClassifiers, ...unclassifiedErrors],
    rules: { "orka/no-error-text-match": "off" },
  },
  {
    files: webLinkOwners,
    rules: { "orka/no-direct-web-link": "off" },
  },
  {
    files: overlayOwners,
    rules: { "orka/no-new-overlay-primitive": "off" },
  },
  {
    files: ["apps/mac/src/components/reader/pierre-diffs-compat.ts"],
    rules: { "orka/no-color-literal": "off" },
  },
  {
    files: ["tests/ui/**/*.ts", "tests/e2e/**/*.ts"],
    languageOptions: { globals: globals.browser },
    rules: { "@typescript-eslint/no-explicit-any": "off" },
  },
);

import { existsSync, readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

// The sync engine will move into crates that other hosts share. Until then it
// lives beside the desktop app, and this check keeps the dependency one-way:
// engine modules use each other and reach the app only through `crate::host`.
// No engine code may use Tauri or a desktop module; the app's Tauri commands
// for engine functions live in `engine_commands`. Test code is not checked.
// thencee's engine is this crate built without the `desktop` feature, so the
// crate root declares each other desktop module only with that feature.

export type Boundary = {
  engine: string[];
  desktop: string[];
  /** Desktop modules that the engine build keeps. */
  engineBuild: string[];
};

/** Indexing, local state, sync and the assistant integrations it serves. */
const engine = [
  "account_profile",
  "agent_sessions",
  "antigravity_sessions",
  "attention",
  "claude_import",
  "codex_import",
  "codex_skills",
  "codex_trust",
  "compat",
  "context_sharing",
  "db",
  "device_metadata",
  "git_artifacts",
  "global_skills",
  "governance",
  "handoffs",
  "history",
  "host",
  "indexer",
  "intake_receipts",
  "linux_platform",
  "local_edit_watch",
  "local_resources",
  "memory_context",
  "memory_upload",
  "memory_upload_review",
  "native",
  "onboarding",
  "opencode_sessions",
  "packages",
  "pi_sessions",
  "plans",
  "plugin_operations",
  "private_cloud",
  "projects",
  "repair",
  "repositories",
  "resource_commands",
  "scan_cache",
  "selective_sharing",
  "session_forks",
  "session_launcher",
  "session_presentation",
  "session_redaction",
  "session_translation",
  "settings",
  "skill_decision",
  "skill_reconciliation",
  "skill_usage",
  "sources",
  "sync",
  "sync_heartbeat",
  "sync_queue",
  "sync_schedule",
  "team_compact_session",
  "transcript",
  "upload_review",
  "windows_platform",
  "worktree_integration",
  "worktrees",
];

/** The application hosts around the engine. `main` is the crate root. */
const desktop = [
  "main",
  "app_record",
  "auth",
  "bundles",
  "commands",
  "desktop_usage",
  "doctor",
  "engine_commands",
  "headless_sync",
  "inbox",
  "main_window",
  "menu_bar",
  "plugin_broker",
  "plugin_connection",
  "plugin_mcp",
  "plugin_process",
  "plugin_update",
  "profiles",
  "session_cleanup",
  "settings_lifecycle",
  "standalone_engine",
  "test_support",
  "updates",
];

/** The engine's entry point, and the `--orka-sync` host whose summary it prints. */
const engineBuild = ["headless_sync", "standalone_engine"];

type File = { module: string; path: string; depth: number; code: string };

const testGate = /#\[cfg\(\s*(?:all\(\s*)?test\b[^\]]*\]/;
/** The comma-separated terms of a cfg list such as the inside of `all(...)`. */
const terms = (list: string) => {
  const found: string[] = [];
  let depth = 0;
  let start = 0;
  for (let index = 0; index < list.length; index++) {
    if (list[index] === "(") depth++;
    else if (list[index] === ")") depth--;
    else if (list[index] === "," && depth === 0) {
      found.push(list.slice(start, index));
      start = index + 1;
    }
  }
  return [...found, list.slice(start)];
};
/** Whether a cfg predicate holds only with the desktop feature, directly or as a term of `all(...)`. */
const needsDesktop = (predicate: string): boolean => {
  const all = /^\s*all\s*\(([\s\S]*)\)\s*$/.exec(predicate);
  return all
    ? terms(all[1]).some(needsDesktop)
    : /^\s*feature\s*=\s*"desktop"\s*$/.test(predicate);
};
const desktopGated = (attributes: string) =>
  [...attributes.matchAll(/#\[cfg\(([\s\S]*?)\)\]/g)].some(([, predicate]) =>
    needsDesktop(predicate),
  );
const declarations =
  /((?:#\[[^\]]*\]\s*)*)(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;/g;
const blank = (text: string) => text.replace(/[^\n]/g, " ");

/** Blanks comments and, unless kept, string and character literals. Offsets and lines stay put. */
function strip(text: string, keepStrings = false) {
  const token =
    /\/\/[^\n]*|\/\*|(?<!\w)b?r(#*)"[\s\S]*?"\1|(?<!\w)b?"(?:\\[\s\S]|[^"\\])*"|'(?:\\(?:u\{[\da-fA-F]+\}|x[\da-fA-F]{2}|[^\n])|[^\\'\n])'/g;
  let out = "";
  let last = 0;
  for (let match = token.exec(text); match; match = token.exec(text)) {
    let end = token.lastIndex;
    if (match[0] === "/*") {
      for (let depth = 1; depth > 0 && end < text.length;) {
        const nested = text.startsWith("/*", end);
        if (nested || text.startsWith("*/", end)) {
          depth += nested ? 1 : -1;
          end += 2;
        } else end += 1;
      }
      token.lastIndex = end;
    }
    const span = text.slice(match.index, end);
    const literal = !span.startsWith("/");
    out +=
      text.slice(last, match.index) +
      (literal && keepStrings ? span : blank(span));
    last = end;
  }
  return out + text.slice(last);
}

/** The offset of the bracket that closes the one at `open`. */
function closing(code: string, open: number) {
  let depth = 0;
  for (let at = open; at < code.length; at += 1) {
    if ("([{".includes(code[at])) depth += 1;
    else if (")]}".includes(code[at])) {
      depth -= 1;
      if (depth === 0) return at;
    }
  }
  return code.length;
}

const item =
  /(?:pub(?:\([^)]*\))?\s+)?(?:(?:async|const|unsafe|extern)\s+)*(?:(?:fn|mod|impl|struct|enum|union|trait|use|static|const|type)\b|\w+!)/y;

/** The end of the item, statement or field that starts at `start`, after its attributes. */
function itemEnd(code: string, start: number) {
  let at = start;
  for (;;) {
    while (/\s/.test(code[at])) at += 1;
    if (!code.startsWith("#[", at)) break;
    at = closing(code, at + 1) + 1;
  }
  item.lastIndex = at;
  const declared = item.test(code);
  let depth = 0;
  for (; at < code.length; at += 1) {
    const char = code[at];
    if ("([{".includes(char)) depth += 1;
    else if (")]}".includes(char)) {
      depth -= 1;
      if (depth < 0) return at;
      if (depth === 0 && char === "}") return at + 1;
    } else if (depth === 0 && (char === ";" || (char === "," && !declared)))
      return at + 1;
  }
  return code.length;
}

/** Blanks every item, statement or field compiled only in tests. */
function withoutTests(code: string) {
  let out = code;
  for (const match of code.matchAll(new RegExp(testGate, "g"))) {
    const end = itemEnd(code, match.index + match[0].length);
    out =
      out.slice(0, match.index) +
      blank(code.slice(match.index, end)) +
      out.slice(end);
  }
  return out;
}

/** Expands a use tree such as `crate::{db::{self, Result}, sync}` into its paths. */
function expand(tree: string): string[][] {
  const open = tree.indexOf("{");
  if (open < 0)
    return [
      tree
        .replace(/^\s*::/, "")
        .split("::")
        .map((part) => part.trim()),
    ];
  const head = tree
    .slice(0, open)
    .split("::")
    .map((part) => part.trim())
    .filter(Boolean);
  const end = closing(tree, open);
  const parts: string[] = [];
  let depth = 0;
  let start = open + 1;
  for (let at = start; at < end; at += 1) {
    if (tree[at] === "{") depth += 1;
    else if (tree[at] === "}") depth -= 1;
    else if (tree[at] === "," && depth === 0) {
      parts.push(tree.slice(start, at));
      start = at + 1;
    }
  }
  parts.push(tree.slice(start, end));
  return parts
    .filter((part) => part.trim())
    .flatMap((part) => expand(part).map((path) => [...head, ...path]));
}

/** The Tauri crate or one of its plugins, as the first segment of a path. */
const tauriCrate = /^tauri(?:_plugin_\w+)?$/;

/** Where a path starts: not inside a word or after `::`. A single colon may come first, as in `json!({"key":crate::x})`. */
const pathStart = String.raw`(?<!\w|::\s*)`;

/** What breaks the boundary in the crate whose root module is `source/main.rs`. */
export function check(source: string, boundary: Boundary) {
  const files: File[] = [];
  const testModules = new Set<string>();
  /** The attributes of each module the crate root declares. */
  const rootAttributes = new Map<string, string>();

  /** Follows `mod` declarations from `path`, skipping modules compiled only in tests. */
  const discover = (
    path: string,
    module: string,
    depth: number,
    ownsDirectory: boolean,
  ) => {
    if (!existsSync(path)) throw new Error(`Missing module file: ${path}`);
    const text = readFileSync(path, "utf8");
    const kept = strip(text, true);
    const stripped = strip(text);
    const code = withoutTests(stripped);
    files.push({ module, path, depth, code });
    if (depth === 0)
      for (const [, attributes, name] of stripped.matchAll(declarations))
        if (testGate.test(attributes)) testModules.add(name);
    for (const match of code.matchAll(declarations)) {
      const attributes = kept.slice(match.index, match.index + match[1].length);
      if (depth === 0) rootAttributes.set(match[2], attributes);
      const owner = depth === 0 ? match[2] : module;
      const chosen = [
        ...attributes.matchAll(
          /#\[(cfg_attr\([^\]]*?)?\bpath\s*=\s*"([^"]+)"/g,
        ),
      ].map(([, condition, file]) => ({
        conditional: Boolean(condition),
        file,
      }));
      // A cfg_attr path replaces the conventional file only where its condition holds.
      if (chosen.every(({ conditional }) => conditional)) {
        const directory = ownsDirectory
          ? dirname(path)
          : path.slice(0, -".rs".length);
        const conventional = [
          join(directory, `${match[2]}.rs`),
          join(directory, match[2], "mod.rs"),
        ];
        const file =
          conventional.find((candidate) => existsSync(candidate)) ??
          conventional[0];
        discover(file, owner, depth + 1, basename(file) === "mod.rs");
      }
      for (const { file } of chosen)
        discover(join(dirname(path), file), owner, depth + 1, true);
    }
  };
  discover(join(source, "main.rs"), "main", 0, true);

  const modules = new Set(files.map((file) => file.module));
  const engineModules = new Set(boundary.engine);
  const desktopModules = new Set(boundary.desktop);
  const problems: string[] = [];
  for (const module of modules)
    if (engineModules.has(module) === desktopModules.has(module))
      problems.push(
        `${module} must be listed once, as an engine or a desktop module.`,
      );
  for (const module of [...boundary.engine, ...boundary.desktop])
    if (!modules.has(module))
      problems.push(`${module} is listed but not declared.`);
  for (const [module, attributes] of rootAttributes)
    if (
      desktopModules.has(module) &&
      !boundary.engineBuild.includes(module) &&
      !desktopGated(attributes)
    )
      problems.push(
        `${module} is a desktop module, so main.rs must declare it with #[cfg(feature = "desktop")].`,
      );

  const found = new Map<string, string[]>();
  /** Module names that each engine module's root file brings into scope, by local name. */
  const imports = new Map<string, Map<string, string>>();
  for (const file of files.filter(({ module }) => engineModules.has(module))) {
    let { code } = file;
    const record = (offset: number, target: string) => {
      const key = `${file.module} -> ${target}`;
      const place = `${file.path}:${code.slice(0, offset).split("\n").length}`;
      found.set(key, [...(found.get(key) ?? []), place]);
    };
    // `name` is a top-level module or an item of the crate root.
    const reach = (offset: number, name: string, symbol?: string) => {
      if (testModules.has(name)) return;
      if (!modules.has(name)) record(offset, `main::${name}`);
      else if (desktopModules.has(name))
        record(offset, symbol ? `${name}::${symbol}` : name);
    };
    const blocks = [...code.matchAll(/\bmod\s+\w+\s*\{/g)].map((match) => {
      const open = match.index + match[0].length - 1;
      return [open, closing(code, open)];
    });
    // The path from the crate root, if `path` at `offset` leads through it.
    const resolve = (path: string[], offset: number) => {
      if (path[0] === "crate") return path.slice(1);
      const levels = path.findIndex((part) => part !== "super");
      const depth =
        file.depth +
        blocks.filter(([open, close]) => offset > open && offset < close)
          .length;
      // An enclosing module's name for a top-level module is taken to import it.
      if (levels === depth || (levels > 0 && modules.has(path[levels])))
        return path.slice(levels);
      return undefined;
    };

    const uses = [...code.matchAll(/\buse\s+([^;]+);/g)].flatMap((match) =>
      expand(match[1]).map((path) => {
        const [last, alias] = path[path.length - 1].split(/\s+as\s+/);
        return {
          offset: match.index,
          path: [...path.slice(0, -1), last],
          alias,
        };
      }),
    );
    // Other names for the Tauri crate, as in `use tauri as t;`, and for this crate.
    const tauriNames = ["tauri(?:_plugin_\\w+)?"];
    const crateNames = new Set(["crate"]);
    // A re-exported name for this crate would let other modules reach the desktop through it.
    const nameCrate = (offset: number, alias: string) => {
      crateNames.add(alias);
      if (/\bpub\s*(?:\([^)]*\)\s*)?$/.test(code.slice(0, offset)))
        reach(offset, "main");
    };
    for (const { offset, path, alias } of uses)
      if (
        tauriCrate.test(path[0]) &&
        (path.length === 1 || (path.length === 2 && path[1] === "self"))
      ) {
        if (path.length === 1) record(offset, "tauri");
        if (alias) tauriNames.push(alias);
      } else if (alias && path.length === 1 && path[0] === "crate")
        nameCrate(offset, alias);
    for (const match of code.matchAll(
      /\bextern\s+crate\s+(\w+)(?:\s+as\s+(\w+))?\s*;/g,
    )) {
      const [, name, alias] = match;
      if (tauriCrate.test(name)) {
        record(match.index, "tauri");
        if (alias) tauriNames.push(alias);
      } else if (name === "self" && alias) nameCrate(match.index, alias);
    }
    const tauriPaths = new RegExp(
      `${pathStart}(?:::\\s*)?(?:${tauriNames.join("|")})\\s*::`,
      "g",
    );
    for (const match of code.matchAll(tauriPaths)) record(match.index, "tauri");

    const aliases = new Map<string, string>(
      file.depth > 1 && /\buse\s+super\s*::\s*\*/.test(code)
        ? imports.get(file.module)
        : [],
    );
    // A path may lead through an imported module, as in `self::updates::executable`.
    const locate = (path: string[], offset: number) => {
      const local = path[0] === "self" ? path.slice(1) : path;
      if (crateNames.has(local[0]))
        return resolve(["crate", ...local.slice(1)], offset);
      const module = aliases.get(local[0]);
      return module ? [module, ...local.slice(1)] : resolve(local, offset);
    };
    const imported = (name?: string, symbol?: string) =>
      name !== undefined && modules.has(name) && (symbol ?? "self") === "self";
    // Repeat until no import is new: `use self::updates as u;` builds on `use crate::updates;`.
    for (let size = -1; size !== aliases.size;) {
      size = aliases.size;
      for (const { offset, path, alias } of uses) {
        const [name, symbol] = locate(path, offset) ?? [];
        if (name === "*")
          for (const module of modules) aliases.set(module, module);
        else if (imported(name, symbol)) aliases.set(alias ?? name, name);
      }
    }
    // Importing a desktop module, or everything in the crate root, counts as well,
    // so a re-export cannot hide it.
    for (const { offset, path } of uses) {
      const [name, symbol] = locate(path, offset) ?? [];
      if (name === "*") reach(offset, "main", "*");
      else if (name !== undefined)
        reach(offset, name, imported(name, symbol) ? undefined : symbol);
    }
    if (file.depth === 1) imports.set(file.module, aliases);
    // The path scan below would count use declarations again.
    code = code.replace(/\buse\s+[^;]+;/g, blank);

    for (const match of code.matchAll(
      new RegExp(`${pathStart}\\w+(?:\\s*::\\s*\\w+)+`, "g"),
    )) {
      const path = match[0].split("::").map((part) => part.trim());
      const [name, symbol] = locate(path, match.index) ?? [];
      if (name !== undefined) reach(match.index, name, symbol);
    }
  }

  for (const [key, places] of found)
    problems.push(`${key} (${places.join(", ")})`);
  return problems;
}

if (import.meta.main) {
  const problems = check("apps/mac/src-tauri/src", {
    engine,
    desktop,
    engineBuild,
  });
  if (problems.length) {
    console.error(
      [
        "The sync engine reaches the desktop app:",
        ...problems.map((problem) => `  ${problem}`),
        "Engine code may not use Tauri or a desktop module. Register Tauri commands in engine_commands.rs, and pass what the engine needs from the app through crate::host.",
      ].join("\n"),
    );
    process.exit(1);
  }
  console.log(
    `Engine boundary passed: ${engine.length} engine modules use neither Tauri nor the ${desktop.length} desktop modules.`,
  );
}

// thencee, in cli/, carries copies of desktop app code until the shared
// engine is extracted. cli/mirror.lock lists every app item it copies or
// follows, with the SHA-256 of the item's source, so a change to one of them
// fails this check instead of drifting unnoticed:
//
//   bun scripts/cli-mirror.ts            check the items
//   bun scripts/cli-mirror.ts --update   record their current hashes
//
// `bun run check:repository` runs the check on every pull request.
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const LOCK = "cli/mirror.lock";
const APP = "apps/mac/src-tauri/src";
const INTERFACE = "apps/mac/src";
const REPOSITORY = fileURLToPath(new URL("..", import.meta.url));

const typeScript = (file: string) => /\.tsx?$/.test(file);

// Where a file in the lock is: Rust under the app's native source, and
// TypeScript under its interface's.
function folder(file: string) {
  return typeScript(file) ? INTERFACE : APP;
}

type Entry = { file: string; item: string; sha256: string };

function readLock(root: string) {
  const lines = readFileSync(join(root, LOCK), "utf8").split("\n");
  const entries = lines.flatMap((line, index): Entry[] => {
    if (!line.trim() || line.startsWith("#")) return [];
    const [file, item, sha256, ...rest] = line.trim().split(/\s+/);
    if (!sha256 || rest.length > 0 || !/^(\w+::)?\w+$/.test(item))
      throw new Error(
        `${LOCK}:${index + 1} isn't "<file> <item> <sha256>": ${line}`,
      );
    return [{ file, item, sha256 }];
  });
  return {
    header: lines.filter((line) => line.startsWith("#")),
    entries,
  };
}

// Where the item that starts at `start` ends. Strings, characters and
// comments are skipped, so a brace or semicolon inside one doesn't count.
function itemEnd(text: string, start: number, constant: boolean) {
  const raw = /b?r(#*)"/y;
  const character = /'(?:\\.[^']*|[^'\\])'/y;
  let depth = 0;
  let index = start;
  while (index < text.length) {
    if (text.startsWith("//", index)) {
      const end = text.indexOf("\n", index);
      index = end < 0 ? text.length : end;
      continue;
    }
    if (text.startsWith("/*", index)) {
      const end = text.indexOf("*/", index + 2);
      index = end < 0 ? text.length : end + 2;
      continue;
    }
    raw.lastIndex = index;
    const rawString = raw.exec(text);
    if (rawString && !/\w/.test(text[index - 1] ?? "")) {
      const close = `"${rawString[1]}`;
      const end = text.indexOf(close, raw.lastIndex);
      index = end < 0 ? text.length : end + close.length;
      continue;
    }
    const at = text[index];
    if (at === '"') {
      index++;
      while (index < text.length && text[index] !== '"')
        index += text[index] === "\\" ? 2 : 1;
      index++;
      continue;
    }
    character.lastIndex = index;
    if (at === "'" && character.exec(text)) {
      index = character.lastIndex;
      continue;
    }
    if ("([{".includes(at)) depth++;
    else if (")]}".includes(at)) {
      depth--;
      // A function ends with its body; a constant with its semicolon.
      if (at === "}" && depth === 0 && !constant) return index + 1;
    } else if (at === ";" && depth === 0) return index + 1;
    index++;
  }
  return text.length;
}

/**
 * Every definition of `item` in a Rust file, with the attributes above it,
 * since `#[cfg]` variants are separate definitions. `name` is a function,
 * `NAME` a constant and `Type::name` the first such method after `impl Type`.
 */
export function extract(text: string, item: string): string[] {
  const constant = /^[A-Z][A-Z0-9_]*$/.test(item);
  let name = item;
  let from = 0;
  if (item.includes("::")) {
    const [type, method] = item.split("::");
    const impl = new RegExp(`^impl(?:<[^>]*>)? ${type}\\b`, "m").exec(text);
    if (!impl) return [];
    from = impl.index;
    name = method;
  }
  const visibility = String.raw`^[ \t]*(?:pub(?:\([^)]*\))? )?`;
  const pattern = new RegExp(
    constant
      ? `${visibility}const ${name}\\b`
      : `${visibility}(?:const )?(?:async )?(?:unsafe )?fn ${name}\\b`,
    "gm",
  );
  pattern.lastIndex = from;
  const found: string[] = [];
  for (let match = pattern.exec(text); match; match = pattern.exec(text)) {
    const above = text.slice(0, match.index).split("\n").slice(0, -1);
    const attributes: string[] = [];
    while (above.at(-1)?.trim().startsWith("#["))
      attributes.unshift(above.pop()!);
    const body = text.slice(match.index, itemEnd(text, match.index, constant));
    found.push([...attributes, body].join("\n"));
    if (item.includes("::")) break;
  }
  return found;
}

/**
 * A top-level TypeScript function, as the repository's formatter lays it
 * out: its `function` line when that ends with `}`, and otherwise up to the
 * first line that is only `}` in its code, not in a template literal or a
 * comment. Its return type can hold braces, so the Rust rules can't find
 * its end.
 */
export function extractFunction(text: string, name: string): string[] {
  const start = new RegExp(
    `^(?:export )?(?:async )?function ${name}\\b.*$`,
    "m",
  ).exec(text);
  if (!start) return [];
  if (start[0].endsWith("}")) return [start[0]];
  return [text.slice(start.index, functionEnd(text, start.index))];
}

// Words after which a `/` starts a regular expression, not a division.
const beforeRegex = new Set([
  "await",
  "case",
  "delete",
  "do",
  "else",
  "in",
  "instanceof",
  "new",
  "of",
  "return",
  "throw",
  "typeof",
  "void",
  "yield",
]);

/**
 * Where the code from `start` reaches a line that is only `}`. It skips
 * strings, regular expressions and comments, which could hold a backtick,
 * and template literals, which can hold such a line, with the code in
 * their `${…}` as code.
 */
function functionEnd(text: string, start: number) {
  // The brace depth at which each open `${` closes.
  const open: number[] = [];
  let depth = 0;
  let template = false;
  let index = start;
  while (index < text.length) {
    const at = text[index];
    if (template) {
      if (at === "\\") index += 2;
      else if (at === "`") {
        template = false;
        index++;
      } else if (text.startsWith("${", index)) {
        open.push(depth++);
        template = false;
        index += 2;
      } else index++;
      continue;
    }
    if (
      at === "\n" &&
      open.length === 0 &&
      /^\}(?:\r?\n|$)/.test(text.slice(index + 1, index + 4))
    )
      return index + 2;
    if (text.startsWith("//", index)) {
      const end = text.indexOf("\n", index);
      index = end < 0 ? text.length : end;
    } else if (text.startsWith("/*", index)) {
      const end = text.indexOf("*/", index + 2);
      index = end < 0 ? text.length : end + 2;
    } else if (at === "'" || at === '"') {
      index = literalEnd(text, index, at);
    } else if (at === "/" && regexCanStart(text, index)) {
      index = literalEnd(text, index, "/");
    } else if (at === "`") {
      template = true;
      index++;
    } else {
      if (at === "{") depth++;
      else if (at === "}" && --depth === open.at(-1)) {
        open.pop();
        template = true;
      }
      index++;
    }
  }
  return text.length;
}

/**
 * Where the string or regular expression that opens with `quote` at
 * `start` ends. Neither spans lines, so a line break ends one that never
 * closes; a regular expression's `[…]` can hold its quote.
 */
function literalEnd(text: string, start: number, quote: string) {
  let index = start + 1;
  let set = false;
  while (index < text.length && text[index] !== "\n") {
    const at = text[index];
    if (at === "\\") index++;
    else if (quote === "/" && (at === "[" || at === "]")) set = at === "[";
    else if (at === quote && !set) return index + 1;
    index++;
  }
  return index;
}

/** Whether the `/` at `index` can start a regular expression. */
function regexCanStart(text: string, index: number) {
  const before = /([\w$]+|\S)\s*$/.exec(
    text.slice(Math.max(0, index - 32), index),
  );
  if (!before) return true;
  const token = before[1];
  if (/^[\w$]+$/.test(token)) return beforeRegex.has(token);
  return !")]".includes(token);
}

// The SHA-256 of the item's definitions with whitespace collapsed, so
// reformatting alone doesn't count as a change.
function itemHash(root: string, { file, item }: Entry) {
  let text: string;
  try {
    text = readFileSync(join(root, folder(file), file), "utf8");
  } catch {
    return undefined;
  }
  const definitions = typeScript(file)
    ? extractFunction(text, item)
    : extract(text, item);
  if (definitions.length === 0) return undefined;
  return createHash("sha256")
    .update(
      definitions
        .map((definition) => definition.replace(/\s+/g, " ").trim())
        .join("\n"),
    )
    .digest("hex");
}

/** The items whose source no longer matches the lock. */
export function mirrorProblems(root = REPOSITORY): string[] {
  return readLock(root).entries.flatMap((entry) => {
    const hash = itemHash(root, entry);
    if (hash === undefined)
      return [
        `${entry.file} ${entry.item}: not found in ${folder(entry.file)}/${entry.file}`,
      ];
    return hash === entry.sha256 ? [] : [`${entry.file} ${entry.item}`];
  });
}

export function mirrorReport(problems: string[]) {
  return [
    `Desktop app code that thencee copies changed (see ${LOCK}):`,
    ...problems.map((problem) => `  ${problem}`),
    "Make the same change to thencee's copy in cli/ where it applies; each copy names its source. Then regenerate the fixtures with `cargo run --example golden -- tests/fixtures` in cli/ and `bun fmt cli/tests/fixtures`, and record the new hashes with `bun scripts/cli-mirror.ts --update`. When an item moved or was renamed, edit its line in the lock first.",
  ].join("\n");
}

/** Records the current hash of every item in the lock. */
export function updateMirror(root = REPOSITORY) {
  const { header, entries } = readLock(root);
  const lines = entries.map((entry) => {
    const hash = itemHash(root, entry);
    if (hash === undefined)
      throw new Error(
        `${entry.item} isn't in ${folder(entry.file)}/${entry.file}. Fix its line in ${LOCK}.`,
      );
    return `${entry.file} ${entry.item} ${hash}`;
  });
  writeFileSync(join(root, LOCK), [...header, ...lines, ""].join("\n"));
  return lines.length;
}

if (resolve(process.argv[1] ?? "") === fileURLToPath(import.meta.url)) {
  if (process.argv.includes("--update")) {
    console.log(`Recorded ${updateMirror()} app items in ${LOCK}.`);
  } else {
    const problems = mirrorProblems();
    if (problems.length > 0) {
      console.error(mirrorReport(problems));
      process.exit(1);
    }
    console.log(`The app items in ${LOCK} are unchanged.`);
  }
}

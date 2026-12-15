import assert from "node:assert/strict";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import postcss, { parse } from "postcss";

const colors =
  /#(?:[0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})(?![\w-])|\b(?:rgba?|hsla?|hwb|(?:ok)?(?:lab|lch)|color)\([^()]*\)/gi;
const lengths = /(?:\d*\.)?\d+(?:(?:px|rem|em|vw|vh)\b|%)/i;
const colorProperty = /^(?:color|(?:-webkit-)?[a-z-]+-color|fill|stroke)$/;
const literalKeyword = /^[a-z]+$/i;
const colorKeywords =
  /^(?:transparent|currentcolor|inherit|none|unset|initial|revert)$/i;
const cssUrl = /\burl\(\s*(?:"[^"]*"|'[^']*'|[^)]*)\s*\)/gi;
const durations = /(?:\d*\.)?\d+(?:ms|s)\b/i;
const jsxLiterals =
  /\b(?:rounded-\[[^\]]+\]|text-\[\d[^\]]*\]|(?:border\w*Radius|fontSize|fontFamily|boxShadow|backdropFilter)\s*:\s*(?:"[^"]*"|'[^']*'|\d+(?:\.\d+)?))/g;

function declarationUsesLiteral(property: string, value: string) {
  if (
    /border(?:-[a-z]+)*-radius$/.test(property) ||
    property.endsWith("font-size")
  )
    return lengths.test(value);
  if (/^(font-family|box-shadow)$/.test(property))
    return !/^(?:var\(|inherit$|none$|unset$|initial$|revert(?:-layer)?$)/.test(
      value,
    );
  if (/^(?:-webkit-)?backdrop-filter$/.test(property)) return value !== "none";
  if (colorProperty.test(property) && literalKeyword.test(value))
    return !colorKeywords.test(value);
  if (/^(?:transition|animation)(?:-duration|-delay)?$/.test(property))
    return durations.test(value);
  return false;
}

function jsxUsesLiteral(value: string) {
  const property = value.match(/^\w+(?=\s*:)/)?.[0];
  if (!property) return lengths.test(value);
  const raw = value
    .slice(value.indexOf(":") + 1)
    .trim()
    .replace(/^["']|["']$/g, "");
  if (/^\d/.test(raw)) return Number(raw) !== 0 || lengths.test(raw);
  const cssProperty = property.replace(
    /[A-Z]/g,
    (char) => `-${char.toLowerCase()}`,
  );
  return declarationUsesLiteral(cssProperty, raw);
}

const source = fileURLToPath(new URL("../apps/mac/src/", import.meta.url));
const newerCss =
  /@starting-style|(?<![\w-])linear\(|transition-behavior|allow-discrete|view-transition|:popover-open/gi;

function newerCssIn(contents: string, from?: string) {
  const root = parse(contents, { from });
  root.walkComments((comment) => {
    comment.remove();
  });
  return root.toString().match(newerCss) ?? [];
}

await test("renderer styles use no CSS newer than the macOS 12 WebKit", () => {
  for (const sample of [
    "@starting-style { .menu { opacity: 0 } }",
    ".menu { transition-timing-function: linear(0, 0.5 40%, 1) }",
    ".menu { transition-behavior: allow-discrete }",
    ".menu { transition: display 50ms allow-discrete }",
    "::view-transition-old(root) { animation: none }",
    ".menu { view-transition-name: menu }",
    ".menu:popover-open { opacity: 1 }",
  ])
    assert.notDeepEqual(newerCssIn(sample), [], sample);
  assert.deepEqual(
    newerCssIn(
      "/* linear( */ .menu { background: linear-gradient(red, blue); transition: opacity 50ms linear }",
    ),
    [],
  );
  const found = readdirSync(source, { recursive: true, encoding: "utf8" })
    .filter((path) => path.endsWith(".css"))
    .flatMap((path) =>
      newerCssIn(readFileSync(join(source, path), "utf8"), path).map(
        (match) => `${path}: ${match}`,
      ),
    );
  assert.deepEqual(
    found,
    [],
    "Orka supports macOS 12. Build motion from opacity and transform with design tokens instead.",
  );
});

await test("renderer styles add no literal values where a design token belongs", () => {
  const baselinePath = new URL(
    "design-literals.baseline.json",
    import.meta.url,
  );
  const counts: Record<string, number> = {};
  for (const path of readdirSync(source, {
    recursive: true,
    encoding: "utf8",
  })) {
    if (
      !/\.(css|tsx)$/.test(path) ||
      path.includes(".test.") ||
      path === "design-system.css"
    )
      continue;
    const contents = readFileSync(join(source, path), "utf8");
    const add = (literal: string) => {
      const key = `${path}: ${literal.trim().replace(/\s+/g, " ")}`;
      counts[key] = (counts[key] ?? 0) + 1;
    };
    if (path.endsWith(".css")) {
      postcss
        .parse(contents, { from: path })
        .walkDecls(({ prop, value, important }) => {
          if (
            important ||
            declarationUsesLiteral(prop, value) ||
            value.replace(cssUrl, "").match(colors)
          )
            add(`${prop}: ${value}${important ? " !important" : ""}`);
        });
    } else {
      for (const line of contents.split("\n")) {
        if (line.trimStart().startsWith("import ")) continue;
        for (const [literal] of line.matchAll(colors)) add(literal);
        for (const [literal] of line.matchAll(jsxLiterals))
          if (jsxUsesLiteral(literal)) add(literal);
        for (const [literal] of line.matchAll(/!important/g)) add(literal);
      }
    }
  }
  const sorted = Object.fromEntries(
    Object.entries(counts).sort(([a], [b]) => a.localeCompare(b)),
  );
  if (process.env.ORKA_DESIGN_BASELINE === "write") {
    writeFileSync(baselinePath, JSON.stringify(sorted, null, 2) + "\n");
    return;
  }
  const baseline = JSON.parse(readFileSync(baselinePath, "utf8")) as Record<
    string,
    number
  >;
  const added = Object.entries(sorted)
    .filter(([key, count]) => count > (baseline[key] ?? 0))
    .map(
      ([key, count]) =>
        `${key} (${baseline[key] ?? 0} allowed, ${count} found)`,
    );
  assert.deepEqual(
    added,
    [],
    "A style file gained a literal value. Use a token from apps/mac/src/design-system.css.",
  );
});

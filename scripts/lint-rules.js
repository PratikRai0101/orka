import path from "node:path";

const textMatchers = new Set([
  "includes",
  "startsWith",
  "endsWith",
  "match",
  "search",
]);
const errorNames = /^(e|err|error|message)$/;
const textNormalizers = new Set([
  "toLowerCase",
  "toUpperCase",
  "toLocaleLowerCase",
  "toLocaleUpperCase",
  "trim",
  "trimStart",
  "trimEnd",
]);

function staticString(node) {
  if (node?.type === "TemplateLiteral" && node.expressions.length === 0)
    return node.quasis[0].value.cooked;
  return typeof node?.value === "string" ? node.value : undefined;
}

function propertyName(node) {
  if (!node.computed && node.property.type === "Identifier")
    return node.property.name;
  return staticString(node.property);
}

function holdsErrorText(node) {
  if (!node) return false;
  if (node.type === "Identifier") return errorNames.test(node.name);
  if (node.type === "MemberExpression")
    return /^(error|message)$/.test(propertyName(node));
  if (node.type === "LogicalExpression") return holdsErrorText(node.left);
  if (node.type === "ChainExpression") return holdsErrorText(node.expression);
  if (node.type !== "CallExpression") return false;
  if (node.callee.type === "MemberExpression")
    return (
      textNormalizers.has(propertyName(node.callee)) &&
      holdsErrorText(node.callee.object)
    );
  return (
    node.callee.type === "Identifier" &&
    node.callee.name === "String" &&
    holdsErrorText(node.arguments[0])
  );
}

function isRegexLiteral(node) {
  return node?.type === "Literal" && node.regex !== undefined;
}

function constInitializer(node, sourceCode) {
  for (let scope = sourceCode.getScope(node); scope; scope = scope.upper) {
    const variable = scope.set.get(node.name);
    if (!variable) continue;
    const [definition] = variable.defs;
    if (
      variable.defs.length === 1 &&
      definition.type === "Variable" &&
      definition.parent.kind === "const" &&
      definition.node.id.type === "Identifier"
    )
      return definition.node.init;
    return undefined;
  }
  return undefined;
}

function isRegex(node, sourceCode) {
  return (
    isRegexLiteral(node) ||
    (node.type === "Identifier" &&
      isRegexLiteral(constInitializer(node, sourceCode)))
  );
}

const noErrorTextMatch = {
  meta: {
    type: "problem",
    schema: [],
    messages: {
      match:
        "Classify this error where it is produced, or in a classifier such as sync-issues.ts. Matching its wording here breaks when the message changes.",
    },
  },
  create(context) {
    return {
      CallExpression(node) {
        const callee = node.callee;
        if (callee.type !== "MemberExpression") return;
        const name = propertyName(callee);
        const tested =
          (name === "test" || name === "exec") &&
          isRegex(callee.object, context.sourceCode)
            ? node.arguments[0]
            : textMatchers.has(name)
              ? callee.object
              : undefined;
        if (holdsErrorText(tested))
          context.report({ node, messageId: "match" });
      },
    };
  },
};

function jsxValue(attribute) {
  const value = attribute?.value;
  return value?.type === "JSXExpressionContainer" ? value.expression : value;
}

function constantString(node, sourceCode, active = new Set()) {
  const literal = staticString(node);
  if (literal !== undefined || !node) return literal;
  if (node.type === "Identifier") {
    const initializer = constInitializer(node, sourceCode);
    if (!initializer || active.has(initializer)) return undefined;
    active.add(initializer);
    const result = constantString(initializer, sourceCode, active);
    active.delete(initializer);
    return result;
  }
  if (node.type !== "BinaryExpression" || node.operator !== "+")
    return undefined;
  const left = constantString(node.left, sourceCode, active);
  const right = constantString(node.right, sourceCode, active);
  return left !== undefined && right !== undefined ? left + right : undefined;
}

const noDirectWebLink = {
  meta: {
    type: "problem",
    schema: [],
    messages: {
      open: "The WebView cannot open a browser window. Hand the URL to the native side with open_web_link.",
      target:
        "A link that leaves Orka needs a native handoff and a failure message. Reuse an existing link component.",
    },
  },
  create(context) {
    return {
      CallExpression(node) {
        const { callee } = node;
        if (
          callee.type === "MemberExpression" &&
          callee.object.type === "Identifier" &&
          callee.object.name === "window" &&
          propertyName(callee) === "open"
        )
          context.report({ node, messageId: "open" });
      },
      JSXOpeningElement(node) {
        if (node.name.type !== "JSXIdentifier" || node.name.name !== "a")
          return;
        const find = (name) =>
          node.attributes.find(
            (attribute) =>
              attribute.type === "JSXAttribute" && attribute.name.name === name,
          );
        const href = find("href") ?? find("xlinkHref");
        const value = jsxValue(href);
        const prefix =
          value?.type === "TemplateLiteral"
            ? value.quasis[0].value.cooked
            : constantString(value, context.sourceCode);
        const target = find("target");
        if (/^\s*(?:https?:)?\/\//i.test(prefix ?? ""))
          context.report({ node: href, messageId: "target" });
        else if (
          target &&
          constantString(
            jsxValue(target),
            context.sourceCode,
          )?.toLowerCase() !== "_self"
        )
          context.report({ node: target, messageId: "target" });
      },
    };
  },
};

const overlayPrimitive =
  /^@radix-ui\/react-(popover|dropdown-menu|context-menu|select)$/;

const noNewOverlayPrimitive = {
  meta: {
    type: "problem",
    schema: [],
    messages: {
      primitive:
        "Reuse an existing menu, popover or select. A new one has to hold while busy, bind to the item clicked and return focus when dismissed.",
    },
  },
  create(context) {
    const check = (node) => {
      if (node.importKind === "type" || node.exportKind === "type") return;
      if (
        node.specifiers?.length &&
        node.specifiers.every(
          (specifier) =>
            specifier.importKind === "type" || specifier.exportKind === "type",
        )
      )
        return;
      if (overlayPrimitive.test(staticString(node.source)))
        context.report({ node, messageId: "primitive" });
    };
    return {
      ImportDeclaration: check,
      ExportNamedDeclaration: check,
      ExportAllDeclaration: check,
      ImportExpression: check,
    };
  },
};

const hex = "#(?:[0-9a-f]{8}|[0-9a-f]{6}|[0-9a-f]{4}|[0-9a-f]{3})";
const standaloneHex = new RegExp("^" + hex + "$", "i");
const embeddedHex = new RegExp("(?:^|[\\s,(])" + hex + "(?=$|[\\s,);])", "i");
const utilityHex = new RegExp("\\[" + hex + "\\]", "i");
const colorFunction = /\b(?:rgb|hsl)a?\(/i;
const cssUrl = /\burl\(\s*(?:"[^"]*"|'[^']*'|[^)]*)\s*\)/gi;
const styleProperty =
  /^(?:style|color|background\w*|border\w*|outline\w*|boxShadow|textShadow|filter|fill|stroke)$/;

function valueName(node) {
  let parent = node.parent;
  while (
    parent?.type === "TemplateLiteral" ||
    parent?.type === "JSXExpressionContainer"
  )
    parent = parent.parent;
  if (parent?.type === "JSXAttribute") return parent.name.name;
  if (parent?.type === "Property" && parent.key !== node)
    return parent.computed
      ? staticString(parent.key)
      : (parent.key.name ?? staticString(parent.key));
  return undefined;
}

const noColorLiteral = {
  meta: {
    type: "problem",
    schema: [],
    messages: {
      color:
        "Use a design-system token. A literal color misses every consumer when the token changes.",
    },
  },
  create(context) {
    const check = (node, text) => {
      const name = valueName(node);
      if (name === "href" || name === "xlinkHref") return;
      const style = styleProperty.test(name);
      const value = style ? text.replace(cssUrl, "") : text;
      if (
        standaloneHex.test(text) ||
        colorFunction.test(value) ||
        utilityHex.test(text) ||
        (style && embeddedHex.test(value))
      )
        context.report({ node, messageId: "color" });
    };
    return {
      Literal(node) {
        if (typeof node.value === "string") check(node, node.value);
      },
      TemplateElement(node) {
        check(node, node.value.cooked ?? "");
      },
    };
  },
};

const rendererEntryFiles = [
  "app.tsx",
  "main.tsx",
  "onboarding-preview.ts",
  "onboarding-2-foundation.tsx",
];
const rendererEntryModules = new Set(
  rendererEntryFiles.map((file) => path.posix.parse(file).name),
);

function rendererPath(file) {
  const root = "/apps/mac/src/";
  const filename = file.split(path.sep).join("/");
  const start = filename.lastIndexOf(root);
  return start === -1 ? undefined : filename.slice(start + root.length);
}

function area(file) {
  const [folder, feature, ...rest] = file.split("/");
  if (folder === "components") {
    if (!feature || ["app", "root", "hooks", "lib"].includes(feature))
      return undefined;
    if (rest.length || !path.posix.extname(feature)) return feature;
    return undefined;
  }
  if (feature)
    return folder === "hooks" || folder === "lib" ? folder : undefined;
  return "root";
}

const allowlist = {
  type: "object",
  additionalProperties: { type: "array", items: { type: "string" } },
};

const featureBoundaries = {
  meta: {
    type: "problem",
    schema: [allowlist, allowlist, allowlist],
    messages: {
      boundary:
        "{{from}} may not import from {{to}}. Move the shared piece down into ui, platform or lib, or add the dependency to the orka/feature-boundaries options in .oxlintrc.config.js with a reason.",
      unconfigured:
        "{{file}} must live in a renderer folder listed in the orka/feature-boundaries options in .oxlintrc.config.js.",
    },
  },
  create(context) {
    const file = rendererPath(context.filename);
    if (!file) return {};
    const [dependencies = {}, exceptions = {}, typeExceptions = {}] =
      context.options;
    const from = rendererEntryFiles.includes(file) ? "app" : area(file);
    if (!from || !Object.hasOwn(dependencies, from)) {
      return {
        Program(node) {
          context.report({ node, messageId: "unconfigured", data: { file } });
        },
      };
    }
    const allowed = dependencies[from];
    const check = (node, source) => {
      const specifier =
        source?.type === "TemplateLiteral" && source.expressions.length === 0
          ? source.quasis[0].value.cooked
          : source?.value;
      if (typeof specifier !== "string" || !specifier.startsWith(".")) return;
      const target = rendererPath(
        path.resolve(
          path.dirname(context.filename),
          specifier.split(/[?#]/, 1)[0],
        ),
      );
      if (!target || exceptions[file]?.includes(target)) return;
      const typeOnly =
        node.type === "TSImportType" ||
        node.importKind === "type" ||
        node.exportKind === "type";
      if (typeOnly && typeExceptions[file]?.includes(target)) return;
      const modulePath = path.posix.parse(target);
      const to =
        !modulePath.dir && rendererEntryModules.has(modulePath.name)
          ? "app"
          : area(target);
      if (to === from || allowed.includes(to)) return;
      context.report({
        node,
        messageId: "boundary",
        data: { from, to: to ?? target },
      });
    };
    return {
      ImportDeclaration: (node) => check(node, node.source),
      ExportNamedDeclaration: (node) => check(node, node.source),
      ExportAllDeclaration: (node) => check(node, node.source),
      ImportExpression: (node) => check(node, node.source),
      TSImportType: (node) => check(node, node.source),
    };
  },
};

const baselineGaps = {
  globals: {
    structuredClone: "a typed copy, such as spreading each nested object",
  },
  statics: {
    "Object.hasOwn": "Object.prototype.hasOwnProperty.call",
    "Object.groupBy": "a loop into a Map or object",
    "Map.groupBy": "a loop into a Map",
    "Promise.withResolvers": "new Promise",
    "Array.fromAsync": "a for await loop",
    "crypto.randomUUID": "createRequestId from lib/request-id",
  },
  methods: {
    at: "list[list.length - 1], or .pop() on a list made for the purpose",
    findLast: "a reverse loop",
    findLastIndex: "a reverse loop",
    toSorted: "[...list].sort()",
    toReversed: "[...list].reverse()",
    toSpliced: "a copy and splice",
  },
};

const browserGlobals = new Set(["globalThis", "window", "self"]);

function memberName(node) {
  if (!node.computed && node.property.type === "Identifier")
    return node.property.name;
  if (
    node.property.type === "Literal" &&
    typeof node.property.value === "string"
  )
    return node.property.value;
}

const webkitBaseline = {
  meta: {
    type: "problem",
    schema: [],
    messages: {
      missing:
        "{{name}} is missing from the WebKit in macOS 12.0, the minimum in tauri.conf.json, and fails there at runtime. Use {{instead}} instead.",
    },
  },
  create(context) {
    const isGlobal = (node) => context.sourceCode.isGlobalReference(node);
    const globalName = (node) => {
      if (isGlobal(node)) return node.name;
      if (
        node.type === "MemberExpression" &&
        browserGlobals.has(node.object.name) &&
        isGlobal(node.object)
      )
        return memberName(node);
    };
    const report = (node, key, gaps, name = key) => {
      if (Object.hasOwn(gaps, key))
        context.report({
          node,
          messageId: "missing",
          data: { name, instead: gaps[key] },
        });
    };
    return {
      CallExpression(node) {
        const callee = node.callee;
        if (callee.type === "Identifier" && isGlobal(callee))
          report(node, callee.name, baselineGaps.globals);
      },
      MemberExpression(node) {
        const property = memberName(node);
        if (!property) return;
        const { parent } = node;
        if (parent.type === "UnaryExpression" && parent.operator === "typeof")
          return;
        const owner = globalName(node.object);
        if (browserGlobals.has(owner))
          report(node, property, baselineGaps.globals);
        if (owner) report(node, `${owner}.${property}`, baselineGaps.statics);
        if (parent.type === "CallExpression" && parent.callee === node)
          report(parent, property, baselineGaps.methods, `.${property}()`);
      },
    };
  },
};

const explanatoryComment = {
  meta: {
    type: "suggestion",
    docs: {
      description:
        "Reports comments that explain code, for the renderer comment baseline in scripts/agent-guidance.test.ts.",
    },
    schema: [],
  },
  create(context) {
    const provenance =
      /^(?:\/\/\/?|\/\*)\s*(?:eslint-|oxlint-|@ts-|prettier-ignore|global\s|<reference)|@license|SPDX-License|Copyright|\badapted\b/i;
    const sourceLink = /^(?:\/\/|\/\*)\s*https?:\/\/\S+\s*(?:\*\/)?$/;
    return {
      Program() {
        for (const comment of context.sourceCode.getAllComments()) {
          const text =
            comment.type === "Line"
              ? `//${comment.value}`
              : `/*${comment.value}*/`;
          if (provenance.test(text) || sourceLink.test(text.trim())) continue;
          context.report({ node: comment, message: text });
        }
      },
    };
  },
};

export default {
  meta: { name: "orka" },
  rules: {
    "no-error-text-match": noErrorTextMatch,
    "no-direct-web-link": noDirectWebLink,
    "no-new-overlay-primitive": noNewOverlayPrimitive,
    "no-color-literal": noColorLiteral,
    "feature-boundaries": featureBoundaries,
    "webkit-baseline": webkitBaseline,
    "explanatory-comment": explanatoryComment,
  },
};

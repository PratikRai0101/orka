import {
  chmod,
  cp,
  lstat,
  mkdir,
  mkdtemp,
  readFile,
  readdir,
  rm,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { resolve, join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
if (
  args.length > 3 ||
  args.some((arg) => arg.startsWith("--") || /^https?:/i.test(arg))
)
  throw new Error(
    "Desktop only. Usage: node plugins/orka/scripts/package.mjs [output.zip] [orka-executable] [profile]",
  );
// Without an explicit executable, the bundled libexec/orka-mcp finds the app.
// It stays out of bin/ because Claude Code adds plugin bin/ to the Bash PATH.
const appBinary = args[1];
if (
  appBinary !== undefined &&
  (!appBinary.startsWith("/") || /[\r\n\0]/.test(appBinary))
)
  throw new Error("Use an absolute path to the installed Orka executable");
const profile = args[2];
if (profile && !/^[a-z][a-z0-9-]{0,47}$/.test(profile))
  throw new Error("Use a valid Orka profile name");
const manifest = JSON.parse(await readFile(join(root, "plugin.json"), "utf8"));
const output = resolve(
  args[0] ?? `artifacts/orka-plugin-${manifest.version}.zip`,
);
if (!output.endsWith(".zip")) throw new Error("Output must end in .zip");
if (manifest.extensions["com.openai"].interface.shortDescription.length > 30)
  throw new Error("Plugin subtitle exceeds 30 characters");
const checkPublicURL = (label, value, maxLength) => {
  const invalid = new Error(
    `Plugin ${label} must be an HTTPS URL without credentials, at most ${maxLength} characters`,
  );
  if (
    typeof value !== "string" ||
    value.length > maxLength ||
    /[\\\p{Cc}]/u.test(value) ||
    !/^https:\/\/[^\s/?#@]+(?:[/?#]\S*)?$/.test(value)
  )
    throw invalid;
  let url;
  try {
    url = new URL(value);
  } catch {
    throw invalid;
  }
  if (
    url.protocol !== "https:" ||
    !url.hostname ||
    url.username ||
    url.password
  )
    throw invalid;
};
checkPublicURL("author.url", manifest.author.url, 2048);
checkPublicURL("homepage", manifest.homepage, 2048);
checkPublicURL(
  "websiteURL",
  manifest.extensions["com.openai"].interface.websiteURL,
  1024,
);
const directory = await mkdtemp(join(tmpdir(), "orka-plugin-package-"));
try {
  const staged = join(directory, "orka");
  await mkdir(staged);
  // opencode/ and pi/ hold the context plugins Orka desktop installs for
  // OpenCode and Pi.
  for (const name of [
    "README.md",
    "skills",
    "assets",
    "libexec",
    "opencode",
    "pi",
  ])
    await cp(join(root, name), join(staged, name), {
      recursive: true,
      filter: async (path) => {
        const entry = await lstat(path);
        if (!entry.isFile() && !entry.isDirectory())
          throw new Error(`Invalid plugin package entry: ${path}`);
        return true;
      },
    });
  await cp(join(root, "../../LICENSE"), join(staged, "LICENSE"));
  await cp(
    join(root, "../../licenses/Orka-MIT.txt"),
    join(staged, "Orka-MIT.txt"),
  );
  await chmod(join(staged, "libexec", "orka-mcp"), 0o755);
  // Claude Code expands ${CLAUDE_PLUGIN_ROOT}. Codex does not, but resolves
  // cwd "." to the installed plugin root (checked on Codex 0.171.0-alpha) and
  // forwards other environment variables only when listed in env_vars.
  const server = (command, extra) => ({
    mcpServers: {
      orka: {
        command: appBinary ?? command,
        args: ["--orka-plugin", ...(profile ? ["--profile", profile] : [])],
        ...(appBinary ? {} : extra),
      },
    },
  });
  await writeFile(
    join(staged, ".mcp.json"),
    JSON.stringify(server("${CLAUDE_PLUGIN_ROOT}/libexec/orka-mcp"), null, 2) +
      "\n",
  );
  const hostManifest = {
    name: manifest.name,
    version: manifest.version,
    description: manifest.description,
    author: manifest.author,
    homepage: manifest.homepage,
    license: manifest.license,
    keywords: manifest.keywords,
  };
  await writeFile(
    join(staged, "package.json"),
    JSON.stringify(
      { ...hostManifest, private: true, pi: { skills: ["./skills"] } },
      null,
      2,
    ) + "\n",
  );
  await mkdir(join(staged, ".claude-plugin"));
  await writeFile(
    join(staged, ".claude-plugin", "plugin.json"),
    JSON.stringify(hostManifest, null, 2) + "\n",
  );
  await mkdir(join(staged, ".codex-plugin"));
  await writeFile(
    join(staged, ".codex-plugin", "mcp.json"),
    JSON.stringify(
      server("./libexec/orka-mcp", {
        cwd: ".",
        env_vars: ["ORKA_PLUGIN_BIN", "ORKA_PROFILE"],
      }),
      null,
      2,
    ) + "\n",
  );
  await writeFile(
    join(staged, ".codex-plugin", "plugin.json"),
    JSON.stringify(
      {
        ...hostManifest,
        skills: "./skills/",
        mcpServers: "./.codex-plugin/mcp.json",
        interface: manifest.extensions["com.openai"].interface,
      },
      null,
      2,
    ) + "\n",
  );
  for (const skill of await readdir(join(staged, "skills"))) {
    const text = await readFile(
      join(staged, "skills", skill, "SKILL.md"),
      "utf8",
    );
    if (
      !text.startsWith(`---\nname: ${skill}\n`) ||
      !text.includes("\ndescription: ")
    )
      throw new Error(`Invalid skill: ${skill}`);
  }
  const archive = join(directory, "orka.zip");
  const packed = spawnSync("zip", ["-q", "-r", archive, "orka"], {
    cwd: directory,
    encoding: "utf8",
  });
  if (packed.status !== 0)
    throw new Error(packed.stderr || "ZIP creation failed");
  const inventory = spawnSync("unzip", ["-Z1", archive], { encoding: "utf8" });
  if (
    inventory.status !== 0 ||
    inventory.stdout
      .split("\n")
      .some(
        (p) =>
          p.includes("..") ||
          p.includes("node_modules") ||
          p.includes(".app.json") ||
          p.includes(".env") ||
          p.includes(".DS_Store"),
      )
  )
    throw new Error("Archive inventory validation failed");
  await mkdir(dirname(output), { recursive: true });
  await cp(archive, output);
  await writeFile(
    output + ".verification.json",
    JSON.stringify(
      {
        createdAt: new Date().toISOString(),
        transport: "stdio",
        desktopRequired: true,
        desktopOwnsIdentity: true,
        executable: appBinary ?? "libexec/orka-mcp",
        profile: profile ?? "default",
        authenticatedNativeWorkflowVerified: false,
      },
      null,
      2,
    ) + "\n",
  );
  console.log(
    `Created ${output}. One desktop bridge; authenticated native acceptance is a separate check.`,
  );
} finally {
  await rm(directory, { recursive: true, force: true });
}

import { execFileSync } from "node:child_process";
import {
  cpSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

type CargoPackage = {
  name: string;
  version: string;
  license: string | null;
  source: string | null;
};
type Manifest = { name: string; version: string; license?: string };

const lock = Bun.JSONC.parse(readFileSync("bun.lock", "utf8")) as {
  packages: Record<string, [string, ...unknown[]]>;
};
const registryManifest = (spec: string) =>
  JSON.parse(
    execFileSync("bun", ["info", spec, "--json"], { encoding: "utf8" }),
  ) as Manifest;
const installRoot = mkdtempSync(join(tmpdir(), "orka-licenses-"));
const javascript = (() => {
  try {
    for (const file of ["package.json", "bun.lock", "apps/mac/package.json"])
      cpSync(file, join(installRoot, file));
    cpSync("vendor", join(installRoot, "vendor"), { recursive: true });
    execFileSync(
      "bun",
      [
        "install",
        "--frozen-lockfile",
        "--ignore-scripts",
        "--os=*",
        "--cpu=*",
        "--silent",
      ],
      { cwd: installRoot, stdio: "inherit" },
    );
    const segments = (key: string) =>
      key
        .split("/")
        .reduce<string[]>(
          (names, part, index, parts) =>
            part.startsWith("@") ||
            (index > 0 && parts[index - 1].startsWith("@"))
              ? part.startsWith("@")
                ? [...names, part]
                : [...names.slice(0, -1), `${names.at(-1)}/${part}`]
              : [...names, part],
          [],
        );
    return Object.entries(lock.packages)
      .filter(([, [spec]]) => !spec.includes("@workspace:"))
      .map(([key]) => {
        const directory = join(
          installRoot,
          ...segments(key).flatMap((name) => ["node_modules", name]),
        );
        const manifest = join(directory, "package.json");
        const pkg = existsSync(manifest)
          ? (JSON.parse(readFileSync(manifest, "utf8")) as Manifest)
          : registryManifest(lock.packages[key][0]);
        return {
          name: pkg.name,
          version: pkg.version,
          license: pkg.license ?? "UNDECLARED",
        };
      })
      .sort(
        (a, b) =>
          a.name.localeCompare(b.name) || a.version.localeCompare(b.version),
      );
  } finally {
    rmSync(installRoot, { recursive: true, force: true });
  }
})();
// The desktop app and the thencee CLI each lock their own Cargo graph.
const crates = new Map<string, CargoPackage>();
for (const manifest of ["apps/mac/src-tauri/Cargo.toml", "cli/Cargo.toml"]) {
  const metadata = JSON.parse(
    execFileSync(
      "cargo",
      [
        "metadata",
        "--locked",
        "--format-version",
        "1",
        "--manifest-path",
        manifest,
      ],
      { encoding: "utf8", maxBuffer: 32_000_000 },
    ),
  ) as { packages: CargoPackage[] };
  for (const pkg of metadata.packages)
    if (pkg.source !== null) crates.set(`${pkg.name}@${pkg.version}`, pkg);
}
const rust = [...crates.values()].sort(
  (a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version),
);
const row = (
  name: string,
  version: string,
  license: string | null,
  url: string,
) =>
  `| [${name}](${url}) | ${version} | ${(license ?? "UNDECLARED").replaceAll("|", "\\|")} |`;
const output = [
  "# Dependency license inventory",
  "",
  "Generated from the locked bun and Cargo graphs with `bun run licenses`. Includes development, optional, and platform-specific dependencies; it is not a list of everything shipped in a particular binary.",
  "",
  "Declared licenses are upstream metadata. Preserve the actual license notices and any applicable source obligations when distributing dependencies. See [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md).",
  "",
  "## JavaScript",
  "",
  "| Package | Version | Declared license |",
  "| --- | --- | --- |",
  ...javascript.map((pkg) =>
    row(
      pkg.name,
      pkg.version,
      pkg.license,
      `https://www.npmjs.com/package/${pkg.name}/v/${pkg.version}`,
    ),
  ),
  "",
  "## Rust",
  "",
  "| Crate | Version | Declared license |",
  "| --- | --- | --- |",
  ...rust.map((pkg) =>
    row(
      pkg.name,
      pkg.version,
      pkg.license,
      `https://crates.io/crates/${pkg.name}/${pkg.version}`,
    ),
  ),
  "",
].join("\n");
const path = "docs/dependency-licenses.md";
if (process.argv.includes("--check")) {
  if (readFileSync(path, "utf8") !== output)
    throw new Error("Dependency inventory is stale; run bun run licenses.");
} else writeFileSync(path, output);
console.log(
  `License inventory: ${javascript.length} npm packages and ${rust.length} crates.`,
);

// Assembles the npm packages for a release: one package per platform with
// its binary, and the main `thencee` package that depends on all of them.
//
//   node cli/npm/assemble.mjs <version> --binaries <folder> [--engine-binaries <folder>] [--out <folder>]
//
// <folder> holds <rust target>/thencee, or thencee.exe for Windows. The
// version must match cli/Cargo.toml so `thencee --version` agrees with npm.
// With --engine-binaries, assemble @thencee/full using the companion
// thencee-engine binaries from the same per-target folder structure.
import {
  chmodSync,
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import {
  binaryName,
  fullPackageName,
  fullPlatforms,
  packageName,
  platforms,
} from "./thencee/lib/platform.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const cli = join(here, "..");
const root = join(cli, "..");

const fail = (message) => {
  console.error(`assemble: ${message}`);
  process.exit(1);
};

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: {
    binaries: { type: "string" },
    "engine-binaries": { type: "string" },
    out: { type: "string", default: join(here, "dist") },
  },
});
const [version] = positionals;
if (positionals.length !== 1 || !values.binaries)
  fail(
    "usage: assemble.mjs <version> --binaries <folder> [--engine-binaries <folder>] [--out <folder>]",
  );
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version))
  fail(`${version} isn't a version like 1.2.3 or 1.2.3-beta.1.`);
const manifest = readFileSync(join(cli, "Cargo.toml"), "utf8");
const crateVersion = manifest.match(/^version = "([^"]+)"/m)?.[1];
if (version !== crateVersion)
  fail(
    `cli/Cargo.toml is at ${crateVersion}. Change its version to ${version} first, so the binary reports the same version.`,
  );
const out = resolve(values.out);
if (existsSync(out) && readdirSync(out).length > 0)
  fail(`${out} isn't empty. Remove it or pass another --out folder.`);

const engineBinaries = values["engine-binaries"];
const full = engineBinaries !== undefined;
const mainPackage = full ? fullPackageName : "thencee";
const releasePlatforms = full ? fullPlatforms : platforms;
const targets = releasePlatforms.map((platform) => {
  const binaries = {
    [binaryName(platform.os)]: values.binaries,
    ...(full
      ? { [binaryName(platform.os, "thencee-engine")]: engineBinaries }
      : {}),
  };
  for (const [name, source] of Object.entries(binaries)) {
    const path = join(source, platform.target, name);
    if (!existsSync(path)) fail(`missing ${path}`);
  }
  return { platform, binaries };
});

// npm checks provenance against the repository that built the package.
const repository = process.env.GITHUB_REPOSITORY
  ? `https://github.com/${process.env.GITHUB_REPOSITORY}`
  : manifest.match(/^repository = "([^"]+)"/m)?.[1];
const common = {
  version,
  license: "GPL-3.0-only",
  repository: {
    type: "git",
    url: `git+${repository}.git`,
    directory: "cli",
  },
  // A prerelease goes out under the next tag, so `npx thencee`, which
  // installs latest, never picks one. npm refuses a prerelease without a tag.
  ...(version.includes("-") ? { publishConfig: { tag: "next" } } : {}),
};
const write = (folder, contents) =>
  writeFileSync(
    join(folder, "package.json"),
    `${JSON.stringify(contents, null, 2)}\n`,
  );

for (const { platform, binaries } of targets) {
  const name = packageName(platform, full);
  const folder = join(out, name.split("/")[1]);
  const description = full
    ? `The thencee CLI and native sync engine for ${platform.name}`
    : `The thencee binary for ${platform.name}`;
  mkdirSync(join(folder, "bin"), { recursive: true });
  for (const [filename, source] of Object.entries(binaries)) {
    const target = join(folder, "bin", filename);
    copyFileSync(join(source, platform.target, filename), target);
    chmodSync(target, 0o755);
  }
  copyFileSync(join(root, "LICENSE"), join(folder, "LICENSE"));
  if (full) {
    copyFileSync(
      join(root, "THIRD_PARTY_NOTICES.md"),
      join(folder, "THIRD_PARTY_NOTICES.md"),
    );
    cpSync(join(root, "licenses"), join(folder, "licenses"), {
      recursive: true,
    });
    mkdirSync(join(folder, "docs"));
    copyFileSync(
      join(root, "docs", "dependency-licenses.md"),
      join(folder, "docs", "dependency-licenses.md"),
    );
  }
  writeFileSync(
    join(folder, "README.md"),
    `# ${name}\n\n${description}. Install [${mainPackage}](https://www.npmjs.com/package/${mainPackage}) to use this package on matching machines.\n`,
  );
  write(folder, {
    name,
    description,
    ...common,
    os: [platform.os],
    cpu: [platform.cpu],
    ...(platform.libc ? { libc: [platform.libc] } : {}),
    files: [
      "bin",
      ...(full
        ? ["THIRD_PARTY_NOTICES.md", "licenses", "docs/dependency-licenses.md"]
        : []),
    ],
    preferUnplugged: true,
  });
}

const main = join(out, full ? "full" : "thencee");
const template = JSON.parse(
  readFileSync(join(here, "thencee", "package.json"), "utf8"),
);
for (const part of ["bin", "lib"])
  cpSync(join(here, "thencee", part), join(main, part), { recursive: true });
chmodSync(join(main, "bin", "thencee.mjs"), 0o755);
copyFileSync(join(root, "LICENSE"), join(main, "LICENSE"));
const fullReadme = `# thencee with the native sync engine

Run \`npx --package @thencee/full thencee-full sync --engine\` in a linked checkout.
The package supports x64 and ARM64 on macOS, Windows, and Linux. The Linux
builds need glibc 2.34 or later, as on Ubuntu 22.04, Debian 12 and RHEL 9, and
no GUI libraries, so they run in containers and VMs without a desktop.

Find sign-in instructions and the command reference in the [CLI guide](${repository}/blob/main/cli/README.md).
`;
if (full) writeFileSync(join(main, "README.md"), fullReadme);
else copyFileSync(join(cli, "README.md"), join(main, "README.md"));
write(main, {
  ...template,
  ...common,
  name: mainPackage,
  description: full
    ? "Sync projects from the command line with the native engine"
    : template.description,
  bin: full ? { "thencee-full": template.bin.thencee } : template.bin,
  optionalDependencies: Object.fromEntries(
    releasePlatforms.map((platform) => [packageName(platform, full), version]),
  ),
});
console.log(`Assembled ${mainPackage} ${version} in ${out}`);

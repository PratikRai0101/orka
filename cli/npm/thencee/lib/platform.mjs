// Which platform package holds the thencee binary for this machine.
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";

// One package per release target. `libc` only applies to Linux.
export const platforms = [
  {
    name: "darwin-arm64",
    os: "darwin",
    cpu: "arm64",
    target: "aarch64-apple-darwin",
  },
  {
    name: "darwin-x64",
    os: "darwin",
    cpu: "x64",
    target: "x86_64-apple-darwin",
  },
  {
    name: "linux-x64-gnu",
    os: "linux",
    cpu: "x64",
    libc: "glibc",
    target: "x86_64-unknown-linux-gnu",
  },
  {
    name: "linux-arm64-gnu",
    os: "linux",
    cpu: "arm64",
    libc: "glibc",
    target: "aarch64-unknown-linux-gnu",
  },
  {
    name: "linux-x64-musl",
    os: "linux",
    cpu: "x64",
    libc: "musl",
    target: "x86_64-unknown-linux-musl",
  },
  {
    name: "linux-arm64-musl",
    os: "linux",
    cpu: "arm64",
    libc: "musl",
    target: "aarch64-unknown-linux-musl",
  },
  {
    name: "win32-x64-msvc",
    os: "win32",
    cpu: "x64",
    target: "x86_64-pc-windows-msvc",
  },
  {
    name: "win32-arm64-msvc",
    os: "win32",
    cpu: "arm64",
    target: "aarch64-pc-windows-msvc",
  },
];

export const fullPackageName = "@thencee/full";

export const fullPlatforms = platforms.filter(
  (platform) => platform.libc !== "musl",
);

export const packageName = (platform, full = false) =>
  `@thencee/cli-${platform.name}${full ? "-full" : ""}`;

export const binaryName = (os, base = "thencee") =>
  os === "win32" ? `${base}.exe` : base;

// Node reports the glibc version it runs on; musl systems have none.
export function detectLibc() {
  if (process.platform !== "linux") return undefined;
  process.report.excludeNetwork = true;
  return process.report.getReport().header.glibcVersionRuntime
    ? "glibc"
    : "musl";
}

// The packages to try, best first. A glibc system can also run the static
// musl build, so it is the fallback when the glibc package isn't installed.
export function candidates(os, cpu, libc) {
  const matching = platforms.filter(
    (platform) => platform.os === os && platform.cpu === cpu,
  );
  if (os !== "linux") return matching;
  const order = libc === "musl" ? ["musl"] : ["glibc", "musl"];
  return order.flatMap((wanted) =>
    matching.filter((platform) => platform.libc === wanted),
  );
}

// Finds the installed binary, or explains why there is none. `resolve` is
// require.resolve from the main package.
export function locate({
  os,
  cpu,
  libc,
  resolve,
  full = false,
  exists = existsSync,
}) {
  const available = candidates(os, cpu, libc);
  const options = full
    ? available.filter((platform) => fullPlatforms.includes(platform))
    : available;
  const main = full ? fullPackageName : "thencee";
  if (options.length === 0)
    return {
      error: `There is no ${main} build for ${os} on ${cpu}${libc ? ` (${libc})` : ""}.`,
    };
  for (const platform of options) {
    let manifest;
    try {
      manifest = resolve(`${packageName(platform, full)}/package.json`);
    } catch {
      continue;
    }
    const folder = join(dirname(manifest), "bin");
    const binary = join(folder, binaryName(os));
    if (
      exists(binary) &&
      (!full || exists(join(folder, binaryName(os, "thencee-engine"))))
    )
      return { binary, platform };
  }
  return {
    error: `Couldn't find the thencee binary in ${packageName(options[0], full)}. npm leaves that package out when optional dependencies are turned off, for example with --omit=optional, --no-optional or omit=optional in .npmrc. Install ${main} again with optional dependencies.`,
  };
}

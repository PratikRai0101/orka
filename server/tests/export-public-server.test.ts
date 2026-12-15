import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const exporter = resolve("scripts/export-public-server.mjs");
const staff = "internal/server/staff_managed.go";
// The public source has neither the exporter nor the staff file.
const skip = !existsSync(exporter) && "The public source has no exporter.";
// A quoted word in a comment is not a staff detail.
const staffFile =
  'package server\n\n// Sets "nothing" else.\nfunc init() { managedAdminEmail, welcomeSenderName = "owner@example.com", "Ada" }\n';

// Exports a fixture repository that commits files, after an optional change to
// its working tree.
function exportFixture(
  files: Record<string, string>,
  change?: (source: string) => void,
) {
  const temporary = mkdtempSync(join(tmpdir(), "orka-export-"));
  try {
    const source = join(temporary, "source");
    for (const [path, content] of Object.entries({
      "scripts/export-public-server.mjs": readFileSync(exporter, "utf8"),
      ...files,
    })) {
      mkdirSync(dirname(join(source, path)), { recursive: true });
      writeFileSync(join(source, path), content);
    }
    const git = (...args: string[]) =>
      execFileSync("git", ["-C", source, ...args]);
    git("init", "-q");
    git("add", ".");
    git(
      ...["-c", "user.name=Orka", "-c", "user.email=orka@example.com"],
      ...["-c", "commit.gpgsign=false", "commit", "-q", "--no-verify"],
      ...["-m", "Fixture"],
    );
    change?.(source);
    const output = join(temporary, "server");
    const { status, stderr } = spawnSync(
      process.execPath,
      [join(source, "scripts/export-public-server.mjs"), output],
      { encoding: "utf8" },
    );
    return { status, stderr, exported: existsSync(output) };
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
}

// The export stops at path and doesn't repeat a staff value.
function assertRefused(
  { status, stderr, exported }: ReturnType<typeof exportFixture>,
  path: string,
) {
  assert.notEqual(status, 0);
  assert.ok(stderr.includes(`Staff detail in ${path}:`), stderr);
  assert.doesNotMatch(stderr, /owner@example\.com|\bada\b/i);
  assert.equal(exported, false);
}

await test(
  "the public export leaves out Orka Cloud's staff details",
  { skip },
  () => {
    assert.ok(existsSync(staff), `Orka Cloud's staff details live in ${staff}`);
    const temporary = mkdtempSync(join(tmpdir(), "orka-export-"));
    try {
      const output = join(temporary, "server");
      const result = spawnSync(
        process.execPath,
        [exporter, output, "--candidate"],
        { encoding: "utf8" },
      );
      assert.equal(result.status, 0, result.stderr);
      const exported = (
        JSON.parse(
          readFileSync(join(output, "source-manifest.json"), "utf8"),
        ) as { files: { path: string }[] }
      ).files.map(({ path }) => path);
      assert.ok(exported.includes("internal/server/dashboard_access.go"));
      assert.ok(!exported.includes(staff));
      assert.equal(existsSync(join(output, staff)), false);
    } finally {
      rmSync(temporary, { recursive: true, force: true });
    }
  },
);

await test(
  "the exporter refuses a file that repeats a staff detail",
  { skip },
  () => {
    assertRefused(
      exportFixture({
        [staff]: staffFile,
        // Neither a quoted word in a comment nor a name inside a longer word,
        // such as a GitHub handle, is a staff detail.
        "docs/nothing.md":
          "Nothing to see in Nevada or at github.com/whysoada.\n",
        // A name after an escape such as \n is, in any letter case.
        "internal/server/welcome.go":
          'package server\n\nconst signOff = "Cheers,\\nADA"\n',
      }),
      "internal/server/welcome.go",
    );
  },
);

await test(
  "the exporter refuses common encodings of a staff detail",
  { skip },
  () => {
    for (const encoded of [
      String.raw`"Cheers,\u000aAda"`,
      String.raw`"Cheers,\x0AAda"`,
      String.raw`"Cheers,\u{a}Ada"`,
      "Cheers%2C%0AAda",
      "owner&#64;example.com",
      "owner&#x40;example.com",
      "owner&commat;example&period;com",
      "owner%40example.com",
    ])
      assertRefused(
        exportFixture({ [staff]: staffFile, "docs/encoded.md": encoded }),
        "docs/encoded.md",
      );
  },
);

await test(
  "the exporter checks licence texts for addresses but not names",
  { skip },
  () => {
    // A licence text may name someone else who shares a staff first name.
    const licences = {
      [staff]: staffFile,
      "licenses/Example-MIT.txt": "Copyright (c) 2026 Ada Example\n",
      "THIRD_PARTY_NOTICES.md": "Example is written by Ada Example.\n",
    };
    const { status, stderr } = exportFixture(licences);
    assert.equal(status, 0, stderr);
    assertRefused(
      exportFixture({
        ...licences,
        "licenses/Example-MIT.txt": "Write to owner@example.com.\n",
      }),
      "licenses/Example-MIT.txt",
    );
  },
);

await test(
  "the exporter reads staff details from the commit being exported",
  { skip },
  () => {
    const files = {
      [staff]: staffFile,
      "docs/owner.md": "Ask OWNER@Example.com for access.\n",
    };
    // Blanking or deleting the staff file locally leaves the guard on.
    assertRefused(
      exportFixture(files, (source) =>
        writeFileSync(join(source, staff), "package server\n"),
      ),
      "docs/owner.md",
    );
    assertRefused(
      exportFixture(files, (source) => rmSync(join(source, staff))),
      "docs/owner.md",
    );
    // A commit without the staff details, or with a blank one, stops the export.
    const commits: Record<string, string>[] = [
      {},
      { [staff]: 'package server\n\nfunc init() { managedAdminEmail = "" }\n' },
    ];
    for (const committed of commits) {
      const { status, stderr, exported } = exportFixture(committed);
      assert.notEqual(status, 0);
      assert.ok(
        stderr.includes(`Commit Orka Cloud's staff details in ${staff}`),
        stderr,
      );
      assert.equal(exported, false);
    }
  },
);

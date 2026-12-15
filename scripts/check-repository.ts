import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { basename } from "node:path";
import { mirrorProblems, mirrorReport } from "./cli-mirror.js";

const tracked = execFileSync("git", ["ls-files", "--cached", "-z"], {
  encoding: "utf8",
})
  .split("\0")
  .filter(Boolean);
const manifest = JSON.parse(readFileSync("vendor/manifest.json", "utf8")) as {
  packages: {
    name: string;
    version: string;
    file: string;
    sha256: string;
    integrity: string;
  }[];
};
assert.deepEqual(
  manifest.packages.map((pkg) => pkg.name),
  ["@portable/protocol"],
);
const protocol = manifest.packages[0];
assert.equal(protocol.file, `portable-protocol-${protocol.version}.tgz`);
assert.deepEqual(readdirSync("vendor").sort(), [
  "manifest.json",
  protocol.file,
]);
const bytes = readFileSync(`vendor/${protocol.file}`);
assert.equal(createHash("sha256").update(bytes).digest("hex"), protocol.sha256);
assert.equal(
  "sha512-" + createHash("sha512").update(bytes).digest("base64"),
  protocol.integrity,
);
assert.ok(
  !readFileSync("bun.lock", "utf8").includes("@portable/server-core"),
  "Keep server dependencies in the separate server workspace, outside the desktop dependency graph.",
);
const server = JSON.parse(
  readFileSync("server/source-manifest.json", "utf8"),
) as {
  repository: string;
  commit: string;
  candidate: boolean;
  sourceTreeSha256: string;
  files: { path: string; sha256: string; mode: number }[];
};
assert.equal(server.repository, "https://github.com/whysosaket/orka-api");
assert.match(server.commit, /^[a-f0-9]{40}$/);
assert.equal(typeof server.candidate, "boolean");
assert.deepEqual(
  server.files
    .map((file) => file.path)
    .filter((path) =>
      /^packages\/server-core\/migrations\/.*\.sql$/.test(path),
    ),
  [
    "packages/server-core/migrations/001_initial.sql",
    "packages/server-core/migrations/002_github_repositories.sql",
    "packages/server-core/migrations/003_email_invitations.sql",
    "packages/server-core/migrations/004_mcp_operations.sql",
    "packages/server-core/migrations/005_source_removal.sql",
    "packages/server-core/migrations/006_github_authorization_completion.sql",
    "packages/server-core/migrations/007_session_retention.sql",
    "packages/server-core/migrations/008_project_soft_delete.sql",
    "packages/server-core/migrations/009_project_tombstones.sql",
    "packages/server-core/migrations/010_desktop_updates.sql",
    "packages/server-core/migrations/011_private_device_names.sql",
    "packages/server-core/migrations/012_desktop_update_automation.sql",
    "packages/server-core/migrations/013_desktop_update_recent_testers.sql",
    "packages/server-core/migrations/014_dashboard_access.sql",
    "packages/server-core/migrations/015_source_remote_key.sql",
    "packages/server-core/migrations/016_artifact_links.sql",
    "packages/server-core/migrations/017_welcome_email.sql",
    "packages/server-core/migrations/018_handoffs.sql",
    "packages/server-core/migrations/019_handoff_blob_writes.sql",
    "packages/server-core/migrations/020_unscored_memory_holds.sql",
    "packages/server-core/migrations/021_hosted_mcp.sql",
    "packages/server-core/migrations/022_private_cloud.sql",
    "packages/server-core/migrations/023_team_session_blob_intents.sql",
    "packages/server-core/migrations/024_private_cloud_mcp_read.sql",
    "packages/server-core/migrations/025_hosted_mcp_project_access.sql",
    "packages/server-core/migrations/026_hosted_mcp_resource.sql",
    "packages/server-core/migrations/027_source_merge.sql",
    "packages/server-core/migrations/028_hosted_mcp_write_scope.sql",
    "packages/server-core/migrations/029_inbox.sql",
    "packages/server-core/migrations/030_inbox_message_metadata.sql",
    "packages/server-core/migrations/031_inbox_replies.sql",
    "packages/server-core/migrations/032_inbox_source_agent.sql",
    "packages/server-core/migrations/033_inbox_agent_identity.sql",
    "packages/server-core/migrations/034_inbox_agent_assignments.sql",
    "packages/server-core/migrations/035_feedback.sql",
    "packages/server-core/migrations/036_inbox_images.sql",
    "packages/server-core/migrations/037_product_feedback.sql",
    "packages/server-core/migrations/038_snapshot_source_checks.sql",
    "packages/server-core/migrations/039_private_item_projects.sql",
    "packages/server-core/migrations/040_handoff_projects.sql",
    "packages/server-core/migrations/041_cli_credentials.sql",
    "packages/server-core/migrations/042_knowledge_roles.sql",
    "packages/server-core/migrations/043_sync_requests.sql",
    "packages/server-core/migrations/044_resource_retention.sql",
    "packages/server-core/migrations/045_capture_preferences.sql",
    "packages/server-core/migrations/046_intake.sql",
    "packages/server-core/migrations/047_intake_queue.sql",
    "packages/server-core/migrations/048_agent_seats.sql",
    "packages/server-core/migrations/049_connection_revert.sql",
    "packages/server-core/migrations/050_dashboard_metrics_access.sql",
    "packages/server-core/migrations/051_onboarding_invites_profile.sql",
    "packages/server-core/migrations/052_sync_request_delivery.sql",
    "packages/server-core/migrations/053_hosted_mcp_refresh_retry.sql",
  ],
);
assert.equal(
  new Set(server.files.map((file) => file.path)).size,
  server.files.length,
);
const sourceTree = createHash("sha256");
for (const file of server.files) {
  assert.ok(
    !file.path.startsWith("/") &&
      !file.path
        .split("/")
        .some((part) => !part || part === ".." || part === "."),
  );
  const bytes = readFileSync(`server/${file.path}`);
  assert.equal(
    createHash("sha256").update(bytes).digest("hex"),
    file.sha256,
    `Server snapshot changed: ${file.path}; update from the canonical backend.`,
  );
  sourceTree
    .update(file.path + "\0")
    .update(bytes)
    .update("\0");
}
assert.equal(sourceTree.digest("hex"), server.sourceTreeSha256);
for (const path of ["LICENSE", "licenses/Orka-MIT.txt"]) {
  const exported = server.files.find((file) => file.path === path);
  assert.equal(
    exported?.sha256,
    createHash("sha256").update(readFileSync(path)).digest("hex"),
    `The public server snapshot must preserve ${path}. Apply the licensing commit before exporting the backend.`,
  );
}
const files = [
  ...new Set([
    ...tracked,
    ...server.files.map((file) => `server/${file.path}`),
    "server/source-manifest.json",
  ]),
];
const forbidden = files.filter((path) => {
  const name = basename(path);
  return (
    /(^|\/)(PLAN|PLANS)\.md$|(^|\/)docs\/[^/]*-plan\.md$/.test(path) ||
    ((name === ".env" || name.startsWith(".env.")) &&
      name !== ".env.example") ||
    /\.(pem|key|p12|pfx|sqlite\w*|db|dump|log|dmg)$/.test(name) ||
    /(^|\/)(node_modules|target|dist|artifacts|\.runtime|backups|\.orka|\.scratch)\//.test(
      path,
    )
  );
});
assert.deepEqual(
  forbidden,
  [],
  "Private or generated files must not be tracked.",
);
for (const path of [
  "PLAN.md",
  "docs/self-hosting-plan.md",
  ".codex/plans/example.md",
  ".env",
  ".env.local",
  "nested/.env.production",
  "credentials.json",
  "private.pem",
  "nested/data.sqlite",
  ".runtime/example.json",
  "artifacts/example.json",
  ".scratch/capture.png",
]) {
  assert.equal(
    spawnSync("git", ["check-ignore", "--no-index", "--quiet", "--", path])
      .status,
    0,
    `Missing ignore protection: ${path}`,
  );
}
for (const path of [".env.example", "server/deploy/self-hosted/.env.example"])
  assert.equal(
    spawnSync("git", ["check-ignore", "--no-index", "--quiet", "--", path])
      .status,
    1,
    `Example must remain publishable: ${path}`,
  );

const privateMetadata =
  /\/Users\/[A-Za-z][\w.-]*\/|\bi-[0-9a-f]{8,17}\b|https:\/\/(?:app\.)?notion\.(?:com|so)\//;
for (const path of files.filter((path) => /\.(md|html)$/.test(path)))
  assert.ok(
    !privateMetadata.test(readFileSync(path, "utf8")),
    `Review personal or internal metadata in ${path}`,
  );
// An app change to code that thencee copies must reach the copy too.
const mirror = mirrorProblems();
assert.deepEqual(mirror, [], mirrorReport(mirror));
console.log(`Repository boundaries passed for ${files.length} source files.`);

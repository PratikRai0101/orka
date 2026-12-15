import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { basename } from "node:path";

const files = execFileSync("git", ["ls-files", "--cached", "-z"], {
  encoding: "utf8",
})
  .split("\0")
  .filter(Boolean);
assert.deepEqual(
  readdirSync("packages/server-core/migrations").filter((name) =>
    name.endsWith(".sql"),
  ),
  [
    "001_initial.sql",
    "002_github_repositories.sql",
    "003_email_invitations.sql",
    "004_mcp_operations.sql",
    "005_source_removal.sql",
    "006_github_authorization_completion.sql",
    "007_session_retention.sql",
    "008_project_soft_delete.sql",
    "009_project_tombstones.sql",
    "010_desktop_updates.sql",
    "011_private_device_names.sql",
    "012_desktop_update_automation.sql",
    "013_desktop_update_recent_testers.sql",
    "014_dashboard_access.sql",
    "015_source_remote_key.sql",
    "016_artifact_links.sql",
    "017_welcome_email.sql",
    "018_handoffs.sql",
    "019_handoff_blob_writes.sql",
    "020_unscored_memory_holds.sql",
    "021_hosted_mcp.sql",
    "022_private_cloud.sql",
    "023_team_session_blob_intents.sql",
    "024_private_cloud_mcp_read.sql",
    "025_hosted_mcp_project_access.sql",
    "026_hosted_mcp_resource.sql",
    "027_source_merge.sql",
    "028_hosted_mcp_write_scope.sql",
    "029_inbox.sql",
    "030_inbox_message_metadata.sql",
    "031_inbox_replies.sql",
    "032_inbox_source_agent.sql",
    "033_inbox_agent_identity.sql",
    "034_inbox_agent_assignments.sql",
    "035_feedback.sql",
    "036_inbox_images.sql",
    "037_product_feedback.sql",
    "038_snapshot_source_checks.sql",
    "039_private_item_projects.sql",
    "040_handoff_projects.sql",
    "041_cli_credentials.sql",
    "042_knowledge_roles.sql",
    "043_sync_requests.sql",
    "044_resource_retention.sql",
    "045_capture_preferences.sql",
    "046_intake.sql",
    "047_intake_queue.sql",
    "048_agent_seats.sql",
    "049_connection_revert.sql",
    "050_dashboard_metrics_access.sql",
    "051_onboarding_invites_profile.sql",
    "052_sync_request_delivery.sql",
    "053_hosted_mcp_refresh_retry.sql",
  ],
);
const forbidden = files.filter((path) => {
  const name = basename(path);
  return (
    /(^|\/)(PLAN|PLANS)\.md$|(^|\/)docs\/[^/]*-plan\.md$/.test(path) ||
    ((name === ".env" || name.startsWith(".env.")) &&
      name !== ".env.example") ||
    /\.(pem|key|p12|pfx|sqlite\w*|db|dump|log|dmg)$/.test(name) ||
    /(^|\/)(node_modules|target|dist|artifacts|\.runtime|backups|\.orka)\//.test(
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
]) {
  assert.equal(
    spawnSync("git", ["check-ignore", "--no-index", "--quiet", "--", path])
      .status,
    0,
    `Missing ignore protection: ${path}`,
  );
}
for (const path of [".env.example", "deploy/ec2/.env.example"])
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
const notices = readFileSync("THIRD_PARTY_NOTICES.md", "utf8");
for (const path of files.filter((path) =>
  path.startsWith("internal/server/templates/hosted-mcp-consent-assets/"),
))
  assert.ok(
    notices.includes(`\`${basename(path)}\``),
    `Name ${path} in THIRD_PARTY_NOTICES.md`,
  );
console.log(`Repository boundaries passed for ${files.length} tracked files.`);

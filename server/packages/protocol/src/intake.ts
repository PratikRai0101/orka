import { z } from "zod";

// Receipts. Every upload of an item gets one: a team push, selected sharing,
// a suggestion, a Hosted MCP or thencee write, and an Only me save. Servers
// that record them advertise `intake: 1` in GET /v2/instance and
// GET /v2/projects/capabilities. Requests without ?intake=1 get the answers
// they got before.
//
// - POST /v2/sync/push?intake=1 adds `id`, `outcome` and `reason` to its
//   receipt. A push based on the current revision that would store exactly
//   what the item holds is dropped: it writes no revision and its receipt has
//   no event.
// - When `intakeQueue: 1` is advertised, a registered desktop can use
//   POST /v2/sync/push?intake=2 for a durable push. It returns an intake
//   summary with HTTP 202 while queued and HTTP 200 once decided. Use the same
//   request ID, manifest and options when retrying. A receipt read with
//   `intake=2` can include queued uploads. Heartbeats still deliver decisions.
// - POST /v2/sharing/selected?intake=1 and POST /v2/cloud/private-items?intake=1
//   add `receipt` with `id`, `outcome` and `reason`.
// - POST /v2/sync/heartbeat?intake=1 adds `receipts`: those of the device's
//   pushes and selected shares with ?intake=1, repeated until the device
//   acknowledges their decision tokens.
// - GET /v2/sync/receipts?ids=… or ?since=… reads receipts back.
// - The Hosted MCP write tools keep `status` and add `id`, `outcome` and
//   `reason` to `receipt`, and get_sync_status lists the latest receipts in
//   `contributions`.

// A rejected immediate upload is reported on the spot. A queued upload's
// eventual rejection is delivered through its receipt.
export const intakeOutcome = z.enum([
  "kept",
  "merged",
  "held",
  "dropped",
  "rejected",
]);
export type IntakeOutcome = z.infer<typeof intakeOutcome>;

// The kind of secret that refused an upload. The server never stores or
// repeats the secret itself. Memories, plans and skills are refused for the
// high-confidence kinds; sessions also for a bearer token or a value assigned
// to a secret's name.
export const secretKind = z.enum([
  "api_key",
  "github_token",
  "aws_access_key",
  "google_api_key",
  "slack_token",
  "stripe_key",
  "thencee_credential",
  "private_key",
  "handoff_link",
  "bearer_token",
  "secret_assignment",
]);
export type SecretKind = z.infer<typeof secretKind>;

// Why an upload was held or dropped: `review` and `memory_hold` (held for a
// decision), `conflict` (held against a newer version), `unchanged` (dropped:
// nothing to store), `rejected_in_review` and `stale_in_review` (dropped by a
// review), or `superseded` (dropped: a held memory gave way to the current
// version). A rejected upload's reason is the code of the error that refused
// it, such as `credential_detected`.
const intakeReason = z.string().min(1).max(64).nullable();

export const intakeSummary = z
  .object({ id: z.uuid(), outcome: intakeOutcome, reason: intakeReason })
  .strict();
export type IntakeSummary = z.infer<typeof intakeSummary>;

const pendingIntake = { outcome: z.literal("queued"), reason: z.null() };
export const intakeQueueSummary = z.union([
  intakeSummary,
  intakeSummary.extend(pendingIntake),
]);
export type IntakeQueueSummary = z.infer<typeof intakeQueueSummary>;

// `id` identifies the receipt. Team uploads also include the project-scoped
// `requestId`. `revision` is the item's revision the upload produced or
// joined. `via` names what sent it: a device, a Hosted MCP connection or a
// thencee sign-in, and the client's label when it was sent.
export const intakeReceipt = z
  .object({
    id: z.uuid(),
    requestId: z.uuid().optional(),
    projectId: z.uuid().nullable(),
    audience: z.enum(["team", "personal"]),
    resourceId: z.uuid(),
    kind: z.enum(["memory", "instructions", "plan", "skill", "session"]),
    outcome: intakeOutcome,
    reason: intakeReason,
    secretKind: secretKind.optional(),
    revision: z.number().int().positive().nullable(),
    reviewRequestId: z.uuid().nullable(),
    via: z
      .object({
        kind: z.enum(["device", "mcp", "cli"]),
        id: z.uuid().nullable(),
        client: z.string().max(128).nullable(),
      })
      .strict(),
    createdAt: z.iso.datetime(),
    decidedAt: z.iso.datetime(),
  })
  .strict();
export type IntakeReceipt = z.infer<typeof intakeReceipt>;

// GET /v2/sync/receipts. `ids` takes up to 100 comma-separated receipt IDs.
// `since` returns those decided after an RFC 3339 time, oldest first, up to
// 200; a receipt decided in the same millisecond can repeat. A thencee
// sign-in reads only its grant's projects and kinds.
export const intakeReceiptsResponse = z
  .object({ receipts: z.array(intakeReceipt).max(200) })
  .strict();
export type IntakeReceiptsResponse = z.infer<typeof intakeReceiptsResponse>;

// Queue-aware receipt reads keep the same envelope. Older clients and
// heartbeat deliveries use intakeReceipt and receive only decisions.
const pendingIntakeReceipt = intakeReceipt.extend({
  ...pendingIntake,
  audience: z.literal("team"),
  projectId: z.uuid(),
  requestId: z.uuid(),
  revision: z.null(),
  reviewRequestId: z.null(),
});
export const intakeQueueReceiptsResponse = z
  .object({
    receipts: z.array(z.union([intakeReceipt, pendingIntakeReceipt])).max(200),
  })
  .strict();
export type IntakeQueueReceiptsResponse = z.infer<
  typeof intakeQueueReceiptsResponse
>;

// The error that refuses an upload carrying a secret: 422 for a memory, plan
// or skill, and 400 for a session, as before.
export const credentialRefusal = z
  .object({
    error: z.string().min(1),
    code: z.literal("credential_detected"),
    secretKind,
  })
  .strict();
export type CredentialRefusal = z.infer<typeof credentialRefusal>;

import { z } from "zod";
import { intakeReceipt } from "./intake.js";

// Sync requests. A Hosted MCP connection asks the account's running devices to
// sync, and each device collects its requests when it heartbeats, about once a
// minute. A device sends POST /v2/sync/heartbeat only when GET /v2/instance
// advertises `syncHeartbeat: 1`.

// The latest sync run on a device, as the device or a sync report gives it.
export const syncRun = z
  .object({
    finishedAt: z.iso.datetime(),
    outcome: z.enum(["synced", "failed", "held"]),
    trigger: z.enum(["timer", "request", "manual"]),
    projects: z.number().int().min(0).max(1000),
    error: z.string().max(500).nullable(),
  })
  .strict();
export type SyncRun = z.infer<typeof syncRun>;

// POST /v2/sync/heartbeat. `projects` lists every project the device syncs,
// with its pull cursor and, once known, the project's policy revision.
// `completed` reports requests the device collected and has finished.
export const syncHeartbeatRequest = z
  .object({
    deviceId: z.uuid(),
    appVersion: z.string().trim().min(1).max(64).optional(),
    projects: z
      .array(
        z
          .object({
            projectId: z.uuid(),
            cursor: z.number().int().min(0),
            policyRevision: z.number().int().min(0).optional(),
          })
          .strict(),
      )
      .max(1000),
    completed: z
      .array(
        z
          .object({
            requestId: z.uuid(),
            outcome: z.enum(["synced", "failed"]),
            error: z.string().max(500).nullable().optional(),
          })
          .strict(),
      )
      .max(100)
      .optional(),
    lastRun: syncRun.optional(),
    receiptAcks: z.array(z.uuid()).max(200).optional(),
  })
  .strict();
export type SyncHeartbeatRequest = z.infer<typeof syncHeartbeatRequest>;

// A request handed to a device. `client` names the assistant that asked, as the
// dashboard labels it, or is null once its connection is gone.
export const syncRequestNotice = z
  .object({
    id: z.uuid(),
    projectIds: z.array(z.uuid()),
    full: z.boolean(),
    requestedAt: z.iso.datetime(),
    client: z.string().min(1).max(128).nullable(),
  })
  .strict();
export type SyncRequestNotice = z.infer<typeof syncRequestNotice>;

// `changed` lists listed projects with changes after the sent cursor or a new
// policy revision. `joined` lists the account's active projects the device
// didn't list. Each request is handed out once. With ?intake=1, `receipts`
// lists the receipts of the device's pushes and selected shares with
// ?intake=1, up to 200. Send each processed decision's `ackToken` in
// `receiptAcks` on the next heartbeat. A new decision has a new token.
export const syncHeartbeatResponse = z
  .object({
    changed: z.array(z.uuid()),
    joined: z.array(z.uuid()),
    requests: z.array(syncRequestNotice),
    nextHeartbeatSeconds: z.number().int().positive(),
    receipts: z
      .array(intakeReceipt.extend({ ackToken: z.uuid() }))
      .max(200)
      .optional(),
  })
  .strict();
export type SyncHeartbeatResponse = z.infer<typeof syncHeartbeatResponse>;

// POST /v2/sync/report. The desktop and thencee report a run they finish
// outside the heartbeat, such as a thencee sync. A thencee sign-in reports only
// projects in its grant.
export const syncReportRequest = z
  .object({
    deviceId: z.uuid(),
    outcome: z.enum(["synced", "failed", "held"]),
    projects: z
      .array(
        z
          .object({
            projectId: z.uuid(),
            written: z.number().int().min(0),
            unchanged: z.number().int().min(0),
            held: z.number().int().min(0),
            failed: z.number().int().min(0),
          })
          .strict(),
      )
      .max(1000),
    error: z.string().max(500).nullable().optional(),
  })
  .strict();
export type SyncReportRequest = z.infer<typeof syncReportRequest>;
export const syncReportResponse = z.object({ ok: z.literal(true) }).strict();
export type SyncReportResponse = z.infer<typeof syncReportResponse>;

// The Hosted MCP `sync` tool asks the account's running Orka apps to sync.
// With a published thencee package configured, it also returns the thencee
// command that syncs the assistant's own machine. It never returns a ticket.
export const syncToolInput = z
  .object({ projectId: z.uuid().optional(), full: z.boolean().optional() })
  .strict();
export type SyncToolInput = z.infer<typeof syncToolInput>;
const executorName = z.string().min(1).max(100);
export const syncPlatform = z.enum(["macos", "linux", "windows"]);
export const syncToolResult = z
  .object({
    signalled: z.array(
      z
        .object({
          executorId: z.uuid(),
          name: executorName,
          platform: syncPlatform,
          lastHeartbeatAt: z.iso.datetime(),
          requestId: z.uuid(),
        })
        .strict(),
    ),
    // An app too old to heartbeat needs an update before it can be asked.
    notSignalled: z.array(
      z
        .object({
          executorId: z.uuid(),
          name: executorName,
          reason: z.enum(["update_required", "offline"]),
        })
        .strict(),
    ),
    command: z.string().min(1).optional(),
    commandAvailable: z.boolean(),
    // false when the account is a consumer in every requested project or no
    // app was asked. A signalled app shares only what its settings share.
    publishes: z.union([z.literal(false), z.literal("app_settings")]),
    instructions: z.string().min(1).max(1200),
  })
  .strict();
export type SyncToolResult = z.infer<typeof syncToolResult>;

// The Hosted MCP `get_sync_status` tool reports the account's executors, each
// with its latest run and last 5 sync requests, and for each project the
// connection can use, what waits for the user. `contributions` lists the
// account's latest 50 receipts from any of its devices and connections, in the
// projects and kinds the connection can use; Only me receipts need its Only
// me access. Servers without `intake` answer `available: false`.
export const syncStatusInput = z
  .object({ projectId: z.uuid().optional() })
  .strict();
export type SyncStatusInput = z.infer<typeof syncStatusInput>;
const timestamp = z.iso.datetime();
export const syncStatusResult = z
  .object({
    checkedAt: timestamp,
    executors: z.array(
      z
        .object({
          id: z.uuid(),
          name: executorName,
          kind: z.enum(["desktop", "thencee"]),
          platform: syncPlatform,
          online: z.boolean(),
          lastHeartbeatAt: timestamp.nullable(),
          lastRun: syncRun.nullable(),
          requests: z
            .array(
              z
                .object({
                  id: z.uuid(),
                  requestedAt: timestamp,
                  collectedAt: timestamp.nullable(),
                  completedAt: timestamp.nullable(),
                  outcome: z
                    .enum([
                      "synced",
                      "failed",
                      "expired",
                      "superseded",
                      "timed_out",
                    ])
                    .nullable(),
                  error: z.string().max(500).nullable(),
                })
                .strict(),
            )
            .max(5),
        })
        .strict(),
    ),
    projects: z.array(
      z
        .object({
          projectId: z.uuid(),
          name: z.string(),
          // The seat, and its knowledge role once the project converts.
          role: z.enum(["owner", "admin", "member"]),
          knowledgeRole: z.enum(["contributor", "consumer"]).nullable(),
          // Only the session's owner with publish access resolves a conflict.
          conflicts: z.array(
            z
              .object({
                resourceId: z.uuid(),
                title: z.string(),
                kind: z.string(),
                since: timestamp.nullable(),
                canResolve: z.boolean(),
              })
              .strict(),
          ),
          reviews: z.array(
            z
              .object({
                requestId: z.uuid(),
                title: z.string(),
                status: z.literal("pending"),
                canReview: z.boolean(),
              })
              .strict(),
          ),
          heldMemories: z.number().int().min(0),
        })
        .strict(),
    ),
    contributions: z.union([
      z
        .object({
          available: z.literal(true),
          items: z.array(intakeReceipt).max(50),
        })
        .strict(),
      z.object({ available: z.literal(false), note: z.string() }).strict(),
    ]),
  })
  .strict();
export type SyncStatusResult = z.infer<typeof syncStatusResult>;

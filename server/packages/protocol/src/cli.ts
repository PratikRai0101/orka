import { z } from "zod";
import { knowledgeRole } from "./knowledge-roles.js";

// thencee CLI sign-in. An assistant connected through Hosted MCP creates a
// single-use ticket, and the CLI exchanges it at POST /v2/cli/login for a
// credential that lasts 30 days. Each is 32 random bytes in base64url after
// its prefix. The CLI sends the credential as a bearer token.
export const cliTicket = z.string().regex(/^thencee_ticket_[A-Za-z0-9_-]{43}$/);
export const cliCredential = z
  .string()
  .regex(/^thencee_cli_[A-Za-z0-9_-]{43}$/);

export const cliLoginRequest = z
  .object({
    ticket: cliTicket,
    label: z.string().trim().min(1).max(64).optional(),
    platform: z.string().trim().min(1).max(32).optional(),
    clientVersion: z.string().trim().min(1).max(64).optional(),
  })
  .strict();
export type CliLoginRequest = z.infer<typeof cliLoginRequest>;

// What the credential may do now. The server computes it from the Hosted MCP
// connection on every request, so it can narrow after sign-in. `kinds` and
// `write` describe it fully: thencee may read each listed kind in the listed
// projects and, when `personal` is set, its Only me items. With `write` it may
// also save every listed kind, and it never saves a kind it can't read. A
// session is listed only when the connection includes its tool records, but a
// session handoff (cliHandoffRequest) needs only the sessions themselves.
// Project rules still decide whether a change publishes or waits for review.
// The grant and the answers below accept fields a later server adds, so an
// older thencee keeps reading them. The requests stay strict.
export const cliGrant = z.object({
  connectionId: z.uuid(),
  clientName: z.string(),
  projectIds: z.array(z.uuid()),
  personal: z.boolean(),
  kinds: z.array(
    z.enum(["memory", "instructions", "plan", "session", "skill"]),
  ),
  write: z.boolean(),
});
export type CliGrant = z.infer<typeof cliGrant>;

export const cliLoginResponse = z.object({
  credential: cliCredential,
  credentialId: z.uuid(),
  expiresAt: z.iso.datetime(),
  accountId: z.uuid(),
  server: z.string(),
  grant: cliGrant,
});
export type CliLoginResponse = z.infer<typeof cliLoginResponse>;

// GET /v2/cli/credential
export const cliCredentialStatus = cliLoginResponse.omit({
  credential: true,
  server: true,
});
export type CliCredentialStatus = z.infer<typeof cliCredentialStatus>;

// POST /v2/cli/handoff opens a team session in a new conversation. The answer
// is what Hosted MCP's prepare_claude_handoff returns for that one session,
// with the goal "Continue <session title>", except that its Markdown names no
// assistant. It needs `sessions` in the grant, but not their tool records,
// because the handoff holds only the conversation.
// An item the sign-in can't open returns 404, before the answers below,
// whatever `expectedRevision` says. An item that isn't a session returns 400,
// and a changed `expectedRevision` 409.
export const cliHandoffRequest = z
  .object({
    projectId: z.uuid(),
    sessionId: z.uuid(),
    expectedRevision: z.number().int().positive().optional(),
  })
  .strict();
export type CliHandoffRequest = z.infer<typeof cliHandoffRequest>;

// `sources` cites the session as prepare_claude_handoff does. The schema lists
// the fields thencee reads: each source also carries that tool's `sourceId`,
// `provider`, `ownerId`, `updatedBy`, `updatedAt` and `url`. A long session
// keeps its end and is marked `truncated`.
export const cliHandoffResponse = z.object({
  filename: z.string(),
  markdown: z.string(),
  sources: z.array(
    z.object({
      id: z.uuid(),
      projectId: z.uuid(),
      title: z.string(),
      kind: z.literal("session"),
      revision: z.number().int().positive(),
      truncated: z.boolean(),
      excerptPosition: z.literal("end"),
    }),
  ),
  starterPrompt: z.string(),
});
export type CliHandoffResponse = z.infer<typeof cliHandoffResponse>;

// One sign-in under a connection's `cliLogins` in GET /v2/hosted-mcp/connections.
// `lastUsedAt` stays null until thencee first uses the credential: the exchange
// that created it doesn't count. Clients parse it inside the connections lists,
// so like them it accepts fields added later.
export const cliLoginSummary = z.object({
  id: z.uuid(),
  label: z.string().min(1).max(64).nullable(),
  platform: z.string().min(1).max(32).nullable(),
  write: z.boolean(),
  createdAt: z.iso.datetime(),
  expiresAt: z.iso.datetime(),
  lastUsedAt: z.iso.datetime().nullable(),
});
export type CliLoginSummary = z.infer<typeof cliLoginSummary>;

// The thencee fields of GET /v2/hosted-mcp/connections; hostedMCPConnectionList
// describes the whole list. `cliLoginAvailable` is false while the server has
// thencee sign-in turned off: the sign-ins are still listed and can be signed
// out, but thencee can't use them. `mcpExpired` marks a connection whose own
// 30 days ended while one of its sign-ins lasts.
export const cliConnectionList = z.object({
  cliLoginAvailable: z.boolean(),
  items: z.array(
    z.object({
      id: z.uuid(),
      mcpExpired: z.boolean(),
      cliLogins: z.array(cliLoginSummary),
    }),
  ),
});
export type CliConnectionList = z.infer<typeof cliConnectionList>;

// GET /v2/hosted-mcp/connections, for the Dashboard and the account's own
// desktop sessions: the account's connections, newest first. `writeGranted`
// is write access that consent gave and the server still allows, and
// `writeAllowed` adds that the current access token, unexpired, carries it.
// `redirectHost` is left out when the callback isn't an HTTP URL. `dataTypes`
// leaves out write types the connection can't use right now. `serverUrl` is
// hostedMCPServer's `url`, and `ownedProjects` lists the active projects the
// account owns with their Hosted MCP team access. `projects` lists those the
// account can choose for a connection, as consent offers them, with its role
// in each and its seat's knowledge role, null until the project converts.
// Servers before browser join leave `projects` out.
export const hostedMCPConnectionList = z.object({
  items: z.array(
    z.object({
      id: z.uuid(),
      clientName: z.string(),
      redirectHost: z.string().optional(),
      projectIds: z.array(z.uuid()),
      dataTypes: z.array(z.string()),
      personalCloud: z.boolean(),
      createdAt: z.iso.datetime(),
      expiresAt: z.iso.datetime(),
      lastUsedAt: z.iso.datetime().nullable(),
      mcpExpired: z.boolean(),
      resource: z.url(),
      writeGranted: z.boolean(),
      writeAllowed: z.boolean(),
      cliLogins: z.array(cliLoginSummary),
    }),
  ),
  serverUrl: z.url(),
  cliLoginAvailable: z.boolean(),
  ownedProjects: z.array(
    z.object({ id: z.uuid(), name: z.string(), enabled: z.boolean() }),
  ),
  projects: z
    .array(
      z.object({
        id: z.uuid(),
        name: z.string(),
        role: z.enum(["owner", "admin", "member"]),
        knowledgeRole: knowledgeRole.nullable(),
        sources: z.array(z.object({ id: z.uuid(), name: z.string() })),
      }),
    )
    .optional(),
});
export type HostedMCPConnectionList = z.infer<typeof hostedMCPConnectionList>;

// The thencee package as ORKA_THENCEE_PACKAGE names it: an npm package with an
// optional version, range or tag, such as thencee@^0.2.
const thenceePackage = z
  .string()
  .max(256)
  .regex(
    /^(@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*(@[0-9A-Za-z.^~*+-]+)?$/,
  );

// `hostedMcpServer` in GET /v2/instance, while Hosted MCP is on. `url` is the
// server to connect assistants to, the resource its OAuth metadata names: the
// standalone endpoint once the operator prefers it, otherwise the API's
// /mcp/hosted. `cliLogin` is whether its connections can sign in thencee.
// `thenceePackage` is the package thencee commands run. It is there only while
// the operator names one and thencee can sign in, and a client shows no thencee
// command without it. Clients parse the server inside the instance response,
// so it accepts fields added later.
export const hostedMCPServer = z.object({
  url: z.url(),
  cliLogin: z.boolean(),
  thenceePackage: thenceePackage.optional(),
});
export type HostedMCPServer = z.infer<typeof hostedMCPServer>;

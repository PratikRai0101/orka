## Cloud usage analytics

An Orka Cloud service with analytics enabled advertises
`desktopUsageAnalytics: 1` in `GET /v2/instance`. A compatible desktop can send
up to 16 signals in order as `{"events":[...]}` to the authenticated
`POST /v2/analytics/desktop` endpoint with `X-Orka-Desktop-Version`. The endpoint
accepts the screen signals `screen:projects`, `screen:sessions`,
`screen:memories`, `screen:skills`, `screen:plans`, `screen:reviews`,
`screen:members`, and `screen:settings`. It accepts the success signals
`feature:session_resumed`, `feature:skill_imported`, and `feature:memory_shared`.
Cloud services that advertise `desktopUsageEventSet: 2` also accept
`screen:logs`, `feature:settings_saved`, `feature:skill_shared`,
`feature:plan_shared`, `feature:session_shared`, `feature:session_forked`,
`feature:source_connected`, and `feature:review_decided`. A client includes
these additions only when the API advertises that event set. A client sends
`feature:settings_saved` once per Settings visit after a confirmed save.

A configured Cloud service advertises `dashboardUsageAnalytics: 1` in the
instance response through the private Dashboard bridge. The Dashboard server
can send up to 16 signals to `POST /internal/dashboard/v2/analytics/dashboard`
using its bridge credentials and the signed-in user's bearer. The route accepts
`screen:projects`, `screen:library`, and `screen:account` in the same
`{"events":[...]}` shape. The API records served artifact downloads and
committed public link changes itself.

Each signal carries only its type. The server supplies the account pseudonym,
event time, and fixed source. The API takes the signed-in user's confirmed
email from GoTrue for the PostHog person profile. Clients cannot send profile
properties.

A valid request returns HTTP 204. Delivery is best effort, including for events
dropped by rate limits. Older clients can keep using the base desktop event
set. Self-hosted services omit the analytics capabilities. See the operator
guide for capture settings and PostHog views.
[Optional Cloud product analytics](../deploy/ec2/README.md#optional-cloud-product-analytics)

## Retired environment sharing

The hosted and self-hosted server remove `GET /v2/env/capabilities` and
`POST /v2/env/action`. Earlier clients lose access to the retired workflow.
This change preserves stored ciphertext, existing schema and historical migrations.
Ordinary process configuration and dotenv-file sharing restrictions still apply.

## Dashboard artifact library

`GET /v2/instance` advertises `artifactLibrary: 1` on Orka Cloud when the
Dashboard bridge is configured. The private catalog and reader accept
authenticated Dashboard bridge requests. They use current project membership
and resource read permissions across active projects. The catalog includes
published skills, plans and sessions with repository and project metadata.
Memories, local resources, drafts and deleted resources do not appear.

When a configured cloud API also advertises `artifactDownloads: 1`, the signed-in
Dashboard can download the revision shown in the Library. Send `projectId`,
`resourceId` and `revision` with `GET /v2/artifacts/download` through the
authenticated bridge. The API rechecks read access and returns 409 if a newer
revision has replaced the requested one. Skills download as ZIP files with every
published file but [operating-system metadata](#skill-operating-system-metadata),
with its executable permission. Plans and readable session conversations
download as Markdown. Downloads require a Dashboard session, including when the
artifact also has a public link.

Project owners and eligible artifact authors can create or revoke a public link
through `/v2/artifact-links`. Link status accepts an optional `revision`;
a stale revision returns 409. Link status also returns an opaque `linkVersion`
for the active link. Creation, replacement and revocation require the reviewed
artifact revision and link version (explicitly `null` when inactive). A changed
link returns 409 so a pending action cannot overwrite a newer one.
Creation returns one URL on the configured Dashboard origin. Create a
replacement to get a new URL. Stored link metadata includes the token hash,
publisher, artifact revision, resource identity and link version. The Dashboard
resolves links through its authenticated bridge without a visitor session. Public responses contain the title and readable
artifact content. Skills expose `SKILL.md`, plans expose `content.md` and
sessions expose readable user and assistant messages. Extra package files,
raw transcripts and project metadata are excluded.

Revocation, link replacement, artifact revision changes or deletion, project
archival or deletion, and loss of the publisher’s eligibility invalidate the
existing URL. Restoring permissions does not reactivate an invalidated link.
The API also rechecks the publisher’s current permissions when a link is opened.
Resources continue to use the existing sync and authorization contracts.

Deploy the companion Dashboard first. It hides the Library while the API lacks
the capability. Apply additive migration `016_artifact_links.sql` and deploy
the API before updating the desktop app. The feature requires the managed
Dashboard bridge and stays disabled for self-hosted instances. No new deployment
variables or pinned desktop protocol package are required.

## One space: Team and Only me items

A project is one space for its memories, instructions, plans, skills and
sessions. Each item has an audience. A Team item is the shared resource that
sync and selected sharing already publish. An Only me item is a private item
under `/v2/cloud/private-items`, readable only through its author's account.
The wire value for Only me is `personal`, which Hosted MCP already returns for
private items.

`GET /v2/instance` and `GET /v2/projects/capabilities` advertise `oneSpace: 1`
in both editions. A client sends the new fields only to a service that
advertises it. An earlier service rejects an unknown field in a private item
with 400.

- `POST /v2/cloud/private-items` accepts an optional `projectId`. The caller
  must be a member of that active project. An omitted `projectId` keeps the
  stored one, so a save from an earlier desktop never clears it. Naming the
  project on an otherwise identical save files the item without a new revision.
- Item responses and list rows include `projectId`, or `null`. It names the
  project the item was filed under, even after the author left it or it was
  archived, so a row listed under `projectId=none` can still carry one. Don't
  send it back on a save: a save into a project the author can't open is
  refused. A full item read also includes `projectName` while its author can
  still open the project. A thencee sign-in gets it only for a project in its
  grant, and `null` otherwise.
- `GET /v2/cloud/private-items` accepts `projectId=<uuid>`, or `projectId=none`
  for the personal space: items with no project, and items whose project the
  author has left or that was archived or deleted. The Library uses the same
  rule, so each item is in exactly one of the two.
- `POST /v2/cloud/private-items/projects` with `{ "projectId", "ids" }` files
  up to 500 of the caller's items that name no project yet. It returns
  `{ "projectId", "updated" }`, changes neither revision nor `updatedAt`, and
  leaves an item that already names a project alone. A project whose Owner
  turned Only me saving off refuses it with `private_saving_disabled`. The
  Dashboard bridge does not expose it.
- `GET /v2/projects` rows include `privateSaving`. It is `true` by default. The
  Owner changes it with the governance action `private-saving` and
  `{ "projectId", "enabled" }`, in a project with or without resource
  permissions. Turning it off refuses a save into that project with 403 and
  code `private_saving_disabled`, including an update from an earlier desktop
  to an item already filed there, and refuses filing items into it. Reading,
  removing and publishing existing items still work.
- `GET /v2/artifacts` accepts `audience=team`, `personal` or `all`. Without it
  the list holds Team items, as before. With `all` the two page as one list in
  one order, and every row carries `audience`. `projectId=none` selects the
  personal space. Only me rows have no repository or `sharedBy`, so a
  `sourceId` filter leaves them out. With `personal` or `all` the `kind` may
  also be `memory` or `instructions`. Team memories and instructions stay out
  of the Library. The Dashboard reads an Only me row through
  `GET /v2/cloud/private-items/{id}`.

Publishing leaves one item. When a team write creates an item, or shares one
again after it was removed, the API retires the author's Only me item with the
same ID in the same transaction, if the team now holds its content: the same
text, or the same skill files. The author is the member who published, or who
proposed the change when a reviewer approves it. An Only me item whose content
differs is kept, such as edits saved while a suggestion awaited review, and so
is one filed under another project. A session is retired when the team's
readable transcript holds everything the Only me transcript saved: the same
provider, each turn in order with the same role and text and exactly the tool
calls it kept, and each saved file path. The team copy may continue past the
last saved turn, give tool calls turns of their own with no text, add tool calls
to turns that saved none, and add files. An extra turn with text before or
between saved turns keeps the copy. So sharing a session that continued since
the save retires it, unless the Only me copy saved tool calls and the team copy
changed those of a saved turn, for example with later calls or output. A session
the API can't read that way, such as one shared in the older format, keeps its
transcript, and so does one shared through an approved suggestion. A private
copy saved after the item became a Team item is kept through later revisions.
Only the author's own row is retired: the ID excludes the author, so a teammate
can hold an Only me item with the same ID. A learned memory can publish under a
different ID than its local one. Its Only me item stays until the author removes
it.

Hosted MCP's read tools return Team and Only me items in one list. See
[Hosted MCP: Team and Only me items in one list](#hosted-mcp-team-and-only-me-items-in-one-list).
Hosted MCP can create an Only me memory or update an existing Only me memory or
plan through its text tools with `audience: "personal"`. The thencee CLI can
save and delete Only me items through the private item routes with a sign-in
that includes Only me items and `cli_writes`.
See [thencee CLI sign-in](#thencee-cli-sign-in).

Nobody but the author reads an Only me item, the project Owner included. The
private routes take no project permission and return 404 for another account.
Leaving or being removed from a project, and purging it, never remove the
author's items. A purge clears the stored `projectId`.

No total storage limit exists. Each private item is capped at 32,000,000
bytes. Private rows are keyed to their author and join no project table, so a
future total counts against the author.

Apply additive migration `039_private_item_projects.sql` and deploy the API
before the Dashboard and the desktop. The previous API release keeps working on
the migrated schema. Earlier desktops and Dashboards ignore the new fields, but
publishing applies to their items too: an earlier desktop's Private Cloud copy
of an item it then shares is retired when the team holds the same content. An
earlier desktop names no project, so the Owner switch cannot stop its first
save of an item. It applies once a newer desktop has filed that item.
`ORKA_TEAM_COMPACT_SESSIONS` is unchanged. No new deployment variable or pinned
desktop protocol package is required.

Self-hosted servers serve Only me items as Orka Cloud does. Both editions
advertise `privateCloud: 1`, `privateCloudBulk: 1`, `oneSpace: 1` and
`cloudSessionPreferences: 1` in `GET /v2/instance`, and serve
`/v2/cloud/private-cloud-settings`. Only me items are stored in the database,
compressed, not in the blob store, so the existing database backup and restore
keep them, with the account's settings in `orka.cloud_session_preferences`.
`feedback` and `productFeedback` still need the Dashboard bridge. Before this
change a self-hosted server served the private item routes and Hosted MCP's
Only me tools but advertised none of these, so the desktop kept Save as Only me
and its settings hidden. A desktop that predates them ignores the new fields.

## Only me capture settings

Both editions advertise `itemCapture: 1` in `GET /v2/instance` and
`GET /v2/projects/capabilities`. Such a server keeps, beside `allowMcpRead`, the
account's settings for saving its items as Only me without being asked, at
`/v2/cloud/private-cloud-settings`:

- `captureItems` is the account's switch, on by default.
- `captureKinds` lists the kinds it covers, from `session`, `skill` and
  `memory`, in that order, all of them by default.
- `captureNoticeAt` is when the account first saw the notice about capture, or
  null.

A client captures nothing until `captureNoticeAt` is set, so an existing
account that gets the defaults starts nothing before a person sees the notice
in the app, the Dashboard or an interactive thencee run. Clients send
`noticeSeen` only once a person has seen it there, never from a daemon or a
hook. The switch and the kinds apply on every machine. A project's Owner
switch still turns Only me saving off for that project, and the server still
refuses those saves. When the server advertises `automaticItemCapture: 1`,
clients mark automatic writes with `POST /v2/cloud/private-items?automatic=1`.
The server checks the notice, switch and kind in the transaction that saves the
item. An automatic save names a project, keeps the existing private copy in
its project, and sends readable sessions without tool details. Clients can
combine this query with `metadata=1`. Manual Only me saves use the existing
route without the automatic query.

An update changes only the fields it sends: `allowMcpRead`, `captureItems`,
`captureKinds`, which replaces the list, and `noticeSeen: true`, which records
the first time the notice was seen and never moves or clears it. An empty
update changes nothing. Any other field is refused with 400. The desktop sends
`PUT`. The Dashboard, whose bridge client sends only GET, POST and DELETE, and
thencee send `POST`, which does the same. Through the bridge the Dashboard can
also read `/v2/cloud/session-preferences` and change the tool-call default with
`POST`. thencee reads these settings with any sign-in. A sign-in with write
access can turn capture off and drop kinds. Turning capture on, adding a kind
and recording the notice also need the Only me items, which a sign-in may have
been approved without and which a pause removes from every sign-in. Without
them, these return 403 with `not_granted`, so such a sign-in can't start
capture. No sign-in can change `allowMcpRead` (403 with `not_granted`), so none
lifts a pause on its own use of Only me items. The protocol package has
`privateCloudSettings`, `privateCloudSettingsUpdate` and `captureKind`, and the
shared fixture `fixtures/private-cloud-settings.json`.

Earlier desktops keep working. `PUT {"allowMcpRead": …}` still changes that
setting alone, and its answer gains the capture fields, which they ignore. They
never capture. A current client waits for `automaticItemCapture` before
starting automatic uploads. On a server predating `itemCapture`, the desktop's
`GET` answers `allowMcpRead` alone, a
`PUT` with the new fields returns 400 and a `POST` returns 404. Through the
Dashboard bridge, an earlier server answers 404 to every call to these settings
and to `POST /v2/cloud/session-preferences`, and thencee gets 403 with
`cli_route_unavailable` for both `GET` and `POST`.

Apply additive migration `045_capture_preferences.sql` before deploying the
API. It adds `capture_items`, `capture_kinds` and `capture_notice_at` to
`orka.cloud_session_preferences` with constant defaults and can run again
safely. The previous API release keeps working on the migrated schema: it never
reads the new columns, and rows it creates take the defaults. Rolling the API
back leaves the columns and the saved choices in place.

## Compact team sessions by default

Compact team sessions are on in both editions unless the server sets
`ORKA_TEAM_COMPACT_SESSIONS` to `false`, `0`, `off` or `no`, in any case. Any
other value, or none, leaves them on. Before, they were on only when it was
`true`. While they are on, the server advertises `teamCompactSessions: 1`, and
`sessionFiles: 1` in `GET /v2/projects/capabilities`, stages readable
transcripts at `POST /v2/cloud/team-session-blobs`, and shares team sessions
only in that format. It refuses a native session file with 409 and "Update
Orka to share a readable session update".

- Desktop 0.3.28 and later upload readable transcripts after detecting the
  capability. They leave out tool calls unless the account's tool-call default
  at `/v2/cloud/session-preferences` includes them, which it doesn't by
  default.
- Desktop 0.3.27 and earlier upload native files, so they can't share sessions
  with the team while compact sessions are on. Orka Cloud already had them on.
  A self-hosted server turns them on when it upgrades to this release. To keep
  native sessions until everyone in its projects has updated, set
  `ORKA_TEAM_COMPACT_SESSIONS=false` before upgrading.
- After they are turned off, a session shared as a readable transcript can't
  be updated until they are on again: the server refuses a native update to it
  with the same 409, and stages nothing. New sessions and sessions shared as
  native files are unaffected.
- A native session suggested in a reviewed project while they were off can't
  be approved once they are on, because approving it would give the team the
  tool calls that readable sessions leave out. Approval returns 409 with "This
  session was suggested before readable sessions were required, so it
  includes tool calls. Reject it and ask its author to share it again from a
  current version of Orka." Likewise, a readable session suggested while they
  were on can't be approved once they are off: approval returns 409 with
  "Readable team session uploads are disabled". Either way the request stays
  pending until a reviewer rejects it, so decide pending session suggestions
  before changing the setting either way. On a self-hosted server, upgrading
  to this release without setting `false` is such a change.
- Sessions already shared keep their stored format until a desktop that
  compacts sessions updates them.
- Unless a person still has the session on their machine to resume, Claude
  Code and Codex open a compact copy as a Markdown handoff, and OpenCode and Pi
  offer to copy the conversation instead. So with this default most team
  sessions open as handoffs.

The self-hosted Compose file and the `.env` examples now pass the setting to
the API, with `true` as the default; before, a Compose installation could not
set it. The managed deploy script reads the setting as the API does, and
checks `/v2/instance` for the capability after each cutover while it is on.

## Hosted MCP: Team and Only me items in one list

`search_resources`, `list_skills`, `list_sessions` and `get_project_context`
return a project's Team items and the caller's Only me items in one list. Each
item carries `audience`: `team`, or `personal` for an Only me item.

- The tools accept `audience`: `team`, `personal` or `all`. Without it, a
  connection that includes Only me items reads `all` and any other reads
  `team`, so a client that predates the argument gets both audiences, each
  item labelled. On a connection without Only me items, `all` reads `team` and
  `personal` is a tool error: "Only me items are unavailable for this
  connection". While the account has paused MCP access to Only me items in
  Settings, every connection reads as one without them.
- A list with `projectId` includes the caller's Only me items filed under that
  project. The project must be one the connection can read, whatever the
  audience, so a project with Hosted MCP turned off shows neither. Without
  `projectId`, `search_resources`, `list_skills` and `list_sessions` list the
  caller's Only me items across the account, including items filed under
  projects outside the grant, as `list_private_items` does. `projectId: "none"`
  lists the items in no project. `get_project_context` still needs a project.
- An Only me item belongs to its author, not to the project it is filed under.
  With Hosted MCP turned off for a project, a member's assistant still reads the
  member's own Only me items filed under it, including Only me copies of the
  project's items, by ID and in lists without `projectId`.
- Only the caller's own Only me items are listed, never another member's, even
  in a project both share. An Only me item has no repository, so a `sourceId`
  filter leaves it out, and its author is the caller, so a `memberId` filter
  for anyone else leaves it out. The connection's data types apply to both
  audiences.
- `search_resources` and `list_skills` keep one order: tier, then `updatedAt`,
  newest first. The cursor keeps its shape. An Only me position names the nil
  project ID and an `updatedAt` with microseconds, where Team items have
  milliseconds, so the two never tie.
- `list_sessions` and `get_project_context` keep Team items in revision order.
  Each Only me item comes before the first Team item older than it, and before
  captured context, which still ends the list. With Only me items the cursor
  is an opaque string that records the position in each source. A team-only
  list keeps its integer or object cursor, and a team cursor passed to a list
  with Only me items starts them from the newest.
- A page resumes each source after the last item it listed. An item that
  doesn't change between pages is listed once. An item saved again moves to
  the front: it isn't listed again, and one not listed yet waits for the next
  pass. Removing the item that issued a cursor doesn't break the next page.
- `get_project_context` includes the caller's Only me memories and
  instructions filed under the project. Each block carries
  `audience: "personal"` and `label`: "Only me: visible only to you. Don't
  quote it into Team items." Team blocks carry `audience: "team"`.
- `read_project_resource`, `fetch_resource` and `get_skill_file` accept
  `audience`: `team` or `personal`. With `personal`, `resourceId` names an Only
  me item and `projectId` isn't needed. A `projectId`, when given, must be one
  the connection can read, whatever the audience: a read that names a project
  outside the grant, or one with Hosted MCP turned off, is refused before any
  Only me item is read. Without `audience`, an ID the named project doesn't
  have is read as an Only me item when the connection includes them. Only me
  reads pin `expectedRevision`, page 16,000 characters at a time
  and, as team reads do, serve no skill file over 1,000,000 bytes. A session
  reads as its readable conversation without tool records. Every read result,
  each page of a skill file included, carries `audience`: `team` or
  `personal`.
- `list_skills` entries add the fields the MCP skills extension builds on:
  - `uri`: `skill://<project-id>/<resource-id>/<name>/SKILL.md` for a team
    skill and `skill://personal/<item-id>/<name>/SKILL.md` for an Only me skill,
    each segment percent-encoded. `<name>` is the frontmatter `name`, not the
    `logicalPath`. The resource ID stays the same across revisions. `uri` is
    present only when the frontmatter follows the Agent Skills rules the MCP
    SDK checks of a skill entry: `name` is 1 to 64 characters from `a-z`, `0-9`
    and `-`, with no hyphen at either end and no `--`; `description` is a
    string of 1 to 1,024 UTF-16 code units; `compatibility`, when present, is
    a string of 1 to 500 UTF-16 code units; and `metadata`, when present, maps
    strings to strings. The SDK counts characters, so a limit in UTF-16 code
    units never admits a skill it refuses. A host also checks the `SKILL.md`
    with the SDK's own reader, a subset of YAML, so `uri` needs that reader to
    read the frontmatter exactly as `frontmatter` lists it. The reader refuses,
    among others, a quoted value or flow collection over more than one line, a
    block scalar indentation indicator, a `__proto__` key, anchors and tags,
    and an opening `---` line with trailing spaces.
  - `frontmatter`: the whole YAML frontmatter of the current `SKILL.md` as
    JSON. The frontmatter sits between `---` lines at the start of the file,
    after at most one byte order mark, and holds at most 32,768 bytes. It must
    be one mapping with string keys and at most 32 levels deep. Quoted and
    block scalars are kept as written. Plain scalars, keys included, follow the
    YAML 1.2 core schema: `~`, `null`, `Null` and `NULL` are null, `true` and
    `false` in those three cases are booleans, decimal, `0o` octal and `0x`
    hexadecimal integers and decimal floats are numbers, and anything else,
    such as `0b101`, `1_000`, `yes` or a date, is a string. A number is the
    one JavaScript reads, so `010` is 10. A scalar tagged `!!null`, `!!bool`,
    `!!int` or `!!float` must read as that type, and one tagged `!!str` or
    `!!timestamp` stays as written. A mapping tagged `!!map` and a sequence
    tagged `!!seq` read as untagged. A bare `!` tag is ignored, so `! 010` is
    10 and `! {a: 1}` a mapping, though, as with any tag, the entry gets no
    `uri`. Anchors, aliases, merge keys, other tags such as `!!binary`,
    `!!set` or `!!omap`, an escaped UTF-16 surrogate, even one of a pair,
    infinity, NaN and numbers too large for JSON, such as `1e999`, make it
    malformed. A malformed, oversized or missing frontmatter leaves the entry
    without `frontmatter` and `uri`, and so does a `SKILL.md` that isn't text:
    over 1,000,000 bytes, not UTF-8, or with a NUL character. Team and Only me
    skills follow the same rule, and neither case fails the list. The
    frontmatter is the author's data: it appears in tool results, never in the
    server's instructions.
  - `files[]` keeps `path`, `hash`, `size` and `executable`, and adds `sha256`,
    the hex SHA-256 of the bytes `get_skill_file` serves, and `script`. It
    leaves out [operating-system metadata](#skill-operating-system-metadata),
    which `get_skill_file` doesn't serve, and so does an Only me skill's
    manifest from `read_project_resource`. `snapshotHash` is still computed
    over the stored manifest, metadata included.
  - `audience` and `revision`. `logicalPath` is `null` for an Only me skill.
- Whether a skill file is a script is decided by the first of these rules
  that applies to it. Operating-system metadata is no part of a skill, so
  it's left out before they apply, whatever its executable bit.
  1. A file marked executable is a script.
  2. An empty file, of 0 bytes, isn't a script, whatever its name or folder.
  3. A file whose path in the skill starts with `scripts/`, in any case, is a
     script.
  4. A file whose name ends, in any case, in one of `.md`, `.markdown`,
     `.txt`, `.json`, `.yaml`, `.yml`, `.toml`, `.csv`, `.png`, `.jpg`,
     `.jpeg`, `.gif`, `.webp` or `.pdf` isn't a script.
  5. Every other file is a script.

  So a `Makefile`, a `LICENSE` without an extension, a `.go` or `.jar` file
  and an `.svg`, which can hold script, are all scripts, as are `.ds_store`
  and `notes.DS_Store`, which aren't metadata. The skills extension uses
  this rule too, and the thencee CLI's copy of it must match it word for
  word.

The aliases `list_private_items`, `fetch_private_item` and
`get_private_skill_file` stay in `tools/list` for older clients. They run
`search_resources`, `read_project_resource` and `get_skill_file` with
`audience: "personal"`, and keep their own arguments, messages and cursor.
`list_private_items` returns the same items, now with the search fields as
well, such as `audience` and `excerpt`. Its cursor is still the base64url of
the last item's time and ID, so a cursor from an earlier release resumes the
list. A page holds at most 50 items, so a larger `limit` returns 50 and a
cursor. A `projectId` outside the connection's grant is refused, as in the
other project lists. The aliases will be removed no earlier than 2027-03-31.
Clients should call the canonical tools with `audience: "personal"` before
then.

No migration or deployment variable is needed. The API adds the Go module
`go.yaml.in/yaml/v3`, the YAML organization's maintained continuation of
`gopkg.in/yaml.v3`, under the MIT and Apache 2.0 licenses. Deploy the API
before clients rely on the new fields. An earlier API refuses `audience` as an
unknown argument, so a client sends it only to a server whose tool input
schema lists it.

## Knowledge roles

Each seat in a project has a knowledge role. A contributor publishes to the
team and a consumer reads. The Owner is always a contributor. Both editions
advertise `knowledgeRoles: 1` in `GET /v2/projects/capabilities` and
`invites.knowledgeRoles: 1` in `GET /v2/instance`. A client that sees the
capability can send `knowledgeRoles: 1` to `POST /v2/projects`: the project
starts with knowledge roles and its Owner contributes. The flag implies
`governance: 1`. Without it, as from older desktops that can't choose a role
when they invite, a new project keeps role policies. A retry with the same
`requestId` returns the project as it was first created, with or without the
flag, as long as it asks for the same governance. Any project without knowledge
roles keeps its role policies or legacy rules until its Owner converts it.

Access to a team item is the lowest of the seat's knowledge role, a rule on the
item and, for Hosted MCP, the connection's grant. A contributor publishes and
adds in every category. A consumer reads and adds nothing. Rules on items only
lower access. Consumers still use the Inbox and save Only me items.
A browser handoff to a project publishes to the team, so a consumer can't
create one: `POST /v2/handoffs` and the connector's `create_handoff` return 403
with `code: "knowledge_role_consumer"`, and Hosted MCP's `create_handoff`
returns the message as a tool error. Consumers still create unlisted handoffs,
list and open project handoffs, and revoke their own.

- `GET /v2/projects` rows and the governance `catalog` include `knowledgeRoles`
  and the caller's `knowledgeRole`. The role is `contributor`, `consumer`, or
  `null` until the project converts. Catalog `members` and `pendingInvites`
  rows, the connector's `get_permissions`, `list_projects` and
  `list_team_members`, and Hosted MCP `list_projects` and `list_team_members`
  include `knowledgeRole` too.
- The governance action `knowledge-roles-preview` takes `{ projectId }` and is
  Owner-only. For each seat other than the Owner it returns `userId`, `role`,
  per-category `access` with `mode` and `create`, `reasons` (`publish`,
  `create`, `suggest`, `read` or `hidden` for each category),
  `classified`, `proposed`, `gainsPublishing`, `gainsRead`, `losesSuggest`,
  `deletesToday`, `losesDelete` and `narrowedItems`. A seat that publishes or adds
  classifies as a contributor and one that can at most suggest as a consumer.
  Converting removes category read restrictions because both roles read every
  category: `gainsRead` lists the categories the seat
  can't read today. Rules on single items still apply. `deletesToday` marks a
  seat that can delete shared content today. With role policies, only an Admin
  who publishes can. Without them, a seat deletes the items it may publish,
  except a teammate's session, and its own sessions and plans when it may add
  them. After converting, only the Owner and Admins who contribute can delete,
  so such a seat keeps deleting only as an Admin made a contributor.
  `losesDelete` applies this rule to the proposed role, and a client applies it
  to the role the Owner chooses. The role chosen on its invite is proposed when there is one. The
  preview also lists `pendingInvites`, `resourceRules` and pending
  `accessRequests`, with a `conversionHash` and the `policyRevision`.
- `knowledge-roles-confirm` takes `projectId`, `expectedPolicyRevision`,
  `operationId`, `conversionHash` and `roles`, which lists
  `{ userId, knowledgeRole }` for every seat except the Owner. It returns
  `{ operationId, knowledgeRoles: true, roles, policyRevision }`, and repeating
  it returns the same receipt. `policy-operation` reconciles a lost response. A
  join or permission change since the preview returns 409. One transaction
  stores the previous state in `knowledge_role_conversions`, sets the roles,
  removes current member category rules, including rules that hide a category,
  keeps rules on items, turns on
  resource permissions with the default role policies when the project had
  none, increments `policyRevision` and logs
  `permissions.knowledge_roles_converted`. Historical rows for the retired
  category stay in storage. Pending suggestions stay reviewable and pending
  access requests go stale.
- `knowledge-role` takes `projectId`, `expectedPolicyRevision`, `userId` and
  `knowledgeRole`, and returns `{ userId, knowledgeRole, policyRevision }`. The
  Owner and Admins change a Member's role, and only the Owner changes an
  Admin's. A change increments `policyRevision`, logs
  `permissions.knowledge_role_changed` and removes public links the seat can no
  longer publish. Transferring ownership makes the new Owner a contributor.
- `POST /v2/invites` accepts `knowledgeRole`. The invite stores it, the invite
  preview returns it and joining gives it to the seat. A project with knowledge
  roles refuses an invite without one with 422, unless a pending invite to the
  same email chose one. The message asks the sender to update Orka. An invite
  without a role that was sent before the conversion joins as a consumer.

Clients that predate knowledge roles see the same statuses and messages as
before, with one exception. A consumer's refused write carries `code:
"knowledge_role_consumer"`, and Hosted MCP and the connector give it a message
of their own that says the user is a consumer and whom to ask to become a
contributor. Sync and sharing keep their message for it, because released
desktops match that text. On a converted project, `migration-preview` and
`save-role-policy` return 422 with a message that asks the Owner to update
Orka. Hosted MCP tool errors carry the message only.

The tools Hosted MCP may advertise are frozen in the protocol package's
`hostedMCPToolContract`: 30 canonical tools, including `create_cli_login`,
`sync`, `get_sync_status` and `update_memory`, and 3 aliases, `list_private_items`,
`fetch_private_item` and `get_private_skill_file`, which run their canonical
tools with `audience: "personal"` until their removal (see
[Hosted MCP: Team and Only me items in one list](#hosted-mcp-team-and-only-me-items-in-one-list)).
`npm run contracts:go` writes `internal/server/hosted-mcp-tools.json`, and Go
tests fail when the served tools differ from it.

Hosted MCP advertises `update_memory` only with the explicit `update_memories`
consent on a project write grant. It takes `projectId`, `resourceId`, the
current `expectedRevision`, a stable `requestId`, complete replacement `text`
and an optional `title`.

`create_memory`, `update_memory` and `update_plan` default to `audience: "team"`.
Team writes follow the project's publishing and review rules. A connection
with `write_private_items`, the tool's write permission and Only me access may explicitly choose
`audience: "personal"` in a project included in its grant. The account's Only
me MCP setting and the Owner's Only me saving setting both apply. A sponsored
agent key cannot use the personal audience. Personal updates require an Only
me item in the named project at the current revision. Personal create uses
`requestId` as the new item's ID, and source or provenance metadata is only
accepted on Team create. A personal save returns `status: "saved"`,
`audience: "personal"`, `item` metadata and its intake `receipt`. The desktop
connector keeps its existing text tool arguments.

Apply additive migration `042_knowledge_roles.sql` and deploy the API before a
desktop or Dashboard that sends roles. The previous API release ignores the new
columns, so on rollback converted projects follow their role policies again,
and a seat that joins one through it has no role and only reads once the API is
upgraded again. No deployment variable is added.

## Browser join

`POST /v2/join` returns `{ id, name, knowledgeRole, hostedMcpEnabled }`, both
when the account joins and when it already belonged to the project.
`knowledgeRole` is the seat's role, or `null` until the project converts to
[knowledge roles](#knowledge-roles). `hostedMcpEnabled` says the project's
Owner lets assistants reach it through Hosted MCP, and is false on a server
without Hosted MCP. Released desktops read only `id`. `projectJoinResponse` in
the protocol package describes the response.

Orka Cloud advertises `browserJoin: 1` in `GET /v2/instance` and accepts
`POST /v2/join` through the Dashboard bridge, so the Dashboard can join a
signed-in visitor from the invite page. The bridge passes the request's headers
on, except its key. A project with resource permissions still needs
`X-Orka-Governance: 1`, and an invite sent to an email address still needs that
account's verified email. Without the capability, the Dashboard keeps the page
that opens Orka.

A server without the Dashboard, such as a self-hosted one, also advertises
`browserJoin: 1` when `PUBLIC_URL` is set and its accounts sign in with a
password. Its own `/join/<token>` page then accepts the form posts that sign a
visitor in and join them, which it answered with 405 before. Until the visitor
joins, the page keeps the link that opens Orka, so released desktops are
unaffected. No setting is added.

A person who joined can add the project to an assistant connection they already
have. `POST /v2/hosted-mcp/connections` takes a Dashboard-only action,
`{ action: "update_projects", id, projectIds }`, that replaces the team projects
of connection `id` with the complete list its owner confirmed: up to 100, each
once. Each project must be one consent would offer, an active project the
account belongs to whose Owner lets assistants reach it. The action renews
`consented_at`, so it is fresh consent to every listed project, and a project
turned off and on again since consent comes back only by being listed. It
answers `{ projectIds }`. Another account's or an unknown connection gets 404,
and a malformed or unavailable list 400. A revoked or expired connection gets
409, and so does one whose client callback the server no longer allows, which
assistants and thencee can't use either.
Assistants and thencee read a connection's projects on each request, so the
change applies at once. `hostedMCPConnectionProjectsUpdate` in the protocol
package describes the request. The connections list gains `projects`, the
projects the account can choose, which `hostedMCPConnectionList` describes.
Without the Dashboard, the Hosted MCP connections page offers the same choice:
**Choose projects** on each live connection lists those projects, with the
connection's current ones checked, and saving is the same fresh consent.

## thencee CLI sign-in

A service with Hosted MCP and `ORKA_HOSTED_MCP_CLI_LOGIN=true` advertises
`cliLogin: 1` in `GET /v2/instance`, on Orka Cloud and on self-hosted servers.
A Hosted MCP connection granted `cli_login` offers the `create_cli_login`
tool. Its single-use ticket signs thencee in at `POST /v2/cli/login`, and the
`thencee_cli_` credential works on a fixed list of `/v2` routes for 30 days.
[Authentication](authentication.md#thencee-cli-sign-in) describes the consent,
the limits and the route list. The protocol package describes the request and
responses in `cli.ts`, and `fixtures/cli-login.json` gives the CLI sample
requests, responses and errors. The responses, and the grant in them, accept
fields a later server adds, so an older thencee keeps reading them.

thencee sends the same requests as the desktop on those routes. It registers a
device with `POST /v2/devices` as `{id, name, platform}`, where `platform` is
`macos`, `linux` or `windows`. The name stays private to the account like a
Mac's, and other project members see the platform in presence: “Mac”, “Linux”
or “Windows”. A device keeps the kind that registered it. thencee can't
register an Orka app's device, including the Orka plugin's, and gets 403 with
“Device belongs to the Orka app”; the app gets “Device belongs to thencee” for
a thencee device. thencee takes back a device that an older API recorded as an
app if it never heartbeated and only thencee registers its kind: a Linux or
Windows device, or a Mac named “thencee on macOS”. Requests that name a
governed project need `X-Orka-Governance: 1`, as the desktop sends, except
[`POST /v2/blobs/links`](#signed-blob-links). Errors keep the usual
`{error, code}` body. The new codes are:

| Status | Code | Meaning |
| --- | --- | --- |
| 400 | `invalid_request` | The exchange carried an `Authorization` header, or the exchange or a handoff request has a malformed body. |
| 400 | `invalid_ticket` | The ticket is used, expired or unknown. A used ticket also signs out the credential it produced, and then the message says so. |
| 401 | `cli_credential_invalid` | The credential expired, was revoked or is unknown. |
| 403 | `cli_login_unavailable` | The server turned thencee sign-in off. Only a live credential gets this answer. |
| 403 | `cli_route_unavailable` | thencee can't use this route or governance action. |
| 403 | `not_granted` | The sign-in is read-only, or leaves out this project, kind or the Only me items. |
| 413 | `request_too_large` | A handoff request's body is over 4 KiB. |
| 413 | `session_too_large` | A session's files are over the 32 MB reading limit. |
| 429 | `sign_in_limit` | The connection has 10 sign-ins or the account 100. The ticket stays unused until it expires. |

The exchange returns 413 without a code for a body over 4 KiB.
`/v2/cli/login` returns 404 while the setting is off.

A sign-in can end before thencee first uses it. The user can sign it out or
revoke its connection as soon as the exchange stores it, and a second exchange
of the same ticket, even one still running alongside the first, signs it out
as a replay. If it ends before the exchange reads the grant back, the exchange
itself answers 401 with `cli_credential_invalid` and returns no credential.
Otherwise thencee's first request gets that answer. Either way the ticket is
used, and exchanging it again only returns `invalid_ticket`. thencee should
drop any credential it stored for the sign-in, say that the sign-in ended, and
ask the user to get a new sign-in command from their assistant. It shouldn't
retry an exchange with the same ticket, because the retry signs out what the
first exchange created.

thencee opens a team session at `POST /v2/cli/handoff` with
`{projectId, sessionId, expectedRevision?}`. The answer is what Hosted MCP's
`prepare_claude_handoff` returns for that one session with the goal
“Continue <session title>”: `filename`, `markdown`, `sources` and
`starterPrompt`, written for any assistant as described below. It includes the
sessions that tool does, with the same
excerpt: team sessions the account can read in the grant's projects. The grant
needs `sessions`, otherwise the answer is 403 with `not_granted`, but not
`session_tools`: the handoff holds the conversation without tool calls or
their output, whether the server stores the session as a compact transcript
or as the provider's own files. So a sign-in with `sessions` but not
`session_tools` opens sessions though its grant's `kinds` leaves out
`session`. Its `/v2/sync/pull` leaves sessions out, and thencee can't call
Hosted MCP, so the session IDs come through the assistant's Hosted MCP
connection, from `list_sessions`. The route only reads, so a read-only
sign-in and a consumer can use it. Only thencee may call it: a desktop or the
Dashboard gets 404, as at `/v2/cli/credential`. `cliHandoffRequest` and
`cliHandoffResponse` in `cli.ts` describe it, and `fixtures/cli-login.json`
has samples and its errors:

- 403 with `not_granted` for a project outside the grant, after the usual
  project answers.
- 404 “Source unavailable” when the item isn't a team memory, plan or session
  the account can read, or its kind is outside the grant. An Only me session
  gets it too. It comes before the answers below, whatever `expectedRevision`
  says.
- 400 for a memory or plan the grant includes.
- 409 when `expectedRevision` isn't the session's revision.
- 413 with `request_too_large` for a body over 4 KiB, and with
  `session_too_large` for a session over the 32 MB reading limit.
- 422 when the session's files can't be read, for example a broken lineage or
  an unknown format. The message names the problem.

For a native conversation copy, send the same request with
`Accept: application/vnd.thencee.session-copy+json`. A successful copy
responds with that content type and `{projectId, sessionId, revision, turns}`.
Each turn contains its `role` and `text`. The response includes readable user
and assistant text only. A turn containing a detected credential is replaced
with `[REDACTED]`. A session without readable turns returns 422 with
`code: "session_empty"`. A copy over 64 MiB after JSON encoding returns 413
with `code: "session_copy_too_large"`. Check the response content type before
reading the copy. Earlier servers answer with their Markdown handoff in
`application/json`.

The handoff names no assistant, because people continue in Claude Code, Codex
or another assistant. Where `prepare_claude_handoff` writes “Continue <project
name> in Claude Code” and “a new Claude Code conversation”, it writes
“Continue <project name>” and “a new conversation”. An earlier API gives the
tool's wording.

`session_too_large` isn't only thencee's: every 413 for a session over the
32 MB reading limit now carries it, with the same status and message as
before. The desktop connector returns it from `fetch_resource`,
`prepare_claude_handoff` and the `resolve_conflict` and `review_request`
previews, and the Dashboard bridge from artifact detail, download and link
creation. Hosted MCP tools still return only the message, and an opened public
link still answers as unavailable.

It adds no migration or setting and works the same on self-hosted servers. An
earlier API answers thencee with 403 and `cli_route_unavailable`, or with
`cli_login_unavailable` while thencee sign-in is off.

Apply migration `041_cli_credentials.sql` and deploy the API with the setting
off. The migration adds the sign-in tables and lets “Linux” and “Windows”
device names stay public. The previous API release keeps working on the
migrated schema.
Then, in this order:

1. Deploy the Dashboard that lists and signs out CLI sign-ins.
2. Release Orka for Mac with thencee redaction (quaylabshq/orka#400). A session
   that shows a ticket is otherwise refused: an older Mac can't save it as Only
   me, share it or hand it off until it updates.
3. Publish thencee to npm under the project's account. The ticket tool tells
   assistants to run `npx thencee`, or the package `ORKA_THENCEE_PACKAGE`
   names, so the package must exist first.
4. Turn the setting on.

Turning it off stops every sign-in and exchange at once, and turning it back on
restores the sign-ins that have not expired.

The Dashboard connections list gains a top-level `cliLoginAvailable`, and
`cliLogins` and `mcpExpired` under each connection. `cliConnectionList` in
`cli.ts` describes them. `cliLoginAvailable` is false while the setting is off,
when the sign-ins are still listed and can be signed out but can't be used. A
sign-in's `lastUsedAt` is null until thencee first uses it. The list also
includes a connection whose own 30 days ended while a sign-in lasts. An earlier
Dashboard shows such a connection with a past `expiresAt` and can revoke it,
which ends its sign-ins.

New projects now have Hosted MCP team access on, and their Owner can turn it
off. Projects created earlier keep their setting until an operator runs the
one-time [script for existing projects](../deploy/ec2/README.md#hosted-mcp-for-existing-projects).

## Hosted MCP server for desktops

While Hosted MCP is on, `GET /v2/instance` also returns `hostedMcpServer`, on
Orka Cloud and on self-hosted servers, so a desktop can connect assistants to
it. `hostedMcp: 1` is unchanged, and older clients ignore the new field.

- `url` is exactly the `resource` that the endpoint's OAuth protected-resource
  metadata names: the standalone endpoint after a deployment with
  `standalone_mcp=prefer`, otherwise `<PUBLIC_URL>/mcp/hosted`. A staged
  standalone endpoint isn't named until then. The Dashboard's `serverUrl` and
  the self-hosted connections page follow the same rule.
- `cliLogin` is `true` while `ORKA_HOSTED_MCP_CLI_LOGIN` is on, like the
  top-level `cliLogin: 1`.
- `thenceePackage` is the package `ORKA_THENCEE_PACKAGE` names, such as
  `thencee@^0.2`. It is there only while the setting is set and `cliLogin` is
  `true`, when the `sync` tool also returns a command. A client shows no
  thencee command without it, and shows one as the API does: `npx -y` and the
  package, in double quotes when it contains `^`, `~` or `*`, which keep it
  literal in POSIX shells, PowerShell and cmd.exe. The field is optional. A
  client that checks `hostedMcpServer` against an older, strict
  `hostedMCPServer` must update before an operator sets the package.

`hostedMCPServer` in `cli.ts` describes the field and accepts fields a later
server adds, and `fixtures/cli-login.json` has a sample.

A desktop session can read its account's connections with
`GET /v2/hosted-mcp/connections`, the list the Dashboard shows. It is
read-only, and it lists only the signed-in account's connections. Revoking a
connection, signing out a thencee sign-in and changing a project's team access
stay with the Dashboard and the self-hosted connections page, and so does
consent at `/v2/hosted-mcp/authorization`. Those routes return 404 to a
desktop. A thencee credential gets 403 with `cli_route_unavailable`. The list
carries no token, hash or callback URL. `hostedMCPConnectionList` in `cli.ts`
describes it:

- `items` holds up to 100 connections, newest first. Each has:
  - `id`, `clientName` and `redirectHost`, the host of its callback.
    `redirectHost` is left out when the callback isn't an HTTP URL.
  - `projectIds`, the granted projects it can still use, and `dataTypes`, the
    granted data types the server still offers. `dataTypes` leaves out a write
    type the connection can't use right now, for example without write access
    or an active destination, and always leaves out `submit_feedback`, which
    grants nothing.
  - `personalCloud`, true when consent included the account's Only me items.
  - `createdAt`, `expiresAt` and `lastUsedAt`, which is null until first use.
    `mcpExpired` is true when the connection's own 30 days of MCP access have
    ended while one of its thencee sign-ins lasts, which keeps it listed.
  - `writeGranted`, true when consent gave it write access that the server
    still allows. `writeAllowed` is true only while its current access token,
    unexpired, also carries that access, so it can save right now.
  - `resource`, the endpoint it was authorized for.
  - `cliLogins`, its thencee sign-ins, each with `id`, `label`, `platform`,
    `write`, `createdAt`, `expiresAt` and `lastUsedAt`. `write` is true when
    the sign-in can save changes: it was created with write access, and the
    connection still lets thencee save. thencee doesn't use the connection's
    endpoint, and it gets its destinations on each request, so `write` can be
    true while the connection's own `dataTypes` leaves out `cli_writes`.
- `serverUrl` is `hostedMcpServer`'s `url`.
- `cliLoginAvailable` is false while thencee sign-in is off.
- `ownedProjects` lists the active projects the account owns, each with `id`,
  `name` and `enabled`, which says whether its Hosted MCP team access is on.
- `projects` lists the projects the account can choose for a connection, as
  consent offers them, each with `id`, `name`, the account's `role`, its seat's
  `knowledgeRole`, null until the project converts, and `sources`. A server
  before [browser join](#browser-join) leaves it out.

No migration or deployment variable is added. An earlier API leaves out
`hostedMcpServer` and returns 404 to a desktop that reads the list, so a client
treats both as a server without them.

## MCP revision 2026-07-28 in Hosted MCP

While `ORKA_HOSTED_MCP_SKILLS_EXTENSION` is on, Hosted MCP also answers
clients that speak MCP revision 2026-07-28, at the same endpoints. The setting
is off by default. A request takes the 2026-07-28 path when it has
`_meta["io.modelcontextprotocol/protocolVersion"]`, whatever version that
names, or its `MCP-Protocol-Version` header names 2026-07-28 or a later
version. The revision serves a request with that `_meta` key by its own rules,
so its headers are checked even when the header names an `initialize`-based
version. `initialize` is the exception: as in the TypeScript SDK, it takes the
2026-07-28 path only when its `_meta` names 2026-07-28 or a later version and
has `io.modelcontextprotocol/clientCapabilities`. The revision has no
`initialize`, so once its headers pass the checks below, it gets 404 with
`-32601`. Every other request gets the same answer as with the setting off.
Hosted MCP checks the token first either way, so a request without one still
gets 401 and the sign-in challenge.

On the 2026-07-28 path:

- A request without `io.modelcontextprotocol/protocolVersion` in `_meta` gets
  HTTP 400 with `-32602`. The `MCP-Protocol-Version` header must be sent once,
  with the same version, or the request gets 400 with `-32020`. Another
  version gets 400 with `-32022` and `data.supported`: `2026-07-28`,
  `2025-11-25`, `2025-06-18` and `2025-03-26`. Then a request without
  `io.modelcontextprotocol/clientCapabilities` gets 400 with `-32602`.
- `Mcp-Method` must equal the method. `Mcp-Name` must equal `params.name` on
  `tools/call` and `prompts/get`, and `params.uri` on `resources/read`, after
  decoding a `=?base64?…?=` value, which must be canonical, padded Base64. A
  value with characters outside printable ASCII must be encoded. A missing,
  repeated, different or badly encoded header gets 400 with `-32020`. A
  request without that `params` field skips the `Mcp-Name` check, and its
  method refuses it: `tools/call` and `resources/read` with `-32602` and HTTP
  200.
- `server/discover` returns those `supportedVersions`,
  `capabilities: {tools: {}, resources: {}}` and the instructions `initialize`
  returns. For a connection that can read skills, `capabilities` also has
  `extensions: {"io.modelcontextprotocol/skills": {}}`. `tools/list` and
  `tools/call` give the tools, in the same order, and the results that
  `initialize`-based clients get. A refused call still gets `-32602` with HTTP
  200. `resources/list` and `resources/templates/list` are empty: a host reads
  a skill's files at the URIs its entry lists. `initialize` still declares
  tools only.
- Every result has `resultType: "complete"` and
  `_meta["io.modelcontextprotocol/serverInfo"]`. `server/discover`,
  `tools/list` and the resource lists also carry `ttlMs: 300000` and
  `cacheScope: "private"`, because each answer depends on the connection's
  grant.
- `ping`, `logging/setLevel`, `subscriptions/listen`, `prompts/list`,
  `prompts/get`, `completion/complete` and any other method get 404 with
  `-32601`, and so do `skills/list` and `skills/get` for a connection that
  can't read skills. Hosted MCP sends no change notifications. A notification
  gets 202 with no body. GET still gets 405, and `Mcp-Session-Id` is ignored.

The MCP Skills extension serves the team skills of the connection's projects
that the user can read. It serves no Only me skill, and no skill with a script
(a file `list_skills` marks `script: true`), with frontmatter that breaks the
Agent Skills rules the MCP SDK checks (a skill `list_skills` lists without
`uri`), or with a file over 1,000,000 bytes. The SDK's `SkillsClient.list()`
refuses a whole listing over one such entry.

- An entry has the `uri` of the skill's `SKILL.md`,
  `skill://<projectId>/<resourceId>/<name>/SKILL.md`, its `frontmatter` as
  JSON, and in `resources` every file's `uri`, `digest` (`sha256:` and the
  SHA-256 of its bytes in hex) and `size`. These re-wrap the `uri`,
  `frontmatter` and `files` that `list_skills` returns, so they leave out
  [operating-system metadata](#skill-operating-system-metadata) too:
  `resources/read` doesn't serve it, and no limit on a skill's files counts
  it.
- `skills/list` returns the 100 most recently changed skills it serves across
  the connection's projects, as one page without `nextCursor`. It looks only
  at the 1,000 most recently changed skills of those projects, served or not,
  so a skill behind 1,000 newer ones isn't listed. Of those, it reads at most
  16 MiB of `SKILL.md` files, newest first, by the sizes in their manifests,
  and stops before the file that would take it past that, so a skill it
  doesn't reach isn't listed either. Each file it reads counts, even when it
  can't list that skill, for example because the SDK would refuse its
  frontmatter. The 16 MiB covers all the connection's projects together, so
  one project's skills can use it up and leave older skills in every project
  unlisted. `skills/get` and `list_skills` don't have this limit. A request
  with a `cursor` gets `-32602`. A skill over the extension's limits, 512
  files or 16 MiB in all, is left out.
- Skills in different projects, or in one, can share a name, and
  `skills/list` lists each of them. The extension says names in a listing
  SHOULD be unique, but a name is only a label: a skill's URI identifies it,
  and these URIs differ by project and resource ID. Hosts must not assume
  names are unique, and must tell same-named skills apart rather than drop
  one.
- `skills/get` with a skill's `SKILL.md` URI returns its entry, whether or not
  `skills/list` has it. Any other URI gets `-32602` "No skill is served at"
  and the URI.
- `resources/read` serves a file whole, at exactly the URI its entry lists,
  through the reader `get_skill_file` uses, at the skill's current revision.
  UTF-8 without NUL comes as `text`, with `mimeType` `text/markdown` for a
  `.md` file and `text/plain` otherwise. Other bytes come as a Base64 `blob`.
  Any other URI gets `-32602` "Resource not found" with the URI in `data`,
  and a file the server can't read gets `-32603`.
- `skills/list` and `skills/get` carry `ttlMs: 60000`, and `resources/read`
  carries `ttlMs: 0`, each with `cacheScope: "private"`. A new revision of a
  skill changes its digests, and a host that checks them reads it again.

The standalone endpoint's gateway also forwards `Mcp-Method` and `Mcp-Name`
now. It doesn't forward `Mcp-Param-*` headers, which no Orka tool asks for.

| Client | Setting off | Setting on |
| --- | --- | --- |
| Speaks only `initialize`-based versions | Works as before. | Works as before. |
| Tries 2026-07-28, then falls back | Its 2026-07-28 request gets 400 with `-32600`, which isn't a 2026-07-28 error, so it falls back to `initialize`. | Uses 2026-07-28, with skills if the connection can read them. |
| Speaks only 2026-07-28 | Can't connect. | Works, with skills if the connection can read them. |

No migration, contract change or `/v2/instance` field is added. To roll back,
deploy with `hosted_mcp_skills_extension=disable`, or an earlier API.
Connections and tokens are unchanged, and no skill is served. A client that
kept 2026-07-28 for the endpoint then gets 400 with `-32600`; the revision
tells it to probe again, and one that also speaks `initialize` falls back.

## Sync requests

Both editions advertise `syncHeartbeat: 1` in `GET /v2/instance`. An Orka app
that sees it can heartbeat while it runs, so an assistant can ask it to sync
through Hosted MCP. The protocol package describes the requests and responses
in `sync.ts`, and `fixtures/sync.json` gives samples and errors.

- `POST /v2/sync/heartbeat` comes from the app's own sign-in and names a device
  the account registered. It sends each project with its pull cursor and policy
  revision, the requests it finished and its last run. The answer lists the
  `changed` projects, whose revision or policy moved on; the `joined` projects,
  active ones the app didn't send; the device's open sync `requests`, each
  handed out once; and `nextHeartbeatSeconds`, 60. thencee can't call it. A
  request names the client that asked, prefixed “Unverified client · ” unless
  its callback is an approved one, and cut to 128 UTF-16 units, ending in “…”.
- `POST /v2/sync/report` records a device's last run. The app and thencee send
  it after a sync, and thencee may report only projects in its grant.
- Orka stores the errors in a last run or a finished request as plain text:
  control characters become spaces, invisible formatting characters are
  dropped, and text longer than 300 UTF-16 units is shortened, ending in “…”.
- A device the account didn't register, or registered as the other kind, gets
  403 with "Register this device first": the app writes only its own devices'
  sync state, and thencee only thencee's. A project outside thencee's grant
  gets 403 with `not_granted`.

Hosted MCP adds `get_sync_status` for every connection and `sync` for a
connection with write access, as
[Authentication](authentication.md#hosted-mcp) describes. `sync` asks only
apps that heartbeated in the last 3 minutes. It lists an app seen in the last
30 days as `offline`, or as `update_required` if it never heartbeated and was
seen in the last 24 hours. A request lasts 10 minutes, and one that no app
collected by then ends as `expired`. An open request that already covers the
ask is reused, and a broader one replaces the narrower ones, but only a full
request replaces a full one. A connection may store requests in 30 calls an
hour. After that, `sync` returns a tool error whose only content is the
message “Orka already asked your devices to sync. Check get_sync_status in a
minute.” A collected request takes the outcome its app reports. One that its
app hasn't reported on an hour after collecting it ends as `timed_out`, and a
later report doesn't change it. Cleanup deletes every request after 7 days.
`full` asks for a full sync, but the first clients that support sync requests,
the Orka app and thencee, ignore it and sync as usual.

| Pairing | Behaviour |
| --- | --- |
| Older Orka app, this API | The app doesn't heartbeat, so `sync` lists it as `update_required`. It keeps syncing on its timer. |
| Newer Orka app, older API | The app sees no `syncHeartbeat` and sends presence only, as before. |
| Hosted MCP clients | `tools/list` gains `get_sync_status` and, with write access, `sync`. Nothing is removed. |
| thencee | Unaffected. `POST /v2/sync/report` is new and optional, and an older API refuses it with `cli_route_unavailable`. |

Apply additive migration `043_sync_requests.sql`, deploy the API, then release
the Orka app that heartbeats. The migration adds heartbeat columns and a
`kind` to `orka.devices`, marks existing “Linux” and “Windows” devices as
thencee and adds `orka.sync_requests`. The previous API release keeps working
on the migrated schema. On rollback it stops advertising `syncHeartbeat`,
returns 404 to both routes and serves neither tool, and the new columns and
table go unused. A thencee device first registered during a rollback counts as
an Orka app until thencee registers it again through this API.
`ORKA_THENCEE_PACKAGE` is optional and stays unset until thencee is published.
The `sync` tool's thencee command passes `--json`, which every thencee command
accepts.

## Upload receipts

Both editions advertise `intake: 1` in `GET /v2/instance` and
`GET /v2/projects/capabilities`. Every upload of an item records a receipt in
`orka.intake`: team pushes, selected sharing, governance submit, Hosted MCP and
thencee writes, the Orka plugin's operations and Only me saves. Uploads from
older apps get receipts too, so `get_sync_status` covers every client from the
day this API deploys. The protocol package describes receipts in `intake.ts`.

- **Outcomes.** A receipt is one of these:
  - `kept`.
  - `merged`: the stored files differ from those sent, because the upload was
    merged with a newer revision.
  - `held`, with `review` (a suggestion waits for the Owner), `memory_hold` (a
    memory waits for evidence) or `conflict` (a stale session edit, or an Only
    me save that another machine overtook). The review, the evidence that
    settles the hold, or resolving the session's conflict decides it later. It
    becomes `kept`, `merged`, or `dropped` with `rejected_in_review`,
    `stale_in_review` or `superseded`.
  - `dropped` with `unchanged`: the upload had nothing new to store.
  - `rejected`, whose reason is the code of the error that refused it. Only a
    refusal with a code is recorded, and a team item's only for a member of
    its project.
- **Answers.** Only requests with `?intake=1` get new fields:
  - `POST /v2/sync/push?intake=1` adds `id`, `outcome` and `reason` to its
    receipt. A push based on the current revision that would store exactly
    what the item holds, files, metadata and memory provenance alike, is
    dropped, and so is one whose skill files differ only in
    [operating-system metadata](#skill-operating-system-metadata). So is a
    stale skill push whose merge comes to the current revision again,
    apart from that metadata. The answer is `{conflict: false, id,
    outcome: "dropped", reason: "unchanged"}`, with no event, and nothing
    is written. Retrying it decides it again.
  - `POST /v2/sharing/selected?intake=1` adds `id`, `outcome` and `reason`
    to its `receipt`, and adds a `receipt` to an answer without one, such as
    `approval_required`. It is never dropped.
  - `POST /v2/cloud/private-items?intake=1` adds `receipt` with `id`,
    `outcome` and `reason`. A save of the title and content the item already
    holds is dropped as `unchanged`; it was already a quiet success.
  - `POST /v2/sync/heartbeat?intake=1` adds `receipts`: up to 200 receipts of
    the device's pushes and shares sent with `?intake=1`. The device sends the
    `ackToken` of each processed decision in `receiptAcks` on its next
    heartbeat. The server repeats unacknowledged receipts and gives each new
    decision a fresh token.
- **Reading receipts.** `GET /v2/sync/receipts?ids=` takes up to 100 receipt
  IDs. Each receipt has a stable server-assigned `id`. Team receipts also
  include the upload's `requestId`, which can be reused in another project.
  `?since=` takes an RFC 3339 time and returns up to 200 receipts decided
  after it, oldest first; one decided in the same millisecond can repeat. Each
  account reads only its own. thencee may call it and reads only its grant's
  projects and kinds.
- **Hosted MCP.** `create_memory` and `update_plan` keep `status`, add `id`,
  `outcome` and `reason` to `receipt`, and add `receipt` to an answer that
  carried only `request`. `get_sync_status` fills `contributions` with
  `{available: true, items}`: the account's latest 50 receipts in the
  connection's projects and kinds. Only me receipts need the connection's Only
  me access.
- **Attribution.** `via` names what sent the upload: a device, with its name at
  the time; a Hosted MCP connection, or a thencee sign-in and the connection
  behind it, with the client's label at the time. The Orka plugin's operations
  run as its “Orka plugin” device.
- **Retention.** Cleanup deletes a receipt 90 days after its last decision.

### Credential scan

A memory, including instructions, a plan or a skill that holds a
high-confidence credential is refused on every upload path with 422,
`code: "credential_detected"` and `secretKind`. The patterns are the key and
token list, private keys and handoff links of `handoff_secrets.go`. A bearer
token or a value assigned to a secret's name doesn't refuse these kinds. The
message names the kind, as in “This item contains a GitHub token. Remove it,
then try again.” Neither the answer nor the receipt repeats the secret, and
the scan records only its kind.

- Blob uploads of up to 1 MB, the largest file a memory, plan or skill may
  hold, record their scan in `orka.blobs.secret_kind`, so a push reads the
  result instead of the file. A push of a blob stored before this release
  scans it then. A file uploaded for a push that is then refused stays in the
  project's blob storage, as any unused upload does, and no item refers to it.
- Hosted MCP and the Orka plugin's operations check the text before storing
  it.
- Only me sessions and staged team sessions keep their broader check. Its 400,
  “Session contains unredacted credential material”, now also carries `code`
  and `secretKind`.
- An Only me save based on a revision another machine replaced keeps its 409,
  “Private cloud item changed”, and now carries
  `code: "private_item_changed"`.

| Pairing | Behaviour |
| --- | --- |
| Older Orka app, this API | The same answers: without `?intake=1`, no receipt fields, no drop and no `receipts`. Its uploads get receipts. A refused memory, plan or skill shows “422: This item contains a GitHub token. Remove it, then try again.” as a sync problem, or in the Only me dialog. A refused Only me session save shows “400: Session contains unredacted credential material”, as before. |
| Newer Orka app, older API | No `intake` capability, so the app sends no `?intake=1` and uses the protocol it used before. |
| thencee | The same answers. `GET /v2/sync/receipts` is new and optional, and an older API refuses it with `cli_route_unavailable`. |
| Hosted MCP clients | Write answers gain fields and `contributions` becomes available. Nothing is removed. |

Apply additive migration `046_intake.sql`, then deploy the API. It adds
`orka.intake` and `orka.blobs.secret_kind`. The previous API release keeps
working on the migrated schema: it ignores both and stops advertising
`intake`. Receipts recorded before a rollback stay until cleanup, which the
previous release doesn't run.

### Durable team pushes

Both editions advertise `intakeQueue: 1` after migration
`047_intake_queue.sql`. A registered desktop can submit the same team push
manifest through `POST /v2/sync/push?intake=2`. Acceptance returns HTTP 202
and an intake summary with `outcome: "queued"`. Repeat the same manifest,
request ID, and memory options to retry acceptance. A retry after a decision
returns HTTP 200 with that receipt's current outcome. A full project queue
returns HTTP 429 with `code: "intake_queue_full"`.

The API processes each project's oldest upload under the ordinary project
lock and checks the author's current membership, publication permission,
and registered device. The publication and its final receipt commit together.
Temporary errors retry with backoff, and an exhausted upload records
`intake_retries_exhausted`. A permanent refusal records its reason without
retaining the queued manifest or publishing it.

`GET /v2/sync/receipts?ids=…&intake=2` can show a queued receipt. The existing
opted-in heartbeat delivers decisions and accepts their acknowledgement
tokens. Keep the original request until its decision arrives. A `kept`,
`merged`, or `held` decision can have an immutable publication receipt that
the client can recover by replaying the same push through `?intake=1`.
`dropped` and `rejected` work has no event to apply. CLI, Hosted MCP,
selected sharing and clients that use the original push mode continue to
use their immediate paths.

Deploy the queue-capable API before clients use `?intake=2`. A rollback
stops new queue acceptance and pauses the worker. Keep migration 047 in
place so a forward deployment can resume existing work.

### Reverting Team changes by connection

An API with migration `049_connection_revert.sql` advertises
`connectionReverts: 1` in `GET /v2/instance`. Account sessions can call
`POST /v2/connections/revert` directly or through the authenticated Dashboard
bridge. Each request specifies a `projectId`. An optional `kind` filters the
results to `memory`, `instructions`, `plan`, `skill` or `session`.

- `action: "list"` lists connections with attributable Team changes,
  including revoked connections. Pass `nextAfterConnectionId` back as
  `afterConnectionId` to continue.
- `action: "preview"` takes a `connectionId` and returns eligible items
  and skips. Pass `nextAfterResourceId` back as `afterResourceId` to
  continue.
- `action: "apply"` takes the `connectionId`, a `requestId`, and up to
  100 selections with `resourceId` and `expectedRevision` from preview.
  Each reverted item returns its new sync revision. An exact request retry
  returns the saved result. Changing the request under that ID returns 409.

The account whose connection wrote the items can act on its own changes.
Project Owners and Admins can act on other connections within that project.
The API also checks current publishing permissions and uses the project lock
to skip items edited after the selected revision. It preserves earlier
teammate edits and reports items with unavailable history, including older
session transcripts the server no longer retains. Only me items remain in
their author's private cloud. Existing sync clients receive ordinary events
for each reverted Team item. An older API can still serve the additive
migration and omits the capability.

## Browser handoffs

`GET /v2/instance` advertises `browserHandoffs: 1` when the managed Dashboard
bridge is configured. `browserHandoffSkills: 1` advertises skill attachments,
and `browserHandoffProjects: 1` advertises project links. Self-hosted APIs omit
these capabilities and return 404 for
handoff routes.

The sender routes require the desktop account's bearer token:

- `POST /v2/handoffs` accepts a UUID `requestId`, title, source (`claude`,
  `codex`, `pi`, `opencode`, or `antigravity`), optional `handoffNote`,
  `includeToolCalls`, `memories`,
  and conversation `turns`. A signed-in user can attach local and shared
  context snapshots using the handoff link. An optional `projectId` creates an
  authenticated link available to current members of that active project.
  Omit `projectId` to create an unlisted link that anyone holding it can open.
  The optional `skills` array holds
  up to 50 entries with `slug`, `title`, and `files`. Each skill has up to 200
  `{ path, content }` text files, including its root `SKILL.md`, with at most
  1,000,000 bytes per file. Paths must be safe and distinct under ZIP
  extraction across platforms. Dotenv files are excluded. The limit is
  3,600,000 request bytes and 3,500,000 normalized payload bytes. A recognized
  secret, including an unlisted browser handoff URL, returns 422 with `code: "HANDOFF_SECRET"` before anything is stored.
- A new handoff returns 201 with `{ id, url, createdAt, expiresAt }`. Links
  expire after seven days. An account can create up to 30 handoffs per hour and
  have up to 100 active links. Either limit returns 429. Retrying an identical
  active `requestId` returns 200 and preserves the original expiry. A retry
  keeps the authenticated project URL, or rotates the unlisted bearer URL and
  invalidates its previous token. A change in project or payload, or an
  inactive request ID, returns 409. The API stores only the token hash.
- `GET /v2/handoffs` returns `{ items: [...] }` with the creator's active link
  metadata, newest first. Project links also require current membership.
  It never returns tokens or URLs.
- `DELETE /v2/handoffs/{id}` returns 204 for the creator. An unknown, unowned,
  or already revoked ID returns 404. Revocation invalidates the URL before
  deleting its payload. The maintenance loop also removes expired payloads
  and retries failed deletes. Neither path deletes the audit row.

Only the Dashboard can call `GET /internal/dashboard/v2/handoffs/public?token=…`
with the bridge key. Recipients do not sign in. With `view=prompt`, the response
contains `title`, `source`, `expiresAt`, `memoryCount`, and `handoffPrompt`,
plus `skillCount` when skills are attached. The prompt contains continuation
instructions, the sender note when provided, absolute Dashboard links, and an
index of attached memories and skills. The query
without `view=prompt` retains the previous transcript and memory response for
older Dashboard versions.
`GET /internal/dashboard/v2/handoffs/public/download?token=…&format=md|zip`
downloads that prompt as Markdown or a ZIP containing the prompt in
`HANDOFF.md`, the standalone transcript in `session.md`, the memory files,
any attached skill files under `skills/`, and `manifest.json`. Agents read `session.md` as text, so it keeps message HTML as
written; the response for older Dashboards still escapes it. Both public views
and downloads list byte-identical memory contents once, including for existing
handoffs. The stored payload, its request ID semantics and the creator's
`memoryCount` in `GET /v2/handoffs` are unchanged. Both successful
attachments carry
`X-Orka-Handoff-Prompt: 1` to identify the prompt-based download format.
Unknown, expired, and revoked links return 404.
Possession of a working unlisted URL grants read access until expiry or
revocation. The Dashboard reads authenticated links via
`GET /internal/dashboard/v2/handoffs/view?id=…&view=prompt` and downloads via
`GET /internal/dashboard/v2/handoffs/view/download?id=…&format=md|zip`.
Both require a signed-in account and recheck current active project membership.
For a personal handoff, the signed-in link is available only to its creator.
Handoff payloads use the existing blob backup volume. Live cleanup does not
remove copies in backups that the operator retains.

Deploy this API before the Dashboard version that requests `view=prompt`.
When rolling back across these versions, roll back the Dashboard first to
keep handoff viewing and downloads available.
For an initial handoff deployment, apply additive migrations
`018_handoffs.sql` and `019_handoff_blob_writes.sql` before activating the API.
Project handoffs use migration `040_handoff_projects.sql` after migrations 038
and 039. Deploy the API, then the Dashboard with authenticated handoff links,
then the desktop. Existing handoffs retain their unlisted URLs and can only be
discovered by their creators.
Desktop clients enable sharing only when the API advertises
`browserHandoffs: 1` and attach skills only with `browserHandoffSkills: 1`.
No new deployment settings, database migration, or shared protocol package is
required for skill attachments. Keep a skill-aware API serving existing
skill-bearing links until they expire or are revoked. Older API versions
cannot read those snapshots. Requests without skills keep their original
normalized payload and continue to support retries across the upgrade.

## Signed blob links

`GET /v2/instance` advertises `blobLinks: 1` when the API can sign blob links.
A self-hosted API with `PUBLIC_URL` always can. Orka Cloud can once
`ORKA_BLOB_LINK_KEY` is set; until then it omits the capability, logs
`blob_links_disabled` at startup, and both routes below return 404.

`POST /v2/blobs/links` takes `{projectId, hashes}`, with 1 to 200 lowercase
SHA-256 hashes, and the caller's bearer token. It answers
`{links: [{hash, size, url, expiresAt}], missing: [hash]}`: a link for each
blob the caller may read, in request order with duplicates answered once, and
every other hash under `missing`. A blob the caller can't read, such as a file
of an item the project's resource permissions hide or of a kind a thencee grant
leaves out, looks the same as one that doesn't exist. Only its timing differs:
in the security review's measurements, a hidden blob that exists took about
0.8 ms longer to answer than an unknown hash, here and on
`GET /v2/blobs/{project}/{hash}`. Asking
about a blob takes its SHA-256 hash, so the difference can only confirm that
the project holds a file the caller already has. The project answers match
`GET /v2/blobs/{project}/{hash}`: 403 with `not_member`, `project_archived`,
`project_deleted` or, for thencee, `not_granted`. A governed project needs no
`X-Orka-Governance` header here: no client from before resource permissions
calls this route, and it applies them itself. Each account can ask 120
times a minute and each client address 600 times, per API process, and more
gets 429 with `Retry-After`. A request that one limit refuses counts against
neither. A client address is the connection's address or, with `TRUST_PROXY`,
the last `X-Forwarded-For` address, which the bundled Caddy sets. An IPv6
address counts as its /64. Behind a further proxy, such as a load balancer in
front of Caddy, every client counts as that proxy's address. The protocol
package describes the request and response in `blob-links.ts`, and
`fixtures/blob-links.json` holds a link signed with a known test key.

A link is `GET /v2/blobs/signed/{project}/{hash}?u={account}&exp={expiry}&sig={signature}`
on the API's `PUBLIC_URL`, with no `Authorization` header. `exp` is in Unix
seconds, and `sig` is the unpadded base64url HMAC-SHA256 of
`v1\n{project}\n{hash}\n{account}\n{exp}`. A link lasts 15 minutes. A changed
or expired link gets 403, as does a malformed query or one that expires more
than 15 minutes and 5 seconds ahead. The 5 seconds allow for a difference
between API processes' clocks. A path whose project or hash is malformed
gets 404. Every download checks again, by the authenticated
GET's rule, that the account may read the blob. A removed member or a deleted
blob gets 404, and so does an item that the project's resource permissions now
hide from the account. Only me items never reach the blob store, so no link can
serve one. Without resource permissions, any member may read every blob the
project has accepted, through the authenticated GET or a new link. That
includes the files of an item removed from the team. A session's files stay
readable until session retention deletes them, and any other item's files stay
readable. A link names the account, not the credential that asked for it, and a
download checks the account's access, not a thencee grant's. Signing out,
narrowing a thencee grant, revoking its connection or turning thencee sign-in
off leaves links already handed out working until they expire, at most 15
minutes and 5 seconds later.

A download answers `GET` and `HEAD`, including `Range` and `If-Range` against
the `ETag`, which is the blob's quoted hash. Blobs store no content type, so the
body is `application/octet-stream` with `Content-Disposition: attachment`. It
carries `Cache-Control: private, max-age={seconds left}, immutable`. Downloads
through valid links count against the link's account: 1,200 a minute per API
process, from any address. The signature is checked first, and refused links
count against their client address instead, also 1,200 a minute, so they never
spend an account's downloads. Over a limit, a request gets 429 with
`Retry-After`.

The download limit is shared by the account's devices, agents and thencee
grants, and anyone holding one of the account's valid links can spend it, from
any address. Until it expires, a leaked link can use up the account's downloads
through links, while the authenticated GET keeps working. A limit per account
and address would protect the account's own downloads, but would let a leaked
link download without bound from many addresses. Clients should honour
`Retry-After` and ask for links just before they use them. An account can get
24,000 links a minute but download only 1,200, so when a pull of more than
about 18,000 blobs asks for all its links at once, the later ones expire before
they're used.

The API's log lines for these routes give the path without its query. The
bundled Caddy configuration logs a request's URI and headers when it can't
reach the API. It writes `REDACTED` for a link's parameters, and for every
other credential the API takes in a URI: the token in a project invite's
`/join/` path, the `token` of a share or sign-in link, GitHub's sign-in `code`,
a hosted MCP consent `transaction`, and any parameter whose name is
percent-encoded. It leaves out the `X-Orka-Dashboard-Key` and
`X-Orka-Hosted-Mcp-Key` headers. The filter matches these as Orka spells them,
so a client that spells one differently, for example by percent-encoding a
letter of `/join/`, can get its own credential logged.
`sh ./orka-server upgrade` loads this configuration into a running Caddy;
[operator releases](../SELF_HOSTING.md#operator-releases) cover an
operator archive from before signed links. A proxy or load balancer of your
own in front of the API keeps its own logs, so keep query strings out of them
too, or a working link can end up there.

Every process that serves links must share the key. Without
`ORKA_BLOB_LINK_KEY`, a self-hosted API signs with a random key that lasts until
the process stops, so a restart ends the links already handed out and a link
signed by one process gets 403 at another. Changing the key ends them too. No
migration is needed and desktops don't use these routes. An older API doesn't
advertise `blobLinks`, so clients check the capability before asking for links.

## Device list

`GET /v2/devices` lists the signed-in account’s devices seen in the last 30
days. A Mac refreshes its registration when it syncs. After a longer absence,
its next sync makes the same row visible again. The service retains older
registrations so queued changes can use their original IDs and a returning Mac
keeps its recorded hardware family. This filter applies to both editions and
to devices registered by older desktops.

Both editions advertise `privateDeviceNames: 1` in `GET /v2/projects/capabilities`.
The account that registered a Mac can read its computer name in its device list
and in session presence. Other project members, including the project owner,
see “Mac” in presence, or a thencee device's platform: “Linux” or “Windows”.
Desktops register `name: "Mac"` and include the optional `privateName` field
only when the service advertises this capability. An omitted private name
preserves the last known name.

Migration `011_private_device_names.sql` moves existing computer names into
the owner-only field and replaces their old labels with “Mac”. It also keeps
the legacy label generic on writes from older API processes. Migration
`041_cli_credentials.sql` lets “Linux” and “Windows” stay public too. Apply the
migration before rolling out the new API so older instances still serving
presence return the generic label. If a Mac registers a rename through an older
instance, its owner sees the previous name until it registers through an
updated instance.

An older API binary rejects migration 011 when it starts. Restart with an image
that recognizes the current ledger. To roll back to a pre-011 image, operators
can use its verified pre-upgrade backup and the
[coordinated restore procedure](../deploy/ec2/README.md#backups-and-restore).

## Desktop rollout offers

Orka Cloud can return a signed macOS rollout manifest from
`GET /v2/desktop-updates`. An anonymous request receives the latest public
approval or `{"manifest":null}`. A signed-in request may receive a higher
version while its verified email is on that release's active early-access list.
Responses with a manifest have a `version` and `audience: "early"` or
`audience: "public"`. Pass `?installedVersion=0.3.15` to return a manifest only
for a strictly newer version. The version parameter accepts three numeric
components without leading zeros.
Manifests have base64 `payload` and `signature` fields. The Ed25519-signed
payload uses `schema: 1`, `purpose: "orka-desktop-rollout"`, and a macOS
`release` descriptor. The public publication workflow uses `?approved=1` to
select public approvals regardless of account. Responses are never cached.

Clients use the signed public feed to enforce version, withdrawal and recovery
policy. They also verify the rollout signature and apply installed version,
architecture, macOS and data-epoch checks. The approval API can still return a
version after it has been withdrawn through the signed public feed. Check the
current signed policy before offering or installing any approved release. The
admin interface is part of the managed Dashboard and is absent on self-hosted
APIs. Disabling rollout configuration
returns 404 and leaves the signed public feed available to installed Macs.

## Dashboard administration access

`GET /internal/dashboard/v2/dashboard/access` reports the authenticated
account's permissions for Releases, Health, Manage and Metrics (`none` or
`view`) and the server's configured Releases, Health and Metrics availability.
Migration `050_dashboard_metrics_access.sql` adds the `metrics` column with
default `'none'` and updates the non-empty grant check so metrics-only grants
are stored without changing existing rows. The restricted Dashboard bridge
uses the account's current verified email. Add `?people=1` with Manage View
access to read the saved grants and their revision. Manage-level writes use
that revision. Concurrent changes return `dashboard_access_conflict`.
Clients that omit `permissions.metrics` from writes preserve the existing
Metrics grant.

Detailed Releases snapshots and Health JSON snapshots advertise `canManage`.
The existing Health `?access=1` probe returns HTTP 204 for users with Health
View or Manage. Public desktop offers remain independent of Dashboard grants.

## Project deletion catalog and access errors

`projectTombstones: 1` in `/v2/projects/capabilities` advertises the versioned
catalog selected by
`GET /v2/projects?includeArchived=true&projectLifecycle=1`. During the restore
window, the owner sees the whole deleted project entry. Other members receive
only `id`, `name`, `role`, `lifecycleRevision`, `deletedAt` and `purgeAfter`.
The caller's role and monotonic lifecycle revision let clients apply membership
changes and reject stale responses without receiving sources or policies.
Access to the project stays refused with `project_deleted`; only the owner can
restore or purge it.

After a purge the same opted-in catalog returns one
`{ id, deletedAt, purged: true }` entry per unexpired tombstone belonging to the
signed-in user. Clients detach it and stop syncing; the tombstone remains
terminal if an older catalog response arrives later. Tombstones disappear 90
days after purge and are never listed to unrelated accounts.

Existing desktops already request `includeArchived=true`, so that query alone
continues returning complete, familiar project rows. Deleted member projects
retain `archivedAt`, `role`, `sources` and `lifecycleRevision`, preserving the
archive gate and connected-folder mappings in desktop 0.3.13. It returns no
sparse entries or tombstones. An unrecognised `projectLifecycle` version also
gets this compatible response. Deletion leaves the active catalog and MCP
`list_projects` unchanged. Update and validate the complete API deletion stack before shipping
new desktops; clients must opt into the versioned catalog and require
`softDelete: 1` before using recoverable deletion.

Access refusals keep their existing 403 status and `Project access denied`
message, and now also carry a `code`: `project_archived`, `project_deleted` or
`not_member`. Deletion is reported before archiving because a deleted project is
also archived, and `not_member` covers an unknown project as well as one the
caller does not belong to. A client that ignores `code` behaves exactly as
before; a newer client combines the code with its opted-in tombstone catalog to
distinguish a purge from lost membership. Both
editions share this implementation, and the versioned protocol package exports
the tombstone entry as `projectTombstone`.

## Recoverable project deletion

`softDelete: 1` in `/v2/projects/capabilities` identifies recoverable project
deletion. Updated desktops must require it before offering Delete project: older
services use the same `delete` action for permanent deletion. The capability's
`projectRestoreWindowDays` is the instance's positive
`orka.project_restore_window_days` setting, defaulting to 7. Use that duration in
the confirmation; an active project has no deletion deadline yet.

Lifecycle mutation receipts contain the authoritative `archivedAt`, `deletedAt`
and `purgeAfter` markers, including null markers after restoration. Clients apply
the receipt immediately instead of waiting for a background catalog refresh.
Retries return the original receipt and markers, even after a later operation
changes the project again. Purge receipts have no remaining lifecycle markers.

## Writes held during a deleted period

While a project is deleted, sync pushes and pulls, blob uploads, session actions
and governance actions return 403 `Project access denied` with code
`project_deleted` for owners and other members. The server checks membership
before looking up a sync receipt, so it also refuses retries of committed
pushes. A refused push writes no sync receipt and leaves the project's content
revision unchanged. Owners can still restore or purge the project, and server
retention can still run.

Clients that capture edits during deletion keep them locally and submit them
through the normal sync flow after restore.

- Upload the bytes before sending the manifest. A refused blob upload stores no
  new bytes. Bytes uploaded before deletion may still be present.
- When retrying a sent push, preserve its original request ID and full payload.
  If it already committed, the server can return the original receipt and
  revision if the device is still registered and the caller can read the
  resource.
  A changed payload under a committed ID returns 409
  `Retry ID reused with different content`. A request that never committed goes
  through the usual first-push checks. Use a fresh ID for a rewritten,
  never-sent request.

Held edits can share a base revision. After restore, stale edits follow the
normal sync rules. Ordinary memory can consolidate, ungoverned skills and
plans can merge, and stale session changes can become conflict candidates.
Non-session deletes and edits to governed instructions, skills and plans
require the exact resource revision. A stale push that fails this check returns
409 `Resource changed; refresh and review the exact version again`.

Clients can capture edits on a deleted project when the catalog supplies a
restore deadline (`purgeAfter`). Require `softDelete: 1` before offering
recoverable deletion. API releases before 0.7.4 permanently delete projects and
provide no restore deadline.

Desktop 0.3.14 and 0.3.15 use the versioned catalog, stop capturing when they
learn of the deletion, and keep queued uploads pending on a
`project_deleted` refusal until the project is restored. They clear queued
403s when they observe the project become active again.

Desktop 0.3.13 uses the full archived row described above. It can record a terminal
`403: Project access denied` for a push or `403: Blob upload rejected` for a
blob upload. Desktop builds with the later restore retry run a one-time sweep
on active projects. When the local catalog stays active through deletion and
restore, that sweep retries the exact `403: Project access denied` error. A
legacy blob rejection can persist and block later edits.
[Desktop restore retry](https://github.com/quaylabshq/orka/pull/129)

## Pi session snapshots

`piSessions: 1` in `/v2/projects/capabilities` advertises support for Pi
session snapshots. Native snapshots use `source: "pi"`, a `pi/` logical path,
and one non-executable `session.jsonl` file. New server-created copies use
`pi/<resourceId>`. Existing copies under `copies/<resourceId>` can still be edited
and removed. The service validates Pi tree formats (versions 2 and 3)
before accepting a snapshot. The reader follows the last persisted entry back
to the root and returns readable user and assistant messages from that branch.
The original snapshot retains all branches. The reader never opens
`parentSession` paths.

Clients can use `provider: "pi"` with `list_sessions` and read the conversation
with `fetch_resource`. Deploy the server before enabling Pi uploads. The
capability only describes server support, not whether every desktop client in
an existing project can read or sync Pi sessions.

## OpenCode and Antigravity session snapshots

`openCodeSessions: 1` and `antigravitySessions: 1` in
`/v2/projects/capabilities` advertise support for these snapshots. Each uses
`source: "opencode"` or `source: "antigravity"`, a logical path under a
matching `opencode/` or `antigravity/` prefix, and one non-executable
`session.jsonl` file. Server-created copies keep that prefix
(`opencode/<resourceId>`, `antigravity/<resourceId>`). The service validates the
format before accepting a snapshot, a copy or a conflict resolution.

An OpenCode snapshot is the session's export, one record per line. The first
record is `{"type":"opencode.session","version":1,"id":"ses_…","cwd":"/abs","info":{…}}`.
`info` is the exported session info, and its `id` and `location.directory`
must match the header. Every later record is
`{"type":"opencode.message","message":{…}}` with the exported message and its unique
`id` and `type`. The reader returns user `text` and assistant `text` parts.
Reasoning, tool, synthetic, system and idle records stay in the snapshot.

Antigravity stores conversations as protobuf steps, so the desktop decodes the
steps it understands into redactable JSON and the snapshot is readable rather
than resumable. The first record is
`{"type":"antigravity.conversation","version":1,"id":"<uuid>","cwd":"/abs","surface":"app"|"cli"|"ide"}`.
Each later record is an `antigravity.step` with a strictly increasing integer `index` and a
`role` of `user`, `assistant` or `tool`. The reader returns user and assistant
`text`.

Clients can filter `list_sessions` with `provider: "opencode"` or
`provider: "antigravity"`, read the conversation with `fetch_resource`, and
send these providers as a handoff `source`. Deploy the server before the
desktop uploads these snapshots. As with Pi, the capability describes server
support only. Before migration `038_snapshot_source_checks.sql`, a browser
handoff from either source fails with 500, as does a team session upload to a
service that advertises `teamCompactSessions: 1`.

## Memory attribution and plans from Pi, OpenCode and Antigravity

`assistantSources: 1` in `/v2/projects/capabilities` marks a service that
treats Pi, OpenCode and Antigravity as assistants alongside Claude Code and
Codex. Both editions advertise it. A service with this capability:

- Accepts `pi`, `opencode` and `antigravity` as a curated memory's
  `memory.provider`, next to `codex`, `claude` and `manual`. Sync pushes,
  selected sharing, suggestions and review decisions validate the same
  metadata. Any other value returns 400. Memories created with `create_memory`
  keep `manual`.
- Has migration `038_snapshot_source_checks.sql`, so the database can store
  browser handoffs and compact team sessions from `opencode` and `antigravity`.
  The capability does not turn either feature on. Handoffs still need the
  Dashboard bridge, advertised as `browserHandoffs: 1` in `GET /v2/instance`,
  and compact sessions still need `teamCompactSessions: 1`. Clients keep
  checking those capabilities.

The same service accepts a plan with `source: "pi"`, `"opencode"` or
`"antigravity"` under the rule for Claude Code and Codex plans: a logical path
under the matching `pi/`, `opencode/` or `antigravity/` prefix that ends in
`.md`, and one non-executable `content.md` of at most 1 MB of UTF-8 Markdown.
These plans behave like other plans in sync, reviews, revision history, the
Dashboard Library and the connector tools: `get_project_context`,
`fetch_resource`, `search_resources`, `update_plan`, `get_resource_history`
and `compare_revisions`. The tools report a plan's source as `provider`.

`assistantPlans: 1` in the same response tells desktops that they may share
these plans. It is off by default in both editions, because desktops released
before this change cannot read them. An operator turns it on with
`ORKA_ASSISTANT_PLANS=true`; any other value, or no value, leaves it off. The
capability advises desktops and does not gate the service: the service accepts
such a plan whenever one is sent, whatever the setting says. Plans shared
while the setting was on therefore keep syncing after it is turned off.

Set `ORKA_ASSISTANT_PLANS` in the deployment's private `.env`. A self-hosted
operator then runs `sh ./orka-server start`; see
[self-hosting](../SELF_HOSTING.md#sign-in-and-optional-configuration). Orka
Cloud reads it at the next
[managed deployment](continuous-deployment.md#plans-from-pi-opencode-and-antigravity).

Sessions are unchanged. A session from these sources is still the single
validated snapshot file described above, and the Pi `copies/<resourceId>` path
applies to sessions only. These assistants have no native memory or skill
form, so a memory or skill with one of them as its `source` returns 400.
Knowledge saved from their sessions is a curated `knowledge/` entry with
`source: "shared"` that names the assistant in `memory.provider`.

### What desktops must do

Deploy the service before a desktop that uses these values. A desktop that
adopts them must:

- Send `pi`, `opencode` or `antigravity` as `memory.provider` only when the
  service advertises `assistantSources: 1`, and record `manual` otherwise. An
  older service rejects the new values with 400 `Invalid request`.
- Share a plan from these sources only when the service advertises
  `assistantPlans: 1`.

No released desktop does either yet. Desktop 0.3.35 and earlier never share
plans from these sources. Their `save-candidate` action stores the `provider`
it is given unchanged, so a value outside `codex`, `claude` and `manual`
reaches the service when the candidate is shared, and an older service returns
400 for it.

### Older desktops in the same project

Memory attribution is safe for older desktops. Desktop 0.3.35 and earlier
print `memory.provider` as a label in the memory index and never match on it,
and the Dashboard does not read it.

Plans are not. Desktop 0.3.35 and earlier accept plan manifests only from
`claude` and `codex`. When such a desktop has the plan's repository connected
and pulls a plan from another source, it does not write the plan into the
folder and records the sync error `Invalid plan source or path` for it on
every sync. The rest of the project keeps syncing, and:

- Deleting the plan does not clear the error. The desktop checks the source
  before it applies the deletion, so the deletion fails the same way. Only
  upgrading the desktop clears it.
- The desktop counts the error as retryable, so it stops counting syncs
  towards its periodic uncached scan of local files, which normally runs on
  every fifth sync. Depending on where the count stood, that scan either never
  runs again or runs on every sync.
- The desktop treats the plan as a session snapshot in three places: after the
  plan is deleted it reports that a session snapshot was removed, a delete
  review stays valid when the plan changes, and local edits do not block
  deletion. Its menu and delete confirmation still describe a plan.

The rollout follows from that:

1. Deploy the service. It advertises `assistantSources: 1` and leaves
   `assistantPlans` off.
2. Release a desktop that can read these plans.
3. Turn `ORKA_ASSISTANT_PLANS` on once the people in the deployment's projects
   use such a desktop.

Turning the setting off again stops desktops from sharing new plans. It does
not remove plans that are already stored, and an older desktop that pulls one
still behaves as described above. As with session snapshots, the capabilities
describe the service, not every desktop in a project.

### Data and rollback

The change adds no migration after 037, and existing rows keep their values.
`ORKA_ASSISTANT_PLANS` is its only deployment setting and changes nothing but
the capability response. The shared protocol package applies the same rules in
`memoryMetadata` and `resourceInput`.

After a rollback to a service without these capabilities, stored memories and
plans with the new values stay readable through sync and the connector tools.
The older service returns 400 for a push, deletion or `update_plan` of such a
resource, and for approving a pending review that contains one, until it is
upgraded again.

A service with `assistantSources: 1` also records `pi` as the client of
feedback sent through the local connector's `X-Orka-Feedback-Client` header,
next to `claude`, `codex`, `opencode` and `antigravity`. An earlier service
stores Pi feedback with the client `unknown`.

## Latest complete session snapshots

`sessionLatestOnly: 1` in `/v2/projects/capabilities` advertises latest-only
session storage and exact cached-session copying. Each session keeps its current
complete native transcript and lineage, while superseded session snapshots are
removed. Memory, plan and skill revision histories are unchanged.
Unresolved session conflicts and pending reviews retain their candidate files.
Session requests to `get_resource_history` and `compare_revisions` return an
explicit latest-only error after normal authorization; use `fetch_resource` to
read the current conversation.

Revision numbers remain monotonic concurrency identifiers. Stale session pushes
still produce conflicts rather than overwriting newer work, without loading the
old transcript. Pull feeds materialize current session resources, related
resources and unresolved conflicts while preserving event cursors and activity
notices. Old event/receipt manifests are small operational metadata and do not
pin superseded session files. Mutation retries keep their original acknowledgement
and outcome, so a desktop never rebases its native binding to bytes it has not
written. Non-session feed/history behavior is unchanged.

The optional `sourceSnapshot` on `POST /v2/sessions/copy` is the exact cached
`resourceInput` manifest; it excludes server fields such as owner, revision,
project ID and access. Upload its files with the signed-in account before copying.
The server validates source identity, current read/addition permissions, the
observed source revision and every file before creating the new owned session.
It does not substitute a newer remote conversation. An older copy request without
`sourceSnapshot` remains valid when its `expectedRevision` is current; a stale
request receives 409 `Cached session revision unavailable` without a receipt.
Committed legacy requests retain their original retry identity.

`sessionUploadReconcile: 1` advertises `POST /v2/sessions/reconcile` with
`{projectId, deviceId, id}`, where `id` is the original queued session request.
It accepts no snapshot content. An accepted request returns
`{status: "accepted", receipt}` with its original acknowledgement and current
read authorization, even when the session has since advanced. A request that has
not committed returns `{status: "cancelled"}` after durably fencing its old ID
under the publication lock. Repeating reconciliation is safe; a delayed original
request receives HTTP 409 instead of committing after cancellation. A client can
then rebuild the queued snapshot under a fresh request ID without duplicating a
copy. Reconciliation is scoped to the signed-in author and requires current
project membership and a registered device. It does not rewrite old server
snapshots or erase previously exposed credentials.

Deploy this capability before desktops that rebuild pre-redaction session
uploads. Without it, clients must retain affected queued requests and require a
server update rather than changing the content of an uncertain retry. Both
server editions use the same handler and existing receipt storage; no migration,
provider setting or protocol package update is required.

Update the API before updated desktops. Desktops detect this capability and
freeze the cached source into their durable request before first submission.
Requests already submitted to older services keep their original body and ID;
a known-failed stale copy can be replaced with a new request ID and its frozen
cached manifest. Existing clients may continue reading and publishing sessions,
but must update to promote a superseded cached session after its files have been
collected. Local native history, paginated Codex lineage, resume, handoff and
exports remain complete. Follow the [session retention operator guide](session-retention.md)
for the grace period, dry-run, backup and rollout steps before upgrading an
existing installation. A source change does not itself run production cleanup.

# Release compatibility

Email invitation candidates add migration 003 and optional `invites.email` /
invite-creation `email` fields. Existing protocol packages and joining-link
requests are unchanged. Email delivery and verified-recipient enforcement are
shared by OSS and managed Go servers. See [project email invitations](authentication.md#project-email-invitations)
for configuration, signup policy and coordinated rollout.

The governance catalog adds `pendingInvites` with `email` and `expiresAt` for
active email invitations. Owners and Admins on role-policy projects can read the
list; other members receive an empty array. Joining links and invitation tokens
are never included. Repeated invitations for one address appear once with the
latest expiry, and known current member addresses are excluded. Expired and
consumed invitations disappear on the next catalog read. Both server editions
share this behavior. Older clients ignore the extra field; updated clients must
also tolerate its absence on older services. No migration or protocol package
update is required.

## Go runtime contract checks

The Go runtime retains the TypeScript protocol package as its contract source.
After changing protocol or MCP schemas, run `npm run build` followed by
`npm run contracts:check`. The latter checks generated schema/transport drift
and replays parser inputs through both the installed Zod/MCP SDK schemas and
the Go validators, comparing acceptance and normalized output. Cases cover
required and unknown fields, defaults, trimming, Unicode length boundaries,
safe integers, nested resource refinements and MCP request envelopes.

Go regression tests cover shared tool schemas, native authentication and canonical
service origins. Remote MCP transport is no longer served. PostgreSQL integration
starts the production executable and
verifies that SIGTERM drains an authenticated request before closing the pool
and exiting. These checks supplement the HTTP, authorization, migration,
sync and final-image suites; credential-dependent provider and
native multi-Mac acceptance still require their configured environments.

## GitHub repository connections

Release 0.6.0 adds optional repository bindings, native clone support and
user-scoped GitHub access requests. It builds on the initial schema baseline,
adding migration `002_github_repositories.sql`. Older services retain local-folder
setup. Both editions share the implementation; see [configuration and the
single-app migration guide](github-repositories.md). Publishing this release does
not provision an operator's GitHub App, credentials or webhook configuration.

## Initial schema baseline

The server starts from `001_initial.sql`, containing the complete baseline
Orka schema, then applies the incremental migrations shipped after it. A fresh
database records each completed migration in `orka.schema_migrations`; repeated
startup does not replay historical upgrades.
GoTrue maintains its own authentication schema and migration ledger separately.

A database that completed the previous eleven Orka migrations can preserve its
data while replacing only that ledger. Take and verify a coordinated backup,
then run the new image's migration command in the existing Compose deployment:

```sh
docker compose stop api auth
docker compose run --rm --no-deps --entrypoint orka-server api migrate --reset-ledger
```

The source-built helper combines backup, verification, ledger adoption and restart
as `sh ./orka-server upgrade --reset-ledger`. Adoption is explicit, transactional,
and accepts only the complete known historical ledger. Partial, missing or unknown
histories are rejected without deleting data or ledger entries. Finish an older
upgrade with its matching server version first, or use a fresh database.
This operation never resets GoTrue accounts, projects, resources or blobs.
Keep historical API instances stopped during adoption. Afterwards, use
baseline-based server images only; rollback to an older lineage requires restoring
the verified pre-adoption backup, not just switching the image.

Release notes below describe the historical migration names; those SQL upgrade
files are no longer shipped. Baseline-era backups restore through the normal
recovery procedure. Historical backups need the matching older server or the
explicit ledger-adoption step before a baseline-based server can start.

A ledger with a `010_unscored_memory_holds.sql` row comes from a server built
from public source `8ae9f97` or earlier. That row records
`020_unscored_memory_holds.sql`, whose statements are the same. The next
migration renames the row, or drops it if the ledger already has the new name,
and applies the migrations the database lacks. No `--reset-ledger` is needed.

## One desktop connector account

The plugin now uses only the running desktop account. Update the API before the
desktop/plugin: `/v2/instance` must advertise `desktopConnector:1` and authenticated
`GET`/`POST /v2/connector/tools` must be available. Shared tools keep their existing
schemas, authorization, review, revision and receipt semantics. Desktop approval
owns read/write/manage scopes; no browser OAuth account or remote MCP credential
is created. See [authentication](authentication.md#desktop-connector-authentication).

This intentionally retires remote-only plugins and old independent OAuth sessions.
Their tool, consent, token and discovery routes return HTTP 410 desktop reconnect
guidance. Old opaque tokens are rejected by native authentication. Reconnect the
updated plugin in Orka desktop; an old remote refresh token cannot upgrade it.
Desktop account/service switches invalidate local approval. The old
`MCP_ENABLED` environment setting has no effect. Source-opening links and ordinary
desktop/provider/Dashboard authentication remain supported.

No new migration is required. Shipped migrations 001–006 and stored OAuth rows
remain unchanged; the unmerged handoff/proof migration 007 is removed rather than
shipping unnecessary state. Operation receipts introduced by migration 004 remain
in use by the shared handlers.

## Selected sharing

`selectedSharing: 1` in `/v2/projects/capabilities` advertises authenticated `POST /v2/sharing/selected`. The endpoint accepts the existing v2 change schema and returns `published` with its normal mutation receipt, `conflict` with its normal conflict receipt, or `approval_required` with an immutable review request. Exact retries retain their identity. Deletions and secret-file payloads are rejected. Existing membership, source audience, publication, suggestion, and ownership checks apply.

Automatic category sharing is a local desktop preference. The native plugin
bridge can submit one explicitly selected frozen snapshot without changing that
preference. Publication and shared-resource tools use the desktop's native
session and the existing project permissions. OSS and managed editions share the
implementation. Selected publication requires no new protocol or migration; the
shared operation receipts continue to use migration `004_mcp_operations.sql`.

`selectedSessionReconcile: 1` advertises authenticated
`POST /v2/sharing/selected/reconcile` for an uncertain manual session share.
Send `{projectId, deviceId, id, resourceId, changeHash, reviewHash}` and the
`X-Orka-Governance: 1` header. The IDs come from the original saved change.
Use lowercase SHA-256 hex digests of canonical JSON for both hashes.
`changeHash` covers the original change and `reviewHash` covers
`{projectId, change}` with that same change. For these session documents,
sort object keys recursively, preserve array order, and encode compact UTF-8
JSON. Use the change as originally prepared for submission, with optional
fields omitted where absent. The server checks the digest against the accepted
submission, so a different body that reused the ID stays paused.

- `published` or `conflict` includes the original publication `receipt`.
- `approval_required` includes the existing pending review `request`.
  `review_closed` includes an approved, rejected or stale `request`.
- `cancelled` means the old request ID is fenced. A replacement uses a fresh
  preview, explicit confirmation and an explicitly minted new ID.

The lookup is scoped to the signed-in author and project and requires a
registered device and current access. The publication and approval paths share
its lock. Repeating reconciliation preserves the recorded outcome or fence.
Existing published snapshots and reviews stay as they are. The legacy
`/v2/sessions/reconcile` route refuses to fence a pending selected session
that already has an approval request.

Upgrade the server before enabling this recovery in desktop. If the
capability is absent, reconciliation fails, or the response is unfamiliar,
keep the affected manual share paused. Both server editions implement the
capability without a database migration or protocol package update.

## Skill operating-system metadata

Operating systems leave their own files in the folders people browse. These
are no part of a skill, whatever their size or executable bit:

- macOS: `.DS_Store`, AppleDouble files whose names start with `._`, the
  custom folder icon `Icon\r`, and everything in `__MACOSX/`,
  `.Spotlight-V100/`, `.Trashes/` and `.fseventsd/` folders.
- Windows and Linux: `Thumbs.db`, `ehthumbs.db`, `desktop.ini` and KDE's
  `.directory`.

Names match in exact case: `.ds_store` is an ordinary file. A folder name
counts for the files in that folder, at any depth, and a file name for the
file itself. The Orka app and the thencee CLI keep the same list in their
shared `orka-core` crate, and a test in each repository pins it to the same
table.

Uploads that contain these files are still accepted, so older apps keep
working, and stored revisions keep what they hold. `Icon\r` is the exception,
as before: no uploaded path may hold a control character. The server leaves
them out of a skill merge's base, current and uploaded versions, so the merged
revision holds none. A push whose skill files differ from the current
revision's only in these files is dropped as `unchanged`, and so is a stale
push whose merge comes to the current revision again apart from them. Only
pushes sent with `?intake=1` or through the intake queue are dropped, as
desktop 0.3.36 and later send them. An earlier app's push still publishes a
revision, and a suggestion in a governed project still goes for review. An
Only me skill counts as published when the team's files match apart from
these files. `list_skills`, `get_skill_file`, the MCP Skills extension,
Library downloads and handoff ZIPs leave them out. Newer apps and thencee
skip them when they read, compare, install or pull a skill, so a revision
that holds them keeps them until the next real edit leaves them out.

## Skill updates and intake merges

Skill updates based on the current accepted revision publish the submitted
package after manifest, blob and link checks. Existing clients without intake
still receive an exact-revision 409 for a stale skill upload. Reviewed updates
and deletions also use the current accepted revision.

Services with `skillMerge: 1` can combine independent file edits from the
submitted base, the current accepted package and a stale upload with
`?intake=1` or `?intake=2`. The merge keeps whole files and their executable
flags together. Divergent edits to the same file or metadata require a new
upload based on the current version. Direct conflicts return 409 with
`code: "skill_merge_conflict"` and may include the affected paths. A queued
conflict records the same code as its reason.

The assembled package goes through the same publication permissions,
credential screening and manifest checks. The service also checks that its
paths fit the downloadable archive and that links in `SKILL.md` do not point
to packaged files removed by either branch. A previous skill revision can
still be republished against the current base.

## Reviewed resource deletion

`resourceDeletion: 1` in `/v2/projects/capabilities` advertises exact-revision
deletion for shared memories, skills and plans through the existing
`POST /v2/sync/push` change contract. A tombstone must name the resource's current
`baseRevision`; a stale deletion returns 409 without changing the resource,
project revision or mutation receipt. The comparison runs under the same project
lock as publication, after membership, source and write authorization. Exact
delete retries retain their original event revision and request identity.

Both Cloud and self-hosted editions use this shared implementation. There is no
wire/schema, database migration or configuration change. Desktop reviewed
deletion requires this capability where older services did not check a
tombstone's exact revision. Ordinary content merge rules remain unchanged, and
sessions keep their existing stale-change conflict and explicit resolution
behavior. A deletion is not a source-preserving unshare or a change to a Mac's
automatic-sharing preferences; local removal still follows native installation,
dirty-file and active-session safeguards. Releasing the service and updating
clients are separate rollout steps.

## Recoverable deletion of shared resources

Cloud and self-hosted servers with `resourceRestoreWindowDays` in
`GET /v2/projects/capabilities` retain newly deleted shared memories,
plans, skills and sessions for 30 days by default. Existing clients keep using
the same `POST /v2/sync/push` tombstone and receive a deletion event. Deleted
items leave normal browsing, search and Hosted MCP. The live service preserves
the last accepted content and its team access rules until restore or expiry.
The retention feature applies to server-side project resources.
Removing a member revokes their access. Their previously shared work starts the
retention window when an authorized user deletes the item.
While an item is deleted, retrying an earlier acknowledged write returns its
original event revision with the current deletion marker.

- `GET /v2/resources/deleted?projectId=<uuid>` returns `{items,
  nextBeforeRevision}`. Each item includes `resourceId`, `kind`, `title`,
  `owner`, `revision`, `deletedAt`, and `purgeAfter`. Pass a returned
  `nextBeforeRevision` as `beforeRevision` to continue paging.
- `POST /v2/resources/restore` accepts `{projectId, resourceId,
  expectedRevision}`. Use the revision from the deleted list. The response
  includes `resourceId` and the new `revision`. Current project owners and
  admins can restore project items. Other current members can restore items
  they own. The API serves the restored snapshot under the current project
  permissions. Publish a new public artifact link if one is needed.
- `POST /v2/resources/permanent-delete` accepts `{projectId, resourceId,
  expectedRevision}`. It erases an available item from the live service
  without a recovery window. The item owner or a current project owner or
  admin must also have ordinary deletion permission. A successful response
  returns `{resourceId, deleted: true}`. Repeating the request at the same
  original revision is safe after an interrupted physical cleanup.

The endpoints use the account's Bearer credential. A changed revision returns
HTTP 409. The restore endpoint returns HTTP 404 for deleted items outside the
actor's authority or retention window. The server records lifecycle actions
with the acting account and agent attribution when the authenticated connection
provides it. Permanent erasure keeps an ID and a content-free sync marker so
older clients can clear cached copies. Copies already delivered to other
clients and independent shared items remain under their own lifecycle.

An item's owner can still publish a document through the existing sharing
flow using the exact deletion revision during the retention window.

The worker checks for expiry every minute and processes queued file removals.
Self-hosted operators can set the PostgreSQL `orka.resource_retention_days`
setting to a positive integer for the API database role. Changing the setting
applies to new deletions. The deadline recorded when an item was deleted stays
in effect. Migration `044_resource_retention.sql` adds storage and indexes
without changing existing resource data or retroactively expiring old tombstones.
The migration protects retained blobs from cleanup by an older API slot during
upgrade. Once retention starts, serve API and Hosted MCP traffic only from
retention-aware builds, including during rollback. Isolated backups follow the
existing recovery cycle. Reapply post-backup erasures before reopening a
restored service. See the [traffic eligibility rule](continuous-deployment.md#shared-resource-retention-traffic-rule)
and the [backup and recovery runbook](../deploy/ec2/README.md#backups-and-restore).

Backend 0.5.3 adds nullable `email` to the existing governance
catalog member rows in both editions. Migration 011 adds one column to the
existing identity table; the normal authenticated GoTrue `/user` lookup refreshes
it from the account email, never user-editable metadata or profile input. Project
membership still gates the entire catalog. Managed deployment backfills existing
project members from GoTrue using the operator-only SQL in `deploy/ec2/` after
migration 011; authenticated requests continue refreshing those identities.
Self-hosted operators can run the same backfill or allow identities to populate
on their next authenticated request. Missing account emails remain null. No per-member network
calls, new endpoint, client state, or protocol package update is needed. Older
desktops ignore the extra field. Deployment status is recorded in the release workflow.

The release advertises `profile.conditionalSave: 1` and returns
an opaque `revision` with profile reads/writes. A Settings profile save supplies
`expectedRevision`; the shared core compares it under the profile row lock and
returns 409 without writing when it is stale. All values remain parameterized.
Existing onboarding and older clients can still write without that optional field.
The new desktop requires this capability for Settings profile edits, displaying
older services as read-only until updated. No database migration or protocol
package change is required.

The release adds role-policy contracts, Admin membership,
idempotent policy operations, and optional device hardware metadata through the
shared core and migration 010. Existing projects keep their rules until the Owner
confirms migration; both server editions use the same authorization and migration.
Retained restriction catalogs expose all records to the Owner and only a person's
own records to other roles. The desktop consumes canonical policy definitions
from a checksummed protocol candidate; its manifest records working-tree
provenance separately from a published release. Older services keep their current
rules and make the new Permissions controls read-only. Earlier desktops cannot
configure role policies and require an update to manage the new Settings model;
server authorization continues to enforce access. Production rollout and final-image
upgrade/restore acceptance remain separate release work.

The onboarding candidate retains projects created before migration 008 through
explicit desktop selection. Owners can fill an unset remote key after connecting;
members retain source-mapping access without permission to set that hint. Renamed
local checkouts keep the existing source ID, and multi-repository projects require
an explicit repository choice when the folder cannot be matched. These corrections
require no additional migration or protocol package update.

An unmatched remote can be connected explicitly to any authorized project,
including a project already keyed to another repository. Desktop remote identity
preserves non-default ports and private-host path case. Dismissed offline setup
retains its reviewed connection receipts for recovery through ordinary sync
without restarting the app. Native acceptance covers these cases against this
API; server migrations and wire schemas are unchanged.

Both SMTP and Resend onboarding mail use sign-in links without code-entry
instructions. Final-image acceptance signs in both fixture accounts through
scanner-safe confirmation and PKCE, while retaining replay, interception, refresh,
membership, blob and backup/restore checks.

Backend 0.5.1 adds owner-only shared project renaming through the existing
`/v2/projects/action` route and advertises `rename: 1` in project capabilities.
Renames use lifecycle revisions and durable receipts, preserving archive/delete
concurrency checks. Both editions use the same core; no schema migration or
protocol format change is needed. The updated desktop keeps optional personal
names in its account/service-specific local cache. Shared names still refresh
from the catalog, while personal names remain on that Mac until reset. Earlier
compatible servers support personal names; shared renaming reports an explicit
upgrade requirement. Production acceptance is recorded in the deployment receipt.

The 0.5.0 source-folder model adds shared source descriptors and repository-scoped
resource identity and native folder mapping. Existing
projects require the explicit server and per-Mac cache migrations documented in
[project sources](project-sources.md). Coordinate desktop and API upgrades; older
clients are outside this model's support contract. Both editions share schema 006,
the source API, and scoped authorization. Local candidate packages are distinct
from a published or deployed release.

New governed projects default to member editing and publication of instructions,
memories, skills, plans and sessions. Owner-only sharing management and
creator-only session mutation are preserved. Both editions
use the canonical protocol defaults through the shared store. No wire change,
database migration or desktop update is required; the behavior takes effect when
the updated backend is released and deployed. Existing saved policies are retained.

Backend 0.4.3 adds an optional `url` to `/v2/invites` when `PUBLIC_URL`
is configured. The existing `token` and authenticated `/v2/join` contract are
unchanged. Both editions serve the scanner-safe `/join/<token>` preview from
the shared core; upgraded desktops preserve the invite and service through
sign-in and validate the selected service natively. Older servers retain
desktop-only links. No migration or shared protocol schema change is required.
The complete handoff requires the updated desktop. Existing desktop 0.4.2
candidate packages remain compatible; no client package update is required
to consume the optional invite URL from a deployed 0.4.3 server.

The 0.4.2 candidate adds paginated, permission-filtered management logs and owner-only
sharing management. Migration 005 imports existing request outcomes as historical
records and clears sharing delegation while preserving file access modes. Earlier
clients may still read these modes, but attempts to delegate sharing are rejected.
The current desktop removes file ACL editing and uses category access with one
additions checkbox. Both OSS and managed entry points consume the same migration
and core. Deployment settings are unchanged.

The 0.4.1 candidate adds account display names to the existing member catalog and
category access requests. Collection requests require 0.4.1 on the server; prior
file requests remain supported. Owners review category requests using the same
revision and exact-preview checks. Existing file exceptions, creation permissions,
and sharing delegation remain unchanged. No database migration is needed.

The 0.4.0 candidate adds resource policy, immutable review requests, memory
provenance and permission-aware sync. Migration 004 is additive. Existing projects
remain legacy until an owner activates governance; new upgraded clients create
governed projects. Governed operations require `X-Orka-Governance: 1` and pull's
`governance=1` declaration, with server authorization on every operation. Earlier
clients receive an upgrade requirement. Capability declarations are compatibility
checks, never proof of permission. Both images use the same core and protocol.
See [governed sharing](governed-sharing.md) for activation and rollback boundaries.

Candidate verification covers 28 backend unit tests and six HTTP/PostgreSQL
integration tests. Native/client verification uses locally pinned packages from
the source commit; published images and signed applications remain coordinated
release acceptance work.

The 0.3.0 candidate adds JEV memory consolidation and optional `event.memoryResolutions` metadata while preserving v2 request/resource formats. No migration is required. Earlier clients ignore additive event fields and already retry HTTP 503 without dropping their queued edit. Operators must configure `JEV_API_KEY` for replacements or explicitly defer them with `MEMORY_JEV_ENABLED=false`. Both editions share the implementation; see [memory consolidation](memory-consolidation.md).

Backend 0.2.0 extracts the previous Orka server without changing `/v2` resource, sync or native command formats. Both images use the same protocol 0.2.0, migration files and GoTrue v2.196.0.

| Consumer                                  | Backend                        | Validation                                                                                                    |
| ----------------------------------------- | ------------------------------ | ------------------------------------------------------------------------------------------------------------- |
| Current `orka` onboarding branch          | OSS and managed 0.2.0          | Native stack test for email/code/PKCE, cache isolation, password, sync/conflicts, retries, daemon and restore |
| Earlier password/default-callback clients | 0.2.0                          | Original route contracts retained; direct verify remains available, password is on by default                 |
| Current `orka`                            | Previous password-only service | Capability fallback and existing native auth tests                                                            |

Compatibility rows about retained contracts are not a claim of testing every historical signed app. Actual signed-app browser handoff, external GitHub consent, delivery to a real mailbox and physical two-Mac native sidebar checks remain staging/release acceptance gates.

The desktop consumes immutable npm tarballs stored under `vendor/`, with the source commit, SHA-256 and npm integrity in `manifest.json` and the lockfile. This works for private repos without shipping registry credentials. Source ownership stays here; the tarballs are generated release artifacts, not another editable server. To update, run `npm run backend:update -- vX.Y.Z` in `orka` with GitHub repository read access, then its compatibility checks. Local pre-release validation accepts an explicit release-directory argument. Never use an unversioned sibling-path dependency.

Rust verifies the canonical signing fixture from the installed protocol package. Both repositories retain contract tests to verify their respective package/source boundary. Client tests import backend test helpers and core rather than maintaining backend source. Production uses released Go images; local development builds the checked-in source with `sh ./orka-server setup --local --email you@example.com`.

Before upgrades, take and verify a coordinated database/blob backup. Baseline-era startup is idempotent; adopt a completed historical ledger explicitly as described above. Rollback after a destructive migration needs a tested restore; changing an image tag alone is not a database rollback plan.

The historical MCP operations update added migration `004_mcp_operations.sql`
and shared operation receipts. Those receipts and the eleven tool handlers are
retained behind the desktop connector API; independent OAuth grants and remote
transport are retired. See [desktop tool operations](mcp-operations.md).


## Cloud inbox

`GET /v2/instance` advertises `inbox: 1` when the signed-in API supports the
inbox. The desktop uses the API bearer and Dashboard sends requests through
its authenticated bridge. Both list the account's private messages alongside
messages in its active team projects.

- `GET /v2/inbox` returns `items`, `projects`, `privateAvailable` and an opaque
  `nextCursor`. It accepts an optional `status` of `open`, `claimed` or `done`.
  Continue with `cursor` and the same filter. List rows contain a preview and
  the current project name for team messages.
- `GET /v2/inbox/{id}` returns the original full message body. Clients can
  display it as Markdown.
- `POST /v2/inbox` sends `{id, projectId?, title, body, author?, metadata?, images?}`.
  Omit `projectId` to send to the signed-in account's private inbox.
  Use a fresh request UUID in `id` for a new send. Retrying with the same UUID
  and equivalent content, author, metadata and images returns the original message
  with its server-assigned ID. Reusing that UUID with different content
  returns 409.
- `POST /v2/inbox/{id}` accepts `{action, expectedRevision}` with actions
  `claim`, `release` and `complete`. A single claimant can hold an open handoff.
  The claimant can release it for others or complete it. A stale revision
  returns 409. Refresh the message before retrying.

Add `details=1` to inbox requests to opt into the enriched response.
The collection then advertises `detailsSupported: true` and each list row
includes the optional `author` label. Item responses include `author` and a
`metadata` object. Requests without the opt-in retain the original response
shape. Older servers ignore the query and omit `detailsSupported`.

The `author` label is optional plain text up to 120 characters on one line.
`authorName` is the independently resolved display name of the signed-in
sender. Messages without a custom label return `author: null`. Custom
`metadata` must be a JSON object up to 8192 UTF-8 bytes in compact form, for
example `{"repositoryName":"website"}`. Metadata can nest up to 64 levels.
Use finite numbers and place integers outside the JSON safe range in strings.
Orka fills the current `projectId` and `projectName` in team message metadata. Omit those keys on sends. A
private message with no custom metadata returns an empty object.
Migration `030_inbox_message_metadata.sql` adds the optional fields to
existing messages.

Add `threads=1` alongside `details=1` to opt into threads. The collection
reports `threadsSupported: true` and lists threads by their latest reply or
original message time. Each opted-in message includes `replyCount` and
`lastActivityAt`. Older clients retain creation-time ordering and the
previous response shape. Migration `031_inbox_replies.sql` preserves every
existing message as a thread with no replies.

- `GET /v2/inbox/{id}/replies?cursor=...` returns `{items, nextCursor}`, newest
  replies first. Each reply includes `id`, `messageId`, `body`, `authorName`,
  and `createdAt`.
- `POST /v2/inbox/{id}/replies` accepts `{id, body, images?}`. Use a request
  UUID and body text up to 8,000 characters. A retry with the same UUID,
  thread, body and images returns the same reply. Reusing the UUID for
  another reply returns 409.
  Replies are available on open, claimed, and completed handoffs and preserve
  the original handoff revision.

Replies follow the thread’s visibility. Hosted MCP exposes
`list_inbox_replies` with Inbox read consent and
`reply_to_inbox_message` with Inbox management consent and write scope.

Sends and replies accept up to four optional `images`, each with `name`,
`contentType` and `data` (standard base64). The service accepts PNG, JPEG,
GIF and WebP with a decoded limit of 768 KiB per image and 1 MiB total.
Image dimensions are limited to 8,192 pixels per side and 16 megapixels.
The order, name, media type and bytes participate in request-ID retries.
Request the collection with `images=1` to check for `imagesSupported: true`.
Request details and replies with `images=1` to include image metadata
(`id`, `name`, `contentType`) when a row has attachments. The same metadata
is included on writes with images and in Hosted MCP message and reply reads.
Retrieve the bytes with `GET /v2/inbox/{messageId}/images/{imageId}` using the
signed-in API bearer or the authenticated Dashboard bridge. Every read uses
the parent thread's current visibility, including images attached to replies.

Add `agent=1&agentIdentity=1` to opt into full agent attribution on Inbox
message and reply responses. `sourceAgent` is an optional agent ID up to
48 characters using lowercase ASCII letters, digits, and internal hyphens.
`sourceAgentFromConnection: true` indicates that Hosted MCP recognized the
agent from its approved OAuth callback. Hosted MCP returns these fields
without a query option. For other clients, a declared `sourceAgent` takes
precedence over the default ID derived from the registered client name. Both
are reported attribution. Hosted MCP `get_profile` exposes the default ID and
the verification flag when the connection has Inbox access and an ID is
available. An authenticated HTTP write can declare an agent
with `X-Orka-Inbox-Agent`. Dashboard writes use the signed-in sender, and
every write uses the account's existing Inbox permissions. Retrying a
write keeps its first attribution.

`agent=1` alone retains the original `claude` and `codex` values and
omits all other agent IDs, including `pi`, `opencode` and `antigravity`,
and the connection indicator. Older servers
ignore `agentIdentity` and only read legacy IDs after a rollback.
Migrations `032_inbox_source_agent.sql` and
`033_inbox_agent_identity.sql` preserve existing messages and replies.

Add `agentAssignment=1` to include `assignedAgentName` on assigned handoffs.
On a service with Hosted MCP, an open message detail also returns
`assignableAgents` with the `id`, `name`, and `createdAt` of each eligible
connection owned by the signed-in account. To assign an open handoff,
post `{action: "assign", expectedRevision, agentConnectionId}` to its
existing Inbox URL. The service rechecks the connection and its destination
access, then moves the message to `claimed`. The original sender stays on
the message. The agent label includes a short connection identifier when
several eligible connections share the same name. Use the same opt-in when
releasing or completing an assignment as the signed-in account, including
after a connection becomes unavailable.

Hosted MCP returns `assignedToYou: true` to the exact assigned connection.
`list_inbox_messages` accepts `assignedToMe: true` to filter to that
connection before pagination. For a write-capable connection,
`read_inbox_message` returns `assignableAgents` on open handoffs, and
`update_inbox_message` accepts `action: "assign"` with `agentConnectionId`,
message `id`, and `expectedRevision`. Existing Inbox write permissions govern
assignment, release, and completion. Migration `034_inbox_agent_assignments.sql`
reuses the existing claim lifecycle, including the reopen on membership removal.

Archived and deleted projects and lost memberships remove their messages from
the available inbox. Team inbox access follows active membership. A message
does not publish or modify the project's shared resources.

Pending invites and the onboarding profile fields use migration
`051_onboarding_invites_profile.sql`, which only adds nullable columns. Apply
it before deploying the API. A desktop looks for invites by the signed-in
address only when `/v2/instance` advertises `invites.pending: 1`, and sends
`agents` and `company` with a profile only when it advertises
`profile.agents` and `profile.company`. Older desktops never send those fields
and keep working unchanged; a profile save without them leaves the stored
values as they are. An invite created before this migration has no recorded
sender, so it is listed without a sender name.

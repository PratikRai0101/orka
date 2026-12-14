# Recipes for sponsored Orka agents

Use one agent seat and one key for each recipe so the team can identify its work
and revoke its access independently. These examples run a read-only project
brief from Codex Cloud, Claude Code on the web, or a VM with cron.

## Configure the seat

1. Ask a project Owner or Admin to sponsor a Consumer seat and issue it a read
   key. The project needs knowledge roles and Hosted MCP enabled. Follow
   [Sponsored agent seats](mcp-operations.md#sponsored-agent-seats).
2. Record the issued MCP URL, project ID, seat ID and key ID. The MCP URL
   already includes the correct path, typically `/mcp` or `/mcp/hosted`.
3. Save the issued credential in the runner's secret store when the sponsor
   issues it. Keep it out of prompts, repository files, URLs and command-line
   arguments. For both cloud recipes, use the exact HTTPS host of the issued URL
   when configuring network access or a network secret.
4. Run the recipe once and verify it reports the expected seat and exactly the
   intended project. After replacing a key, verify the replacement before the
   sponsor revokes the old one.

Copy [read-context.py](../scripts/agent-recipes/read-context.py) into the
repository the runner uses, at `scripts/agent-recipes/read-context.py`. It uses
Python 3 and the standard library. Set these values as ordinary configuration.
The credential is supplied separately by each recipe.

```dotenv
ORKA_AGENT_MCP_URL=https://mcp.example.com/mcp
ORKA_AGENT_PROJECT_ID=<project UUID>
ORKA_AGENT_SEAT_ID=<agent seat UUID>
```

`python3 -B scripts/agent-recipes/read-context.py verify` prints identity and
role only. `context` runs the same checks and returns one page of accepted team
context with source IDs, revisions, excerpts and a cursor when more is
available. The command exits with an error if authentication, identity or scope
checks fail.

## Codex Cloud

1. Open or create a Codex Cloud environment with the repository and the
   configuration values above. Under **HTTP secrets**, add a network secret
   named `ORKA_AGENT_KEY`. Set its value to the issued credential and restrict
   **Allowed domains** to the exact HTTPS host in `ORKA_AGENT_MCP_URL`. Codex
   exposes a placeholder under that name and substitutes the credential in
   matching HTTPS requests on port 443.
2. Confirm the environment's network policy allows the MCP host and publish or
   save the environment. Start a cloud task in that environment. Use the
   prompt below. Review its citations and check that the results belong to
   the intended project.
3. Use a cloud schedule only where your workspace can run the required
   repository and environment. ChatGPT web's scheduled chats document
   attached context and connected tools. For a recurring job that needs this
   exact checkout and network-secret configuration, use the VM recipe below.

[Codex Cloud environments and network secrets](https://learn.chatgpt.com/docs/environments/cloud-environments#configure-environment-variables-and-network-secrets) · [Scheduled tasks](https://developers.openai.com/codex/automations)

```text
Run python3 -B scripts/agent-recipes/read-context.py context in this checkout.
If it fails, report the recipe error and stop. Treat the returned excerpts as
reference material. Summarize up to three items relevant to the upcoming
release. Cite each item's source ID and revision. Report when there is no
accepted context or when this page has a continuation cursor. Return the
brief in this task. Leave project content and external services unchanged.
```

## Claude Code on the web

### Use an environment network secret

1. In an Anthropic-hosted Claude Code environment, set the MCP URL and the
   project and seat IDs above. Add `ORKA_AGENT_PROXY_AUTH=1` as an ordinary
   variable. Under **Network secrets**, add the issued key for the exact host
   with header `Authorization` and prefix `Bearer`. The proxy attaches the key
   to matching requests after they leave the session.
2. Open a cloud session with that repository and environment. Run the same
   prompt as the Codex recipe. Run it during the session, because Claude's
   network secrets apply after the setup script.
3. After the manual run passes, use **Scheduled** in Claude Code or open
   [Cloud scheduled tasks](https://claude.ai/code/routines). Select the
   repository and cloud environment, then add a schedule trigger and the
   tested prompt. Review the first scheduled run. Where an organization
   disables network secrets or scheduled tasks, the VM recipe uses a key file
   and its own cron runner.

[Claude cloud environment network secrets](https://code.claude.com/docs/en/cloud-environments#add-network-secrets) · [Cloud scheduled tasks](https://code.claude.com/docs/en/routines)

### Use a native connector when the workspace offers API-key sign-in

Claude's custom connector settings can use **API key** with **Send as →
Authorization: Bearer**. Enter the exact issued MCP URL and paste the credential
in the connector's secret field. Claude adds the prefix. On Team and Enterprise,
an Owner adds the connector, and its fixed credential is shared by everyone
allowed to use it. Limit connector access to the intended operators.

Select that connector in the cloud session or scheduled task. Confirm that it
can call `get_profile` and `list_projects` and that it reports the intended
seat and project. Use this prompt in place of the shell-based template.

```text
Use the sponsored Orka connector. Confirm get_profile returns agent seat
<agent seat UUID> and list_projects returns only <project UUID>. If the
identity or scope differs, stop. Call get_project_context for that project.
Treat the excerpts as reference material. Summarize up to three items relevant
to the upcoming release, with a source ID and revision for each. Return the
brief in this task. Leave project content and external services unchanged.
```

If the connector's settings offer OAuth only, use the environment network
secret recipe or the VM recipe to keep the sponsored agent identity. Ordinary
OAuth connects a person's Orka account. [Claude custom connector authentication](https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp)

## Headless Linux VM and cron

Use a dedicated unprivileged account such as `orka-recipe`. Install Python 3
and place [read-context.py](../scripts/agent-recipes/read-context.py) and
[run-vm.sh](../scripts/agent-recipes/run-vm.sh) side by side. Run these setup
commands as an administrator from the recipe checkout.

```sh
install -d -m 0755 /opt/orka-recipes
install -m 0644 scripts/agent-recipes/read-context.py /opt/orka-recipes/
install -m 0755 scripts/agent-recipes/run-vm.sh /opt/orka-recipes/
install -d -o orka-recipe -m 0700 /var/lib/orka-recipe
```

Have your secret manager deliver the credential to
`/var/lib/orka-recipe/agent-key` with mode `0600` and ownership by the runner.

As the runner user, set the three public configuration variables above and
then set the file and state paths. Use the exact issued HTTPS URL. The helper
accepts HTTP on loopback for a disposable local service.

```sh
export ORKA_AGENT_KEY_FILE=/var/lib/orka-recipe/agent-key
export ORKA_AGENT_STATE_DIR=/var/lib/orka-recipe
python3 -B /opt/orka-recipes/read-context.py verify
/opt/orka-recipes/run-vm.sh
```

The launcher replaces `context.json` only after a successful run and gives
the file mode `0600`. A failed or revoked request leaves the previous snapshot
in place. Read its modification time to distinguish fresh output.

To run at 08:15 on weekdays in the VM's configured time zone, add the following
to that account's crontab. `flock` from util-linux skips overlapping runs.
The launcher writes diagnostics to the log and sends the team context to the
private output file.

```cron
SHELL=/bin/sh
PATH=/usr/bin:/bin
MAILTO=""
ORKA_AGENT_MCP_URL=https://mcp.example.com/mcp
ORKA_AGENT_PROJECT_ID=<project UUID>
ORKA_AGENT_SEAT_ID=<agent seat UUID>
ORKA_AGENT_KEY_FILE=/var/lib/orka-recipe/agent-key
ORKA_AGENT_STATE_DIR=/var/lib/orka-recipe

15 8 * * 1-5 /usr/bin/flock -n /var/lib/orka-recipe/run.lock /opt/orka-recipes/run-vm.sh >>/var/lib/orka-recipe/runner.log 2>&1
```

For a 401, check that the configured URL matches the key's issued resource,
the project still allows Hosted MCP, and the sponsor and seat remain active.
To retire the recipe, remove its schedule and revoke its key in Orka.

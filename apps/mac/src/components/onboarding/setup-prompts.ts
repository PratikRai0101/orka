import type { AgentId } from "./agents-step.js";

const places: Partial<Record<AgentId, string>> = {
  cursor: "~/.cursor/mcp.json, under “mcpServers”, with a “url” field",
  copilot:
    "my VS Code user MCP configuration (mcp.json), under “servers”, with “type” set to “http” and a “url” field",
  gemini:
    "~/.gemini/settings.json, under “mcpServers”, with an “httpUrl” field",
  windsurf:
    "~/.codeium/windsurf/mcp_config.json, under “mcpServers”, with a “serverUrl” field",
  cline:
    "Cline’s MCP settings file (cline_mcp_settings.json), under “mcpServers”, with “type” set to “streamableHttp” and a “url” field",
  opencode:
    "~/.config/opencode/opencode.json, under “mcp”, with “type” set to “remote” and a “url” field",
  zed: "~/.config/zed/settings.json, under “context_servers”, with a “url” field",
};

export function setupPrompt(id: AgentId, name: string, address: string) {
  return [
    `Set up Thencee in ${name}.`,
    `Add a remote MCP server named “thencee” to ${places[id] ?? "your MCP settings"}. Its URL is ${address}`,
    "Keep every server that is already there. It signs in with OAuth, so start the sign-in and I’ll approve it in the browser.",
    "When it’s connected, call its list_projects tool and tell me what it returns.",
  ].join("\n");
}

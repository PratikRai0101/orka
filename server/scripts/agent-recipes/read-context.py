#!/usr/bin/env python3
"""Verify an Orka agent seat or read its project's accepted context."""

import argparse
from http.client import HTTPException
import json
import os
from pathlib import Path
import stat
import sys
from urllib import error, parse, request
from uuid import UUID


PROTOCOL = "2025-06-18"
MAX_RESPONSE_BYTES = 8 * 1024 * 1024


class RecipeError(Exception):
    pass


class NoRedirect(request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def endpoint():
    value = os.environ.get("ORKA_AGENT_MCP_URL", "")
    url = parse.urlsplit(value)
    local = url.hostname in {"127.0.0.1", "::1", "localhost"}
    if (
        not url.hostname
        or (url.scheme != "https" and not (url.scheme == "http" and local))
        or url.path not in {"/mcp", "/mcp/hosted"}
        or url.username is not None
        or "?" in value
        or "#" in value
        or any(ord(char) < 33 or ord(char) > 126 for char in value)
    ):
        raise RecipeError("Set ORKA_AGENT_MCP_URL to the issued Hosted MCP URL.")
    return value


def expected_id(name):
    try:
        return str(UUID(os.environ.get(name, "")))
    except ValueError:
        raise RecipeError(f"Set {name} to its issued UUID.") from None


def authorization():
    key = os.environ.get("ORKA_AGENT_KEY", "")
    filename = os.environ.get("ORKA_AGENT_KEY_FILE", "")
    proxy = os.environ.get("ORKA_AGENT_PROXY_AUTH", "")
    if proxy not in {"", "1"} or sum(map(bool, (key, filename, proxy))) != 1:
        raise RecipeError("Configure one Orka key source or enable proxy authentication.")
    if proxy:
        return {}
    if filename:
        path = Path(filename)
        mode = path.stat().st_mode
        if not stat.S_ISREG(mode) or stat.S_IMODE(mode) & 0o077:
            raise RecipeError("The Orka key must be a private file, such as mode 0600.")
        with path.open(encoding="ascii") as saved:
            key = saved.read(4097).rstrip("\r\n")
    if not key or len(key) > 4096 or any(ord(char) < 33 or ord(char) > 126 for char in key):
        raise RecipeError("The Orka key source did not supply a usable token.")
    return {"Authorization": "Bearer " + key}


class HostedMCP:
    def __init__(self, url, auth):
        self.url = url
        self.opener = request.build_opener(NoRedirect())
        self.headers = {
            "Accept": "application/json, text/event-stream",
            "Content-Type": "application/json",
            "MCP-Protocol-Version": PROTOCOL,
            **auth,
        }
        self.request_id = 0

    def send(self, method, params=None, notification=False):
        envelope = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            envelope["params"] = params
        if not notification:
            self.request_id += 1
            envelope["id"] = self.request_id
        message = request.Request(
            self.url, data=json.dumps(envelope).encode(), headers=self.headers, method="POST"
        )
        try:
            with self.opener.open(message, timeout=20) as response:
                if notification:
                    if response.status != 202:
                        raise RecipeError("Hosted MCP did not acknowledge initialization.")
                    return None
                if response.headers.get_content_type() != "application/json":
                    raise RecipeError("Hosted MCP did not return a JSON response.")
                payload = response.read(MAX_RESPONSE_BYTES + 1)
        except error.HTTPError as failure:
            raise RecipeError(f"Hosted MCP returned HTTP {failure.code} for {method}.") from None
        if len(payload) > MAX_RESPONSE_BYTES:
            raise RecipeError("Hosted MCP response exceeded the recipe size limit.")
        reply = json.loads(payload)
        if (
            not isinstance(reply, dict)
            or reply.get("jsonrpc") != "2.0"
            or reply.get("id") != self.request_id
            or not isinstance(reply.get("result"), dict)
            or "error" in reply
        ):
            raise RecipeError(f"Hosted MCP refused {method} or returned an unexpected response.")
        return reply["result"]

    def initialize(self):
        result = self.send(
            "initialize",
            {
                "protocolVersion": PROTOCOL,
                "capabilities": {},
                "clientInfo": {"name": "Orka agent recipe", "version": "1"},
            },
        )
        if result.get("protocolVersion") != PROTOCOL:
            raise RecipeError("Hosted MCP did not negotiate the expected protocol version.")
        self.send("notifications/initialized", notification=True)

    def tool(self, name, arguments):
        result = self.send("tools/call", {"name": name, "arguments": arguments})
        content = result.get("structuredContent")
        if result.get("isError") or not isinstance(content, dict):
            raise RecipeError(f"Hosted MCP refused the {name} tool.")
        return content

    def verify(self, seat, project):
        profile = self.tool("get_profile", {})
        if profile.get("kind") != "agent" or profile.get("id") != seat:
            raise RecipeError("Hosted MCP did not identify the expected agent seat.")
        projects = self.tool("list_projects", {}).get("items")
        if (
            not isinstance(projects, list)
            or len(projects) != 1
            or not isinstance(projects[0], dict)
            or projects[0].get("id") != project
        ):
            raise RecipeError("Hosted MCP did not grant exactly the expected project.")
        role = projects[0].get("knowledgeRole")
        if role not in {"consumer", "contributor"}:
            raise RecipeError("Hosted MCP did not return a recognized knowledge role.")
        return {"seatId": seat, "projectId": project, "knowledgeRole": role}


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("action", choices=["verify", "context"])
    command = args.parse_args().action
    try:
        url = endpoint()
        seat = expected_id("ORKA_AGENT_SEAT_ID")
        project = expected_id("ORKA_AGENT_PROJECT_ID")
        mcp = HostedMCP(url, authorization())
        mcp.initialize()
        result = mcp.verify(seat, project)
        if command == "context":
            result["context"] = mcp.tool("get_project_context", {"projectId": project})
        print(json.dumps(result))
        return 0
    except RecipeError as failure:
        print(f"Orka recipe: {failure}", file=sys.stderr)
    except (HTTPException, OSError, ValueError, TypeError):
        # Filesystem, network and parsing errors may repeat sensitive values.
        print("Orka recipe: could not read the key or complete the Hosted MCP request.", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())

// @vitest-environment jsdom
import React from "react";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { SessionConflict } from "@portable/protocol";
import { ConflictPanel } from "./conflict-panel.js";

afterEach(cleanup);

const actions = [
  "Keep local",
  "Override",
  "Keep deleted",
  "Restore session",
  "Create copy",
];

function renderPanel(
  kind: "session" | "memory",
  props: {
    consumer?: boolean;
    owner?: string;
    projectRole?: "owner" | "admin" | "member";
    recovery?: boolean;
    sharingOff?: boolean;
    multipleCandidates?: boolean;
  },
) {
  const conflict = {
    id: "conflict-1",
    resourceId: "resource-1",
    author: "member",
    deviceId: "other-mac",
    revision: 2,
    candidate: { kind, deleted: false },
  } as unknown as SessionConflict;
  render(
    <ConflictPanel
      conflict={conflict}
      deviceId="this-mac"
      user="member"
      owner="member"
      busy={false}
      preview=""
      onPreview={() => {}}
      onResolve={() => {}}
      {...props}
    />,
  );
}

describe("conflict panel", () => {
  for (const [kind, props, heading, summary] of [
    [
      "session",
      {},
      "Two session versions conflict.",
      "You can view either version. The person who shared it decides which one to keep; you can ask them in the Inbox.",
    ],
    [
      "memory",
      {},
      "Two versions conflict.",
      "You can view either version. The person who shared it decides which one to keep; you can ask them in the Inbox.",
    ],
    [
      "session",
      { recovery: true, sharingOff: true },
      "This shared session was deleted.",
      "You can view the incoming copy. The person who shared it decides whether to restore it; you can ask them in the Inbox.",
    ],
    [
      "session",
      { recovery: true, multipleCandidates: true },
      "This shared session was deleted.",
      "You can view each incoming version. The person who shared it decides whether to restore one; you can ask them in the Inbox.",
    ],
  ] as const)
    it(`tells a consumer what they can read and who decides (${kind} ${JSON.stringify(props)})`, () => {
      renderPanel(kind, { ...props, consumer: true, owner: "teammate" });
      expect(screen.getByText(heading, { exact: true })).toBeTruthy();
      expect(screen.getByText(summary, { exact: true })).toBeTruthy();
      expect(screen.queryByText(/choice|Share automatically/)).toBeNull();
      expect(
        screen.getByRole("button", { name: "View incoming version" }),
      ).toBeTruthy();
      for (const name of actions)
        expect(screen.queryByRole("button", { name })).toBeNull();
    });

  it("tells a consumer who shared the item whom to ask to decide it", () => {
    renderPanel("memory", { consumer: true });
    expect(
      screen.getByText(
        "You can view either version. To decide which one to keep, ask the project’s Owner or an Admin to make you a contributor.",
        { exact: true },
      ),
    ).toBeTruthy();
    cleanup();
    // Only the Owner changes an Admin's role.
    renderPanel("session", {
      consumer: true,
      projectRole: "admin",
      recovery: true,
    });
    expect(
      screen.getByText(
        "You can view the incoming copy. To decide whether to restore it, ask the project’s Owner to make you a contributor.",
        { exact: true },
      ),
    ).toBeTruthy();
  });

  it("offers everyone else the choices and the copy", () => {
    renderPanel("session", { recovery: true, multipleCandidates: true });
    expect(
      screen.getByText(
        "Keeping it deleted or restoring this version closes every incoming version for this session. Create a copy to preserve one separately.",
        { exact: true },
      ),
    ).toBeTruthy();
    for (const name of ["Keep deleted", "Restore session", "Create copy"])
      expect(screen.getByRole("button", { name })).toBeTruthy();
  });
});

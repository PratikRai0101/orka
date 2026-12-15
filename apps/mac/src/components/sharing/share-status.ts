import type { AccessMode, ReviewRequest } from "@portable/protocol";
import type { ProjectResource, SyncProgress } from "../../types.js";
import { requestStatus } from "./review-presentation.js";

export type SharePhase =
  | { step: "preparing" }
  | { step: "preview-failed"; error: string }
  | { step: "ready" }
  | { step: "sending"; progress: SyncProgress | null }
  | { step: "share-failed"; error: string }
  | { step: "approval"; review: ReviewRequest["status"] }
  | { step: "conflict"; requestId: string; checking?: boolean; error?: string }
  | { step: "conflict-unavailable" }
  | { step: "held" }
  | { step: "queued"; unsupported: boolean };

export const shareReviewOutcomes = {
  pending: { title: "Sent for approval", kind: "info", icon: "clock" },
  approved: { title: "Request approved", kind: "success", icon: "shield" },
  rejected: { title: "Request rejected", kind: "error", icon: "warning" },
  stale: { title: "Request is out of date", kind: "warning", icon: "refresh" },
} as const;

export type ShareTone = "neutral" | "info" | "warning" | "success" | "danger";
export type ShareIcon =
  | "laptop"
  | "loader"
  | "shield"
  | "refresh"
  | "lock"
  | "warning"
  | "file"
  | "clock"
  | "compare"
  | "cloud-off";
export type ShareAction =
  "share" | "close" | "retry" | "requests" | "compare" | "none";

export interface ShareStatus {
  heading: string;
  pill: string;
  tone: ShareTone;
  icon: ShareIcon;
  action: ShareAction;
  actionLabel: string;
  actionDisabled: boolean;
  secondary?: { action: ShareAction; label: string };
}

export interface ShareFacts {
  phase: SharePhase;
  source: ProjectResource["source"];
  update: boolean;
  stale: boolean;
  files?: number;
  access?: AccessMode;
  consumer?: boolean;
  online: boolean;
}

function shareLabel(facts: ShareFacts) {
  if (facts.access === "suggest") return "Send for approval";
  if (facts.update) return "Share update";
  return "Share with team";
}

const status = (
  heading: string,
  pill: string,
  tone: ShareTone,
  icon: ShareIcon,
  action: ShareAction,
  actionLabel: string,
  actionDisabled = false,
): ShareStatus => ({
  heading,
  pill,
  tone,
  icon,
  action,
  actionLabel,
  actionDisabled,
});

export function shareStatus(facts: ShareFacts): ShareStatus {
  const { phase } = facts;
  const label = shareLabel(facts);
  switch (phase.step) {
    case "approval": {
      const { title, icon } = shareReviewOutcomes[phase.review];
      const review = requestStatus(phase.review);
      return {
        ...status(
          title,
          review.label,
          phase.review === "pending" ? "neutral" : review.tone,
          icon,
          "close",
          "Done",
        ),
        secondary: { action: "requests", label: "View request" },
      };
    }
    case "conflict-unavailable":
      return status(
        "Conflict no longer available",
        "Project refreshed",
        "neutral",
        "refresh",
        "close",
        "Done",
      );
    case "conflict":
      if (phase.checking)
        return status(
          "Someone changed it first",
          "Refreshing project",
          "info",
          "loader",
          "none",
          "Refreshing…",
          true,
        );
      return status(
        "Someone changed it first",
        "Version conflict",
        "warning",
        "compare",
        "compare",
        "Review changes",
      );
    case "held":
      return status(
        "Queued until project restore",
        "Project inactive",
        "warning",
        "clock",
        "close",
        "Done",
      );
    case "queued":
      return phase.unsupported
        ? status(
            "Waiting for Thencee update",
            "Not supported yet",
            "warning",
            "warning",
            "close",
            "Done",
          )
        : status(
            "Queued to share",
            facts.online ? "Queued to send" : "Sends when online",
            "neutral",
            "cloud-off",
            "close",
            "Done",
          );
    case "share-failed":
      return status(
        "Couldn’t share",
        "Couldn’t share",
        "danger",
        "cloud-off",
        "retry",
        "Try again",
      );
    case "sending": {
      const { completed, total } = phase.progress ?? {};
      const count =
        total && completed !== undefined
          ? `Sending ${Math.min(total, Math.max(0, completed))} of ${total}`
          : "Sending";
      return status(
        "Share with team",
        count,
        "info",
        "loader",
        "none",
        "Sharing…",
        true,
      );
    }
  }
  if (facts.stale)
    return status(
      "Share with team",
      "Item changed",
      "warning",
      "refresh",
      "close",
      "Close",
    );
  if (phase.step === "preview-failed")
    return status(
      "Share with team",
      "Preview failed",
      "danger",
      "warning",
      "retry",
      "Try again",
    );
  if (phase.step === "preparing")
    return status(
      "Share with team",
      "Preparing preview",
      "info",
      "loader",
      "share",
      label,
      true,
    );
  if (facts.files === 0)
    return status(
      "Share with team",
      "Nothing to share",
      "neutral",
      "file",
      "share",
      label,
      true,
    );
  if (facts.consumer || facts.access === "hidden" || facts.access === "read")
    return status(
      "Share with team",
      facts.consumer ? "Consumers can’t publish" : "Owners only",
      "neutral",
      "lock",
      "share",
      "Share with team",
      true,
    );
  if (facts.source === "pi")
    return status(
      "Share with team",
      "Includes all branches",
      "warning",
      "warning",
      "share",
      label,
    );
  if (facts.access === "suggest")
    return status(
      "Share with team",
      "Needs approval",
      "neutral",
      "shield",
      "share",
      label,
    );
  if (label === "Share update")
    return status(
      "Share with team",
      "Updates shared copy",
      "neutral",
      "refresh",
      "share",
      label,
    );
  return status(
    "Share with team",
    "On your Mac",
    "neutral",
    "laptop",
    "share",
    label,
  );
}

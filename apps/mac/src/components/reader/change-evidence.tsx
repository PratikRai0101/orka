import React from "react";
import type { ProjectResource, Snapshot } from "../../types.js";

const reasons: Record<string, string> = {
  conflicting_versions: "The versions conflict.",
  unverified_combination: "A combined version still needs verification.",
  no_verified_evidence: "No source confirms either version.",
  conflicting_citations: "The cited memories support different versions.",
  corroborating_citation: "A cited memory supports one version.",
  source_matches_without_proof:
    "The source matches, but its revision history is inconclusive.",
  accepted_target_revision:
    "A later accepted revision contains the proposed change.",
  verified_source_and_target:
    "The source and the accepted memory confirm the combined text.",
  verified_source_revision: "The designated source confirms this version.",
};

export function ChangeEvidence({
  score,
  reason,
  createdAt,
}: {
  score?: number;
  reason?: string;
  createdAt?: string;
}) {
  if (score !== 0 && score !== 1 && score !== 2) return null;
  const fallback = [
    "The available evidence cannot settle this change.",
    "There is a possible resolution awaiting verification.",
    "Thencee verified this change.",
  ];
  return (
    <p className="detail-info-note">
      {createdAt && (
        <time dateTime={createdAt}>
          {new Date(createdAt).toLocaleString()} ·{" "}
        </time>
      )}
      Change evidence {score}/2.{" "}
      {(reason &&
        Object.prototype.hasOwnProperty.call(reasons, reason) &&
        reasons[reason]) ||
        fallback[score]}
    </p>
  );
}

export function memoryChangeEvidence(
  resource: ProjectResource,
  requests: Snapshot["reviewRequests"],
  user: string | null,
) {
  if (!user || resource.kind !== "memory" || resource.local) return null;
  const assessed = (requests ?? []).filter(
    (request) =>
      request.projectId === resource.projectId &&
      request.resourceId === resource.resourceId &&
      request.author === user &&
      request.decisionKind === "memory_conflict" &&
      request.retained &&
      (request.evidenceScore === 0 ||
        request.evidenceScore === 1 ||
        request.evidenceScore === 2),
  );
  const held = assessed.filter((request) => request.evidenceScore !== 2);
  const visible = held.length
    ? held
    : assessed
        .sort((a, b) => b.createdAt.localeCompare(a.createdAt))
        .slice(0, 1);
  if (!visible.length) return null;
  return visible.map((request) => (
    <ChangeEvidence
      key={request.id}
      score={request.evidenceScore}
      reason={request.evidenceReason}
      createdAt={visible.length > 1 ? request.createdAt : undefined}
    />
  ));
}

import type { ManagementLog, ReviewRequest } from "@portable/protocol";

export const isMemoryConflict = (request: ReviewRequest) =>
  "decisionKind" in request && request.decisionKind === "memory_conflict";

export const visibleRequest = (
  request: Pick<ReviewRequest, "requestedClass">,
) => request.requestedClass !== "env";

export const actionableRequest = (
  request: Pick<ReviewRequest, "requestedClass" | "status" | "canReview">,
) =>
  visibleRequest(request) && request.status === "pending" && request.canReview;

export const visibleManagementLog = (
  entry: Pick<ManagementLog, "category" | "action">,
) => entry.category !== "env" && entry.action !== "env.replaced";

import type { KnowledgeRole, Project } from "../../types.js";

export const knowledgeRoleNames: Record<KnowledgeRole, string> = {
  contributor: "Contributor",
  consumer: "Consumer",
};

export const consumerNotice =
  "You’re a consumer in this project. You can read and post in the Inbox, but not publish.";

export const consumerHandoffNotice =
  "You’re a consumer in this project. You can share an unlisted link, but not add a handoff to the project.";

export const isConsumer = (project?: Pick<Project, "knowledgeRole"> | null) =>
  project?.knowledgeRole === "consumer";

export const contributorApprover = (role?: Project["role"]) =>
  role === "admin" ? "the project’s Owner" : "the project’s Owner or an Admin";

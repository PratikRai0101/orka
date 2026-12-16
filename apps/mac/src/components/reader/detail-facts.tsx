import React from "react";
import type { ProjectResource as Resource } from "../../types.js";
import type { DetailFact } from "./detail-layout.js";
import { factDate, metaDate } from "./detail-document.js";
import { SourceLabel } from "../projects/source-label.js";

const isShared = (resource: Resource) =>
  !resource.local && resource.revision > 0;

export function sharingStatus(resource: Resource) {
  if (resource.oversizedLocalSession)
    return (
      <span className="detail-status detail-status--neutral">
        Local transcript
      </span>
    );
  if (!resource.local && !resource.localChanges) return null;
  return (
    <span
      className={`detail-status detail-status--${resource.local ? "neutral" : "warning"}`}
    >
      {!resource.local
        ? "Local changes"
        : resource.onlyMe
          ? "Only me"
          : "On this Mac"}
    </span>
  );
}

export function detailFacts(resource: Resource, author: string): DetailFact[] {
  return [
    { label: "Updated by", value: author },
    {
      label: "Updated at",
      value: (
        <time dateTime={resource.updatedAt}>
          {factDate(resource.updatedAt)}
        </time>
      ),
    },
    { label: "Source", value: <SourceLabel source={resource.source} /> },
    ...(resource.repositoryName
      ? [{ label: "Repository", value: resource.repositoryName }]
      : []),
    ...(isShared(resource)
      ? [
          {
            label: "Version",
            value: resource.oversizedLocalSession
              ? `${resource.revision} (shared)`
              : resource.revision,
          },
        ]
      : []),
  ];
}

export function detailMeta(resource: Resource, author: string) {
  return (
    <>
      Updated by {author} · {metaDate(resource.updatedAt)} ·{" "}
      <SourceLabel source={resource.source} />
      {isShared(resource) &&
        ` · ${resource.oversizedLocalSession ? "Shared version" : "Version"} ${resource.revision}`}
    </>
  );
}

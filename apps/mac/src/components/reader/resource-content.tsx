import React from "react";
import Markdown, { type Components } from "react-markdown";
import { diffLines } from "diff";
import type { Inspection } from "../../types.js";
import { Button } from "../ui/button.js";
import {
  MarkdownProperties,
  readMarkdownProperties,
} from "./markdown-properties.js";
import {
  MarkdownCallout,
  MarkdownPre,
  markdownRemarkPlugins,
} from "./markdown-blocks.js";
import { LoadingRegion } from "../ui/loading-region.js";
import { WebLink } from "../ui/web-link.js";

const sampleInspection: Inspection = {
  content:
    "# Project notes\n\nKeep the project context available across your tools.\n\n## Working notes\n\nReview the current approach and the decisions behind it.\n\n- Inspect the existing behavior\n- Keep useful context together\n- Verify the result",
  previous: "Earlier project notes",
  paths: [],
};

export const markdownComponents: Components = {
  aside: MarkdownCallout,
  pre: MarkdownPre,
  li: ({ children, className }) => (
    <li className={className}>
      {className?.includes("task-list-item") ? (
        <label>{children}</label>
      ) : (
        children
      )}
    </li>
  ),
  a: WebLink,
  img: ({ alt }) => (
    <span className="markdown-image-note">
      Image: {alt || "Untitled image"}
    </span>
  ),
  table: ({ children }) => (
    <div
      className="markdown-table"
      role="region"
      aria-label="Markdown table"
      tabIndex={0}
    >
      <table>{children}</table>
    </div>
  ),
};

type ResourceContentProps = {
  inspection: Inspection | null;
  changes: boolean;
  markdown: boolean;
  error?: string;
  onRetry?: () => void;
  errorState?: React.ReactNode;
  tooLarge?: (
    inspection: Extract<Inspection, { tooLarge: true }>,
  ) => React.ReactNode;
};

export function ResourceContent(props: ResourceContentProps) {
  return (
    <LoadingRegion
      id="resource-content"
      label="Loading content…"
      data={props.inspection}
      sample={sampleInspection}
      error={
        props.error && props.errorState ? (
          props.errorState
        ) : props.error ? (
          <div className="content-message" role="alert">
            <p>{props.error}</p>
            {props.onRetry && (
              <Button size="sm" variant="tertiary" onClick={props.onRetry}>
                Retry
              </Button>
            )}
          </div>
        ) : undefined
      }
    >
      {(inspection) => (
        <LoadedResourceContent {...props} inspection={inspection} />
      )}
    </LoadingRegion>
  );
}

function LoadedResourceContent({
  inspection,
  changes,
  markdown,
  tooLarge,
}: ResourceContentProps & { inspection: Inspection }) {
  if (inspection.tooLarge)
    return tooLarge ? (
      tooLarge(inspection)
    ) : (
      <p className="content-message">Too large to show here.</p>
    );
  if (inspection.content === null)
    return (
      <p className="content-message">Binary file. Open it in your editor.</p>
    );
  if (changes) {
    if (inspection.previous === null)
      return (
        <p className="content-message">
          Previous revision is not cached on this Mac.
        </p>
      );
    return (
      <pre className="content" aria-label="File changes">
        {diffLines(inspection.previous, inspection.content).map((part, i) => (
          <span
            key={i}
            className={part.added ? "addition" : part.removed ? "deletion" : ""}
          >
            {part.added || part.removed
              ? (part.value.match(/[^\n]*\n|[^\n]+$/g) ?? []).map(
                  (line, index) => (
                    <span className="block" key={index}>
                      <span
                        className="diff-marker"
                        aria-label={part.added ? "Added" : "Removed"}
                      >
                        {part.added ? "+" : "−"}
                      </span>
                      {line}
                    </span>
                  ),
                )
              : part.value}
          </span>
        ))}
      </pre>
    );
  }
  const content = inspection.content;
  if (!markdown) return <pre className="content">{content}</pre>;
  return <FormattedFileMarkdown content={content} />;
}

export function FormattedFileMarkdown({
  content,
  showProperties = true,
}: {
  content: string;
  showProperties?: boolean;
}) {
  const frontmatter = React.useMemo(
    () => (showProperties ? readMarkdownProperties(content) : null),
    [content, showProperties],
  );
  return (
    <article className="markdown-content" aria-label="Rendered Markdown">
      {frontmatter && <MarkdownProperties rows={frontmatter.rows} />}
      <Markdown
        remarkPlugins={markdownRemarkPlugins}
        components={markdownComponents}
      >
        {frontmatter?.body ?? content}
      </Markdown>
    </article>
  );
}

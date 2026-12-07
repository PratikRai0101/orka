import { useEffect, useId, useRef, useState } from "react";
import {
  useFluidHover,
  useRegisterFluidHoverItem,
} from "../../hooks/use-fluid-hover.js";
import { CollectionSkeleton } from "../library/collection-skeleton.js";
import { Button } from "../ui/button.js";
import { EmptyState } from "../ui/empty-state.js";
import { FluidHoverHighlight } from "../ui/fluid-hover-highlight.js";
import { Icon } from "../ui/icon.js";
import { IconButton } from "../ui/icon-button.js";
import { LoadingRegion } from "../ui/loading-region.js";
import {
  SegmentedControl,
  type SegmentedOption,
} from "../ui/segmented-control.js";
import { useToasts } from "../ui/toasts.js";
import { UpdatedTime } from "../ui/updated-time.js";
import { InboxComposer } from "./inbox-composer.js";
import {
  InboxBackIcon,
  InboxComposeIcon,
  InboxPrivateIcon,
  InboxRefreshIcon,
  InboxTeamIcon,
  InboxTrayIcon,
} from "./inbox-icons.js";
import {
  inboxFailure,
  useInbox,
  useInboxMessage,
  useUpdateInboxMessage,
  type InboxAccount,
  type InboxAction,
  type InboxFilter,
  type InboxMessage,
  type InboxStatus,
} from "./use-inbox.js";
import "./inbox.css";

const filterOptions: SegmentedOption<InboxFilter>[] = [
  { value: "all", label: "All" },
  { value: "open", label: "Open" },
  { value: "claimed", label: "Claimed" },
  { value: "done", label: "Done" },
];
const statusLabel: Record<InboxStatus, string> = {
  open: "Open",
  claimed: "Claimed",
  done: "Done",
};

function MessageScope({ message, id }: { message: InboxMessage; id?: string }) {
  const label = message.projectId
    ? `Team · ${message.projectName ?? "Project"}`
    : "Private Cloud";
  return (
    <span
      id={id}
      className="inbox-scope"
      title={label}
      data-scope={message.projectId ? "team" : "private"}
    >
      <Icon
        icon={message.projectId ? InboxTeamIcon : InboxPrivateIcon}
        size="xs"
      />
      <span>{label}</span>
    </span>
  );
}

function InboxMessageRow({
  message,
  index,
  register,
  now,
  onRead,
}: {
  message: InboxMessage;
  index: number;
  register: ReturnType<typeof useFluidHover>["registerItem"];
  now: Date;
  onRead: (id: string) => void;
}) {
  const label = useId();
  const destination = useId();
  const authorId = useId();
  const senderId = useId();
  const ref = useRef<HTMLButtonElement>(null);
  useRegisterFluidHoverItem(register, index, ref);
  return (
    <li className="inbox-item">
      <button
        ref={ref}
        id={`inbox-message-${message.id}`}
        type="button"
        className="inbox-row"
        aria-labelledby={[
          label,
          destination,
          message.author ? authorId : null,
          senderId,
        ]
          .filter(Boolean)
          .join(" ")}
        onClick={() => onRead(message.id)}
      >
        <span className="inbox-row-content">
          <span className="inbox-row-title" id={label}>
            {message.title}
          </span>
          <span className="inbox-row-preview">{message.preview}</span>
          <span className="inbox-row-source">
            <MessageScope message={message} id={destination} />
            {message.author && (
              <span
                id={authorId}
                className="inbox-row-author"
                title={message.author}
              >
                By <bdi>{message.author}</bdi>
              </span>
            )}
            <span
              id={senderId}
              className="inbox-row-sender"
              title={message.authorName}
            >
              Sent by <bdi>{message.authorName}</bdi>
            </span>
          </span>
        </span>
        <span className="inbox-row-meta">
          <span className="inbox-row-status" data-status={message.status}>
            {statusLabel[message.status]}
          </span>
          <UpdatedTime value={message.createdAt} now={now} label="Sent" />
        </span>
      </button>
    </li>
  );
}

function InboxList({
  messages,
  onRead,
}: {
  messages: InboxMessage[];
  onRead: (id: string) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const hover = useFluidHover(ref, { axis: "y" });
  const now = new Date();
  return (
    <div className="inbox-list" ref={ref} {...hover.handlers}>
      <FluidHoverHighlight hover={hover} className="inbox-highlight" />
      <ul aria-label="Inbox messages">
        {messages.map((message, index) => (
          <InboxMessageRow
            key={message.id}
            message={message}
            index={index}
            register={hover.registerItem}
            now={now}
            onRead={onRead}
          />
        ))}
      </ul>
    </div>
  );
}

function InboxLoading({ title, id }: { title: string; id: string }) {
  return (
    <LoadingRegion
      id={id}
      label={title}
      loading
      skeleton={<CollectionSkeleton />}
    >
      <div />
    </LoadingRegion>
  );
}

function MessageReader({
  account,
  id,
  onBack,
}: {
  account: InboxAccount;
  id: string;
  onBack: () => void;
}) {
  const messageQuery = useInboxMessage(account, id);
  const mutation = useUpdateInboxMessage(account, id);
  const message = messageQuery.data;
  const pending = messageQuery.isFetching && !messageQuery.isFetchedAfterMount;
  const back = useRef<HTMLButtonElement>(null);
  const actions = useRef<HTMLDivElement>(null);
  const status = useRef<HTMLDivElement>(null);
  const restoreActionFocus = useRef(false);
  useEffect(() => back.current?.focus(), []);
  useEffect(() => {
    if (!restoreActionFocus.current || mutation.isPending) return;
    restoreActionFocus.current = false;
    if (document.activeElement !== document.body) return;
    (actions.current?.querySelector("button") ?? status.current)?.focus();
  }, [mutation.isPending]);
  const change = (action: InboxAction) => {
    if (!message || mutation.isPending) return;
    restoreActionFocus.current = Boolean(
      actions.current?.contains(document.activeElement),
    );
    mutation.mutate({ action, expectedRevision: message.revision });
  };
  const gone =
    inboxFailure(messageQuery.error, "unavailable") ||
    inboxFailure(messageQuery.error, "scope_changed");
  return (
    <div className="inbox-content">
      <div className="inbox-toolbar">
        <Button ref={back} size="sm" variant="tertiary" onClick={onBack}>
          <Icon icon={InboxBackIcon} /> Back to Inbox
        </Button>
      </div>
      {pending ? (
        <InboxLoading title="Loading message" id="inbox-message" />
      ) : messageQuery.isError || !message ? (
        <EmptyState
          title={gone ? "Message unavailable" : "Couldn’t load message"}
          description={
            gone ? "It may no longer be shared with you." : undefined
          }
          announce
          actions={
            !gone && (
              <Button size="sm" onClick={() => void messageQuery.refetch()}>
                Try again
              </Button>
            )
          }
        />
      ) : (
        <article className="inbox-reader">
          <div
            ref={status}
            className="inbox-reader-facts"
            role="status"
            tabIndex={-1}
          >
            <MessageScope message={message} />
            <span className="inbox-row-status" data-status={message.status}>
              {statusLabel[message.status]}
            </span>
          </div>
          <h2>{message.title}</h2>
          <p className="inbox-reader-meta">
            {message.author && (
              <span>
                By <bdi>{message.author}</bdi>
              </span>
            )}
            <span>
              Sent by <bdi>{message.authorName}</bdi>
            </span>
            <UpdatedTime
              value={message.createdAt}
              now={new Date()}
              label="Sent"
            />
            {message.status === "claimed" && (
              <span>
                {message.claimedByYou
                  ? "Claimed by you"
                  : `Claimed by ${message.claimedByName ?? "a team member"}`}
              </span>
            )}
          </p>
          <p className="inbox-reader-body">{message.body}</p>
          <div ref={actions} className="inbox-reader-actions">
            {message.status === "open" && (
              <Button
                variant="primary"
                size="sm"
                disabled={mutation.isPending}
                onClick={() => change("claim")}
              >
                Claim message
              </Button>
            )}
            {message.status === "claimed" && message.claimedByYou && (
              <>
                <Button
                  size="sm"
                  disabled={mutation.isPending}
                  onClick={() => change("release")}
                >
                  Release claim
                </Button>
                <Button
                  variant="primary"
                  size="sm"
                  disabled={mutation.isPending}
                  onClick={() => change("complete")}
                >
                  Mark complete
                </Button>
              </>
            )}
          </div>
          {mutation.isError && (
            <p className="inbox-action-error" role="alert">
              {inboxFailure(mutation.error, "conflict")
                ? "This message changed. The latest status is shown above."
                : "Couldn’t update the message. Try again."}
            </p>
          )}
          {message.metadata && Object.keys(message.metadata).length > 0 && (
            <details className="inbox-details">
              <summary>Metadata</summary>
              <pre className="inbox-metadata-json">
                {JSON.stringify(message.metadata, null, 2)}
              </pre>
            </details>
          )}
        </article>
      )}
    </div>
  );
}

export function Inbox({ account }: { account: InboxAccount }) {
  const [filter, setFilter] = useState<InboxFilter>("all");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [composing, setComposing] = useState(false);
  const returnTo = useRef<string | null>(null);
  const refresh = useRef<HTMLButtonElement>(null);
  const query = useInbox(account, filter);
  const destinations = query.data?.pages[0];
  // A message can reappear at a pagination boundary when the status filter changes.
  const messages = Array.from(
    new Map(
      query.data?.pages.flatMap((page) =>
        page.items.map((item) => [item.id, item] as const),
      ),
    ).values(),
  );
  const { notify } = useToasts();
  const pending = query.isFetching && !query.isFetchedAfterMount;
  const unavailable = inboxFailure(query.error, "unsupported");
  const staleAccount = inboxFailure(query.error, "scope_changed");
  useEffect(() => {
    if (!selectedId && returnTo.current) {
      const previous = document.getElementById(
        `inbox-message-${returnTo.current}`,
      );
      (previous ?? refresh.current)?.focus();
      returnTo.current = null;
    }
  }, [selectedId]);
  if (selectedId)
    return (
      <MessageReader
        account={account}
        id={selectedId}
        onBack={() => setSelectedId(null)}
      />
    );
  return (
    <div className="inbox-content">
      <div className="inbox-toolbar">
        <SegmentedControl
          label="Message status"
          className="inbox-status-filter"
          value={filter}
          options={filterOptions}
          onChange={setFilter}
          disabled={unavailable || staleAccount}
        />
        <div className="inbox-toolbar-actions">
          <IconButton
            ref={refresh}
            icon={InboxRefreshIcon}
            size="sm"
            aria-label="Refresh Inbox"
            title="Refresh Inbox"
            disabled={query.isFetching || staleAccount}
            onClick={() => void query.refetch()}
          />
          <Button
            variant="primary"
            size="sm"
            disabled={
              pending ||
              query.isError ||
              !destinations ||
              !(destinations.privateAvailable || destinations.projects.length)
            }
            onClick={() => setComposing(true)}
          >
            <Icon icon={InboxComposeIcon} /> New message
          </Button>
        </div>
      </div>
      {pending ? (
        <InboxLoading title="Loading Inbox" id="inbox-list" />
      ) : query.isError && (!messages.length || unavailable || staleAccount) ? (
        <EmptyState
          title={
            unavailable
              ? "Inbox unavailable on this service"
              : "Couldn’t load Inbox"
          }
          description={
            unavailable ? "Update your Orka service to use Inbox." : undefined
          }
          announce
          actions={
            !staleAccount &&
            !unavailable && (
              <Button size="sm" onClick={() => void query.refetch()}>
                Try again
              </Button>
            )
          }
        />
      ) : messages.length === 0 ? (
        <EmptyState
          icon={InboxTrayIcon}
          title={
            filter === "all"
              ? "No messages yet"
              : `No ${statusLabel[filter].toLowerCase()} messages`
          }
          description={
            filter === "all"
              ? "Send a message to leave a handoff for yourself or your team."
              : undefined
          }
          announce
        />
      ) : (
        <>
          {query.isRefetchError && (
            <p role="alert" className="inbox-action-error">
              Couldn’t refresh Inbox. Try again.
            </p>
          )}
          <InboxList
            messages={messages}
            onRead={(id) => {
              returnTo.current = id;
              setSelectedId(id);
            }}
          />
          {query.hasNextPage && (
            <Button
              size="sm"
              disabled={query.isFetching}
              onClick={() => void query.fetchNextPage()}
            >
              {query.isFetchingNextPage
                ? "Loading…"
                : query.isFetchNextPageError
                  ? "Retry loading messages"
                  : "Load more"}
            </Button>
          )}
        </>
      )}
      {composing && destinations && !staleAccount && (
        <InboxComposer
          account={account}
          destinations={destinations}
          onClose={() => setComposing(false)}
          onSent={() => {
            setComposing(false);
            setFilter("all");
            notify({ title: "Message sent" });
          }}
        />
      )}
    </div>
  );
}

import { useDocumentTitle } from "../../ui/document-title";
import { EntityKindMenuItem } from "../page/EntityKindMenuItem";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Navigate, useNavigate, useParams } from "react-router";
import { FolderIcon, InfoIcon, MoreHorizontalIcon, PaletteIcon, Trash2Icon } from "lucide-react";
import type { TagSnapshot } from "../../core-port/snapshot";
import { findTag, outlineOwnerKey, queryDocument, stringValue } from "../../core-port/snapshot";
import { canonicalEntityName, namedDocuments, wasDeleted } from "../../entities/names";
import { configuredTimezone } from "../../entities/journal";
import { tagPlan } from "../../entities/query-plan";
import { tagGroup } from "../../entities/tag-identity";
import { useI18n } from "../../i18n";
import { graphPath } from "../graphs/routing";
import { LOCAL_REPOSITORY_ID } from "../../repositories/directory";
import { ConfirmDialog, Dialog } from "../../ui/components";
import { Button } from "@/ui/shadcn/button";
import { elementAnchor } from "@/ui/anchored";
import { EditableTitle } from "../shell/EditableTitle";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/ui/shadcn/dropdown-menu";
import { useNotify } from "../notify/context";
import { Outliner } from "../outline/Outliner";
import { DocumentHeader, Tombstone } from "../page/PageView";
import { FavouriteToggle } from "../page/FavouriteToggle";
import { DocumentChrome } from "../shell/document-chrome";
import { PropertyPicker } from "../properties/PropertyPicker";
import { QueryPanel } from "../query/QueryPanel";
import { useSession, useSessionSelector } from "../shell/session-context";
import { TagDefaults } from "./TagDefaults";
import { TagIdentityPicker } from "./TagIdentityPicker";
import { TagMark } from "./TagMark";
import { writeClipboardText } from "@/lib/clipboard";
import { LinkedReferences } from "../references/LinkedReferences";

export function TagView() {
  const { repositoryId = LOCAL_REPOSITORY_ID, graphId = "", tagId = "" } = useParams();
  const state = useSessionSelector(
    (current) => current,
    (left, right) =>
      left.snapshot === right.snapshot &&
      left.readonlyReason === right.readonlyReason &&
      left.status === right.status &&
      left.hydratedOutlines === right.hydratedOutlines,
  );
  const session = useSession();
  const notify = useNotify();
  const { message } = useI18n();
  const tag = findTag(state.snapshot, tagId);
  const load = useCallback<() => void>(() => {
    void session.hydrateOutline({ kind: "tag", id: tagId }).catch((error: unknown) => {
      notify.failure(message("failure.loadTag"), error, {
        label: message("common.retry"),
        run: load,
      });
    });
  }, [message, notify, session, tagId]);

  useEffect(() => {
    if (
      !tag ||
      state.status !== "ready" ||
      state.hydratedOutlines.has(outlineOwnerKey({ kind: "tag", id: tagId }))
    )
      return;
    load();
  }, [load, state.hydratedOutlines, state.status, tag, tagId]);

  if (!tag && state.snapshot.pages.some((page) => page.id === tagId))
    return <Navigate replace to={graphPath(repositoryId, graphId, `p/${tagId}`)} />;
  if (!tag) {
    return (
      <Tombstone
        title={message("tags.missing")}
        detail={message("tags.missingDetail")}
        graphId={graphId}
        actions={
          wasDeleted(state.snapshot, tagId) ? (
            <Button
              data-testid="restore-tag"
              disabled={state.readonlyReason !== null}
              onClick={() =>
                void session
                  .execute({ type: "restore_tag", tag_id: tagId })
                  .catch((error: unknown) => {
                    notify.failure(message("failure.restoreTag"), error);
                  })
              }
            >
              {message("tags.restore")}
            </Button>
          ) : undefined
        }
      />
    );
  }
  return <TagBody key={tag.id} tag={tag} graphId={graphId} />;
}

function TagBody({ tag, graphId }: { tag: TagSnapshot; graphId: string }) {
  const { message } = useI18n();
  const readonly = useSessionSelector((state) => state.readonlyReason !== null);
  const [picker, setPicker] = useState<{ key?: string; anchor: HTMLElement | null } | null>(null);
  const [identityAt, setIdentityAt] = useState<HTMLElement | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const [scrollElement, setScrollElement] = useState<HTMLDivElement | null>(null);
  const notesHeadingId = useId();
  const document = queryDocument(tag.properties);
  const group = tagGroup(tag);

  return (
    <div className="page-scroll" ref={setScrollElement}>
      <article className="page-body tag-body enter-fade-view">
        <DocumentChrome>
          <FavouriteToggle entity={tag} owner={{ kind: "tag", tag_id: tag.id }} />
          <Button
            size="icon"
            disabled={readonly}
            data-testid="tag-customize-trigger"
            aria-label={message("tags.customizeNamed", { name: tag.name })}
            title={message("tags.customizeNamed", { name: tag.name })}
            aria-haspopup="dialog"
            onClick={(event) => setIdentityAt(event.currentTarget)}
          >
            <PaletteIcon aria-hidden />
          </Button>
          <TagMenu
            tag={tag}
            graphId={graphId}
            open={menuOpen}
            onOpenChange={setMenuOpen}
            onCustomize={setIdentityAt}
          />
        </DocumentChrome>
        <DocumentHeader
          name={`#${tag.name}`}
          onContextMenu={(event) => {
            event.preventDefault();
            setMenuOpen(true);
          }}
          caption={
            group && (
              <span className="tag-page-group" data-testid="tag-page-group">
                <FolderIcon aria-hidden />
                {group}
              </span>
            )
          }
        >
          <span className="tag-title-mark">
            <TagMark
              tag={tag}
              size="lg"
              disabled={readonly}
              onOpen={(anchor) => setIdentityAt(anchor)}
            />
          </span>
          <TagTitle tag={tag} />
        </DocumentHeader>
        <TagDefaults
          tag={tag}
          onEdit={readonly ? undefined : (key, anchor) => setPicker({ key, anchor })}
        />
        <QueryPanel
          binding={{
            kind: "managed",
            owner: { kind: "tag", tag_id: tag.id },
            document,
            seedPlan: tagPlan(tag.id),
          }}
          executionKey={JSON.stringify(["tag", tag.id])}
          variant="page"
          label={message("tags.queryFor", { name: tag.name })}
          title={message("tags.content")}
        />
        <section className="tag-notes" data-testid="tag-notes" aria-labelledby={notesHeadingId}>
          <h2 className="document-section-heading" id={notesHeadingId}>
            {message("tags.notes")}
          </h2>
          <Outliner
            owner={{ kind: "tag", id: tag.id }}
            blocks={tag.blocks}
            scrollElement={scrollElement}
          />
        </section>
        <LinkedReferences owner={{ kind: "tag", id: tag.id }} />
      </article>
      {picker && (
        <PropertyPicker
          target={{ owner: { kind: "tag_default", tag_id: tag.id }, bag: tag.defaults }}
          anchor={elementAnchor(picker.anchor)}
          initialKey={picker.key}
          returnFocus={() =>
            picker.anchor?.isConnected
              ? picker.anchor
              : (scrollElement?.querySelector<HTMLElement>('[data-testid="tag-defaults-toggle"]') ??
                null)
          }
          onClose={() => setPicker(null)}
        />
      )}
      {identityAt && (
        <TagIdentityPicker
          tag={tag}
          anchor={elementAnchor(identityAt)}
          onClose={() => setIdentityAt(null)}
        />
      )}
    </div>
  );
}

function TagTitle({ tag }: { tag: TagSnapshot }) {
  const state = useSessionSelector(
    (current) => current,
    (left, right) =>
      left.snapshot === right.snapshot && left.readonlyReason === right.readonlyReason,
  );
  const notify = useNotify();
  const { message } = useI18n();
  useDocumentTitle(tag.name);
  return (
    <EditableTitle
      value={tag.name}
      label={message("tags.name")}
      testId="tag-title"
      className="tag-title-field"
      readonly={state.readonlyReason !== null}
      validate={(next) => {
        const clash = namedDocuments(state.snapshot)
          .filter((entry) => !entry.deleted)
          .find(
            (other) =>
              other.id !== tag.id && canonicalEntityName(other.title) === canonicalEntityName(next),
          );
        if (!clash) return true;
        notify.show({
          tone: "info",
          key: "tag-duplicate",
          title: message("entity.duplicate", { name: next }),
        });
        return false;
      }}
      rename={(name) => ({ type: "rename_tag", tag_id: tag.id, name })}
      onError={(error) => {
        notify.failure(message("failure.renameTag", { name: tag.name }), error);
      }}
    />
  );
}

function TagMenu({
  tag,
  graphId,
  open,
  onOpenChange,
  onCustomize,
}: {
  tag: TagSnapshot;
  graphId: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCustomize: (anchor: HTMLElement) => void;
}) {
  const { repositoryId = LOCAL_REPOSITORY_ID } = useParams();
  const session = useSession();
  const readonly = useSessionSelector((state) => state.readonlyReason !== null);
  const navigate = useNavigate();
  const notify = useNotify();
  const { message } = useI18n();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const [dialog, setDialog] = useState<"info" | "delete" | null>(null);

  return (
    <>
      <DropdownMenu modal={false} open={open} onOpenChange={onOpenChange}>
        <DropdownMenuTrigger asChild>
          <Button
            ref={triggerRef}
            size="icon"
            aria-label={message("tags.actions")}
            data-testid="tag-actions-trigger"
          >
            <MoreHorizontalIcon aria-hidden />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          {!readonly && (
            <>
              <DropdownMenuItem
                data-testid="menu-tag-customize"
                onSelect={() => {
                  const trigger = triggerRef.current;
                  if (trigger) requestAnimationFrame(() => onCustomize(trigger));
                }}
              >
                <PaletteIcon aria-hidden />
                {message("tags.customize")}
              </DropdownMenuItem>
            </>
          )}
          <DropdownMenuItem data-testid="menu-tag-info" onSelect={() => setDialog("info")}>
            <InfoIcon aria-hidden />
            {message("tags.info")}
          </DropdownMenuItem>
          {!readonly && (
            <>
              <EntityKindMenuItem id={tag.id} kind="page" />
              <DropdownMenuSeparator />
              <DropdownMenuItem
                variant="destructive"
                data-testid="tag-delete"
                onSelect={() => setDialog("delete")}
              >
                <Trash2Icon aria-hidden />
                {message("tags.deleteAction")}
              </DropdownMenuItem>
            </>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
      {dialog === "info" && (
        <TagInfoDialog tag={tag} graphId={graphId} onClose={() => setDialog(null)} />
      )}
      {dialog === "delete" && (
        <ConfirmDialog
          title={message("tags.deleteTitle")}
          cancelLabel={message("common.cancel")}
          confirmLabel={message("tags.deleteAction")}
          testId="confirm-delete-tag"
          returnFocus={() => triggerRef.current}
          onClose={() => setDialog(null)}
          onConfirm={async () => {
            await session.execute({ type: "delete_tag", tag_id: tag.id });
            navigate(graphPath(repositoryId, graphId, "tags"));
          }}
          onConfirmError={(error) =>
            notify.failure(message("failure.deleteTag", { name: tag.name }), error)
          }
        >
          {message("tags.deleteConfirm", { name: tag.name })}
        </ConfirmDialog>
      )}
    </>
  );
}

function TagInfoDialog({
  tag,
  graphId,
  onClose,
}: {
  tag: TagSnapshot;
  graphId: string;
  onClose: () => void;
}) {
  const notify = useNotify();
  const { message, formatInstant } = useI18n();
  const created = stringValue(tag.properties, "builtin.created-at");
  const updated = stringValue(tag.properties, "builtin.updated-at");
  const [copied, setCopied] = useState(false);

  return (
    <Dialog title={message("tags.info")} onClose={onClose}>
      <dl className="page-info">
        {created && (
          <>
            <dt>{message("page.created")}</dt>
            <dd>{formatInstant(created, configuredTimezone())}</dd>
          </>
        )}
        {updated && (
          <>
            <dt>{message("page.updated")}</dt>
            <dd>{formatInstant(updated, configuredTimezone())}</dd>
          </>
        )}
        <dt>{message("tags.tagId")}</dt>
        <dd>
          <button
            type="button"
            aria-label={message("tags.copyId")}
            onClick={() => {
              void writeClipboardText(tag.id).then(
                () => setCopied(true),
                (error: unknown) => {
                  notify.failure(message("failure.copyPageId"), error);
                },
              );
            }}
          >
            {copied ? message("common.copied") : tag.id}
          </button>
        </dd>
        <dt>{message("page.graph")}</dt>
        <dd className="mono">{graphId}</dd>
      </dl>
    </Dialog>
  );
}

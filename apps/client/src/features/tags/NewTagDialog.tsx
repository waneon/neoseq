import { useId, useRef, useState } from "react";
import { canonicalEntityName, namedDocuments } from "../../entities/names";
import { Dialog } from "../../ui/components";
import { Button } from "@/ui/shadcn/button";
import { Input } from "@/ui/shadcn/input";
import { useI18n } from "../../i18n";
import { randomUUID } from "@/lib/crypto";
import { useSession, useSessionSelector } from "../shell/session-context";
import { newTagCommands } from "./tag-directory";
import { TagGroupField } from "./TagGroupField";

/**
 * The one place a tag is created. A page that already carries the name becomes
 * the tag rather than a second thing answering to it.
 */
export function NewTagDialog({
  group,
  initialName,
  onCreated,
  onCancel,
  returnFocus,
}: {
  group: string | null;
  initialName: string;
  onCreated: () => void;
  onCancel: () => void;
  returnFocus: () => HTMLElement | null;
}) {
  const session = useSession();
  const { message } = useI18n();
  const [draft, setDraft] = useState(initialName);
  const [groupDraft, setGroupDraft] = useState(group ?? "");
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const pendingRef = useRef(false);
  const nameId = useId();
  const groupId = useId();
  const snapshot = useSessionSelector((state) => state.snapshot);
  const name = draft.trim();
  const duplicate =
    name &&
    snapshot.tags.some((tag) => canonicalEntityName(tag.name) === canonicalEntityName(name));

  const page = namedDocuments(snapshot).find(
    (entry) =>
      !entry.deleted &&
      !entry.journal_date &&
      !snapshot.tags.some((tag) => tag.id === entry.id) &&
      canonicalEntityName(entry.title) === canonicalEntityName(name),
  );
  const create = async () => {
    if (!name || duplicate || pendingRef.current) return;
    pendingRef.current = true;
    setPending(true);
    setFailure(null);
    const commands = newTagCommands({
      tagId: page?.id ?? `t-${randomUUID()}`,
      name,
      convertsPage: page !== undefined,
      group: groupDraft.trim() || null,
      existing: snapshot.tags,
    });
    try {
      await session.execute({ type: "batch", commands });
      onCreated();
    } catch {
      setFailure(message("failure.createEntity", { name }));
      pendingRef.current = false;
      setPending(false);
    }
  };

  return (
    <Dialog
      title={message("tags.new")}
      onClose={onCancel}
      dismissible={!pending}
      returnFocus={returnFocus}
    >
      <form
        className="tag-create-form"
        aria-busy={pending || undefined}
        onSubmit={(event) => {
          event.preventDefault();
          void create();
        }}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing && event.key === "Enter") event.preventDefault();
        }}
      >
        <div className="tag-create-field">
          <label htmlFor={nameId}>{message("tags.name")}</label>
          <Input
            id={nameId}
            autoFocus
            data-testid="new-tag-name"
            placeholder={message("tags.namePlaceholder")}
            value={draft}
            disabled={pending}
            aria-invalid={!!duplicate}
            aria-describedby={duplicate ? `${nameId}-error` : undefined}
            onChange={(event) => {
              setDraft(event.target.value);
              setFailure(null);
            }}
          />
          {duplicate && (
            <p className="field-error" id={`${nameId}-error`} role="status">
              {message("tags.duplicate", { name })}
            </p>
          )}
        </div>
        <div className="tag-create-field">
          <label htmlFor={groupId}>
            {message("tags.group")}
            <span>{message("tags.optional")}</span>
          </label>
          <TagGroupField
            id={groupId}
            testId="new-tag-group"
            value={groupDraft || null}
            disabled={pending}
            onChange={(value) => setGroupDraft(value ?? "")}
          />
        </div>
        {failure && (
          <p className="field-error" role="alert">
            {failure}
          </p>
        )}
        <div className="dialog-actions">
          <Button variant="secondary" disabled={pending} onClick={onCancel}>
            {message("common.cancel")}
          </Button>
          <Button
            type="submit"
            data-testid="new-tag-submit"
            disabled={!name || !!duplicate || pending}
          >
            {message(page ? "entity.convertToTag" : "tags.new")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

// The shared property picker: every owner surface adds, edits, empties, and
// removes properties through it.
//
// The component composes. Its stages and their transitions are `picker-stage`,
// what the catalog offers is `picker-candidates`, what each verb writes and
// whether it may is `picker-writes`, how a write reaches the graph is
// `use-property-commit`, and where focus goes is `use-picker-focus`. Each stage
// presents itself.

import { useMemo, useRef, useState } from "react";
import { ArrowLeftIcon, XIcon } from "lucide-react";
import type { Command, PropertyOwnerRef } from "../../core-port/commands";
import type { PropertyField, PropertyValue } from "../../core-port/snapshot";
import { canUserWrite, validateKey } from "../../entities/properties";
import { todayLocalDate } from "../../entities/journal";
import { isTaskDateKey } from "../../entities/tasks";
import type { Anchor } from "@/ui/anchored";
import { AnchoredPanel } from "@/ui/anchored-panel";
import { useTouch } from "@/ui/input-modality";
import { Button } from "@/ui/shadcn/button";
import { useI18n } from "../../i18n";
import { useSessionSelector } from "../shell/session-context";
import { createQueryCommand } from "../query/commands";
import { NewPropertyForm } from "./NewPropertyForm";
import {
  genericFields,
  propertyCandidates,
  writeTargetOf,
  type Candidate,
} from "./picker-candidates";
import { describeField, describeValue } from "./picker-describe";
import {
  chosenStage,
  initialStage,
  previousStage,
  stageKey,
  typedStage,
  type PickerStage,
} from "./picker-stage";
import {
  cardinalityIn,
  clearMomentCommand,
  ensureFieldCommand,
  fieldOf,
  holdsUnsupported,
  momentWrite,
  newKeyIssue,
  valueCommand,
  valueIssue,
} from "./picker-writes";
import { PropertyCatalog } from "./PropertyCatalog";
import { propertyDisplayName, propertyGlyph, storageKeyForQuery } from "./property-display";
import { validationMessage } from "./property-validation";
import { PropertyValueEditor } from "./PropertyValueEditor";
import { usePropertyCommit } from "./use-property-commit";
import { useRestartFromAnchor, useStageFocus } from "./use-picker-focus";

export interface PropertyTarget {
  owner: PropertyOwnerRef;
  bag: PropertyField[];
}

export function PropertyPicker({
  target,
  anchor,
  initialKey,
  commandPrefix,
  returnFocus,
  onClose,
}: {
  target: PropertyTarget;
  anchor: Anchor;
  initialKey?: string;
  /** A completion-token edit that must commit with the chosen property. */
  commandPrefix?: Command;
  returnFocus?: () => HTMLElement | null;
  onClose: () => void;
}) {
  const state = useSessionSelector(
    (current) => current,
    (left, right) =>
      left.snapshot === right.snapshot && left.readonlyReason === right.readonlyReason,
  );
  const { message, compare } = useI18n();
  const touch = useTouch();
  const readonly = state.readonlyReason !== null;
  const initial = initialKey?.trim() || null;
  const { owner, bag } = target;
  const [stage, setStage] = useState<PickerStage>(() =>
    initialStage(initial, bag, todayLocalDate()),
  );
  const [query, setQuery] = useState("");
  const commit = usePropertyCommit({ commandPrefix, onClose });
  const { committing, close } = commit;
  const panelRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  useStageFocus(stage.kind, { panel: panelRef, search: searchRef, name: nameRef });
  useRestartFromAnchor(anchor, () => {
    if (commit.isSubmitting()) return;
    setStage(initialStage(initial, bag, todayLocalDate()));
    setQuery("");
    commit.reset();
  });

  // One field and one cardinality for the property in hand, read from the whole
  // bag, so what the editor shows and what each verb writes cannot disagree.
  const key = stageKey(stage);
  const writeTarget = writeTargetOf(owner);
  const field = fieldOf(bag, key);
  const cardinality = key === null ? "single" : cardinalityIn(bag, key);
  const writeDisabled =
    readonly || holdsUnsupported(bag, key) || (key !== null && !canUserWrite(key, writeTarget));

  const fields = useMemo(() => genericFields(bag), [bag]);
  const candidates = useMemo(
    () =>
      propertyCandidates({
        bag,
        query,
        writeTarget,
        displayName: (item) => propertyDisplayName(item, message),
        compare,
      }),
    [bag, compare, message, query, writeTarget],
  );
  // Report a bad key only when it is a dead end: while matches are still on
  // screen the query is a search, not a mistake.
  const queryIssue =
    stage.kind === "property" && query.trim() && candidates.length === 0
      ? validateKey(storageKeyForQuery(query))
      : null;

  const back = () => {
    setStage(previousStage);
    commit.reset();
  };

  const write = async (command: Command) => {
    if (await commit.run(command)) close();
  };

  const chooseKey = (candidate: Candidate) => {
    if (commit.isSubmitting()) return;
    if (candidate.key === "builtin.query") {
      if (readonly || owner.kind === "tag_default") return;
      void write(createQueryCommand(owner));
      return;
    }
    setStage(
      chosenStage(
        candidate.key,
        bag,
        propertyDisplayName(candidate.key, message),
        todayLocalDate(),
      ),
    );
  };

  const chooseType = (valueType: Parameters<typeof typedStage>[1]) => {
    if (stage.kind !== "type" || !key || readonly || committing) return;
    const issue = newKeyIssue(key, bag, writeTarget);
    if (issue) {
      commit.fail(
        issue === "taken" ? message("properties.nameTaken") : validationMessage(issue, message),
      );
      return;
    }
    setStage(typedStage(stage, valueType, todayLocalDate()));
    commit.reset();
  };

  /** The value stage's verbs, each refused while the field cannot be written. */
  const valueVerb =
    <Args extends unknown[]>(verb: (key: string, ...args: Args) => void) =>
    (...args: Args) => {
      if (stage.kind !== "value" || writeDisabled) return;
      verb(stage.key, ...args);
    };
  const actions = {
    commit: valueVerb((key, value: PropertyValue) => {
      const issue = valueIssue(key, value, cardinality, writeTarget);
      if (issue) {
        commit.fail(validationMessage(issue, message));
        return;
      }
      void write(valueCommand(owner, key, value, cardinality));
    }),
    ensureEmpty: valueVerb((key) => {
      if (stage.kind !== "value") return;
      void write(ensureFieldCommand(owner, key, stage.valueType, cardinality));
    }),
    removeValue: valueVerb(
      (key, value: PropertyValue) =>
        void write({ type: "remove_repeated_property", owner, key, value }),
    ),
    clearValues: valueVerb((key) => void write({ type: "clear_property_values", owner, key })),
    removeField: valueVerb((key) => void write({ type: "remove_property", owner, key })),
    commitMoment: valueVerb(
      (key, date: string, time: string | null, repeat: string | null | undefined) => {
        if (!isTaskDateKey(key)) return;
        const planned = momentWrite({ owner, bag, key, date, time, repeat, writeTarget });
        if ("issue" in planned) {
          commit.fail(validationMessage(planned.issue, message));
          return;
        }
        void write(planned.command);
      },
    ),
    clearMoment: valueVerb((key) => {
      if (isTaskDateKey(key)) void write(clearMomentCommand(owner, key));
    }),
    createPage: (id: string) =>
      commit.withPrefix(valueCommand(owner, key ?? "", { type: "page", value: id }, cardinality)),
    pageCreated: () => {
      commit.prefixSent();
      close();
    },
    cancel: close,
  };

  const taskMoment = stage.kind === "value" && isTaskDateKey(stage.key);
  const backToCreation = stage.kind === "value" && stage.customName !== undefined;

  return (
    <AnchoredPanel
      anchor={anchor}
      className="property-picker"
      label={message("properties.addOrChange")}
      options={{
        width: taskMoment ? 640 : 400,
        minWidth: 280,
        maxHeight: taskMoment ? 480 : 520,
      }}
      revision={stage.kind}
      testId="property-picker"
      surfaceRef={panelRef}
      dismissOnExternalScroll
      onClose={close}
      returnFocus={returnFocus}
      onEscapeKeyDown={(event) => {
        if (commit.isSubmitting()) {
          event.preventDefault();
          return;
        }
        if (stage.kind === "property") return;
        event.preventDefault();
        back();
      }}
      onFocusOutside={(event) => event.preventDefault()}
    >
      <div className="property-picker-head">
        {stage.kind !== "property" && (
          <Button
            variant="ghost"
            size="icon"
            aria-label={message(backToCreation ? "properties.backToNew" : "properties.back")}
            disabled={committing}
            onClick={back}
          >
            <ArrowLeftIcon data-icon aria-hidden />
          </Button>
        )}
        {stage.kind === "value" && (
          <span className="property-picker-heading-glyph">
            {propertyGlyph(stage.key, stage.valueType)}
          </span>
        )}
        <strong>
          {stage.kind === "property"
            ? message("properties.title")
            : stage.kind === "type"
              ? message("properties.newProperty")
              : propertyDisplayName(stage.key, message)}
        </strong>
        {stage.kind === "value" && !taskMoment && (
          <span className="property-picker-type-label">
            {message(`properties.typeLabel.${stage.valueType}`)}
          </span>
        )}
        <Button
          variant="ghost"
          size="icon"
          aria-label={message("common.close")}
          disabled={committing}
          onClick={close}
        >
          <XIcon data-icon aria-hidden />
        </Button>
      </div>

      {stage.kind === "property" && (
        <PropertyCatalog
          ownerKind={owner.kind}
          query={query}
          onQuery={setQuery}
          candidates={candidates}
          fields={fields}
          describeField={(item) => describeField(item, state.snapshot, message)}
          queryIssue={queryIssue}
          readonly={readonly}
          committing={committing}
          touch={touch}
          searchRef={searchRef}
          onChoose={chooseKey}
          onNew={() => {
            setStage({
              kind: "type",
              name: query.trim() ? propertyDisplayName(storageKeyForQuery(query), message) : "",
            });
            commit.reset();
          }}
        />
      )}

      {stage.kind === "type" && (
        <NewPropertyForm
          name={stage.name}
          nameRef={nameRef}
          disabled={readonly || committing}
          readonly={readonly}
          onName={(name) => {
            setStage({ ...stage, name });
            commit.reset();
          }}
          onType={chooseType}
        />
      )}

      {stage.kind === "value" && (
        <PropertyValueEditor
          propertyKey={stage.key}
          valueType={stage.valueType}
          draft={stage.draft}
          bag={bag}
          field={field}
          cardinality={cardinality}
          writeDisabled={writeDisabled}
          committing={committing}
          describe={(value) => describeValue(value, state.snapshot, message)}
          onDraft={(draft) =>
            setStage((current) => (current.kind === "value" ? { ...current, draft } : current))
          }
          actions={actions}
        />
      )}

      {commit.request.status === "failed" && (
        <p className="field-error" role="alert" data-testid="props-error">
          {commit.request.message}
        </p>
      )}
    </AnchoredPanel>
  );
}

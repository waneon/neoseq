import type { RefObject } from "react";
import { ChevronRightIcon, PlusIcon, SearchIcon } from "lucide-react";
import {
  Autocomplete,
  Header,
  Input as AriaInput,
  ListBox,
  ListBoxItem,
  ListBoxSection,
  SearchField,
  Text,
} from "react-aria-components";
import type { PropertyOwnerRef } from "../../core-port/commands";
import type { PropertyField } from "../../core-port/snapshot";
import { valueTypeOf, type ValidationIssue } from "../../entities/properties";
import { Button } from "@/ui/shadcn/button";
import { Input } from "@/ui/shadcn/input";
import { useI18n, type MessageKey } from "../../i18n";
import {
  candidateDescription,
  candidateGroups,
  unavailableCandidates,
  type Candidate,
  type CandidateGroupId,
} from "./picker-candidates";
import { propertyDisplayName, propertyGlyph } from "./property-display";
import { validationMessage } from "./property-validation";

const EXISTING_LABEL = {
  block: "properties.onBlock",
  page: "properties.onPage",
  tag: "properties.onTag",
  tag_default: "properties.onTag",
} as const satisfies Record<PropertyOwnerRef["kind"], MessageKey>;

/** The picker's first stage: search the owner's and the registry's properties, or start a new one. */
export function PropertyCatalog({
  ownerKind,
  query,
  onQuery,
  candidates,
  fields,
  describeField,
  queryIssue,
  readonly,
  committing,
  touch,
  searchRef,
  onChoose,
  onNew,
}: {
  ownerKind: PropertyOwnerRef["kind"];
  query: string;
  onQuery: (query: string) => void;
  candidates: Candidate[];
  /** The owner's generic fields, previewed beside the properties it already has. */
  fields: PropertyField[];
  describeField: (field: PropertyField) => string;
  queryIssue: ValidationIssue | null;
  readonly: boolean;
  committing: boolean;
  touch: boolean;
  searchRef: RefObject<HTMLInputElement | null>;
  onChoose: (candidate: Candidate) => void;
  onNew: () => void;
}) {
  const { message } = useI18n();
  const label = (id: CandidateGroupId) =>
    message(
      id === "existing"
        ? EXISTING_LABEL[ownerKind]
        : id === "available"
          ? "properties.available"
          : "properties.newProperty",
    );
  const groups = candidateGroups(candidates).map((group) => ({ ...group, label: label(group.id) }));

  return (
    <>
      <div className="property-picker-browser">
        <Autocomplete inputValue={query} onInputChange={onQuery}>
          <SearchField
            className="property-picker-search"
            aria-label={message("properties.propertyKey")}
          >
            <SearchIcon data-icon aria-hidden />
            <AriaInput
              render={(props) => <Input {...props} className="h-9 ps-8" />}
              ref={searchRef}
              autoFocus={!touch}
              placeholder={message("properties.searchPlaceholder")}
            />
          </SearchField>
          <ListBox
            aria-label={message("properties.addOrChange")}
            className="property-picker-list property-picker-catalog"
            items={groups}
            disabledKeys={unavailableCandidates(candidates, { committing, readonly })}
            onAction={(id) => {
              const candidate = candidates.find((item) => item.key === id);
              if (candidate) onChoose(candidate);
            }}
            renderEmptyState={() => (
              <p className="property-picker-empty">{message("properties.noKeys")}</p>
            )}
          >
            {(group) => (
              <ListBoxSection
                id={group.id}
                className="property-picker-section"
                aria-label={group.label}
              >
                {group.id !== "create" && (
                  <Header className="property-picker-section-title">{group.label}</Header>
                )}
                {group.items.map((candidate) => {
                  const field = fields.find((item) => item.key === candidate.key);
                  const description =
                    candidate.existing && field
                      ? describeField(field)
                      : candidateDescription(candidate.key, message);
                  return (
                    <ListBoxItem
                      key={candidate.key}
                      id={candidate.key}
                      textValue={propertyDisplayName(candidate.key, message)}
                      className="property-picker-option property-picker-property"
                      data-existing={candidate.existing || undefined}
                      data-create={candidate.create || undefined}
                    >
                      {candidate.create ? (
                        <PlusIcon data-type-glyph aria-hidden />
                      ) : (
                        propertyGlyph(
                          candidate.key,
                          valueTypeOf(candidate.key) ?? field?.value_type,
                        )
                      )}
                      <span className="property-picker-candidate">
                        <Text slot="label">
                          {candidate.create
                            ? message("properties.createProperty", {
                                key: propertyDisplayName(candidate.key, message),
                              })
                            : propertyDisplayName(candidate.key, message)}
                        </Text>
                        {description && !candidate.existing && (
                          <Text slot="description" className="property-picker-description">
                            {description}
                          </Text>
                        )}
                      </span>
                      {candidate.existing && (
                        <Text
                          slot="description"
                          className="property-picker-preview"
                          title={description}
                        >
                          {description}
                        </Text>
                      )}
                      <ChevronRightIcon className="property-picker-chevron" data-icon aria-hidden />
                    </ListBoxItem>
                  );
                })}
              </ListBoxSection>
            )}
          </ListBox>
        </Autocomplete>
      </div>
      {queryIssue && (
        <p className="field-error" role="alert" data-testid="props-error">
          {validationMessage(queryIssue, message)}
        </p>
      )}
      <div className="property-picker-create-bar">
        <Button
          variant="ghost"
          className="property-picker-create"
          disabled={readonly || committing}
          onClick={onNew}
        >
          <PlusIcon data-icon aria-hidden />
          {message("properties.newProperty")}
        </Button>
        {readonly && (
          <span className="property-picker-readonly">{message("properties.readonly")}</span>
        )}
      </div>
    </>
  );
}

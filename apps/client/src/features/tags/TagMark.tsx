import type { TagSnapshot } from "../../core-port/snapshot";
import { tagColor, tagIcon, type TagColor } from "../../entities/tag-identity";
import { useI18n, type MessageKey } from "../../i18n";

/** The name each of a tag's hues is read out as. */
export const TAG_COLOR_MESSAGE = {
  red: "accent.red",
  orange: "accent.orange",
  green: "accent.green",
  teal: "accent.teal",
  blue: "accent.blue",
  iris: "accent.iris",
  violet: "accent.violet",
  rose: "accent.rose",
} as const satisfies Record<TagColor, MessageKey>;

/**
 * A tag's mark, in its own colour, wherever the tag appears. Given `onOpen` it
 * is also the way into the tag's identity.
 */
export function TagMark({
  tag,
  size = "sm",
  disabled = false,
  onOpen,
}: {
  tag: TagSnapshot;
  size?: "sm" | "lg";
  /** A mark that opens its identity, shown but closed to a reader. */
  disabled?: boolean;
  onOpen?: (anchor: HTMLElement) => void;
}) {
  const { message } = useI18n();
  const icon = tagIcon(tag);
  const body = icon ?? <span className="hash">#</span>;
  const shared = {
    className: "tag-mark",
    "data-hue": tagColor(tag) ?? undefined,
    "data-size": size,
    "data-icon": icon ? "true" : undefined,
    "data-testid": "tag-mark",
  } as const;
  if (!onOpen) {
    return (
      <span {...shared} aria-hidden>
        {body}
      </span>
    );
  }
  return (
    <button
      type="button"
      {...shared}
      aria-label={message("tags.customizeNamed", { name: tag.name })}
      aria-haspopup="dialog"
      disabled={disabled}
      title={message("tags.customizeNamed", { name: tag.name })}
      onClick={(event) => onOpen(event.currentTarget)}
    >
      {body}
    </button>
  );
}

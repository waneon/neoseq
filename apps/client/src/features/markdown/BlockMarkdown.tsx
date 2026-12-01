import {
  memo,
  useId,
  useMemo,
  useRef,
  type FocusEvent,
  type MouseEvent,
  type PointerEvent,
  type ReactNode,
} from "react";
import Markdown, { type Components, type ExtraProps } from "react-markdown";
import { Link, useParams } from "react-router";
import rehypeSanitize from "rehype-sanitize";
import remarkBreaks from "remark-breaks";
import remarkGfm from "remark-gfm";
import { cn } from "../../lib/utils";
import { CodeView } from "../code/CodeView";
import { sourceOffsetFromPoint } from "./caret";
import { markdownSanitizeSchema, markdownUrlTransform } from "./profile";
import type { MarkdownActivationMethod } from "../blocks/editor/activation";
import type { PageReferenceSpan } from "../../core-port/snapshot";
import { graphPath } from "../graphs/routing";
import { LOCAL_REPOSITORY_ID } from "../../repositories/directory";
import { isTouch } from "@/ui/input-modality";
import { isTextEntry } from "@/ui/overlay-focus";

export type MarkdownVariant = "block" | "compact";
export type { MarkdownActivationMethod } from "../blocks/editor/activation";

export interface BlockMarkdownProps {
  markdown: string;
  variant?: MarkdownVariant;
  className?: string;
  pageReferences?: readonly PageReferenceSpan[];
  graphId?: string;
  /**
   * Activates the source editor when non-interactive rendered text is pressed,
   * with the source offset under the pointer, or `undefined` for the end of the
   * block when the projection was reached by keyboard.
   */
  onActivate?: (
    caret: number | undefined,
    anchor: HTMLElement,
    inputMethod: MarkdownActivationMethod,
  ) => void;
}

/** A soft break inside a block is a line the author broke: `remark-breaks`
    keeps it one, and GFM adds the tables, strikethrough, and bare links people
    actually write. Neither plugin can reach graph semantics. */
const remarkPlugins = [remarkGfm, remarkBreaks];

/** The outline's own threshold for "this press became a drag". */
const DRAG_THRESHOLD_PX = 4;

function InertImage({ alt }: { alt?: string }) {
  if (!alt) return null;
  return <span className="markdown-image-alt">{alt}</span>;
}

const PAGE_REFERENCE_HREF = "#neoseq-page:";

type HastNode = NonNullable<ExtraProps["node"]>["children"][number];

function textOf(node: HastNode): string {
  if (node.type === "text") return node.value;
  return "children" in node ? node.children.map(textOf).join("") : "";
}

/** Fenced code reads as a code block; its fence's first word names the language. */
function FencedCode({ node, children }: { node?: ExtraProps["node"]; children?: ReactNode }) {
  const code = node?.children[0];
  if (code?.type !== "element" || code.tagName !== "code") return <pre>{children}</pre>;
  const classes = code.properties.className;
  const language = (Array.isArray(classes) ? classes : [])
    .map(String)
    .find((name) => name.startsWith("language-"))
    ?.slice("language-".length);
  return <CodeView code={textOf(code).replace(/\n$/u, "")} info={language ?? ""} />;
}

function SafeLink({
  href,
  children,
  graphId,
  pageReferencePrefix,
}: {
  href?: string;
  children?: ReactNode;
  graphId?: string;
  pageReferencePrefix?: string;
}) {
  const { repositoryId = LOCAL_REPOSITORY_ID } = useParams();
  if (!href) return <span className="markdown-link-blocked">{children}</span>;
  if (pageReferencePrefix && href.startsWith(pageReferencePrefix) && graphId) {
    let pageId: string;
    try {
      pageId = decodeURIComponent(href.slice(pageReferencePrefix.length));
    } catch {
      return <span className="markdown-link-blocked">{children}</span>;
    }
    return (
      <Link
        className="page-reference"
        to={graphPath(repositoryId, graphId, `p/${pageId}`)}
        onClick={(event) => event.stopPropagation()}
      >
        {children}
      </Link>
    );
  }
  const external = /^https?:\/\//iu.test(href);
  return (
    <a
      href={href}
      target={external ? "_blank" : undefined}
      rel={external ? "noopener noreferrer" : undefined}
      onClick={(event) => event.stopPropagation()}
    >
      {children}
    </a>
  );
}

const blockComponents: Components = {
  h1: ({ children }) => (
    <h2 className="markdown-heading" data-level="1">
      {children}
    </h2>
  ),
  h2: ({ children }) => (
    <h3 className="markdown-heading" data-level="2">
      {children}
    </h3>
  ),
  h3: ({ children }) => (
    <h4 className="markdown-heading" data-level="3">
      {children}
    </h4>
  ),
  h4: ({ children }) => (
    <h5 className="markdown-heading" data-level="4">
      {children}
    </h5>
  ),
  h5: ({ children }) => (
    <h6 className="markdown-heading" data-level="5">
      {children}
    </h6>
  ),
  h6: ({ children }) => (
    <h6 className="markdown-heading" data-level="6">
      {children}
    </h6>
  ),
  // A table is the one construct that can outgrow the measure, so it scrolls
  // inside the block instead of widening the outline.
  table: ({ children }) => (
    <div className="markdown-table-wrap">
      <table>{children}</table>
    </div>
  ),
  pre: FencedCode,
  a: ({ href, children }) => <SafeLink href={href}>{children}</SafeLink>,
  img: ({ alt }) => <InertImage alt={alt} />,
};

/**
 * Query cells use a phrasing-only projection, so block constructs cannot create
 * a second line inside a one-line row. Links retain the same navigation as the
 * outline; edit and open controls live outside the rendered content.
 */
const compactComponents: Components = {
  p: ({ children }) => <span className="markdown-compact-paragraph">{children}</span>,
  h1: ({ children }) => <strong className="markdown-compact-heading">{children}</strong>,
  h2: ({ children }) => <strong className="markdown-compact-heading">{children}</strong>,
  h3: ({ children }) => <strong className="markdown-compact-heading">{children}</strong>,
  h4: ({ children }) => <strong className="markdown-compact-heading">{children}</strong>,
  h5: ({ children }) => <strong className="markdown-compact-heading">{children}</strong>,
  h6: ({ children }) => <strong className="markdown-compact-heading">{children}</strong>,
  blockquote: ({ children }) => <span className="markdown-compact-quote">{children}</span>,
  ul: ({ children }) => (
    <span className="markdown-compact-list" data-kind="unordered">
      {children}
    </span>
  ),
  ol: ({ children }) => (
    <span className="markdown-compact-list" data-kind="ordered">
      {children}
    </span>
  ),
  li: ({ children }) => <span className="markdown-compact-list-item">{children}</span>,
  pre: ({ children }) => <span className="markdown-compact-pre">{children}</span>,
  table: ({ children }) => <span className="markdown-compact-table">{children}</span>,
  thead: ({ children }) => <span className="markdown-compact-row-group">{children}</span>,
  tbody: ({ children }) => <span className="markdown-compact-row-group">{children}</span>,
  tr: ({ children }) => <span className="markdown-compact-row">{children}</span>,
  th: ({ children }) => <span className="markdown-compact-cell">{children}</span>,
  td: ({ children }) => <span className="markdown-compact-cell">{children}</span>,
  hr: () => (
    <span className="markdown-compact-break" aria-hidden>
      {" "}
      · · ·{" "}
    </span>
  ),
  br: () => <span> </span>,
  input: ({ checked }) => (
    <span className="markdown-compact-task" data-checked={checked ?? false} />
  ),
  img: ({ alt }) => <InertImage alt={alt} />,
};

function BlockMarkdownView({
  markdown,
  variant = "block",
  className,
  pageReferences = [],
  graphId,
  onActivate,
}: BlockMarkdownProps) {
  const compact = variant === "compact";
  const pageReferencePrefix = `${PAGE_REFERENCE_HREF}${encodeURIComponent(useId())}:`;
  const pressOrigin = useRef<{ x: number; y: number } | null>(null);
  const pointerFocus = useRef(false);
  const pressClearsSelection = useRef(false);

  const beginPress = (event: PointerEvent<HTMLElement>) => {
    pointerFocus.current = true;
    pressOrigin.current = { x: event.clientX, y: event.clientY };
    // A tap that dismisses a text selection has collapsed it by the time its
    // click arrives, so the selection is read as the press begins.
    pressClearsSelection.current = !(window.getSelection()?.isCollapsed ?? true);
    // Moving from one block's editor to this one: on touch, focus passing
    // through the projection would put the keyboard away only to raise it
    // again. It stays in the field until the click hands it on.
    if (event.pointerType === "touch" && isTouch() && isTextEntry(document.activeElement)) {
      event.preventDefault();
    }
  };

  const endPress = () => {
    pointerFocus.current = false;
  };

  const cancelPress = () => {
    pointerFocus.current = false;
    pressOrigin.current = null;
  };

  const activate = (event: MouseEvent<HTMLElement>) => {
    if (!onActivate || event.defaultPrevented || event.button !== 0) return;
    const target = event.target;
    // A blocked link and an inert image still look like content to press; a
    // press on them is not a request to edit around them.
    if (
      target instanceof Element &&
      target.closest("a, button, input, .markdown-image-alt, .markdown-link-blocked")
    ) {
      return;
    }
    if (pressClearsSelection.current) {
      pressClearsSelection.current = false;
      return;
    }
    // A press that travelled was a drag, and in this outline a drag over quiet
    // writing surface already means something: a text selection, or the block
    // range selection that crossing a row starts. Either way it is not a
    // request to open the editor, and opening one would undo it.
    const origin = pressOrigin.current;
    pressOrigin.current = null;
    if (
      origin &&
      Math.abs(event.clientX - origin.x) + Math.abs(event.clientY - origin.y) >= DRAG_THRESHOLD_PX
    ) {
      return;
    }
    const selection = window.getSelection();
    if (selection && !selection.isCollapsed) return;
    const caret = sourceOffsetFromPoint(
      event.currentTarget,
      event.clientX,
      event.clientY,
      markdown,
    );
    onActivate(caret ?? undefined, event.currentTarget, "pointer");
  };

  // An editable projection stands in for the textarea, so it has to stand in
  // for its tab stop too — otherwise a page of rendered blocks has none. A
  // pointer press is left to `activate`, which knows where the caret belongs.
  // Compact query projections use the same hand-off when they are editable;
  // read-only Markdown keeps its ordinary link tab stops.
  const handOver = (event: FocusEvent<HTMLElement>) => {
    if (!onActivate || event.target !== event.currentTarget) return;
    // Pointer focus happens between pointerdown and click. Waiting for click is
    // what preserves its source offset and distinguishes a click from a drag;
    // handing over here would unmount the projection before that click arrives.
    if (pointerFocus.current) return;
    if (!event.currentTarget.matches(":focus-visible")) return;
    onActivate(undefined, event.currentTarget, "keyboard");
  };

  const Root = compact ? "span" : "div";
  const renderedMarkdown = projectPageReferences(markdown, pageReferences, pageReferencePrefix);
  // Renderer functions are React component types. Recreating them during an
  // unrelated focus update replaces links between pointerdown and click.
  const components = useMemo<Components>(
    () => ({
      ...(compact ? compactComponents : blockComponents),
      a: ({ href, children }) => (
        <SafeLink href={href} graphId={graphId} pageReferencePrefix={pageReferencePrefix}>
          {children}
        </SafeLink>
      ),
    }),
    [compact, graphId, pageReferencePrefix],
  );

  return (
    <Root
      className={cn("block-markdown", className)}
      data-variant={variant}
      data-testid="block-markdown"
      dir="auto"
      tabIndex={!onActivate ? undefined : 0}
      onPointerDown={!onActivate ? undefined : beginPress}
      onPointerUp={!onActivate ? undefined : endPress}
      onPointerLeave={!onActivate ? undefined : endPress}
      onPointerCancel={!onActivate ? undefined : cancelPress}
      onClick={activate}
      onFocus={!onActivate ? undefined : handOver}
    >
      <Markdown
        components={components}
        remarkPlugins={remarkPlugins}
        rehypePlugins={[[rehypeSanitize, markdownSanitizeSchema]]}
        skipHtml
        urlTransform={markdownUrlTransform}
      >
        {renderedMarkdown}
      </Markdown>
    </Root>
  );
}

export const BlockMarkdown = memo(BlockMarkdownView);

function projectPageReferences(
  markdown: string,
  references: readonly PageReferenceSpan[],
  pageReferencePrefix: string,
): string {
  if (references.length === 0) return markdown;
  const points = Array.from(markdown);
  const ordered = [...references].sort((left, right) => right.start - left.start);
  for (const reference of ordered) {
    const source = points.slice(reference.start, reference.end).join("");
    const label = source.replace(/[\\[\]]/gu, "\\$&");
    const link = `[${label}](${pageReferencePrefix}${encodeURIComponent(reference.page_id)})`;
    points.splice(reference.start, reference.end - reference.start, ...Array.from(link));
  }
  return points.join("");
}

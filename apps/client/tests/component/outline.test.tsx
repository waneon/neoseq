// Outline keyboard mapping and IME safety on the virtualized tree.

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { MemoryRouter } from "react-router";
import { useState, type ReactElement } from "react";
import { PageView } from "../../src/features/page/PageView";
import { Dialog } from "../../src/ui/components";
import { findPage } from "../../src/core-port/snapshot";
import { CorePortFailure } from "../../src/core-port/port";
import { resetAppSettingsCache, setEditorKeymap } from "../../src/entities/settings";
import { openWasmSession } from "./wasm-test-port";
import { Outliner } from "../../src/features/outline/Outliner";
import { SessionContext } from "../../src/features/shell/session-context";
import { HistoryProvider } from "../../src/features/history/context";
import { NotifyProvider } from "../../src/features/notify/context";
import { LocaleProvider } from "../../src/i18n";
import { GRAPH_ID, mountAt, openBlockMenu, TestCommandProvider } from "./harness";

async function mountOutline(markdowns: string[] = ["alpha"], custom?: ReactElement) {
  const harness = await mountAt(`/g/${GRAPH_ID}/p/home`, custom);
  const { session } = harness;
  await harness.settle(async () => {
    await session.execute({ type: "ensure_page", page_id: "home", title: "Home" });
    for (const [index, markdown] of markdowns.entries()) {
      await session.execute({
        type: "insert_block",
        owner: { kind: "page", id: "home" },
        parent: null,
        index,
        markdown,
      });
    }
  });
  await waitFor(() =>
    expect(screen.queryAllByLabelText("Block text")).toHaveLength(markdowns.length),
  );
  return harness;
}

/** Lets the one deferred frame `releaseFocus` waits for actually run. */
async function settleFrame(): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
  });
}

function waitForPendingRowsToSettle(): Promise<void> {
  if (!document.querySelector('[data-block-id^="provisional:"]')) return Promise.resolve();
  return new Promise((resolve) => {
    const observer = new MutationObserver(() => {
      if (document.querySelector('[data-block-id^="provisional:"]')) return;
      observer.disconnect();
      resolve();
    });
    // A created row keeps its element and changes only the id it carries.
    observer.observe(document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["data-block-id"],
    });
  });
}

describe("outliner keyboard commands", () => {
  it("keeps rejected input and stops history until the shared target can save", async () => {
    const { session, port, settle } = await mountOutline();
    const user = userEvent.setup();
    const input = (await screen.findAllByLabelText("Block text"))[0];
    let rejected!: () => void;
    const rejection = new Promise<void>((resolve) => {
      rejected = resolve;
    });
    port.beforeExecute = async (command) => {
      if (command.type === "splice_block_content" || command.type === "splice_block_contents") {
        rejected();
        throw new Error("Rejected edit");
      }
    };
    await user.click(input);
    await settle(async () => {
      fireEvent.change(input, { target: { value: "alpha tail" } });
      fireEvent.keyDown(input, { key: "z", metaKey: true });
      await rejection;
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    expect(input).toHaveValue("alpha tail");
    expect(findPage(session.getState().snapshot, "home")!.blocks).toHaveLength(1);
    port.beforeExecute = null;
    await settle(async () => {
      const revision = session.getState().revision;
      const restored = new Promise<void>((resolve) => {
        const unsubscribe = session.subscribe(() => {
          if (
            session.getState().revision <= revision ||
            findPage(session.getState().snapshot, "home")!.blocks[0].markdown !== "alpha"
          )
            return;
          unsubscribe();
          resolve();
        });
      });
      fireEvent.keyDown(input, { key: "z", metaKey: true });
      await restored;
      // The content session settles the draft and reveal after core publication.
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    await waitFor(() => expect(input).toHaveValue("alpha"));
  });

  it("leaves completion open when Escape closes a dialog above the editor", async () => {
    let openHelp!: () => void;
    function PageWithHelp() {
      const [open, setOpen] = useState(false);
      openHelp = () => setOpen(true);
      return (
        <>
          <PageView />
          {open && (
            <Dialog title="Editor help" onClose={() => setOpen(false)}>
              <button type="button">Continue editing</button>
            </Dialog>
          )}
        </>
      );
    }
    const harness = await mountOutline([""], <PageWithHelp />);
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text");
    await user.click(textarea);
    await user.type(textarea, "/");
    expect(await screen.findByTestId("slash-menu")).toBeInTheDocument();
    await harness.settle(async () => {
      fireEvent.blur(textarea);
      await harness.session.executePrepared(() => null);
    });
    await waitFor(() =>
      expect(findPage(harness.session.getState().snapshot, "home")?.blocks[0].markdown).toBe("/"),
    );

    // A global keyboard command may put a modal above a completion without
    // the outside pointer gesture that would have dismissed the completion.
    await harness.settle(openHelp);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Continue editing" })).toHaveFocus(),
    );
    await user.keyboard("{Escape}");

    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await waitFor(() => expect(textarea).toHaveFocus());
    expect(screen.getByTestId("slash-menu")).toBeInTheDocument();
    expect(textarea).toHaveValue("/");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByTestId("slash-menu")).not.toBeInTheDocument());
    await settleFrame();
  });

  it("enters Insert on the press, not on the click a paint later", async () => {
    setEditorKeymap("vim");
    try {
      await mountOutline(["alpha", "beta"]);
      const [first, second] = screen.getAllByLabelText("Block text") as HTMLTextAreaElement[];

      // A focus no press caused keeps the mode it found: this is how `j`, undo,
      // and a revealed history target arrive.
      await act(async () => {
        fireEvent.focus(second);
      });
      expect(second).toHaveAttribute("data-vim-mode", "normal");

      // A press is going to write. The browser hands that entrance over as a
      // bare `focus` and the `click` that would say a pointer caused it is one
      // paint later — which is one frame of the Normal-mode block caret sitting
      // in a line the reader is already typing into.
      await act(async () => {
        fireEvent.pointerDown(first);
        fireEvent.focus(first);
      });
      expect(first).toHaveAttribute("data-vim-mode", "insert");
    } finally {
      localStorage.clear();
      resetAppSettingsCache();
    }
  });

  it("uses one Vim session across block motion and structural edits", async () => {
    setEditorKeymap("vim");
    try {
      const { session } = await mountOutline(["one two", "middle", "second"]);
      const user = userEvent.setup();
      const first = screen.getAllByLabelText("Block text")[0] as HTMLTextAreaElement;
      await user.click(first);
      first.setSelectionRange(0, 0);

      expect(first).not.toHaveAttribute("readonly");
      expect(first).toHaveAttribute("data-vim-mode", "insert");
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("INSERT");
      await user.keyboard("{Escape}");
      expect(first).toHaveAttribute("data-vim-mode", "normal");
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("NORMAL");
      await user.keyboard("w");
      expect([first.selectionStart, first.selectionEnd]).toEqual([4, 4]);

      await user.keyboard("i");
      await waitFor(() => expect(first).toHaveAttribute("data-vim-mode", "insert"));
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("INSERT");
      await user.keyboard("big ");
      await user.keyboard("{Escape}");
      await waitFor(() => expect(first).toHaveAttribute("data-vim-mode", "normal"));
      await user.keyboard("0dw");
      expect(first).toHaveValue("big two");

      await act(async () => {
        fireEvent.keyDown(first, { key: "j" });
        await Promise.resolve();
      });
      const middle = screen.getAllByLabelText("Block text")[1] as HTMLTextAreaElement;
      await waitFor(() => expect(middle).toHaveFocus());
      expect(middle).toHaveAttribute("data-vim-mode", "normal");

      await user.keyboard(">>");
      await waitFor(() => {
        expect(screen.getAllByRole("treeitem")[1]).toHaveAttribute("aria-level", "2");
      });

      await user.keyboard("dd");
      await waitFor(() => {
        const page = findPage(session.getState().snapshot, "home");
        expect(page?.blocks[0].children).toHaveLength(0);
      });
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("NORMAL");

      await user.keyboard("u");
      await waitFor(() => {
        const page = findPage(session.getState().snapshot, "home");
        expect(page?.blocks[0].children[0]?.markdown).toBe("middle");
      });
    } finally {
      localStorage.clear();
      resetAppSettingsCache();
    }
  });

  it("carries word motions and one undoable operator across block text", async () => {
    setEditorKeymap("vim");
    try {
      const { session } = await mountOutline(["one tail", "next words", "last"]);
      const user = userEvent.setup();
      const inputs = screen.getAllByLabelText("Block text") as HTMLTextAreaElement[];
      await user.click(inputs[0]);
      await user.keyboard("{Escape}");
      inputs[0].setSelectionRange(4, 4);

      await user.keyboard("2w");
      await waitFor(() => expect(inputs[1]).toHaveFocus());
      expect([inputs[1].selectionStart, inputs[1].selectionEnd]).toEqual([5, 5]);

      inputs[1].setSelectionRange(0, 0);
      await user.keyboard("b");
      await waitFor(() => expect(inputs[0]).toHaveFocus());
      expect([inputs[0].selectionStart, inputs[0].selectionEnd]).toEqual([4, 4]);

      inputs[0].setSelectionRange(7, 7);
      await user.keyboard("e");
      await waitFor(() => expect(inputs[1]).toHaveFocus());
      expect([inputs[1].selectionStart, inputs[1].selectionEnd]).toEqual([3, 3]);

      await user.click(inputs[0]);
      await user.keyboard("{Escape}");
      inputs[0].setSelectionRange(4, 4);
      await user.keyboard("d2w");
      await waitFor(() => {
        const page = findPage(session.getState().snapshot, "home");
        expect(page?.blocks.map((block) => block.markdown)).toEqual(["one ", "words", "last"]);
      });
      expect(findPage(session.getState().snapshot, "home")?.blocks).toHaveLength(3);

      await user.keyboard("u");
      await waitFor(() => {
        const page = findPage(session.getState().snapshot, "home");
        expect(page?.blocks.map((block) => block.markdown)).toEqual([
          "one tail",
          "next words",
          "last",
        ]);
      });

      const restored = screen.getAllByLabelText("Block text") as HTMLTextAreaElement[];
      await user.click(restored[1]);
      await user.keyboard("{Escape}");
      restored[1].setSelectionRange(1, 1);
      await user.keyboard("ciwfresh{Escape}");
      await waitFor(() => {
        const page = findPage(session.getState().snapshot, "home");
        expect(page?.blocks.map((block) => block.markdown)).toEqual([
          "one tail",
          "fresh words",
          "last",
        ]);
      });
      expect(findPage(session.getState().snapshot, "home")?.blocks).toHaveLength(3);
    } finally {
      localStorage.clear();
      resetAppSettingsCache();
    }
  });

  it("extends Visual Line across visible blocks and restores the caret at its head", async () => {
    setEditorKeymap("vim");
    try {
      await mountOutline(["one", "two", "three", "four"]);
      const user = userEvent.setup();
      const first = screen.getAllByLabelText("Block text")[0] as HTMLTextAreaElement;
      await user.click(first);
      await user.keyboard("{Escape}");
      first.setSelectionRange(2, 2);

      await user.keyboard("V");
      await waitFor(() => expect(screen.getByRole("tree")).toHaveFocus());
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("VISUAL LINE");
      expect(screen.getAllByRole("treeitem").map((row) => row.dataset.selected)).toEqual([
        "true",
        "false",
        "false",
        "false",
      ]);

      await user.keyboard("2j");
      expect(screen.getAllByRole("treeitem").map((row) => row.dataset.selected)).toEqual([
        "true",
        "true",
        "true",
        "false",
      ]);
      await user.keyboard("k");
      expect(screen.getAllByRole("treeitem").map((row) => row.dataset.selected)).toEqual([
        "true",
        "true",
        "false",
        "false",
      ]);
      await user.keyboard("G");
      expect(screen.getAllByRole("treeitem").every((row) => row.dataset.selected === "true")).toBe(
        true,
      );
      await user.keyboard("gg");
      expect(screen.getAllByRole("treeitem").map((row) => row.dataset.selected)).toEqual([
        "true",
        "false",
        "false",
        "false",
      ]);
      await user.keyboard("G");
      await user.keyboard("V");

      const fourth = screen.getAllByLabelText("Block text")[3] as HTMLTextAreaElement;
      await waitFor(() => expect(fourth).toHaveFocus());
      expect(fourth).toHaveAttribute("data-vim-mode", "normal");
      expect([fourth.selectionStart, fourth.selectionEnd]).toEqual([2, 2]);
      expect(screen.getAllByRole("treeitem").every((row) => row.dataset.selected === "false")).toBe(
        true,
      );
    } finally {
      localStorage.clear();
      resetAppSettingsCache();
    }
  });

  it("moves Visual Line past descendants already covered by the selection", async () => {
    setEditorKeymap("vim");
    try {
      const { session } = await mountOutline(["A", "D"]);
      const page = findPage(session.getState().snapshot, "home")!;
      const child = await session.execute({
        type: "insert_block",
        owner: { kind: "page", id: "home" },
        parent: page.blocks[0].id,
        index: 0,
        markdown: "B",
      });
      await session.execute({
        type: "insert_block",
        owner: { kind: "page", id: "home" },
        parent: child.created_block,
        index: 0,
        markdown: "C",
      });
      await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(4));

      const user = userEvent.setup();
      const first = screen.getAllByLabelText("Block text")[0] as HTMLTextAreaElement;
      await user.click(first);
      await user.keyboard("{Escape}V");
      expect(screen.getAllByRole("treeitem").map((row) => row.dataset.selected)).toEqual([
        "true",
        "true",
        "true",
        "false",
      ]);

      await user.keyboard("j");
      expect(screen.getAllByRole("treeitem").every((row) => row.dataset.selected === "true")).toBe(
        true,
      );

      await user.keyboard("kV");
      await waitFor(() => expect(first).toHaveFocus());
      expect(screen.getAllByRole("treeitem").map((row) => row.dataset.selected)).toEqual([
        "false",
        "false",
        "false",
        "false",
      ]);
    } finally {
      localStorage.clear();
      resetAppSettingsCache();
    }
  });

  it("leaves Visual Line through pointer editing and structural actions", async () => {
    setEditorKeymap("vim");
    try {
      const { session } = await mountOutline(["root", "two", "three", "tail"]);
      const user = userEvent.setup();
      const inputs = screen.getAllByLabelText("Block text") as HTMLTextAreaElement[];
      await user.click(inputs[1]);
      await user.keyboard("{Escape}Vj");
      expect(screen.getAllByRole("treeitem")[1]).toHaveAttribute("data-selected", "true");
      expect(screen.getAllByRole("treeitem")[2]).toHaveAttribute("data-selected", "true");

      await user.click(inputs[3]);
      expect(inputs[3]).toHaveAttribute("data-vim-mode", "insert");
      expect(screen.getAllByRole("treeitem").every((row) => row.dataset.selected === "false")).toBe(
        true,
      );

      await user.click(inputs[1]);
      await user.keyboard("{Escape}Vj>");
      await waitFor(() => {
        expect(screen.getAllByRole("treeitem")[1]).toHaveAttribute("aria-level", "2");
        expect(screen.getAllByRole("treeitem")[2]).toHaveAttribute("aria-level", "2");
      });
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("NORMAL");

      await user.keyboard("Vk");
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("VISUAL LINE");
      await user.keyboard("d");
      await waitFor(() => {
        const page = findPage(session.getState().snapshot, "home");
        expect(page?.blocks.map((block) => block.markdown)).toEqual(["root", "tail"]);
        expect(page?.blocks[0].children).toHaveLength(0);
      });
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("NORMAL");
    } finally {
      localStorage.clear();
      resetAppSettingsCache();
    }
  });

  it("keeps IME input behind the Vim mode boundary", async () => {
    setEditorKeymap("vim");
    try {
      await mountOutline(["한"]);
      const user = userEvent.setup();
      const textarea = screen.getByLabelText("Block text") as HTMLTextAreaElement;
      await user.click(textarea);
      await user.keyboard("{Escape}");

      // A few browser/IME combinations deliver a non-cancelable composition
      // input even when beforeinput was rejected. Normal mode restores the
      // DOM value before React can turn it into a graph edit.
      fireEvent.compositionStart(textarea);
      textarea.dispatchEvent(
        new InputEvent("beforeinput", {
          bubbles: true,
          cancelable: false,
          data: "글",
          inputType: "insertCompositionText",
          isComposing: true,
        }),
      );
      textarea.setRangeText("글", 1, 1, "end");
      textarea.dispatchEvent(
        new InputEvent("input", {
          bubbles: true,
          data: "글",
          inputType: "insertCompositionText",
          isComposing: true,
        }),
      );
      fireEvent.compositionEnd(textarea, { data: "글" });
      expect(textarea).toHaveValue("한");

      await user.keyboard("i");
      fireEvent.compositionStart(textarea);
      fireEvent.keyDown(textarea, { key: "Escape", isComposing: true, keyCode: 229 });
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("INSERT");
      fireEvent.compositionEnd(textarea);
      await user.keyboard("{Escape}");
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("NORMAL");
    } finally {
      localStorage.clear();
      resetAppSettingsCache();
    }
  });

  it("opens outline units into Vim Insert mode", async () => {
    setEditorKeymap("vim");
    try {
      const { session } = await mountOutline(["anchor"]);
      const user = userEvent.setup();
      await user.click(screen.getByLabelText("Block text"));
      await user.keyboard("{Escape}");

      await user.keyboard("o");
      await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(2));
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("INSERT");
      await user.keyboard("below{Escape}");

      await user.keyboard("O");
      await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(3));
      await user.keyboard("between{Escape}");

      await waitFor(() => {
        const page = findPage(session.getState().snapshot, "home");
        expect(page?.blocks.map((block) => block.markdown)).toEqual(["anchor", "between", "below"]);
      });
    } finally {
      localStorage.clear();
      resetAppSettingsCache();
    }
  });

  it("enters Vim Insert mode for every pointer-driven block creation", async () => {
    setEditorKeymap("vim");
    try {
      const { settle } = await mountOutline([]);
      const user = userEvent.setup();

      await settle(() => fireEvent.click(screen.getByTestId("outline-start")));
      await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(1));
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("INSERT");

      await user.keyboard("{Escape}");
      await settle(() => fireEvent.click(screen.getByTestId("outline-append")));
      await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(2));
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("INSERT");

      await user.keyboard("{Escape}");
      await openBlockMenu(0);
      await settle(() =>
        fireEvent.click(screen.getByRole("menuitem", { name: "Add child block" })),
      );
      await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(3));
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("INSERT");
    } finally {
      localStorage.clear();
      resetAppSettingsCache();
    }
  });

  it("enters Vim Insert mode when a pointer opens rendered Markdown", async () => {
    setEditorKeymap("vim");
    try {
      await mountOutline(["Read **bold** text"]);
      const user = userEvent.setup();

      await user.click(screen.getByTestId("block-markdown"));

      expect(screen.getByLabelText("Block text")).toHaveFocus();
      expect(screen.getByTestId("vim-mode-indicator")).toHaveTextContent("INSERT");
    } finally {
      localStorage.clear();
      resetAppSettingsCache();
    }
  });

  it.each(["next line", "**next line**"])(
    "keeps an outgoing source visible until a press on %s completes",
    async (next) => {
      await mountOutline([`[foo](${"long".repeat(80)})`, next]);
      const user = userEvent.setup();
      const [source, destination] = screen.getAllByLabelText("Block text");
      await user.click(screen.getAllByTestId("block-markdown")[0]);
      expect(source).toHaveFocus();

      const target = next.startsWith("**") ? screen.getByTestId("block-markdown") : destination;
      fireEvent.pointerDown(target, { button: 0, clientX: 50, clientY: 100 });
      act(() => target.focus());
      // A slow press permits blur's deferred check to run before pointerup.
      await settleFrame();
      expect(source).not.toHaveAttribute("hidden");
      fireEvent.pointerUp(target, { button: 0, clientX: 50, clientY: 100 });
      fireEvent.click(target, { button: 0, clientX: 50, clientY: 100 });
      await waitFor(() => expect(destination).toHaveFocus());
      expect(source).toHaveAttribute("hidden");
    },
  );

  it("shows Markdown at rest and restores the source editor on activation", async () => {
    await mountOutline(["Read **bold** text", "plain"]);
    const user = userEvent.setup();
    const [markdownSource, plainSource] = screen.getAllByLabelText("Block text");

    expect(markdownSource).toHaveAttribute("hidden");
    expect(screen.getByText("bold").tagName).toBe("STRONG");

    await user.click(screen.getByTestId("block-markdown"));
    expect(markdownSource).not.toHaveAttribute("hidden");
    expect(markdownSource).toHaveFocus();
    expect(markdownSource).toHaveValue("Read **bold** text");

    await user.click(plainSource);
    await waitFor(() => expect(markdownSource).toHaveAttribute("hidden"));
    expect(screen.getByText("bold").tagName).toBe("STRONG");

    // The browser's dictionary has no entry for a page name or a property key.
    expect(markdownSource).toHaveAttribute("spellcheck", "false");
  });

  it("returns to the projection when focus leaves the row, but not for an overlay", async () => {
    await mountOutline(["Read **bold** text"]);
    const user = userEvent.setup();
    const source = screen.getByLabelText("Block text");

    await user.click(screen.getByTestId("block-markdown"));
    expect(source).not.toHaveAttribute("hidden");

    // The block's own menu takes focus out of the textarea and gives it straight
    // back, so the editor has to stay open underneath it — otherwise choosing
    // `Properties` re-rendered the row out from under the menu that was opening.
    await openBlockMenu(0);
    await settleFrame();
    expect(source).not.toHaveAttribute("hidden");
    await user.keyboard("{Escape}");
    await settleFrame();

    // A press on the quiet page around the writing focuses nothing at all, so a
    // blur is the only thing the row ever hears. It used to hear it and stay on
    // source forever, which meant the reading projection never came back.
    await act(async () => {
      screen.getByLabelText("Block text").blur();
    });
    await settleFrame();
    await waitFor(() => expect(screen.getByLabelText("Block text")).toHaveAttribute("hidden"));
    expect(screen.getByText("bold").tagName).toBe("STRONG");
  });

  it("flushes text edits as splices on blur", async () => {
    const { session } = await mountOutline(["alpha"]);
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text");
    await user.click(textarea);
    await user.type(textarea, " beta");
    await user.tab({ shift: true }); // blur without structural command
    await waitFor(() => {
      const page = session.getState().snapshot.pages.find((p) => p.id === "home");
      expect(page?.blocks[0].markdown).toBe("alpha beta");
    });
  });

  it("flushes the final debounced edit when the outline unmounts", async () => {
    const { session, view } = await mountOutline(["alpha"]);
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text");
    await user.click(textarea);
    await user.type(textarea, " beta");

    view.unmount();

    await waitFor(() => {
      const page = findPage(session.getState().snapshot, "home");
      expect(page?.blocks[0].markdown).toBe("alpha beta");
    });
  });

  it("auto-pairs delimiters, steps across closers, and deletes empty pairs", async () => {
    const { session } = await mountOutline([""]);
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await user.click(textarea);

    await user.keyboard("(");
    expect(textarea).toHaveValue("()");
    expect([textarea.selectionStart, textarea.selectionEnd]).toEqual([1, 1]);

    await user.keyboard("x");
    expect(textarea).toHaveValue("(x)");
    expect([textarea.selectionStart, textarea.selectionEnd]).toEqual([2, 2]);
    await user.keyboard("{Backspace}");

    await user.keyboard(")");
    expect(textarea).toHaveValue("()");
    expect([textarea.selectionStart, textarea.selectionEnd]).toEqual([2, 2]);

    textarea.setSelectionRange(1, 1);
    await user.keyboard("{Backspace}");
    expect(textarea).toHaveValue("");
    expect([textarea.selectionStart, textarea.selectionEnd]).toEqual([0, 0]);

    await user.keyboard("[[");
    await user.tab({ shift: true });
    await waitFor(() => {
      const page = findPage(session.getState().snapshot, "home");
      expect(page?.blocks[0].markdown).toBe("[]");
    });
  });

  it("wraps selected block text and keeps it selected", async () => {
    await mountOutline(["alpha"]);
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await user.click(textarea);
    textarea.setSelectionRange(0, textarea.value.length, "backward");

    await user.keyboard("[[");

    expect(textarea).toHaveValue("[alpha]");
    expect([textarea.selectionStart, textarea.selectionEnd]).toEqual([1, 6]);
    expect(textarea.selectionDirection).toBe("backward");
  });

  it("overtype-repairs a Korean IME closer without mutating the live composition", async () => {
    await mountOutline([""]);
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await user.click(textarea);
    await user.keyboard("[[");

    const setNativeValue = Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!;
    const compositionInput = (data: string, next: string, caret: number) => {
      const beforeInput = new InputEvent("beforeinput", {
        bubbles: true,
        cancelable: false,
        data,
        inputType: "insertCompositionText",
        isComposing: true,
      });
      expect(textarea.dispatchEvent(beforeInput)).toBe(true);
      setNativeValue.call(textarea, next);
      textarea.setSelectionRange(caret, caret);
      textarea.dispatchEvent(
        new InputEvent("input", {
          bubbles: true,
          data,
          inputType: "insertCompositionText",
          isComposing: true,
        }),
      );
    };

    await act(async () => {
      fireEvent.compositionStart(textarea);
      compositionInput("안녕", "[안녕]", 3);
      compositionInput("]", "[안녕]]", 4);
      fireEvent.compositionEnd(textarea, { data: "]" });
    });

    expect(textarea).toHaveValue("[안녕]");
    expect([textarea.selectionStart, textarea.selectionEnd]).toEqual([4, 4]);

    // The repair keeps provenance on the surviving generated closer, so a
    // later IME overtype at the same boundary is safe as well.
    textarea.setSelectionRange(3, 3);
    await act(async () => {
      fireEvent.compositionStart(textarea);
      compositionInput("]", "[안녕]]", 4);
      fireEvent.compositionEnd(textarea, { data: "]" });
    });
    expect(textarea).toHaveValue("[안녕]");
    expect([textarea.selectionStart, textarea.selectionEnd]).toEqual([4, 4]);
  });

  it("Enter inserts a sibling and focuses it; Tab indents; Shift+Tab outdents", async () => {
    await mountOutline(["alpha"]);
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text");
    await user.click(textarea);
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(2));
    const rows = screen.getAllByRole("treeitem");
    expect(rows[1]).toHaveAttribute("aria-level", "1");
    expect(document.activeElement).toBe(screen.getAllByLabelText("Block text")[1]);

    await user.keyboard("{Tab}");
    await waitFor(() =>
      expect(screen.getAllByRole("treeitem")[1]).toHaveAttribute("aria-level", "2"),
    );

    await user.keyboard("{Shift>}{Tab}{/Shift}");
    await waitFor(() =>
      expect(screen.getAllByRole("treeitem")[1]).toHaveAttribute("aria-level", "1"),
    );
  });

  it("keeps rapid input focused while a pending row adopts its real block id", async () => {
    const { session, port } = await openWasmSession("pending-handoff");
    await session.execute({ type: "ensure_page", page_id: "home", title: "Home" });
    await session.execute({
      type: "insert_block",
      owner: { kind: "page", id: "home" },
      parent: null,
      index: 0,
      markdown: "alpha",
    });
    await session.hydrateOutline({ kind: "page", id: "home" });
    const frozenPage = findPage(session.getState().snapshot, "home");
    if (!frozenPage) throw new Error("test page was not created");
    let releaseSplit = () => undefined;
    const splitGate = new Promise<void>((resolve) => {
      releaseSplit = resolve;
    });
    let signalSplitStarted = () => undefined;
    const splitStarted = new Promise<void>((resolve) => {
      signalSplitStarted = resolve;
    });
    let releaseIndent = () => undefined;
    const indentGate = new Promise<void>((resolve) => {
      releaseIndent = resolve;
    });
    let signalIndentStarted = () => undefined;
    const indentStarted = new Promise<void>((resolve) => {
      signalIndentStarted = resolve;
    });
    let pauseNextSplit = true;
    let pauseNextIndent = true;
    const commandTypes: string[] = [];
    port.beforeExecute = async (command) => {
      commandTypes.push(command.type);
      if (command.type === "split_block" && pauseNextSplit) {
        pauseNextSplit = false;
        signalSplitStarted();
        await splitGate;
      } else if (command.type === "indent_blocks" && pauseNextIndent) {
        pauseNextIndent = false;
        signalIndentStarted();
        await indentGate;
      }
    };

    // Model the real handoff race: GraphSession has reconciled the insert,
    // while the parent still holds the page object from the previous render.
    render(
      <LocaleProvider initialPreference="en">
        <NotifyProvider>
          <MemoryRouter>
            <TestCommandProvider>
              <SessionContext.Provider value={session}>
                <HistoryProvider session={session} graphId="pending-handoff">
                  <Outliner
                    owner={{ kind: "page", id: frozenPage.id }}
                    blocks={frozenPage.blocks}
                    scrollElement={null}
                  />
                </HistoryProvider>
              </SessionContext.Provider>
            </TestCommandProvider>
          </MemoryRouter>
        </NotifyProvider>
      </LocaleProvider>,
    );
    const user = userEvent.setup();
    await user.click(screen.getByLabelText("Block text"));
    // Chain a second pending row while the first split is still in flight.
    await user.keyboard("{Enter}{Tab}child{Enter}");
    await splitStarted;
    await act(async () => {
      releaseSplit();
      await indentStarted;
    });
    // Queue a third row while the first pending row is replaying its indent.
    // The second split must wait, then resolve placement from the new tree.
    await user.keyboard("{Tab}grandchild{Enter}");
    await act(async () => {
      releaseIndent();
      await Promise.resolve();
    });

    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(4));
    expect(document.activeElement).toBe(screen.getAllByLabelText("Block text")[3]);
    await waitFor(() => {
      expect(commandTypes.filter((type) => type === "indent_blocks")).toHaveLength(2);
      const page = findPage(session.getState().snapshot, "home");
      expect(page?.blocks.map((block) => block.markdown)).toEqual(["alpha"]);
      expect(page?.blocks[0].children.map((block) => block.markdown)).toEqual(["child"]);
      expect(page?.blocks[0].children[0].children.map((block) => block.markdown)).toEqual([
        "grandchild",
        "",
      ]);
    });
  });

  it("Enter on an empty block inserts below and moves the caret there", async () => {
    const { session } = await mountOutline(["alpha", "", "omega"]);
    const user = userEvent.setup();
    const empty = screen.getAllByLabelText("Block text")[1];
    await user.click(empty);
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(4));
    // The new block sits under the one Enter was pressed in, never above it.
    await waitFor(() => {
      const page = session.getState().snapshot.pages.find((p) => p.id === "home");
      expect(page?.blocks.map((b) => b.markdown)).toEqual(["alpha", "", "", "omega"]);
    });
    expect(document.activeElement).toBe(screen.getAllByLabelText("Block text")[2]);
  });

  it("splits the block when Enter is pressed mid-text", async () => {
    const { session } = await mountOutline(["headtail"]);
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await user.click(textarea);
    textarea.setSelectionRange(4, 4);
    await user.keyboard("{Enter}");
    await waitFor(() => {
      const page = session.getState().snapshot.pages.find((p) => p.id === "home");
      expect(page?.blocks.map((b) => b.markdown)).toEqual(["head", "tail"]);
    });
    await user.keyboard("{Meta>}z{/Meta}");
    await waitFor(() => {
      const page = session.getState().snapshot.pages.find((p) => p.id === "home");
      expect(page?.blocks.map((b) => b.markdown)).toEqual(["headtail"]);
    });
  });

  it("projects both halves exactly once while a middle split is in flight", async () => {
    const { session, port } = await mountOutline(["headtail"]);
    let releaseSplit = () => undefined;
    const splitGate = new Promise<void>((resolve) => {
      releaseSplit = resolve;
    });
    let signalSplitStarted = () => undefined;
    const splitStarted = new Promise<void>((resolve) => {
      signalSplitStarted = resolve;
    });
    port.beforeExecute = async (command) => {
      if (command.type !== "split_block") return;
      signalSplitStarted();
      await splitGate;
    };

    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await user.click(textarea);
    textarea.setSelectionRange(4, 4);
    await user.keyboard("{Enter}");
    await act(async () => splitStarted);

    const pending = screen.getAllByLabelText("Block text") as HTMLTextAreaElement[];
    expect(pending.map((input) => input.value)).toEqual(["head", "tail"]);

    const adopted = waitForPendingRowsToSettle();
    await act(async () => {
      releaseSplit();
      await adopted;
    });
    await waitFor(() => {
      const page = findPage(session.getState().snapshot, "home");
      expect(page?.blocks.map((block) => block.markdown)).toEqual(["head", "tail"]);
    });
    port.beforeExecute = null;
    expect(
      (screen.getAllByLabelText("Block text") as HTMLTextAreaElement[]).map((input) => input.value),
    ).toEqual(["head", "tail"]);
  });

  it("queues a backward merge from a pending split tail", async () => {
    const { session, port } = await mountOutline(["headtail"]);
    let releaseSplit = () => undefined;
    const splitGate = new Promise<void>((resolve) => {
      releaseSplit = resolve;
    });
    let signalSplitStarted = () => undefined;
    const splitStarted = new Promise<void>((resolve) => {
      signalSplitStarted = resolve;
    });
    port.beforeExecute = async (command) => {
      if (command.type !== "split_block") return;
      signalSplitStarted();
      await splitGate;
    };

    const user = userEvent.setup();
    const original = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await user.click(original);
    original.setSelectionRange(4, 4);
    await user.keyboard("{Enter}");
    await act(async () => splitStarted);
    const pendingTail = screen.getAllByLabelText("Block text")[1] as HTMLTextAreaElement;
    await user.clear(pendingTail);
    expect(pendingTail).toHaveValue("");
    await user.keyboard("{Backspace}");
    expect(screen.getAllByLabelText("Block text")).toHaveLength(1);
    expect(screen.getByLabelText("Block text")).toHaveValue("head");

    const persisted = new Promise<void>((resolve) => {
      const unsubscribe = session.subscribe(() => {
        const page = findPage(session.getState().snapshot, "home");
        if (page?.blocks.length !== 1 || page.blocks[0].markdown !== "head") return;
        unsubscribe();
        resolve();
      });
    });
    await act(async () => {
      releaseSplit();
      await persisted;
    });
    port.beforeExecute = null;
  });

  it.each([
    { command: "split_block", initial: "abcd", tail: "cd" },
    { command: "insert_block", initial: "", tail: "" },
  ])(
    "adopts an applied but unsaved $command without abandoning raced input",
    async ({ command: type, initial, tail }) => {
      const harness = await mountOutline([initial]);
      const { session, port } = harness;
      let release!: () => void;
      let entered!: () => void;
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      const started = new Promise<void>((resolve) => {
        entered = resolve;
      });
      port.beforeExecute = async (command) => {
        if (command.type !== type) return;
        port.beforeExecute = null;
        entered();
        await gate;
      };
      const user = userEvent.setup();
      const source = screen.getByLabelText("Block text") as HTMLTextAreaElement;
      await user.click(source);
      source.setSelectionRange(2, 2);
      await user.keyboard("{Enter}");
      await started;
      await user.keyboard("X");
      port.failNextSave = { code: "storage_full", message: "disk full", retryable: true };
      await harness.settle(async () => {
        release();
        await session.executePrepared(() => null);
      });
      await waitFor(() => {
        expect(document.querySelector('[data-block-id^="provisional:"]')).toBeNull();
        expect(document.activeElement).toHaveValue(`X${tail}`);
      });
      expect(session.getState().save.kind).toBe("unsaved");
      await harness.settle(() => session.retry());
      fireEvent.blur(document.activeElement!);
      await waitFor(() => {
        expect(
          findPage(session.getState().snapshot, "home")?.blocks.map((block) => block.markdown),
        ).toEqual([initial.slice(0, 2), `X${tail}`]);
      });
    },
  );

  it.each([
    { command: "split_block", initial: "abcd", tail: "cd", input: "X" },
    { command: "insert_block", initial: "", tail: "", input: "X" },
    { command: "insert_block", initial: "", tail: "", input: "" },
  ])(
    "retains an applied $command with input '$input' when its authoritative read fails",
    async ({ command: type, initial, tail, input }) => {
      const { session, port } = await mountOutline([initial]);
      let release!: () => void;
      let entered!: () => void;
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      const started = new Promise<void>((resolve) => {
        entered = resolve;
      });
      let creations = 0;
      port.beforeExecute = async (command) => {
        if (command.type !== type) return;
        creations += 1;
        if (creations === 1) {
          entered();
          await gate;
        }
      };
      const user = userEvent.setup();
      const source = screen.getByLabelText("Block text") as HTMLTextAreaElement;
      await user.click(source);
      source.setSelectionRange(2, 2);
      await user.keyboard("{Enter}");
      await started;
      if (input) await user.keyboard(input);
      const read = port.read.bind(port);
      port.read = async () => {
        port.read = read;
        throw new CorePortFailure({
          code: "internal",
          message: "Authoritative read failed",
          retryable: true,
        });
      };
      const persisted = new Promise<void>((resolve) => {
        const unsubscribe = session.subscribe(() => {
          const blocks = findPage(session.getState().snapshot, "home")?.blocks;
          if (blocks?.length !== 2 || blocks[1].markdown !== `${input}${tail}`) return;
          unsubscribe();
          resolve();
        });
      });
      await act(async () => {
        release();
        await persisted;
      });
      expect(creations).toBe(1);
      expect(
        findPage(session.getState().snapshot, "home")?.blocks.map((block) => block.markdown),
      ).toEqual([initial.slice(0, 2), `${input}${tail}`]);
      expect(document.querySelector('[data-block-id^="provisional:"]')).toBeNull();
      expect(document.activeElement).toHaveValue(`${input}${tail}`);
    },
  );

  it.each([
    { initial: "abcd", command: "split_block", reads: 1, middle: "Xcd" },
    { initial: "", command: "insert_block", reads: 1, middle: "X" },
    { initial: "abcd", command: "split_block", reads: 2, middle: "Xcd" },
    { initial: "", command: "insert_block", reads: 2, middle: "X" },
  ])(
    "keeps chained Enter input after $command with $reads failed reads",
    async ({ initial, command: type, reads, middle }) => {
      const { session, port } = await mountOutline([initial]);
      let release!: () => void;
      let entered!: () => void;
      let recoveryFailed!: () => void;
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      const started = new Promise<void>((resolve) => {
        entered = resolve;
      });
      const failedRecovery = new Promise<void>((resolve) => {
        recoveryFailed = resolve;
      });
      let creations = 0;
      port.beforeExecute = async (command) => {
        if (command.type !== "insert_block" && command.type !== "split_block") return;
        creations += 1;
        if (creations === 1) {
          expect(command.type).toBe(type);
          entered();
          await gate;
        }
      };
      const user = userEvent.setup();
      const source = screen.getByLabelText("Block text") as HTMLTextAreaElement;
      await user.click(source);
      source.setSelectionRange(2, 2);
      await user.keyboard("{Enter}");
      await started;
      await user.keyboard("X{End}{Enter}Y");
      // The structural edit refreshes only its outline, so that read fails.
      const readOutline = port.readOutline.bind(port);
      let failures = reads;
      port.readOutline = async (request) => {
        if (failures > 0) {
          failures -= 1;
          if (failures === 0) recoveryFailed();
          throw new CorePortFailure({
            code: "internal",
            message: "Authoritative read failed",
            retryable: true,
          });
        }
        return readOutline(request);
      };
      const persisted = new Promise<void>((resolve) => {
        const unsubscribe = session.subscribe(() => {
          const blocks = findPage(session.getState().snapshot, "home")?.blocks;
          if (blocks?.length !== 3 || blocks[1].markdown !== middle || blocks[2].markdown !== "Y")
            return;
          unsubscribe();
          resolve();
        });
      });
      if (reads > 1) {
        await act(async () => {
          release();
          await failedRecovery;
        });
        expect(creations).toBe(1);
        expect(
          screen
            .getAllByLabelText("Block text")
            .map((input) => (input as HTMLTextAreaElement).value),
        ).toEqual([initial.slice(0, 2), middle, "Y"]);
        expect(document.activeElement).toHaveValue("Y");
        await act(async () => {
          await session.executePrepared(() => null);
          await persisted;
        });
      } else {
        await act(async () => {
          release();
          await persisted;
        });
      }
      expect(creations).toBe(2);
      expect(document.querySelector('[data-block-id^="provisional:"]')).toBeNull();
      expect(document.activeElement).toHaveValue("Y");
      expect(
        findPage(session.getState().snapshot, "home")?.blocks.map((block) => block.markdown),
      ).toEqual([initial.slice(0, 2), middle, "Y"]);
    },
  );

  it.each([
    { token: "/scheduled", menu: "slash-menu" },
    { token: "#project", menu: "tag-menu" },
  ])("keeps $token completion through pending-row adoption", async ({ token, menu }) => {
    const harness = await mountOutline(["alpha"]);
    const { session, port } = harness;
    await harness.settle(() =>
      session.execute({ type: "ensure_tag", tag_id: "project", name: "Project" }),
    );
    let release!: () => void;
    let entered!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const started = new Promise<void>((resolve) => {
      entered = resolve;
    });
    port.beforeExecute = async (command) => {
      if (command.type !== "split_block") return;
      port.beforeExecute = null;
      entered();
      await gate;
    };
    const user = userEvent.setup();
    const source = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await user.click(source);
    source.setSelectionRange(source.value.length, source.value.length);
    await user.keyboard("{Enter}");
    await started;
    await user.keyboard(token);
    expect(screen.getByTestId(menu)).toBeInTheDocument();
    await harness.settle(async () => {
      release();
      await session.executePrepared(() => null);
    });
    expect(document.querySelector('[data-block-id^="provisional:"]')).toBeNull();
    expect(screen.getByTestId(menu)).toBeInTheDocument();
    expect(document.activeElement).toHaveValue(token);
    await user.keyboard("{Enter}");
    if (token.startsWith("/")) {
      expect(await screen.findByTestId("property-picker")).toBeInTheDocument();
    } else {
      await waitFor(() =>
        expect(findPage(session.getState().snapshot, "home")?.blocks[1].tags).toEqual(["project"]),
      );
    }
  });

  it("removes the complete split projection when the canonical split fails", async () => {
    const { port } = await mountOutline(["headtail"]);
    let rejectSplit = () => undefined;
    const splitGate = new Promise<void>((resolve) => {
      rejectSplit = resolve;
    });
    let signalSplitStarted = () => undefined;
    const splitStarted = new Promise<void>((resolve) => {
      signalSplitStarted = resolve;
    });
    port.beforeExecute = async (command) => {
      if (command.type !== "split_block") return;
      signalSplitStarted();
      await splitGate;
      throw new Error("split rejected");
    };

    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await user.click(textarea);
    textarea.setSelectionRange(4, 4);
    await user.keyboard("{Enter}");
    await act(async () => splitStarted);
    expect(
      (screen.getAllByLabelText("Block text") as HTMLTextAreaElement[]).map((input) => input.value),
    ).toEqual(["head", "tail"]);

    const restored = waitForPendingRowsToSettle();
    await act(async () => {
      rejectSplit();
      await restored;
    });
    expect(screen.getAllByLabelText("Block text")).toHaveLength(1);
    expect(screen.getByLabelText("Block text")).toHaveValue("headtail");
  });

  it("inserts before a leading caret and preserves the original block metadata", async () => {
    const { session } = await mountOutline(["alpha"]);
    const original = findPage(session.getState().snapshot, "home")!.blocks[0];
    await session.execute({
      type: "set_property",
      owner: { kind: "block", owner: { kind: "page", id: "home" }, id: original.id },
      key: "builtin.task-status",
      value: { type: "string", value: "doing" },
    });
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await user.click(textarea);
    textarea.setSelectionRange(0, 0);
    await user.keyboard("{Enter}");

    await waitFor(() => {
      const page = findPage(session.getState().snapshot, "home")!;
      expect(page.blocks.map((block) => block.markdown)).toEqual(["", "alpha"]);
      expect(page.blocks[1].id).toBe(original.id);
      expect(page.blocks[1].properties).toEqual(
        expect.arrayContaining([
          expect.objectContaining({
            key: "builtin.task-status",
            values: [{ type: "string", value: "doing" }],
          }),
        ]),
      );
    });

    await user.keyboard("{Meta>}z{/Meta}");
    await waitFor(() => {
      const page = findPage(session.getState().snapshot, "home")!;
      expect(page.blocks).toHaveLength(1);
      expect(page.blocks[0].id).toBe(original.id);
      expect(page.blocks[0].markdown).toBe("alpha");
      expect(page.blocks[0].properties).toEqual(
        expect.arrayContaining([expect.objectContaining({ key: "builtin.task-status" })]),
      );
    });
  });

  it("never lets block commands interrupt an IME composition", async () => {
    const { session } = await mountOutline(["한글"]);
    const textarea = screen.getByLabelText("Block text");
    fireEvent.focus(textarea);
    fireEvent.compositionStart(textarea);
    fireEvent.change(textarea, { target: { value: "한글입" } });
    fireEvent.keyDown(textarea, { key: "Enter", isComposing: true, keyCode: 229 });
    // Still one block: composition boundary was preserved.
    expect(screen.getAllByLabelText("Block text")).toHaveLength(1);
    fireEvent.compositionEnd(textarea);
    fireEvent.blur(textarea);
    await waitFor(() => {
      const page = session.getState().snapshot.pages.find((p) => p.id === "home");
      expect(page?.blocks[0].markdown).toBe("한글입");
      expect(page?.blocks).toHaveLength(1);
    });
  });

  it("preserves both dirty endpoints before projecting a backward merge", async () => {
    const { session } = await mountOutline(["head", "tail"]);
    const [target, source] = screen.getAllByLabelText("Block text") as HTMLTextAreaElement[];
    fireEvent.focus(target);
    fireEvent.change(target, { target: { value: "head!" } });
    fireEvent.focus(source);
    fireEvent.change(source, { target: { value: "tail?" } });
    source.setSelectionRange(0, 0);
    fireEvent.keyDown(source, { key: "Backspace" });
    await waitFor(() => {
      expect(
        findPage(session.getState().snapshot, "home")?.blocks.map((block) => block.markdown),
      ).toEqual(["head!tail?"]);
    });
  });

  it.each([false, true])(
    "merges backward and serializes raced typing after it (read failure: %s)",
    async (readFailure) => {
      const { session, port } = await mountOutline(["head", "tail"]);
      let releaseMerge = () => undefined;
      const mergeGate = new Promise<void>((resolve) => {
        releaseMerge = resolve;
      });
      let signalMergeStarted = () => undefined;
      const mergeStarted = new Promise<void>((resolve) => {
        signalMergeStarted = resolve;
      });
      port.beforeExecute = async (command) => {
        if (command.type !== "merge_block_backward") return;
        signalMergeStarted();
        await mergeGate;
      };

      const user = userEvent.setup();
      const source = screen.getAllByLabelText("Block text")[1] as HTMLTextAreaElement;
      await user.click(source);
      source.setSelectionRange(0, 0);
      await user.keyboard("{Backspace}");
      await act(async () => mergeStarted);

      const target = screen.getByLabelText("Block text") as HTMLTextAreaElement;
      expect(screen.getAllByLabelText("Block text")).toHaveLength(1);
      expect(target).toHaveValue("headtail");
      expect(target).toHaveFocus();
      expect([target.selectionStart, target.selectionEnd]).toEqual([4, 4]);
      await user.keyboard("!");
      expect(target).toHaveValue("head!tail");

      if (readFailure) {
        const read = port.read.bind(port);
        port.read = async () => {
          port.read = read;
          throw new CorePortFailure({
            code: "internal",
            message: "Authoritative read failed",
            retryable: true,
          });
        };
      }

      const persisted = new Promise<void>((resolve) => {
        const unsubscribe = session.subscribe(() => {
          const page = findPage(session.getState().snapshot, "home");
          if (page?.blocks.length !== 1 || page.blocks[0].markdown !== "head!tail") return;
          unsubscribe();
          resolve();
        });
      });
      await act(async () => {
        releaseMerge();
        await persisted;
      });
      port.beforeExecute = null;
      expect(findPage(session.getState().snapshot, "home")?.blocks[0].markdown).toBe("head!tail");

      await user.keyboard("{Meta>}z{/Meta}");
      await waitFor(() => {
        const page = findPage(session.getState().snapshot, "home");
        expect(page?.blocks.map((block) => block.markdown)).toEqual(["headtail"]);
      });
      await user.keyboard("{Meta>}z{/Meta}");
      await waitFor(() => {
        const page = findPage(session.getState().snapshot, "home");
        expect(page?.blocks.map((block) => block.markdown)).toEqual(["head", "tail"]);
      });
    },
  );

  it("restores both blocks and the source caret when a backward merge fails", async () => {
    const { port } = await mountOutline(["head", "tail"]);
    let rejectMerge = () => undefined;
    const mergeGate = new Promise<void>((resolve) => {
      rejectMerge = resolve;
    });
    let signalMergeStarted = () => undefined;
    const mergeStarted = new Promise<void>((resolve) => {
      signalMergeStarted = resolve;
    });
    port.beforeExecute = async (command) => {
      if (command.type !== "merge_block_backward") return;
      signalMergeStarted();
      await mergeGate;
      throw new Error("merge rejected");
    };

    const user = userEvent.setup();
    const source = screen.getAllByLabelText("Block text")[1] as HTMLTextAreaElement;
    await user.click(source);
    source.setSelectionRange(0, 0);
    await user.keyboard("{Backspace}");
    await act(async () => mergeStarted);
    expect(screen.getAllByLabelText("Block text")).toHaveLength(1);
    expect(screen.getByLabelText("Block text")).toHaveValue("headtail");

    const restored = new Promise<void>((resolve) => {
      const observer = new MutationObserver(() => {
        if (screen.queryAllByLabelText("Block text").length !== 2) return;
        observer.disconnect();
        resolve();
      });
      observer.observe(document.body, { childList: true, subtree: true });
    });
    await act(async () => {
      rejectMerge();
      await restored;
    });
    const blocks = screen.getAllByLabelText("Block text") as HTMLTextAreaElement[];
    expect(blocks.map((block) => block.value)).toEqual(["head", "tail"]);
    expect(blocks[1]).toHaveFocus();
    expect([blocks[1].selectionStart, blocks[1].selectionEnd]).toEqual([0, 0]);
  });

  it("outdents a first child and leaves the first root intact at its leading boundary", async () => {
    const { session } = await mountOutline(["parent", "child"]);
    const user = userEvent.setup();
    const child = screen.getAllByLabelText("Block text")[1] as HTMLTextAreaElement;
    await user.click(child);
    await user.keyboard("{Tab}");
    await waitFor(() => {
      expect(screen.getAllByRole("treeitem")[1]).toHaveAttribute("aria-level", "2");
    });
    child.setSelectionRange(0, 0);
    await user.keyboard("{Backspace}");
    await waitFor(() => {
      expect(screen.getAllByRole("treeitem")[1]).toHaveAttribute("aria-level", "1");
      expect(
        findPage(session.getState().snapshot, "home")?.blocks.map((block) => block.markdown),
      ).toEqual(["parent", "child"]);
    });

    const first = screen.getAllByLabelText("Block text")[0] as HTMLTextAreaElement;
    await user.click(first);
    first.setSelectionRange(0, 0);
    await user.keyboard("{Backspace}");
    expect(
      findPage(session.getState().snapshot, "home")?.blocks.map((block) => block.markdown),
    ).toEqual(["parent", "child"]);
  });

  it("merges an empty block with Backspace and moves within siblings with Alt+Arrows", async () => {
    const { session } = await mountOutline(["one", "two", ""]);
    const user = userEvent.setup();
    const empty = screen.getAllByLabelText("Block text")[2];
    await user.click(empty);
    await user.keyboard("{Backspace}");
    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(2));
    expect(screen.getAllByLabelText("Block text")[1]).toHaveFocus();

    const first = screen.getAllByLabelText("Block text")[0];
    await user.click(first);
    await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
    await waitFor(() => {
      const page = session.getState().snapshot.pages.find((p) => p.id === "home");
      expect(page?.blocks.map((b) => b.markdown)).toEqual(["two", "one"]);
    });
  });

  it("joins Backspace with the line above the caret", async () => {
    const { session, settle } = await mountOutline(["A", "B", "C", "", ""]);
    const owner = { kind: "page", id: "home" } as const;
    const ids = () =>
      findPage(session.getState().snapshot, "home")!.blocks.map((block) => block.id);
    const [, b, c] = ids();
    await settle(() => session.execute({ type: "indent_blocks", owner, block_ids: [b, c] }));
    await waitFor(() =>
      expect(screen.getAllByRole("treeitem")[2]).toHaveAttribute("aria-level", "2"),
    );
    const user = userEvent.setup();

    // A expanded: the line above the empty block is C.
    await user.click(screen.getAllByLabelText("Block text")[3]);
    await user.keyboard("{Backspace}");
    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(4));
    const lastChild = screen.getAllByLabelText("Block text")[2] as HTMLTextAreaElement;
    expect(lastChild).toHaveValue("C");
    expect(lastChild).toHaveFocus();
    expect(lastChild.selectionStart).toBe(1);
    await waitFor(() =>
      expect(
        findPage(session.getState().snapshot, "home")!.blocks.map((block) => block.markdown),
      ).toEqual(["A", ""]),
    );

    // A collapsed: the line above is A itself.
    await user.click(screen.getAllByRole("button", { name: "Collapse" })[0]);
    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(2));
    await user.click(screen.getAllByLabelText("Block text")[1]);
    await user.keyboard("{Backspace}");
    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(1));
    expect(screen.getByLabelText("Block text")).toHaveFocus();
    await waitFor(() =>
      expect(
        findPage(session.getState().snapshot, "home")!.blocks.map((block) => block.children.length),
      ).toEqual([2]),
    );
  });

  it("undo and redo run through the core command path", async () => {
    const { session } = await mountOutline(["alpha"]);
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text");
    await user.click(textarea);
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(2));
    await user.keyboard("{Meta>}z{/Meta}");
    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(1));
    // Undo removed the focused block; refocus the outline before redoing.
    await user.click(screen.getByLabelText("Block text"));
    await user.keyboard("{Meta>}{Shift>}z{/Shift}{/Meta}");
    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(2));
  });

  it("reconciles a focused text draft after undo and redo", async () => {
    const { session } = await mountOutline(["alpha"]);
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text");
    await user.click(textarea);
    await user.keyboard("beta");
    await waitFor(() => {
      const page = session.getState().snapshot.pages.find((p) => p.id === "home");
      expect(page?.blocks[0].markdown).toBe("alphabeta");
    });

    await user.keyboard("{Meta>}z{/Meta}");
    await waitFor(() => {
      expect(textarea).toHaveValue("alpha");
      const page = session.getState().snapshot.pages.find((p) => p.id === "home");
      expect(page?.blocks[0].markdown).toBe("alpha");
    });

    await user.keyboard("{Meta>}{Shift>}z{/Shift}{/Meta}");
    await waitFor(() => {
      expect(textarea).toHaveValue("alphabeta");
      const page = session.getState().snapshot.pages.find((p) => p.id === "home");
      expect(page?.blocks[0].markdown).toBe("alphabeta");
    });
  });

  it("keeps a completed page reference semantic and reprojects a focused draft on rename", async () => {
    const { session } = await mountOutline(["See "]);
    await act(async () => {
      await session.execute({ type: "ensure_page", page_id: "roadmap", title: "Roadmap" });
    });
    const user = userEvent.setup();
    const textarea = screen.getByLabelText("Block text");
    await user.click(textarea);
    // user-event escapes one literal `[` as `[[`; this sends two real openers.
    await user.keyboard("[[[[Road");

    const menu = await screen.findByTestId("page-reference-menu");
    expect(menu).toHaveTextContent("Roadmap");
    await user.keyboard("{Enter}");
    await waitFor(() => {
      const block = findPage(session.getState().snapshot, "home")?.blocks[0];
      expect(block?.markdown).toBe("See [[Roadmap]]");
      expect(block?.page_references).toEqual([expect.objectContaining({ page_id: "roadmap" })]);
    });

    await user.type(textarea, " soon");
    await act(async () => {
      await session.execute({ type: "rename_page", page_id: "roadmap", title: "Plan" });
    });
    await waitFor(() => expect(textarea).toHaveValue("See [[Plan]] soon"));
    await waitFor(() => {
      const block = findPage(session.getState().snapshot, "home")?.blocks[0];
      expect(block?.markdown).toBe("See [[Plan]] soon");
      expect(block?.page_references).toEqual([
        expect.objectContaining({
          page_id: "roadmap",
          start: 4,
          end: 12,
        }),
      ]);
    });
  });

  it("maps a focused native caret through disjoint canonical edits", async () => {
    const { session } = await mountOutline(["abcdef"]);
    const textarea = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await userEvent.setup().click(textarea);
    textarea.setSelectionRange(3, 3);
    const block = findPage(session.getState().snapshot, "home")!.blocks[0];
    await act(async () => {
      await session.execute({
        type: "splice_block_contents",
        owner: { kind: "page", id: "home" },
        splices: [
          { block_id: block.id, index: 1, delete: 0, insert: [{ type: "markdown", value: "X" }] },
          { block_id: block.id, index: 5, delete: 0, insert: [{ type: "markdown", value: "Y" }] },
        ],
      });
    });
    expect(textarea).toHaveValue("aXbcdYef");
    expect([textarea.selectionStart, textarea.selectionEnd]).toEqual([4, 4]);
  });

  it("rebases composed input only after the native composition boundary", async () => {
    const { session } = await mountOutline(["abc"]);
    const textarea = screen.getByLabelText("Block text") as HTMLTextAreaElement;
    await userEvent.setup().click(textarea);
    fireEvent.compositionStart(textarea);
    fireEvent.change(textarea, { target: { value: "abc한" } });
    const block = findPage(session.getState().snapshot, "home")!.blocks[0];
    await act(async () => {
      await session.execute({
        type: "splice_block_content",
        owner: { kind: "page", id: "home" },
        block_id: block.id,
        index: 0,
        delete: 0,
        insert: [{ type: "markdown", value: "X" }],
      });
    });
    expect(textarea).toHaveValue("abc한");
    fireEvent.compositionEnd(textarea);
    await waitFor(() => expect(textarea).toHaveValue("Xabc한"));
    await waitFor(() =>
      expect(findPage(session.getState().snapshot, "home")!.blocks[0].markdown).toBe("Xabc한"),
    );
  });

  it("dismisses an open menu when the empty region below the writing is clicked", async () => {
    await mountOutline(["alpha"]);
    const menu = await openBlockMenu();
    expect(menu).toBeInTheDocument();

    // The region under the last block is both "make a block" and "the nearest
    // place with nothing on it", and the second reading has to win: this click
    // used to close the menu AND append an empty row nobody asked for, every
    // time anyone dismissed a block menu by clicking past it.
    const append = screen.getByTestId("outline-append");
    fireEvent.pointerDown(append);
    fireEvent.click(append);

    await waitFor(() => expect(screen.queryByRole("menu")).not.toBeInTheDocument());
    expect(screen.getAllByLabelText("Block text")).toHaveLength(1);

    // With nothing floating, the same target is a new block again.
    fireEvent.pointerDown(append);
    fireEvent.click(append);
    await waitFor(() => expect(screen.getAllByLabelText("Block text")).toHaveLength(2));
  });
});

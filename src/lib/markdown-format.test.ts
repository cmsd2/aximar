import { describe, expect, it } from "vitest";
import { applyEdit, continueList, insertLink, toggleInline, toggleLines } from "./markdown-format";

/** The text after the edit, and what is selected in it */
function run(value: string, edit: ReturnType<typeof toggleInline>) {
  const text = applyEdit(value, edit);
  return { text, selected: text.slice(edit.selStart, edit.selEnd), cursor: edit.selStart };
}

describe("toggleInline", () => {
  it("wraps_the_selection_and_keeps_it_selected", () => {
    const r = run("un mot ici", toggleInline("un mot ici", 3, 6, "bold"));
    expect(r.text).toBe("un **mot** ici");
    expect(r.selected).toBe("mot");
  });

  it("opens_an_empty_pair_with_the_cursor_inside", () => {
    const r = run("ab", toggleInline("ab", 1, 1, "italic"));
    expect(r.text).toBe("a**b");
    expect(r.cursor).toBe(2);
  });

  it("removes_the_mark_when_the_text_is_inside_it", () => {
    const r = run("un **mot** ici", toggleInline("un **mot** ici", 5, 8, "bold"));
    expect(r.text).toBe("un mot ici");
    expect(r.selected).toBe("mot");
  });

  it("removes_the_mark_when_the_selection_includes_it", () => {
    const r = run("un **mot** ici", toggleInline("un **mot** ici", 3, 10, "bold"));
    expect(r.text).toBe("un mot ici");
  });

  it("removes_an_empty_pair", () => {
    const r = run("a****b", toggleInline("a****b", 3, 3, "bold"));
    expect(r.text).toBe("ab");
  });

  it("italic_does_not_take_half_of_a_bold_mark", () => {
    const r = run("**mot**", toggleInline("**mot**", 2, 5, "italic"));
    expect(r.text).toBe("***mot***");
  });

  it("unwraps_italic", () => {
    expect(run("*mot*", toggleInline("*mot*", 1, 4, "italic")).text).toBe("mot");
  });

  it("uses_each_marker", () => {
    expect(run("x", toggleInline("x", 0, 1, "strike")).text).toBe("~~x~~");
    expect(run("x", toggleInline("x", 0, 1, "code")).text).toBe("`x`");
    expect(run("x", toggleInline("x", 0, 1, "math")).text).toBe("$x$");
  });
});

describe("toggleLines", () => {
  it("sets_a_heading_and_puts_the_cursor_after_it", () => {
    const r = run("titre", toggleLines("titre", 2, 2, "heading", 2));
    expect(r.text).toBe("## titre");
    expect(r.cursor).toBe(5);
  });

  it("sets_a_heading_on_an_empty_line_to_type_after", () => {
    const r = run("", toggleLines("", 0, 0, "heading", 1));
    expect(r.text).toBe("# ");
    expect(r.cursor).toBe(2);
  });

  it("takes_the_same_heading_off", () => {
    const r = run("## titre", toggleLines("## titre", 5, 5, "heading", 2));
    expect(r.text).toBe("titre");
    expect(r.cursor).toBe(2);
  });

  it("replaces_another_heading_level", () => {
    expect(run("# a", toggleLines("# a", 1, 1, "heading", 3)).text).toBe("### a");
  });

  it("makes_a_bulleted_list_of_the_selected_lines", () => {
    expect(run("a\nb", toggleLines("a\nb", 0, 3, "bullet")).text).toBe("- a\n- b");
  });

  it("numbers_lines_and_skips_blank_ones", () => {
    expect(run("a\n\nb", toggleLines("a\n\nb", 0, 4, "number")).text).toBe("1. a\n\n2. b");
  });

  it("takes_a_list_off_when_every_line_has_it", () => {
    expect(run("- a\n- b", toggleLines("- a\n- b", 0, 7, "bullet")).text).toBe("a\nb");
  });

  it("changes_a_bullet_into_a_number", () => {
    expect(run("- a", toggleLines("- a", 3, 3, "number")).text).toBe("1. a");
  });

  it("leaves_out_a_last_line_the_selection_only_touches_at_its_start", () => {
    expect(run("a\nb\n", toggleLines("a\nb\n", 0, 2, "quote")).text).toBe("> a\nb\n");
  });
});

describe("insertLink", () => {
  it("puts_the_cursor_after_https_to_type_the_address", () => {
    const r = run("mot", insertLink("mot", 0, 3));
    expect(r.text).toBe("[mot](https://)");
    expect(r.selected).toBe("");
    expect(r.cursor).toBe("[mot](https://".length);
  });

  it("puts_the_cursor_in_the_brackets_with_no_selection", () => {
    const r = run("x", insertLink("x", 1, 1));
    expect(r.text).toBe("x[](https://)");
    expect(r.cursor).toBe(2);
  });
});

describe("continueList", () => {
  /** The text after Return with the cursor at |, with the cursor shown as | */
  function enter(withCursor: string): string | null {
    const at = withCursor.indexOf("|");
    const value = withCursor.replace("|", "");
    const edit = continueList(value, at, at);
    if (!edit) return null;
    const text = applyEdit(value, edit);
    return text.slice(0, edit.selStart) + "|" + text.slice(edit.selStart);
  }

  it("continues_a_bulleted_list_with_the_same_marker", () => {
    expect(enter("- un|")).toBe("- un\n- |");
    expect(enter("* un|")).toBe("* un\n* |");
    expect(enter("+ un|")).toBe("+ un\n+ |");
  });

  it("numbers_the_next_item", () => {
    expect(enter("1. un\n2. deux|")).toBe("1. un\n2. deux\n3. |");
    expect(enter("9) neuf|")).toBe("9) neuf\n10) |");
  });

  it("keeps_the_indent_and_the_space_after_the_marker", () => {
    expect(enter("- un\n  -   deux|")).toBe("- un\n  -   deux\n  -   |");
  });

  it("takes_the_text_after_the_cursor_into_the_new_item", () => {
    expect(enter("- un |deux")).toBe("- un \n- |deux");
  });

  it("continues_an_item_in_the_middle_of_a_list", () => {
    expect(enter("- un|\n- deux")).toBe("- un\n- |\n- deux");
  });

  it("gives_a_task_item_an_empty_box", () => {
    expect(enter("- [x] fait|")).toBe("- [x] fait\n- [ ] |");
  });

  it("ends_the_list_with_a_blank_line_on_an_empty_item", () => {
    expect(enter("- un\n- |")).toBe("- un\n\n|");
    expect(enter("1. un\n2. |")).toBe("1. un\n\n|");
    expect(enter("- un\n  - |")).toBe("- un\n\n|");
    expect(enter("- [ ] |")).toBe("\n|");
    expect(enter("- un\n- |\n- deux")).toBe("- un\n\n|\n- deux");
  });

  it("leaves_return_alone_outside_a_list_item", () => {
    expect(enter("texte|")).toBe(null);
    expect(enter("-texte|")).toBe(null);
    expect(enter("1.texte|")).toBe(null);
    expect(enter("# Titre|")).toBe(null);
  });

  it("leaves_return_alone_in_the_marker", () => {
    expect(enter("|- un")).toBe(null);
    expect(enter("-| un")).toBe(null);
  });

  it("leaves_return_alone_after_a_thematic_break", () => {
    expect(enter("* * *|")).toBe(null);
    expect(enter("- - -|")).toBe(null);
  });

  it("leaves_return_alone_in_a_code_block", () => {
    expect(enter("```\n- un|\n```")).toBe(null);
    expect(enter("```\nx\n```\n- un|")).toBe("```\nx\n```\n- un\n- |");
  });

  it("leaves_return_alone_with_a_selection", () => {
    expect(continueList("- un", 2, 4)).toBe(null);
  });
});

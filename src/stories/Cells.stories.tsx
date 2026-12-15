import type { Meta, StoryObj } from "@storybook/react-vite";
import { TrustBanner } from "../components/TrustBanner";
import { useNotebookStore } from "../store/notebookStore";
import type { SyncCell } from "../lib/notebook-commands";
import { fixtures } from "./fixtures";
import { StoryNotebook } from "./notebook";
import { seedNotebook } from "./store";
import { WaitFor } from "./wait";

const meta: Meta = { title: "Cells" };
export default meta;

const output = {
  text_output: "", latex: null, plot_svg: null, plot_data: null, image_png: null, error: null,
  is_error: false, duration_ms: 12, output_label: "%o1", execution_count: 1, text_plain: null,
  stale: false, error_info: null, notes: [],
};
const rat = fixtures.notes[0];
const cells: SyncCell[] = [
  { id: "m1", cell_type: "markdown", input: "# Notes\nSome *text*.", output: null, status: "idle" },
  {
    id: "c1", cell_type: "code", input: "rat(0.5*x);", status: "success",
    output: { ...output, latex: "{{x}\\over{2}}", text_plain: "x/2", text_output: rat.text_output, notes: rat.notes },
  },
  {
    id: "c2", cell_type: "code", input: "1/0;", status: "error",
    output: { ...output, is_error: true, output_label: null, error: fixtures.explanations[0].error, error_info: fixtures.explanations[0].error_info },
  },
  { id: "c3", cell_type: "code", input: "", output: null, status: "idle" },
];


/** Code and Markdown cells: a result with a note, an error, an empty cell */
export const Notebook: StoryObj = {
  loaders: [async () => seedNotebook(cells)],
  render: () => <StoryNotebook />,
};

/** The banner over an untrusted notebook whose cell calls a blocked function */
export const TrustBannerShown: StoryObj = {
  loaders: [async () => seedNotebook([], { trusted: false, pendingTrust: ["system", "load"] })],
  render: () => <TrustBanner />,
};

const printed: SyncCell[] = [
  {
    id: "p1", cell_type: "code", status: "success",
    input: 'print("before")$ tex(x^2)$ print("a =", x^2)$\nfor n:1 thru 2 do (print("n =", n, ":"), tex(n/(n+1)))$ print("after")$',
    output: { ...output, output_label: null, text_output: "before\n$$x^2$$\na = x^2\nn = 1 :\n$${{1}\\over{2}}$$\nn = 2 :\n$${{2}\\over{3}}$$\nafter" },
  },
  {
    id: "p2", cell_type: "code", status: "success",
    input: 'print("label:")$ tex(sqrt(x))$ tex(integrate(1/(1+x^2),x))$ print("tail")$ x^2/2;',
    output: { ...output, latex: "{{x^2}\\over{2}}", text_plain: "x^2/2", text_output: "label:\n$$\\sqrt{x}$$\n$$\\arctan x$$\ntail" },
  },
  {
    id: "p3", cell_type: "code", status: "success",
    input: 'print("plain text only")$ print("second line")$ x;',
    output: { ...output, latex: "x", text_plain: "x", text_output: "plain text only\nsecond line" },
  },
  {
    id: "p4", cell_type: "code", status: "success",
    input: "x^2/2;",
    output: { ...output, latex: "{{x^2}\\over{2}}", text_plain: "x^2/2" },
  },
  {
    id: "p5", cell_type: "code", status: "error",
    input: "frobnicate(1);",
    output: { ...output, is_error: true, output_label: null, error: "frobnicate: something went wrong.\n -- an error. To debug this try: debugmode(true);" },
  },
];

/**
 * print() and tex() output mixed, and the Out label beside each kind of
 * first line: printed text, a LaTeX result, an error with no explanation
 */
export const PrintAndTex: StoryObj = {
  loaders: [async () => seedNotebook(printed)],
  render: () => <StoryNotebook />,
};

/** Two cells selected: a result and an error, so the ring shows beside a red border */
export const Selection: StoryObj = {
  loaders: [
    async () => {
      seedNotebook(cells);
      useNotebookStore.getState().setSelectedCellIds(["c1", "c2"]);
    },
  ],
  render: () => <StoryNotebook />,
};

/** The same selection in bracket style: the brackets right of the cells */
export const BracketSelection: StoryObj = {
  parameters: { cellStyle: "bracket" },
  loaders: Selection.loaders,
  render: () => <StoryNotebook />,
};

/** A Markdown cell holding `markdown`, with its first link clicked */
function linkStory(markdown: string): StoryObj {
  return {
    loaders: [async () => seedNotebook([{ id: "m1", cell_type: "markdown", output: null, status: "idle", input: markdown }])],
    render: () => (
      <div style={{ height: 240, display: "flex", flexDirection: "column" }}>
        <StoryNotebook />
        <WaitFor
          selector=".link-popover"
          run={async () => {
            let link: HTMLElement | null = null;
            while (!(link = document.querySelector<HTMLElement>("#storybook-root .markdown-link"))) {
              await new Promise((r) => setTimeout(r, 50));
            }
            link.click();
          }}
        />
      </div>
    ),
  };
}

/** A link's address, shown on a click before anything opens */
export const LinkAddress = linkStory(
  "# Further reading\nSee [Maxima's manual](https://maxima.sourceforge.io/docs/manual/maxima_toc.html) for more.",
);

/** A link written without https://, which can't open: the box says what to add */
export const LinkWithoutScheme = linkStory("# Further reading\nSee [the course notes](example.com/notes) for more.");

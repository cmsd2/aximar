/**
 * How Aximar draws a Plotly figure: its own margins, the theme's text and
 * grid colours, transparent backgrounds, and sizing that fills the cell
 * unless the figure fixes its width or height.
 *
 * The first render and every redraw from a reactive control (a slider,
 * number box, checkbox or drop-down) use drawSettings, so a redraw looks
 * the same as the first render.  A redraw that passed only the figure's
 * own layout fell back to Plotly's wider default margins and shrank the
 * plot on the first slider move.
 */
import { fixAxesForFrames, type Figure } from "./plotly-animation";

export interface ThemeColors {
  text: string;
  grid: string;
}

export interface DrawSettings {
  layout: Record<string, unknown>;
  config: Record<string, unknown>;
}

/** The current theme's text and grid colours */
export function themeColors(): ThemeColors {
  const style = getComputedStyle(document.documentElement);
  return {
    text: style.getPropertyValue("--text-primary").trim() || "#e0e0e0",
    grid: style.getPropertyValue("--border-color").trim() || "#333",
  };
}

/** True when the figure sets its own width or height */
export function hasFixedSize(layout: Record<string, unknown> | undefined): boolean {
  return Boolean(layout?.width || layout?.height);
}

/** The layout and config to draw the figure with */
export function drawSettings(figure: Figure, colors: ThemeColors): DrawSettings {
  const figureLayout = fixAxesForFrames(figure);
  const fixed = hasFixedSize(figure.layout);
  return {
    layout: {
      ...figureLayout,
      autosize: !fixed,
      margin: { l: 50, r: 30, t: 40, b: 50 },
      paper_bgcolor: "transparent",
      plot_bgcolor: "transparent",
      font: { color: colors.text },
      xaxis: {
        ...(figureLayout?.xaxis as object),
        gridcolor: colors.grid,
        zerolinecolor: colors.grid,
      },
      yaxis: {
        ...(figureLayout?.yaxis as object),
        gridcolor: colors.grid,
        zerolinecolor: colors.grid,
      },
    },
    config: {
      responsive: !fixed,
      displayModeBar: true,
      displaylogo: false,
      modeBarButtonsToRemove: ["sendDataToCloud", "toImage", "lasso2d", "select2d"],
    },
  };
}

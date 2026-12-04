import { describe, expect, it } from "vitest";
import { drawSettings, hasFixedSize } from "./plotly-layout";

const colors = { text: "#111", grid: "#ccc" };
const trace = { type: "scatter", x: [0, 1, 2], y: [0, 1, 0] };

describe("drawSettings", () => {
  it("fills the cell when the figure sets no size", () => {
    const { layout, config } = drawSettings({ data: [trace], layout: { title: "t" } }, colors);
    expect(layout).toMatchObject({
      title: "t",
      autosize: true,
      margin: { l: 50, r: 30, t: 40, b: 50 },
      paper_bgcolor: "transparent",
      plot_bgcolor: "transparent",
      font: { color: "#111" },
    });
    expect(config).toMatchObject({ responsive: true, displaylogo: false });
  });

  it("keeps a fixed size, as ax-plots sets by default", () => {
    const { layout, config } = drawSettings(
      { data: [trace], layout: { width: 700, height: 450 } },
      colors,
    );
    expect(layout).toMatchObject({ width: 700, height: 450, autosize: false });
    expect(layout.margin).toEqual({ l: 50, r: 30, t: 40, b: 50 });
    expect(config.responsive).toBe(false);
  });

  it("adds the theme's grid colours to the figure's own axis settings", () => {
    const { layout } = drawSettings(
      { data: [trace], layout: { xaxis: { title: "x", range: [0, 2] } } },
      colors,
    );
    expect(layout.xaxis).toEqual({ title: "x", range: [0, 2], gridcolor: "#ccc", zerolinecolor: "#ccc" });
    expect(layout.yaxis).toEqual({ gridcolor: "#ccc", zerolinecolor: "#ccc" });
  });

  it("draws a reactive redraw the same as the first render", () => {
    // A slider redraw sends the same layout with new data; it used to lose
    // the margins and config, and Plotly's default margins shrank the plot
    const layout = { width: 700, height: 450, xaxis: { gridcolor: "#ddd" } };
    const first = drawSettings({ data: [{ ...trace, y: [0, 1, 0] }], layout }, colors);
    const redraw = drawSettings({ data: [{ ...trace, y: [0, 2, 0] }], layout }, colors);
    expect(redraw).toEqual(first);
  });

  it("doesn't change the figure it is given", () => {
    const layout = { width: 700, xaxis: { title: "x" } };
    drawSettings({ data: [trace], layout }, colors);
    expect(layout).toEqual({ width: 700, xaxis: { title: "x" } });
  });
});

describe("hasFixedSize", () => {
  it("is true when either dimension is set", () => {
    expect(hasFixedSize({ width: 700 })).toBe(true);
    expect(hasFixedSize({ height: 450 })).toBe(true);
    expect(hasFixedSize({ title: "t" })).toBe(false);
    expect(hasFixedSize(undefined)).toBe(false);
  });
});

import { useRef, useEffect, useMemo, useState, useCallback } from "react";
import Plotly from "plotly.js-dist-min";
import { useLingui } from "@lingui/react/macro";
import {
  setSignalAndReplot,
  type ReactiveBlock,
  type ReactiveSignalMeta,
} from "../lib/reactive-client";
import { keepEveryLinePoint, type Figure } from "../lib/plotly-animation";
import { drawSettings, hasFixedSize, themeColors } from "../lib/plotly-layout";
import { useTabScope } from "../store/tabScope";

interface PlotlyChartProps {
  plotData: string;
}

interface PlotlySpec {
  data: Plotly.Data[];
  layout?: Partial<Plotly.Layout>;
  frames?: Partial<Plotly.Frame>[];
  _reactive?: ReactiveBlock;
}

export function PlotlyChart({ plotData }: PlotlyChartProps) {
  const { t } = useLingui();
  const containerRef = useRef<HTMLDivElement>(null);
  const [renderError, setRenderError] = useState<string | null>(null);

  const spec = useMemo<PlotlySpec | null>(() => {
    try {
      return JSON.parse(plotData) as PlotlySpec;
    } catch {
      console.warn("[PlotlyChart] Failed to parse plot data");
      return null;
    }
  }, [plotData]);

  const reactive = spec?._reactive;

  useEffect(() => {
    if (!containerRef.current || !spec) return;
    setRenderError(null);

    // Animations: steady axes, and every point of each line (see
    // plotly-animation.ts).  Margins, theme colours and sizing come from
    // drawSettings, which the reactive redraw below also uses.
    const figure = keepEveryLinePoint(spec as Figure) as PlotlySpec;
    const settings = drawSettings(figure as Figure, themeColors());
    const layout = settings.layout as Partial<Plotly.Layout>;
    const config = settings.config as Partial<Plotly.Config>;
    const fixedSize = hasFixedSize(spec.layout as Record<string, unknown> | undefined);

    // Track cancellation so a resolving/rejecting Plotly promise can't touch
    // a container that was torn down (cell re-run, unmount) or set error state
    // after this effect was cleaned up.
    let cancelled = false;
    const failed = (err: unknown) => {
      console.error("[PlotlyChart] Failed to render plot", err);
      if (!cancelled) {
        setRenderError(err instanceof Error ? err.message : String(err));
      }
    };

    try {
      Plotly.newPlot(containerRef.current, figure.data, layout, config)
        .then(() => {
          // Animated figures (ax-plots `animate(...)`) carry a top-level
          // `frames` array plus layout.sliders / layout.updatemenus.  The
          // slider steps reference frames by name; addFrames registers them
          // so the play button and slider scrub actually animate.
          if (cancelled || !containerRef.current) return;
          if (figure.frames && figure.frames.length > 0) {
            Plotly.addFrames(containerRef.current, figure.frames);
          }
        })
        .catch(failed);
    } catch (err) {
      // Plotly can also throw synchronously (e.g. invalid trace data).
      failed(err);
    }

    // Resize Plotly charts for print: the print CSS changes the container
    // dimensions, so we need to tell Plotly to re-fit.
    const el = containerRef.current;
    const resizePlot = () => {
      // A chart in a hidden tab has no size to fit; it fits when shown
      if (!el || el.getClientRects().length === 0) return;
      // Use matchMedia to get the actual container width under print layout
      const isPrint = window.matchMedia("print").matches;
      if (isPrint) {
        // Force Plotly to use the container's print-constrained size
        const rect = el.getBoundingClientRect();
        Plotly.relayout(el, { width: rect.width, height: Math.min(rect.height || 400, 500) });
      } else {
        // Restore autosize for screen
        if (fixedSize) {
          Plotly.relayout(el, {
            width: spec.layout?.width ?? undefined,
            height: spec.layout?.height ?? undefined,
          });
        } else {
          Plotly.relayout(el, { autosize: true, width: undefined, height: undefined });
          Plotly.Plots.resize(el);
        }
      }
    };

    window.addEventListener("beforeprint", resizePlot);
    window.addEventListener("afterprint", resizePlot);

    return () => {
      cancelled = true;
      window.removeEventListener("beforeprint", resizePlot);
      window.removeEventListener("afterprint", resizePlot);
      try {
        Plotly.purge(el);
      } catch (err) {
        console.error("[PlotlyChart] Failed to purge plot", err);
      }
    };
  }, [spec]);

  // A chart drawn, or a window resized, while its tab was hidden has the
  // wrong size, so fit it to its container when the tab shows again
  const { visible } = useTabScope();
  const wasVisible = useRef(visible);
  useEffect(() => {
    const shown = visible && !wasVisible.current;
    wasVisible.current = visible;
    const el = containerRef.current as (HTMLDivElement & { _fullLayout?: unknown }) | null;
    if (!shown || !el?._fullLayout || hasFixedSize(spec?.layout as Record<string, unknown> | undefined)) return;
    // resize returns a promise, though its type says void
    Promise.resolve()
      .then(() => Plotly.Plots.resize(el))
      .catch((err: unknown) => console.warn("[PlotlyChart] Failed to resize plot", err));
  }, [visible, spec]);

  if (!spec) {
    return (
      <div className="plot-error">
        {t({
          message: "Failed to parse plot data",
          comment: "Shown in place of a chart whose data in the cell output is not valid JSON",
        })}
      </div>
    );
  }

  return (
    <div className="plotly-chart">
      {renderError && <RenderError reason={renderError} />}
      <div ref={containerRef} className="plotly-output" />
      {reactive && reactive.signals.length > 0 && (
        <ReactiveControls containerRef={containerRef} reactive={reactive} />
      )}
    </div>
  );
}

/** The note above a chart Plotly could not draw */
function RenderError({ reason }: { reason: string }) {
  const { t } = useLingui();
  return (
    <div className="plot-error">
      {t({
        message: `Failed to render plot: ${reason}`,
        comment: "Shown in place of a chart that could not be drawn. reason is the error text from the chart library, in English",
      })}
    </div>
  );
}

interface ReactiveControlsProps {
  containerRef: React.RefObject<HTMLDivElement | null>;
  reactive: ReactiveBlock;
}

/**
 * Live UI controls for signals embedded in a Plotly figure.  Each slider
 * holds local state for instant visual feedback; updates are sent to the
 * Maxima kernel with a "trailing latest" strategy — at most one invoke
 * is in flight per view, and any newer drag value supersedes pending ones.
 */
function ReactiveControls({ containerRef, reactive }: ReactiveControlsProps) {
  const [values, setValues] = useState<Record<string, number>>(() => {
    const initial: Record<string, number> = {};
    for (const sig of reactive.signals) initial[sig.name] = sig.value;
    return initial;
  });

  // When the registered view changes (different cell re-run), reset state
  // to the freshly-parsed signal metadata.
  useEffect(() => {
    const next: Record<string, number> = {};
    for (const sig of reactive.signals) next[sig.name] = sig.value;
    setValues(next);
  }, [reactive.view_id, reactive.signals]);

  const inflightRef = useRef(false);
  const pendingRef = useRef<{ name: string; value: number } | null>(null);

  const dispatch = useCallback(
    async (name: string, value: number) => {
      if (inflightRef.current) {
        pendingRef.current = { name, value };
        return;
      }
      inflightRef.current = true;
      try {
        for (;;) {
          let result;
          try {
            result = await setSignalAndReplot(reactive.view_id, name, value);
          } catch (err) {
            console.warn("[PlotlyChart] set_signal_and_replot failed", err);
            break;
          }
          if (result.plot_data && containerRef.current) {
            try {
              // Draw the new figure exactly as the first render did, so
              // the margins, colours and sizing don't change
              const next = keepEveryLinePoint(JSON.parse(result.plot_data) as Figure) as PlotlySpec;
              const settings = drawSettings(next as Figure, themeColors());
              await Plotly.react(
                containerRef.current,
                next.data,
                settings.layout as Partial<Plotly.Layout>,
                settings.config as Partial<Plotly.Config>,
              );
            } catch {
              console.warn("[PlotlyChart] Failed to parse replot response");
            }
          } else if (result.is_error) {
            console.warn("[PlotlyChart] Replot error:", result.error);
          }
          const next = pendingRef.current;
          pendingRef.current = null;
          if (!next) break;
          name = next.name;
          value = next.value;
        }
      } finally {
        inflightRef.current = false;
      }
    },
    [reactive.view_id, containerRef],
  );

  const onChange = useCallback(
    (sig: ReactiveSignalMeta, value: number) => {
      if (!Number.isFinite(value)) return;
      setValues((prev) => ({ ...prev, [sig.name]: value }));
      dispatch(sig.name, value);
    },
    [dispatch],
  );

  return (
    <div className="reactive-controls">
      {reactive.signals.map((sig) => (
        <SignalControl
          key={sig.name}
          sig={sig}
          value={values[sig.name] ?? sig.value}
          onChange={onChange}
        />
      ))}
    </div>
  );
}

interface SignalControlProps {
  sig: ReactiveSignalMeta;
  value: number;
  onChange: (sig: ReactiveSignalMeta, value: number) => void;
}

function SignalControl({ sig, value, onChange }: SignalControlProps) {
  const label = <span className="reactive-control-name">{sig.name}</span>;

  switch (sig.kind) {
    case "checkbox": {
      const checked = value >= 0.5;
      return (
        <div className="reactive-control reactive-control-checkbox">
          <label>
            <input
              type="checkbox"
              checked={checked}
              onChange={(e) => onChange(sig, e.target.checked ? 1 : 0)}
            />
            {label}
          </label>
        </div>
      );
    }
    case "dropdown": {
      const choices = sig.choices ?? [];
      return (
        <div className="reactive-control reactive-control-dropdown">
          <label>
            {label}
            <select
              value={String(value)}
              onChange={(e) => onChange(sig, Number(e.target.value))}
            >
              {choices.map((c) => (
                <option key={c} value={String(c)}>
                  {formatValue(c)}
                </option>
              ))}
            </select>
          </label>
        </div>
      );
    }
    case "number": {
      return (
        <div className="reactive-control reactive-control-number">
          <label>
            {label}
            <input
              type="number"
              min={sig.lo}
              max={sig.hi}
              step={(sig.hi - sig.lo) / 200 || 0.01}
              value={value}
              onChange={(e) => onChange(sig, Number(e.target.value))}
            />
          </label>
        </div>
      );
    }
    default: {
      // slider (and any unknown kind falls back to a range track)
      const step = (sig.hi - sig.lo) / 200 || 0.01;
      return (
        <div className="reactive-control">
          <label>
            {label}
            <input
              type="range"
              min={sig.lo}
              max={sig.hi}
              step={step}
              value={value}
              onChange={(e) => onChange(sig, Number(e.target.value))}
            />
            <span className="reactive-control-value">{formatValue(value)}</span>
          </label>
        </div>
      );
    }
  }
}

function formatValue(v: number): string {
  if (Math.abs(v) >= 100 || (v !== 0 && Math.abs(v) < 0.01)) {
    return v.toExponential(2);
  }
  return v.toFixed(3);
}

import "uplot/dist/uPlot.min.css";

import { useEffect, useRef } from "react";
import uPlot from "uplot";

const clock = (t: number) => new Date(t * 1000).toLocaleTimeString("en-GB");

export interface Series {
  label: string;
  color: string;
  values: (number | null)[];
  /** scale key: series sharing a key share an axis; at most two keys per chart */
  scale?: string;
}

/** A time series chart (uPlot): time on the horizontal axis, left to right, in every language. */
export function TimeChart({ times, series, height = 180, yMax }: { times: number[]; series: Series[]; height?: number; yMax?: number }) {
  const host = useRef<HTMLDivElement>(null);
  const plot = useRef<uPlot | null>(null);
  const shape = series.map((s) => `${s.label}:${s.scale ?? "y"}`).join("|");

  useEffect(() => {
    if (!host.current) return;
    const css = getComputedStyle(document.documentElement);
    const grid = css.getPropertyValue("--c-line").trim() || "#223";
    const text = css.getPropertyValue("--c-dim").trim() || "#889";
    const scales = [...new Set(series.map((s) => s.scale ?? "y"))];
    const opts: uPlot.Options = {
      width: host.current.clientWidth || 600,
      height,
      padding: [8, 8, 0, 0],
      legend: { show: true, live: true },
      cursor: { drag: { x: false, y: false } },
      scales: Object.fromEntries([["x", { time: true }], ...scales.map((k) => [k, { range: (_u: uPlot, min: number, max: number) => [Math.min(0, min), yMax && k === "y" ? Math.max(yMax, max) : max * 1.15 || 1] as uPlot.Range.MinMax }])]),
      axes: [
        { stroke: text, grid: { stroke: grid, width: 1 }, ticks: { stroke: grid }, font: "11px Vazirmatn, sans-serif", space: 90, values: (_u: uPlot, ticks: number[]) => ticks.map(clock) },
        ...scales.map((k, i) => ({
          scale: k,
          side: i === 0 ? 3 : 1,
          stroke: text,
          grid: { show: i === 0, stroke: grid, width: 1 },
          ticks: { stroke: grid },
          font: "11px Vazirmatn, sans-serif",
          size: 44,
        })),
      ],
      series: [{ label: "", value: (_u: uPlot, v: number | null) => (v == null ? "--" : clock(v)) }, ...series.map((s) => ({ label: s.label, stroke: s.color, width: 1.8, scale: s.scale ?? "y", points: { show: false }, spanGaps: true }))],
    };
    plot.current?.destroy();
    plot.current = new uPlot(opts, [times, ...series.map((s) => s.values)] as uPlot.AlignedData, host.current);
    const ro = new ResizeObserver(() => {
      if (host.current && plot.current) plot.current.setSize({ width: host.current.clientWidth, height });
    });
    ro.observe(host.current);
    return () => {
      ro.disconnect();
      plot.current?.destroy();
      plot.current = null;
    };
    // the chart is rebuilt only when its shape changes; data flows in below
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shape, height, yMax]);

  useEffect(() => {
    plot.current?.setData([times, ...series.map((s) => s.values)] as uPlot.AlignedData);
  }, [times, series]);

  return <div ref={host} dir="ltr" className="w-full text-[11px]" />;
}

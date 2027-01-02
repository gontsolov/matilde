// Draws every canvas[data-chart] of the page with Chart.js, in the page's colors.
import { BarController, BarElement, CategoryScale, Chart, Filler, Legend, LinearScale, LineController, LineElement, PointElement, Tooltip } from "chart.js";
import type { ChartSpec } from "../src/chart";

Chart.register(BarController, BarElement, CategoryScale, Filler, Legend, LinearScale, LineController, LineElement, PointElement, Tooltip);

const day = (value: string, options: Intl.DateTimeFormatOptions) =>
  new Date(value + "T00:00:00Z").toLocaleDateString("en-US", { timeZone: "UTC", month: "short", day: "numeric", ...options });

function draw(canvas: HTMLCanvasElement): Chart {
  const spec = JSON.parse(canvas.dataset.chart!) as ChartSpec;
  const style = getComputedStyle(document.documentElement);
  const color = (name: string) => style.getPropertyValue("--" + name).trim();
  const colors = spec.series.length > 1 ? [color("second"), color("accent")] : [color("accent")];
  const area = spec.kind === "area";
  const font = { family: getComputedStyle(document.body).fontFamily, size: 11 };

  return new Chart<"bar" | "line", number[], string>(canvas, {
    type: area ? "line" : "bar",
    data: {
      labels: spec.days,
      datasets: spec.series.map((s, i) => ({
        label: s.name,
        data: s.values,
        backgroundColor: area ? colors[i] + "26" : colors[i],
        borderColor: colors[i],
        borderWidth: area ? 2 : 0,
        borderRadius: 3,
        maxBarThickness: 28,
        fill: area,
        cubicInterpolationMode: "monotone" as const,
        pointRadius: 0,
        pointHoverRadius: 4,
        pointHoverBackgroundColor: colors[i],
      })),
    },
    options: {
      maintainAspectRatio: false,
      animation: false,
      interaction: { mode: "index", intersect: false },
      scales: {
        x: {
          grid: { display: false },
          border: { color: color("rule") },
          ticks: { color: color("muted"), font, maxRotation: 0, autoSkipPadding: 20, callback: (_, i) => day(spec.days[i]!, {}) },
        },
        y: {
          beginAtZero: true,
          suggestedMax: 4,
          grid: { color: color("rule") },
          border: { display: false },
          ticks: { color: color("muted"), font, precision: 0, maxTicksLimit: 5, padding: 6 },
        },
      },
      plugins: {
        legend: {
          display: spec.series.length > 1,
          align: "end",
          labels: { color: color("muted"), font: { ...font, size: 12 }, usePointStyle: true, pointStyle: "rectRounded", boxHeight: 8 },
        },
        tooltip: {
          backgroundColor: color("ink"),
          titleColor: color("paper"),
          bodyColor: color("paper"),
          titleFont: font,
          bodyFont: { ...font, size: 13 },
          padding: 10,
          cornerRadius: 8,
          displayColors: spec.series.length > 1,
          callbacks: {
            title: ([item]) => {
              const date = spec.days[item!.dataIndex]!;
              return spec.weekly ? "Week of " + day(date, {}) : day(date, { weekday: "short" });
            },
          },
        },
      },
    },
  });
}

const canvases = [...document.querySelectorAll<HTMLCanvasElement>("canvas[data-chart]")];
let charts = canvases.map(draw);
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => {
  charts.forEach((chart) => chart.destroy());
  charts = canvases.map(draw);
});

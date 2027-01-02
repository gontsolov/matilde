/** What client/charts.ts draws, carried in the canvas's data-chart. */
export interface ChartSpec {
  kind: "bar" | "area";
  /** One date per value: the day itself, or the Monday of a week. */
  days: string[];
  weekly?: boolean;
  series: { name: string; values: number[] }[];
}

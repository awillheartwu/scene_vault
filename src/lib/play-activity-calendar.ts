export type PlayPeriod = "day" | "week" | "month" | "year";

const dateLabel = new Intl.DateTimeFormat("zh-CN", { year: "numeric", month: "numeric", day: "numeric" });

export function localDateKey(date: Date): string {
  const year = String(date.getFullYear()).padStart(4, "0");
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

function shift(date: Date, period: PlayPeriod, amount: number): Date {
  const next = new Date(date);
  switch (period) {
    case "day": next.setDate(next.getDate() + amount); break;
    case "week": next.setDate(next.getDate() + amount * 7); break;
    case "month": next.setMonth(next.getMonth() + amount); break;
    case "year": next.setFullYear(next.getFullYear() + amount); break;
  }
  next.setHours(0, 0, 0, 0);
  return next;
}

export function playActivityRange(anchor: string, period: PlayPeriod) {
  const start = new Date(`${anchor}T00:00:00`);
  if (period === "week") start.setDate(start.getDate() - (start.getDay() + 6) % 7);
  if (period === "month") start.setDate(1);
  if (period === "year") start.setMonth(0, 1);
  start.setHours(0, 0, 0, 0);
  const end = shift(start, period, 1);
  const boundariesMs = [start.getTime()];
  const buckets: { key: string; label: string }[] = [];
  const step = period === "year" ? "month" : "day";
  for (let date = start; date < end; date = shift(date, step, 1)) {
    const label = period === "year" ? `${date.getMonth() + 1}月`
      : period === "week" ? `${date.getMonth() + 1}/${date.getDate()}` : String(date.getDate());
    buckets.push({ key: localDateKey(date), label });
    boundariesMs.push(shift(date, step, 1).getTime());
  }
  return {
    start,
    end,
    boundariesMs,
    buckets,
    label: period === "year" ? `${start.getFullYear()} 年`
      : period === "month" ? `${start.getFullYear()} 年 ${start.getMonth() + 1} 月`
      : period === "week" ? `${dateLabel.format(start)} – ${dateLabel.format(shift(end, "day", -1))}`
      : dateLabel.format(start),
  };
}

export function adjacentPlayActivityDate(start: Date, period: PlayPeriod, direction: -1 | 1) {
  return localDateKey(shift(start, period, direction));
}

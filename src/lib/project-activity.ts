const activityDateOptions = {
  month: "numeric",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
} satisfies Intl.DateTimeFormatOptions;

const currentYearFormat = new Intl.DateTimeFormat("zh-CN", activityDateOptions);
const otherYearFormat = new Intl.DateTimeFormat("zh-CN", {
  ...activityDateOptions,
  year: "2-digit",
});
const fullFormat = new Intl.DateTimeFormat("zh-CN", {
  ...activityDateOptions,
  year: "numeric",
  second: "2-digit",
});

export function formatProjectActivity(timestamp: string) {
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) {
    return { text: "尚无活动", title: "尚无活动", datetime: undefined };
  }

  const format = date.getFullYear() === new Date().getFullYear() ? currentYearFormat : otherYearFormat;
  return {
    text: format.format(date),
    title: `最近活动：${fullFormat.format(date)}`,
    datetime: timestamp,
  };
}

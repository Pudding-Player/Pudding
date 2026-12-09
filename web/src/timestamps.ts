import { useEffect, useState } from "react";

type Timestamp = string | Date | null | undefined;

const twoDigits = (value: number) => String(value).padStart(2, "0");

/** 按本地日历精简时间。传入 null 作为参照时始终保留完整日期。 */
export function formatTimestamp(
  value: Timestamp,
  reference: Date | null = new Date(),
) {
  if (value == null || value === "") return "";
  const date = new Date(value);
  if (!Number.isFinite(date.getTime())) return "";

  const year = date.getFullYear();
  const month = date.getMonth();
  const day = date.getDate();
  const time = `${twoDigits(date.getHours())}:${twoDigits(date.getMinutes())}`;
  const monthDay = `${twoDigits(month + 1)}-${twoDigits(day)}`;
  if (reference && year === reference.getFullYear()) {
    if (month === reference.getMonth() && day === reference.getDate())
      return time;
    return `${monthDay} ${time}`;
  }
  return `${String(year).padStart(4, "0")}-${monthDay} ${time}`;
}

/** 同一视图内的时间使用同一个参照日期，停留到次日时自动更新。 */
export function useTimestampFormatter() {
  const [day, setDay] = useState(() => new Date());
  useEffect(() => {
    let timer: number | undefined;
    const refreshDay = () => {
      window.clearTimeout(timer);
      const now = new Date();
      const midnight = new Date(
        now.getFullYear(),
        now.getMonth(),
        now.getDate() + 1,
      );
      setDay((previous) =>
        previous.toDateString() === now.toDateString() ? previous : now,
      );
      timer = window.setTimeout(refreshDay, midnight.getTime() - now.getTime());
    };
    refreshDay();
    window.addEventListener("focus", refreshDay);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("focus", refreshDay);
    };
  }, []);
  return (value: Timestamp) => formatTimestamp(value, day);
}

// Date text and ticks (100 ns units since 0001-01-01), for the filter UI's typed literals. The
// engine owns the real date rules; this only turns what a person types into a literal the engine's
// criteria compare, and a literal back into text for the filter cell.

export const TICKS_PER_DAY = 864_000_000_000n;
const TICKS_PER_SECOND = 10_000_000n;

/** Days from 0001-01-01 to the civil date (proleptic Gregorian; month 1 to 12). */
export function daysFromCivil(y: number, m: number, d: number): number {
  const yy = m <= 2 ? y - 1 : y;
  const era = Math.floor(yy / 400);
  const yoe = yy - era * 400;
  const mp = (m + 9) % 12;
  const doy = Math.floor((153 * mp + 2) / 5) + d - 1;
  const doe = yoe * 365 + Math.floor(yoe / 4) - Math.floor(yoe / 100) + doy;
  // 719162 days separate 0001-01-01 from 1970-01-01.
  return era * 146097 + doe - 719468 + 719162;
}

/** The civil date of a day count since 0001-01-01. */
export function civilFromDays(days: number): { y: number; m: number; d: number } {
  const z = days - 719162 + 719468;
  const era = Math.floor(z / 146097);
  const doe = z - era * 146097;
  const yoe = Math.floor((doe - Math.floor(doe / 1460) + Math.floor(doe / 36524) - Math.floor(doe / 146096)) / 365);
  const doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100));
  const mp = Math.floor((5 * doy + 2) / 153);
  const d = doy - Math.floor((153 * mp + 2) / 5) + 1;
  const m = mp < 10 ? mp + 3 : mp - 9;
  return { y: yoe + era * 400 + (m <= 2 ? 1 : 0), m, d };
}

const DATE = /^(\d{4})-(\d{2})-(\d{2})(?:[ T](\d{1,2}):(\d{2})(?::(\d{2})(?:\.(\d{1,7}))?)?)?$/;

/** `yyyy-MM-dd`, optionally followed by ` HH:mm[:ss[.fffffff]]`, to ticks; null when it is not a date. */
export function parseTicks(text: string): bigint | null {
  const m = DATE.exec(text.trim());
  if (!m) return null;
  const [y, mo, d, h = "0", mi = "0", s = "0", f = ""] = m.slice(1);
  const [yn, mon, dn, hn, minn, sn] = [y, mo, d, h, mi, s].map(Number) as [number, number, number, number, number, number];
  if (yn < 1 || mon < 1 || mon > 12 || dn < 1 || dn > 31 || hn > 23 || minn > 59 || sn > 59) return null;
  const days = daysFromCivil(yn, mon, dn);
  const back = civilFromDays(days);
  if (back.y !== yn || back.m !== mon || back.d !== dn) return null; // 2024-02-31 is not a date
  const frac = BigInt((f + "0000000").slice(0, 7));
  return BigInt(days) * TICKS_PER_DAY + (BigInt(hn) * 3600n + BigInt(minn) * 60n + BigInt(sn)) * TICKS_PER_SECOND + frac;
}

const two = (n: number | bigint) => String(n).padStart(2, "0");

/** `yyyy-MM-dd HH:mm:ss`, with `.fffffff` only when there are fractional ticks. */
export function ticksText(ticks: bigint): string {
  const days = ticks / TICKS_PER_DAY;
  const rem = ticks % TICKS_PER_DAY;
  const { y, m, d } = civilFromDays(Number(days));
  const secs = rem / TICKS_PER_SECOND;
  const frac = rem % TICKS_PER_SECOND;
  const base = `${String(y).padStart(4, "0")}-${two(m)}-${two(d)} ${two(secs / 3600n)}:${two((secs / 60n) % 60n)}:${two(secs % 60n)}`;
  return frac === 0n ? base : `${base}.${String(frac).padStart(7, "0")}`;
}

/** `yyyy-MM-dd` of the day a tick count falls in. */
export function dayText(ticks: bigint): string {
  return ticksText(ticks).slice(0, 10);
}

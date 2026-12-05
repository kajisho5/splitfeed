// 数字の見せ方。

const grouped = new Intl.NumberFormat('en-US', { maximumFractionDigits: 0 });

/// ビット毎秒を kbps に（3桁区切り）。
export function kbps(bitsPerSecond: number): string {
  return grouped.format(Math.round(bitsPerSecond / 1000));
}

/// ミリ秒を秒に（小数2桁）。
export function seconds2(ms: number): string {
  return (ms / 1000).toFixed(2);
}

export function count(value: number): string {
  return grouped.format(value);
}

/// ミリ秒を 00:42:18 の形に。
export function clock(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const pad = (value: number) => String(value).padStart(2, '0');
  return `${pad(Math.floor(total / 3600))}:${pad(Math.floor((total % 3600) / 60))}:${pad(total % 60)}`;
}

/// バイトを MiB に（整数）。
export function mib(bytes: number): string {
  return grouped.format(Math.round(bytes / (1024 * 1024)));
}

/// 残り時間を、切り上げた秒に。
export function secondsLeft(ms: number): number {
  return Math.max(0, Math.ceil(ms / 1000));
}

/// 1秒あたりのコマ数。59.94 のような端数は2桁まで。
export function fps(rate: number): string {
  return Number.isInteger(rate) ? String(rate) : rate.toFixed(2).replace(/0+$/, '').replace(/\.$/, '');
}

/// 時刻（時:分:秒）。
export function timeOfDay(unixMs: number): string {
  const date = new Date(unixMs);
  const pad = (value: number) => String(value).padStart(2, '0');
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

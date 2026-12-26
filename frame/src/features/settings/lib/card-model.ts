/** What a card form can say about a card before native judges it. Native's own
 *  rules, in `zephium-core`, decide; both are tested with the same cases. */

export type CardBrand =
  "visa" | "mastercard" | "amex" | "discover" | "jcb" | "diners_club" | "unionpay" | "unknown";

const NAMES: Record<CardBrand, string> = {
  visa: "Visa",
  mastercard: "Mastercard",
  amex: "Amex",
  discover: "Discover",
  jcb: "JCB",
  diners_club: "Diners Club",
  unionpay: "UnionPay",
  unknown: "Card",
};

const RANGES: ReadonlyArray<readonly [CardBrand, number, number, number]> = [
  ["visa", 1, 4, 4],
  ["amex", 2, 34, 34],
  ["amex", 2, 37, 37],
  ["discover", 6, 622126, 622925],
  ["unionpay", 2, 62, 62],
  ["mastercard", 4, 2221, 2720],
  ["mastercard", 2, 51, 55],
  ["jcb", 4, 3528, 3589],
  ["discover", 4, 6011, 6011],
  ["discover", 3, 644, 649],
  ["discover", 2, 65, 65],
  ["diners_club", 3, 300, 305],
  ["diners_club", 2, 36, 36],
  ["diners_club", 2, 38, 39],
];

const LENGTHS: Record<CardBrand, readonly [number, number]> = {
  visa: [13, 19],
  mastercard: [16, 16],
  amex: [15, 15],
  discover: [16, 19],
  jcb: [16, 19],
  diners_club: [14, 19],
  unionpay: [16, 19],
  unknown: [13, 19],
};

export const brandName = (brand: string): string => NAMES[brand as CardBrand] ?? NAMES.unknown;
export const digitsOf = (text: string): string => text.replace(/[\s-]/gu, "");

export function brandOf(number: string): CardBrand {
  const digits = digitsOf(number);
  for (const [brand, length, from, to] of RANGES) {
    const prefix = Number(digits.slice(0, length));
    if (digits.length >= length && prefix >= from && prefix <= to) return brand;
  }
  return "unknown";
}

function luhn(digits: string): boolean {
  let sum = 0;
  for (let at = 0; at < digits.length; at += 1) {
    let digit = Number(digits[digits.length - 1 - at]);
    if (at % 2 === 1) digit = digit > 4 ? digit * 2 - 9 : digit * 2;
    sum += digit;
  }
  return sum % 10 === 0;
}

export function validNumber(number: string): boolean {
  const digits = digitsOf(number);
  const brand = brandOf(digits);
  const [least, most] = LENGTHS[brand];
  if (!/^\d+$/u.test(digits) || digits.length < least || digits.length > most) return false;
  if (brand === "visa" && ![13, 16, 19].includes(digits.length)) return false;
  return luhn(digits);
}

export const codeLength = (brand: CardBrand): number => (brand === "amex" ? 4 : 3);

export function validCode(code: string, brand: CardBrand): boolean {
  if (brand === "unknown") return /^\d{3,4}$/u.test(code);
  return /^\d+$/u.test(code) && code.length === codeLength(brand);
}

export type PastedCard = { number: string; month: string; year: string; code: string };

/** What follows the number: a month and a year, then the code if there is one. */
const REST =
  /^[\s|,;:]+(0?[1-9]|1[0-2])\s*[|/\-.\s]\s*(20\d{2}|\d{2})(?:[\s|,;:]+(\d{3,4}))?[\s|,;:]*$/u;
const JOINED = /^[\s|,;:]+(0[1-9]|1[0-2])(\d{2})(?:[\s|,;:]+(\d{3,4}))?[\s|,;:]*$/u;

/**
 * Reads a card copied as one line, as virtual card apps hand it out:
 * `4111…|08/29|123`, `4111…|08|2029|123` or `4111 … 4444 08/29 123`.
 * Spaces may stand inside the number and after it, so every place it could end
 * is tried; one with a good check digit is preferred.
 */
export function readPasted(text: string): PastedCard | null {
  const line = text.trim();
  if (line.length > 80 || !/^\d/u.test(line)) return null;
  let digits = "";
  let fallback: PastedCard | null = null;
  for (let at = 0; at < line.length && digits.length < 19; at += 1) {
    const char = line[at]!;
    if (!/[\d\s-]/u.test(char)) break;
    if (!/\d/u.test(char)) continue;
    digits += char;
    if (digits.length < 13) continue;
    const rest = line.slice(at + 1);
    const found = REST.exec(rest) ?? JOINED.exec(rest);
    if (!found) continue;
    const [, month, year, code] = found;
    const card = {
      number: digits,
      month: month!.padStart(2, "0"),
      year: year!.length === 2 ? `20${year!}` : year!,
      code: code ?? "",
    };
    if (validNumber(digits)) return card;
    fallback ??= card;
  }
  return fallback;
}

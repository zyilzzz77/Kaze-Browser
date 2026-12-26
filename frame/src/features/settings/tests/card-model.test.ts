import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import { brandOf, readPasted, validCode, validNumber, type CardBrand } from "../lib/card-model";

const cases = JSON.parse(
  readFileSync(
    new URL("../../../../../crates/zephium-core/src/card_cases.json", import.meta.url),
    "utf8",
  ),
) as {
  numbers: Array<[string, CardBrand, boolean]>;
  codes: Array<[string, CardBrand, boolean]>;
};

describe("a card, judged as native judges it", () => {
  test.each(cases.numbers)("%s is %s, good: %s", (number, brand, good) => {
    expect(brandOf(number)).toBe(brand);
    expect(validNumber(number)).toBe(good);
  });
  test.each(cases.codes)("code %j of a %s card, good: %s", (code, brand, good) => {
    expect(validCode(code, brand)).toBe(good);
  });
});

describe("a card pasted as one line", () => {
  const visa = { number: "4242424242424242", month: "08", year: "2029", code: "123" };
  test.each([
    ["4242424242424242|08/29|123", visa],
    ["4242424242424242|08|2029|123", visa],
    ["4242 4242 4242 4242 08/29 123", visa],
    ["4242-4242-4242-4242, 8/2029, 123", visa],
    ["4242424242424242 0829 123", visa],
    ["  4242424242424242\t08/29\t123\n", visa],
    ["4242424242424242|08/29", { ...visa, code: "" }],
    [
      "378282246310005|12/30|1234",
      { number: "378282246310005", month: "12", year: "2030", code: "1234" },
    ],
    // A number that fails its check digit still fills the form, which says so.
    [
      "4111222233334444|08/29|123",
      { number: "4111222233334444", month: "08", year: "2029", code: "123" },
    ],
    [
      "4111 2222 3333 4444 08/29 123",
      { number: "4111222233334444", month: "08", year: "2029", code: "123" },
    ],
  ])("%s", (text, card) => {
    expect(readPasted(text)).toEqual(card);
  });

  test.each([
    "",
    "hello",
    "4242424242424242",
    "4242424242424242|13/29|123",
    "4242424242424242|08/29|12345",
    "081234567890",
    "https://shop.example/4242424242424242|08/29|123",
    "4".repeat(200),
  ])("%j is no card", (text) => {
    expect(readPasted(text)).toBeNull();
  });
});

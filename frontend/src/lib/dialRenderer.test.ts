import { describe, expect, it } from "vitest";
import { tween } from "./dialRenderer";

describe("tween", () => {
  it("从起点单调过渡，并精确停在目标值", () => {
    const seq = Array.from({ length: 13 }, (_, i) => tween([10], [70], i / 10)[0]);
    expect(seq[0]).toBe(10);
    expect(seq.every((v, i) => i === 0 || v >= seq[i - 1])).toBe(true);
    expect(seq[10]).toBe(70);
    expect(seq[12]).toBe(70);
  });
});

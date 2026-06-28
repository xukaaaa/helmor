import { describe, expect, it } from "vitest";
import {
	REWIND_MODES,
	type RewindMode,
	resolveRewindModes,
} from "./rewind-mode";

describe("resolveRewindModes", () => {
	it("returns all three modes for the claude provider", () => {
		expect(resolveRewindModes("claude")).toEqual<RewindMode[]>([
			"conversation",
			"files",
			"both",
		]);
	});

	it("returns no modes for codex", () => {
		expect(resolveRewindModes("codex")).toEqual([]);
	});

	it("returns no modes for custom codex providers", () => {
		expect(resolveRewindModes("codex:zai")).toEqual([]);
	});

	it.each([
		"cursor",
		"opencode",
		"kimi",
	] as const)("returns no modes for %s", (provider) => {
		expect(resolveRewindModes(provider)).toEqual([]);
	});

	it("returns no modes when provider is null or undefined", () => {
		expect(resolveRewindModes(null)).toEqual([]);
		expect(resolveRewindModes(undefined)).toEqual([]);
	});

	it("exposes the canonical ordered mode list", () => {
		expect(REWIND_MODES).toEqual(["conversation", "files", "both"]);
	});
});

import { describe, expect, it } from "bun:test";
import { parseRewindParams } from "./request-parser.js";

const base = {
	providerSessionId: "psess",
	cwd: "/repo",
};

describe("parseRewindParams", () => {
	it("requires userMessageId for files mode", () => {
		const p = parseRewindParams({
			...base,
			mode: "files",
			userMessageId: "u1",
		});
		expect(p.userMessageId).toBe("u1");
		// forkUpToMessageId unused for files — defaults to empty.
		expect(p.forkUpToMessageId).toBe("");
	});

	it("rejects files mode without userMessageId", () => {
		expect(() => parseRewindParams({ ...base, mode: "files" })).toThrow(
			/userMessageId/,
		);
	});

	it("requires forkUpToMessageId for conversation mode", () => {
		const p = parseRewindParams({
			...base,
			mode: "conversation",
			forkUpToMessageId: "a1",
		});
		expect(p.forkUpToMessageId).toBe("a1");
		expect(p.userMessageId).toBe("");
	});

	it("rejects conversation mode without forkUpToMessageId", () => {
		expect(() => parseRewindParams({ ...base, mode: "conversation" })).toThrow(
			/forkUpToMessageId/,
		);
	});

	it("requires both uuids for both mode", () => {
		const p = parseRewindParams({
			...base,
			mode: "both",
			userMessageId: "u1",
			forkUpToMessageId: "a1",
		});
		expect(p.userMessageId).toBe("u1");
		expect(p.forkUpToMessageId).toBe("a1");
	});

	it("rejects both mode missing either uuid", () => {
		expect(() =>
			parseRewindParams({ ...base, mode: "both", forkUpToMessageId: "a1" }),
		).toThrow(/userMessageId/);
		expect(() =>
			parseRewindParams({ ...base, mode: "both", userMessageId: "u1" }),
		).toThrow(/forkUpToMessageId/);
	});

	it("rejects an unknown mode", () => {
		expect(() =>
			parseRewindParams({ ...base, mode: "sideways", userMessageId: "u1" }),
		).toThrow(/rewind mode/);
	});
});

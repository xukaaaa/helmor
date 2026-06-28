import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { helmorQueryKeys } from "@/lib/query-client";
import { useRewindAgentMutation } from "./use-rewind-agent-mutation";

const apiMocks = vi.hoisted(() => ({
	rewindAgent: vi.fn(),
}));

vi.mock("@/lib/api", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/api")>();
	return { ...actual, rewindAgent: apiMocks.rewindAgent };
});

function createWrapper(queryClient: QueryClient) {
	return function Wrapper({ children }: { children: ReactNode }) {
		return (
			<QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
		);
	};
}

describe("useRewindAgentMutation", () => {
	beforeEach(() => {
		apiMocks.rewindAgent.mockReset();
	});
	afterEach(() => {
		vi.clearAllMocks();
	});

	it("calls rewindAgent with session/message/mode and invalidates the session thread", async () => {
		apiMocks.rewindAgent.mockResolvedValue({ newSessionId: "new-sess" });
		const queryClient = new QueryClient({
			defaultOptions: { queries: { retry: false } },
		});
		const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");
		const { result } = renderHook(
			() => useRewindAgentMutation({ sessionId: "s1" }),
			{ wrapper: createWrapper(queryClient) },
		);

		await act(async () => {
			await result.current.rewind({ messageId: "m1", mode: "conversation" });
		});

		expect(apiMocks.rewindAgent).toHaveBeenCalledWith(
			"s1",
			"m1",
			"conversation",
		);
		expect(invalidateSpy).toHaveBeenCalledWith(
			expect.objectContaining({
				queryKey: [...helmorQueryKeys.sessionMessages("s1"), "thread"],
			}),
		);
	});

	it("surfaces the new session id from the result", async () => {
		apiMocks.rewindAgent.mockResolvedValue({ newSessionId: "forked" });
		const queryClient = new QueryClient({
			defaultOptions: { queries: { retry: false } },
		});
		const { result } = renderHook(
			() => useRewindAgentMutation({ sessionId: "s1" }),
			{ wrapper: createWrapper(queryClient) },
		);

		let res: { newSessionId?: string | null } = {};
		await act(async () => {
			res = await result.current.rewind({ messageId: "m1", mode: "both" });
		});
		expect(res.newSessionId).toBe("forked");
	});

	it("is pending while the rewind is in flight and false after", async () => {
		let resolve!: (v: { filesChanged?: string[] }) => void;
		apiMocks.rewindAgent.mockReturnValue(
			new Promise<{ filesChanged?: string[] }>((r) => (resolve = r)),
		);
		const queryClient = new QueryClient({
			defaultOptions: { queries: { retry: false } },
		});
		const { result } = renderHook(
			() => useRewindAgentMutation({ sessionId: "s1" }),
			{ wrapper: createWrapper(queryClient) },
		);

		let p!: Promise<unknown>;
		act(() => {
			p = result.current.rewind({ messageId: "m1", mode: "files" });
		});
		await waitFor(() => expect(result.current.isPending).toBe(true));
		await act(async () => {
			resolve({ filesChanged: ["a.ts"] });
			await p;
		});
		await waitFor(() => expect(result.current.isPending).toBe(false));
	});

	it("skips the call when a rewind is already in flight", async () => {
		let resolve!: (v: unknown) => void;
		apiMocks.rewindAgent.mockReturnValue(new Promise((r) => (resolve = r)));
		const queryClient = new QueryClient({
			defaultOptions: { queries: { retry: false } },
		});
		const { result } = renderHook(
			() => useRewindAgentMutation({ sessionId: "s1" }),
			{ wrapper: createWrapper(queryClient) },
		);

		act(() => {
			result.current.rewind({ messageId: "m1", mode: "conversation" });
		});
		await waitFor(() => expect(result.current.isPending).toBe(true));
		await act(async () => {
			await result.current.rewind({ messageId: "m2", mode: "conversation" });
		});
		expect(apiMocks.rewindAgent).toHaveBeenCalledTimes(1);
		await act(async () => {
			resolve({ newSessionId: "n" });
		});
	});
});

import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useCallback, useRef } from "react";
import { toast } from "sonner";
import {
	type RewindAgentResult,
	type RewindMode,
	rewindAgent,
	type ThreadMessageLike,
} from "@/lib/api";
import { helmorQueryKeys } from "@/lib/query-client";

interface UseRewindAgentMutationInput {
	sessionId: string;
}

interface RewindInput {
	messageId: string;
	mode: RewindMode;
}

/** Custom event the composer listens for to restore plain text into the
 * editor (re-send semantics after a conversation rewind). See the composer's
 * `helmor:composer-restore` listener. */
export const COMPOSER_RESTORE_EVENT = "helmor:composer-restore";

export function dispatchComposerRestore(sessionId: string, text: string): void {
	window.dispatchEvent(
		new CustomEvent(COMPOSER_RESTORE_EVENT, {
			detail: { sessionId, text },
		}),
	);
}

/** Pull the target user message's plain text out of the cached thread so the
 * composer can restore it after a conversation rewind. Returns `null` when
 * the message isn't in the cache (e.g. evicted) — the caller just skips
 * restore in that case. */
function readUserMessageText(
	queryClient: ReturnType<typeof useQueryClient>,
	sessionId: string,
	messageId: string,
): string | null {
	const cached = queryClient.getQueryData<ThreadMessageLike[]>([
		...helmorQueryKeys.sessionMessages(sessionId),
		"thread",
	]);
	if (!cached) return null;
	const msg = cached.find((m) => m.id === messageId);
	if (!msg) return null;
	const text = msg.content
		.filter(
			(p): p is { type: "text"; id: string; text: string } => p.type === "text",
		)
		.map((p) => p.text)
		.join("\n");
	return text || null;
}

/**
 * Drives a rewind RPC. On success it invalidates the session thread messages
 * so the post-rewind history refetches. The broader UI sync (session-list,
 * active streams) is handled by the `SessionRewound` bridge event published
 * from Rust; this hook only owns the thread cache for its own session.
 *
 * For conversation/both (re-send semantics) it also restores the rewound
 * user message text into the composer so the user can edit + re-send.
 *
 * Guards against concurrent invocations — a second call while one is in flight
 * is a no-op (the SDK can't fork/rewind a session that's mid-operation).
 */
export function useRewindAgentMutation(input: UseRewindAgentMutationInput): {
	rewind: (rewindInput: RewindInput) => Promise<RewindAgentResult>;
	isPending: boolean;
} {
	const queryClient = useQueryClient();
	const inFlightRef = useRef(false);

	const mutation = useMutation({
		mutationFn: (vars: RewindInput) =>
			rewindAgent(input.sessionId, vars.messageId, vars.mode),
		onSuccess: (data) => {
			if (data.warning) {
				toast.warning(data.warning);
			}
			queryClient.invalidateQueries({
				queryKey: [
					...helmorQueryKeys.sessionMessages(input.sessionId),
					"thread",
				],
			});
		},
		onError: (error) => {
			toast.error(error instanceof Error ? error.message : "Rewind failed");
		},
	});

	const rewind = useCallback(
		async (rewindInput: RewindInput): Promise<RewindAgentResult> => {
			if (inFlightRef.current) {
				return {};
			}
			// Capture the prompt text BEFORE the await — onSuccess invalidates
			// the thread cache, so reading after could race the refetch.
			const restoreText =
				rewindInput.mode === "conversation" || rewindInput.mode === "both"
					? readUserMessageText(
							queryClient,
							input.sessionId,
							rewindInput.messageId,
						)
					: null;
			inFlightRef.current = true;
			try {
				const result = await mutation.mutateAsync(rewindInput);
				if (restoreText) {
					dispatchComposerRestore(input.sessionId, restoreText);
				}
				return result;
			} finally {
				inFlightRef.current = false;
			}
		},
		[mutation, queryClient, input.sessionId],
	);

	return {
		rewind,
		isPending: mutation.isPending,
	};
}

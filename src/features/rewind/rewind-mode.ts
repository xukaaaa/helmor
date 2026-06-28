import type { RewindMode } from "@/lib/api";

export type { RewindMode };

/** Canonical order shown in the rewind menu. */
export const REWIND_MODES: readonly RewindMode[] = [
	"conversation",
	"files",
	"both",
];

/**
 * Rewind is Claude-only — the SDK APIs (`forkSession` for conversation,
 * `Query.rewindFiles` for files) are Claude-specific. Other providers get no
 * rewind UI. Mirrors Paseo's capability gating but collapses it to a provider
 * check since no other Helmor provider supports rewind.
 *
 * Accepts a loose `string` because the session summary carries `agentType` as
 * an untyped string — only the `=== "claude"` check matters here.
 */
export function resolveRewindModes(
	provider: string | null | undefined,
): RewindMode[] {
	if (provider === "claude") {
		return [...REWIND_MODES];
	}
	return [];
}

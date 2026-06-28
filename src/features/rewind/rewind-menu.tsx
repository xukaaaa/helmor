import { Undo2 } from "lucide-react";
import { useCallback } from "react";
import { Button } from "@/components/ui/button";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { RewindMode } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { resolveRewindModes } from "./rewind-mode";
import { useRewindAgentMutation } from "./use-rewind-agent-mutation";

const MODE_LABEL_KEY: Record<RewindMode, string> = {
	conversation: "rewindConversation",
	files: "rewindFiles",
	both: "rewindBoth",
};

export interface RewindMenuProps {
	/** Available modes — empty list hides the menu (provider gate). */
	modes: RewindMode[];
	messageId: string;
	onRewind: (mode: RewindMode) => void;
	isPending: boolean;
}

/**
 * Per-user-message rewind trigger. Claude-only by construction — callers pass
 * `resolveRewindModes(provider)`, which is empty for every other provider so
 * this renders nothing. Mirrors Paseo's Undo2 dropdown but collapses the
 * capability-flag system to a provider check.
 */
export function RewindMenu({
	modes,
	messageId,
	onRewind,
	isPending,
}: RewindMenuProps) {
	const { t } = useI18n();

	if (modes.length === 0) return null;

	const trigger = (
		<Button
			type="button"
			variant="ghost"
			size="icon-sm"
			data-testid="rewind-menu-trigger"
			data-message-id={messageId}
			aria-label={t("rewindAction")}
			disabled={isPending}
			className={cn(
				"shrink-0 text-muted-foreground/28 hover:bg-accent/60 hover:text-muted-foreground focus-visible:border-transparent focus-visible:ring-0",
				isPending && "opacity-60",
			)}
		>
			<Undo2 className="size-3.5" strokeWidth={1.8} />
		</Button>
	);

	return (
		<DropdownMenu>
			<DropdownMenuTrigger asChild>{trigger}</DropdownMenuTrigger>
			<DropdownMenuContent align="end" className="w-56">
				{modes.map((mode) => (
					<DropdownMenuItem
						key={mode}
						data-testid={`rewind-menu-${mode}`}
						onClick={() => onRewind(mode)}
						className="cursor-pointer"
					>
						{t(MODE_LABEL_KEY[mode])}
					</DropdownMenuItem>
				))}
			</DropdownMenuContent>
		</DropdownMenu>
	);
}

/**
 * Wires the menu to the rewind mutation for a specific user message. Only
 * mounted when the host row has a `sessionId` + `provider` (so legacy callers
 * that render `ChatUserMessage` with just a `message` don't pull in the
 * React Query client this hook needs).
 */
export function RewindMenuContainer({
	sessionId,
	messageId,
	provider,
}: {
	sessionId: string;
	messageId: string;
	provider: string | null | undefined;
}) {
	const { rewind, isPending } = useRewindAgentMutation({ sessionId });
	const handleRewind = useCallback(
		(mode: RewindMode) => {
			void rewind({ messageId, mode });
		},
		[rewind, messageId],
	);
	return (
		<RewindMenu
			modes={resolveRewindModes(provider)}
			messageId={messageId}
			onRewind={handleRewind}
			isPending={isPending}
		/>
	);
}

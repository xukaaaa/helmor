import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RewindMode } from "@/lib/api";
import { RewindMenu } from "./rewind-menu";

function renderMenu(
	props: Partial<Parameters<typeof RewindMenu>[0]> & {
		modes?: RewindMode[];
	} = {},
) {
	const queryClient = new QueryClient({
		defaultOptions: { queries: { retry: false } },
	});
	const modes = props.modes ?? ["conversation", "files", "both"];
	const onRewind = props.onRewind ?? vi.fn();
	const utils = render(
		<QueryClientProvider client={queryClient}>
			<RewindMenu
				modes={modes}
				messageId={props.messageId ?? "m1"}
				onRewind={onRewind}
				isPending={props.isPending ?? false}
			/>
		</QueryClientProvider>,
	);
	return { ...utils, onRewind };
}

describe("RewindMenu", () => {
	beforeEach(() => {
		vi.clearAllMocks();
	});
	afterEach(() => {
		cleanup();
	});

	it("renders nothing when there are no available modes (non-claude provider)", () => {
		const { container } = renderMenu({ modes: [] });
		expect(
			container.querySelector("[data-testid='rewind-menu-trigger']"),
		).toBeNull();
	});

	it("renders a trigger when modes are available", () => {
		renderMenu();
		expect(screen.getByTestId("rewind-menu-trigger")).toBeInTheDocument();
	});

	it("disables the trigger while a rewind is pending", () => {
		renderMenu({ isPending: true });
		expect(screen.getByTestId("rewind-menu-trigger")).toBeDisabled();
	});

	it.each([
		["conversation", "rewind-menu-conversation"],
		["files", "rewind-menu-files"],
		["both", "rewind-menu-both"],
	] as const)("fires onRewind with mode %s when its item is clicked", async (mode, testId) => {
		const user = userEvent.setup();
		const { onRewind } = renderMenu();

		await user.click(screen.getByTestId("rewind-menu-trigger"));
		const item = await screen.findByTestId(testId);
		await user.click(item);

		expect(onRewind).toHaveBeenCalledWith(mode);
	});
});

import { test, expect, type Page } from "@playwright/test";

// OVERLAY_WIDTH and OVERLAY_HEIGHT in src-tauri/src/overlay.rs.
test.use({ viewport: { width: 266, height: 50 } });

type Handler = (event: { event: string; id: number; payload: unknown }) => void;
type TestWindow = Window & {
  overlayCalls: string[];
  emitToOverlay: (event: string, payload: unknown) => void;
};

async function openOverlay(page: Page) {
  await page.addInitScript(() => {
    const callbacks = new Map<number, Handler>();
    const listeners = new Map<string, Set<number>>();
    let nextId = 1;
    const calls: string[] = [];
    Object.assign(window, {
      overlayCalls: calls,
      emitToOverlay: (event: string, payload: unknown) => {
        for (const id of listeners.get(event) ?? [])
          callbacks.get(id)?.({ event, id, payload });
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: {
        unregisterListener: (event: string, id: number) =>
          listeners.get(event)?.delete(id),
      },
      __TAURI_INTERNALS__: {
        metadata: {
          currentWindow: { label: "recording_overlay" },
          currentWebview: { label: "recording_overlay" },
        },
        transformCallback: (callback: Handler) => {
          callbacks.set(nextId, callback);
          return nextId++;
        },
        unregisterCallback: (id: number) => callbacks.delete(id),
        invoke: async (
          command: string,
          args: { event: string; handler: number },
        ) => {
          calls.push(command);
          if (command === "plugin:event|listen") {
            const ids = listeners.get(args.event) ?? new Set();
            listeners.set(args.event, ids.add(args.handler));
            return args.handler;
          }
          if (command === "get_app_settings")
            return { app_language: "en", overlay_position: "bottom" };
          return null;
        },
      },
    });
  });
  await page.goto("/src/overlay/index.html");
  // The last listener the overlay registers.
  await page.waitForFunction(
    () =>
      (window as unknown as TestWindow).overlayCalls.filter(
        (call) => call === "plugin:event|listen",
      ).length >= 10,
  );
  await page.waitForTimeout(300);
}

const emit = (page: Page, event: string, payload: unknown = null) =>
  page.evaluate(
    ([event, payload]) =>
      (window as unknown as TestWindow).emitToOverlay(event as string, payload),
    [event, payload],
  );

const calls = (page: Page, command: string) =>
  page.evaluate(
    (command) =>
      (window as unknown as TestWindow).overlayCalls.filter(
        (call) => call === command,
      ).length,
    command,
  );

test("a learned word shows after a dictation, and its undo forgets it", async ({
  page,
}) => {
  await openOverlay(page);
  await emit(page, "show-overlay", "recording");
  await emit(page, "show-overlay", "transcribing");
  await page.waitForTimeout(300);
  await emit(page, "hide-overlay");
  await page.waitForTimeout(600);

  await emit(page, "overlay-learned-word", "Coolify");
  await emit(page, "show-overlay", "learned_word");

  const label = page.getByText('Added "Coolify"');
  const undo = page.getByRole("button", { name: "Undo" });
  await expect(label).toBeInViewport({ ratio: 1 });
  await expect(undo).toBeInViewport({ ratio: 1 });
  await expect(page.locator(".ov-stage")).toHaveCSS("opacity", "1");
  await page.screenshot({ path: "test-results/learned-word.png" });

  await undo.click();
  expect(await calls(page, "forget_learned_word")).toBe(1);
  expect(await calls(page, "dismiss_overlay_notice")).toBe(1);
});

import { userEvent } from "vite-plus/test/browser";
import { expect, it } from "vite-plus/test";
import { hasKeyboardFocus, trackKeyboardFocus } from "./keyboardFocus";

it("shows focus the keyboard moved, not focus a script moves after Esc or a click", async () => {
  document.body.innerHTML =
    '<button id="a">a</button><button id="b">b</button><input id="field" /><button id="c">c</button>';
  const find = (id: string) => document.getElementById(id)!;
  const stop = trackKeyboardFocus(document);
  try {
    await userEvent.click(find("a"));
    await userEvent.keyboard("{Escape}");
    find("b").focus();
    expect(find("b").matches(":focus-visible")).toBe(true);
    expect(hasKeyboardFocus(find("b"))).toBe(false);

    await userEvent.keyboard("{Tab}");
    expect(hasKeyboardFocus(find("field"))).toBe(true);
    await userEvent.keyboard("{Tab}");
    expect(document.activeElement).toBe(find("c"));
    expect(hasKeyboardFocus(find("c"))).toBe(true);
    // Esc after moving by keyboard still shows where focus returns.
    await userEvent.keyboard("{Escape}");
    find("b").focus();
    expect(hasKeyboardFocus(find("b"))).toBe(true);

    await userEvent.click(find("field"));
    expect(hasKeyboardFocus(find("field"))).toBe(true);
    // An arrow that moves the caret is not navigation.
    await userEvent.keyboard("{ArrowLeft}{Escape}");
    find("b").focus();
    expect(hasKeyboardFocus(find("b"))).toBe(false);
  } finally {
    stop();
    document.body.innerHTML = "";
  }
});
